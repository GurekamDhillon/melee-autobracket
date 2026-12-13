//! Ranking within a type and the set picker (spec "Calibration").
//!
//! [`Cdf`] holds, per kind, sorted quantile points of `raw` over the reference sample (built
//! offline by `examples/moment_dist.rs`, versioned, loaded by the server and the wasm). A
//! moment's rank is its percentile within its own kind. [`pick`] takes the best with variety
//! under the caps.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{Kind, Moment};

/// The fewest reference samples (points) a kind needs for the table to be loaded: under it,
/// the kind's percentiles are too coarse to hold a p90 floor (review M1).
pub const MIN_POINTS: usize = 20;

/// Per-kind quantile points of `raw`, ascending.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Cdf {
    pub version: String,
    pub kinds: BTreeMap<String, Vec<f32>>,
}

impl Cdf {
    pub fn from_json(b: &[u8]) -> Result<Cdf, String> {
        let mut c: Cdf = serde_json::from_slice(b).map_err(|e| format!("moments cdf: {e}"))?;
        for v in c.kinds.values_mut() {
            if v.iter().any(|x| !x.is_finite()) {
                return Err("moments cdf: a point is not finite".into());
            }
            v.sort_by(f32::total_cmp);
        }
        // Every kind, each with enough points: a table that fails open for a kind is refused.
        for k in Kind::ALL {
            match c.kinds.get(k.key()) {
                None => return Err(format!("moments cdf: no points for {}", k.key())),
                Some(v) if v.len() < MIN_POINTS => {
                    return Err(format!("moments cdf: {} has {} points, under {MIN_POINTS}", k.key(), v.len()))
                }
                Some(_) => {}
            }
        }
        Ok(c)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("cdf serialises")
    }

    /// The table from raw samples: per kind at most `points` evenly spaced quantiles (every
    /// sample when there are fewer). `version` is left empty for the caller.
    pub fn build(samples: &BTreeMap<Kind, Vec<f32>>, points: usize) -> Cdf {
        let mut kinds = BTreeMap::new();
        for (k, v) in samples {
            let mut v: Vec<f32> = v.iter().copied().filter(|x| x.is_finite()).collect();
            if v.is_empty() {
                continue;
            }
            v.sort_by(f32::total_cmp);
            let q = if v.len() <= points || points < 2 {
                v
            } else {
                let n = v.len() - 1;
                (0..points).map(|i| v[(i * n + (points - 1) / 2) / (points - 1)]).collect()
            };
            kinds.insert(k.key().to_owned(), q);
        }
        Cdf { version: String::new(), kinds }
    }
}

/// The moment's percentile within its kind: the share of the kind's points at or under its
/// `raw`, in `0..=1`. A kind without data ranks 0.0: it never clears a floor (review M1).
pub fn rank(m: &Moment, cdf: &Cdf) -> f32 {
    match cdf.kinds.get(m.kind.key()) {
        Some(v) if !v.is_empty() => v.partition_point(|&x| x <= m.raw) as f32 / v.len() as f32,
        _ => 0.0,
    }
}

/// A moment of game `game` (the caller's id) with its percentile.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Ranked {
    pub game: i64,
    pub moment: Moment,
    pub pct: f32,
}

/// The picker's limits: at most `per_set` moments, `per_game` from one game, each at or above
/// percentile `floor`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Caps {
    pub per_set: usize,
    pub per_game: usize,
    pub floor: f32,
}

impl Caps {
    /// A ladder set: 3 per set, 2 per game, each at its kind's p90 or above.
    pub const SET: Caps = Caps { per_set: 3, per_game: 2, floor: 0.90 };
}

/// The best moments under `caps`, best first. Candidates under the floor are dropped; a moment
/// whose span overlaps a better one of the same game is dropped (one clip per span); and no
/// kind is taken twice until every qualifying kind that still fits has one (variety).
pub fn pick(mut all: Vec<Ranked>, caps: Caps) -> Vec<Ranked> {
    all.retain(|r| r.pct >= caps.floor);
    all.sort_by(|a, b| {
        b.pct
            .total_cmp(&a.pct)
            .then(b.moment.raw.total_cmp(&a.moment.raw))
            .then(a.game.cmp(&b.game))
            .then(a.moment.from.cmp(&b.moment.from))
            .then(a.moment.kind.cmp(&b.moment.kind))
    });
    // Overlaps first: a span keeps only its best moment, taken or not.
    let mut kept: Vec<Ranked> = Vec::new();
    for r in all {
        let clash = kept
            .iter()
            .any(|k| k.game == r.game && k.moment.from <= r.moment.to && r.moment.from <= k.moment.to);
        if !clash {
            kept.push(r);
        }
    }
    let mut out: Vec<Ranked> = Vec::new();
    let mut taken = vec![false; kept.len()];
    let fits = |out: &[Ranked], r: &Ranked| {
        out.len() < caps.per_set && out.iter().filter(|o| o.game == r.game).count() < caps.per_game
    };
    let mut kinds: BTreeSet<Kind> = BTreeSet::new();
    for (i, r) in kept.iter().enumerate() {
        if !kinds.contains(&r.moment.kind) && fits(&out, r) {
            kinds.insert(r.moment.kind);
            out.push(r.clone());
            taken[i] = true;
        }
    }
    for (i, r) in kept.iter().enumerate() {
        if !taken[i] && fits(&out, r) {
            out.push(r.clone());
        }
    }
    out.sort_by(|a, b| b.pct.total_cmp(&a.pct));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(kind: Kind, from: i32, raw: f32) -> Moment {
        Moment { kind, from, to: from + 100, focus: from + 50, by_port: 1, raw }
    }

    fn r(game: i64, kind: Kind, from: i32, pct: f32) -> Ranked {
        Ranked { game, moment: m(kind, from, pct), pct }
    }

    #[test]
    fn rank_is_percentile_within_kind() {
        let mut s = BTreeMap::new();
        s.insert(Kind::Edgeguard, (1..=100).map(|i| i as f32 / 100.0).collect::<Vec<_>>());
        s.insert(Kind::Spike, vec![10.0, 20.0, 30.0, 40.0]);
        let cdf = Cdf::build(&s, 101);
        assert!((rank(&m(Kind::Edgeguard, 0, 0.9), &cdf) - 0.9).abs() < 1e-6);
        assert_eq!(rank(&m(Kind::Edgeguard, 0, 0.0), &cdf), 0.0);
        assert_eq!(rank(&m(Kind::Edgeguard, 0, 5.0), &cdf), 1.0);
        // The same raw ranks by its own kind's sample.
        assert_eq!(rank(&m(Kind::Spike, 0, 0.9), &cdf), 0.0);
        assert_eq!(rank(&m(Kind::Spike, 0, 25.0), &cdf), 0.5);
        // No data for a kind: 0.0 (review M1).
        assert_eq!(rank(&m(Kind::Read, 0, 0.1), &cdf), 0.0);
        // A table without every kind is refused; with every kind at MIN_POINTS, it round-trips.
        assert!(Cdf::from_json(cdf.to_json().as_bytes()).unwrap_err().contains("no points"));
        let full: BTreeMap<Kind, Vec<f32>> =
            Kind::ALL.iter().map(|&k| (k, (0..MIN_POINTS).map(|i| i as f32).collect())).collect();
        let full = Cdf::build(&full, 101);
        assert_eq!(Cdf::from_json(full.to_json().as_bytes()).unwrap(), full);
        let mut short = full.clone();
        short.kinds.get_mut("spike").unwrap().pop();
        assert!(Cdf::from_json(short.to_json().as_bytes()).unwrap_err().contains("under 20"));
        let thin = Cdf::build(&s, 11);
        let e = &thin.kinds["edgeguard"];
        assert_eq!((e.len(), e[0], e[10]), (11, 0.01, 1.0));
        assert!(Cdf::from_json(b"{\"version\":\"x\",\"kinds\":{\"spike\":[1,null]}}").is_err());
    }

    #[test]
    fn pick_takes_every_kind_before_a_second() {
        let all = vec![
            r(1, Kind::Edgeguard, 0, 0.99),
            r(2, Kind::Edgeguard, 0, 0.98),
            r(3, Kind::Edgeguard, 0, 0.97),
            r(1, Kind::Comeback, 1000, 0.91),
        ];
        let p = pick(all, Caps::SET);
        let kinds: Vec<Kind> = p.iter().map(|x| x.moment.kind).collect();
        assert_eq!(kinds, [Kind::Edgeguard, Kind::Edgeguard, Kind::Comeback]);
        assert_eq!(p[1].game, 2);
    }

    #[test]
    fn pick_caps_three_per_set_two_per_game() {
        let all: Vec<Ranked> = (0..6).map(|i| r(1 + i64::from(i >= 3), Kind::ALL[i as usize], i * 1000, 0.95)).collect();
        let p = pick(all, Caps::SET);
        assert_eq!(p.len(), 3);
        assert_eq!(p.iter().filter(|x| x.game == 1).count(), 2);
        let one_game: Vec<Ranked> = (0..5).map(|i| r(7, Kind::ALL[i as usize], i * 1000, 0.95)).collect();
        assert_eq!(pick(one_game, Caps::SET).len(), 2);
    }

    #[test]
    fn overlaps_keep_the_better() {
        // An edgeguard that is also a spike: one clip for the span, the better-ranked kind.
        let all = vec![r(1, Kind::Edgeguard, 500, 0.93), r(1, Kind::Spike, 500, 0.97), r(2, Kind::Edgeguard, 500, 0.92)];
        let p = pick(all, Caps::SET);
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].game, p[0].moment.kind), (1, Kind::Spike));
        assert_eq!((p[1].game, p[1].moment.kind), (2, Kind::Edgeguard));
    }

    #[test]
    fn below_floor_dropped() {
        let p = pick(vec![r(1, Kind::Read, 0, 0.89), r(1, Kind::Spike, 500, 0.9)], Caps::SET);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].moment.kind, Kind::Spike);
    }
}
