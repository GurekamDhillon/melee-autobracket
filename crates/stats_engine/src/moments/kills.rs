//! The kill detectors: edgeguard, zero to death, spike, signature kill and read. Each reads
//! the killing conversions of [`crate::conversions`].

use std::collections::BTreeMap;
use std::sync::OnceLock;

use replay::FrameState;

use super::{offstage, stage_edge, Kind, Moment};
use crate::analyse::Models;
use crate::conversions::Conversion;

/// A zero-to-death starts at or under this percent.
pub const ZTD_MAX_START: f32 = 5.0;
/// ...and has at least this many distinct moves (a lone hit that kills is no combo).
pub const ZTD_MIN_MOVES: u16 = 2;
/// A read: the kill's conversion starts within this many frames of the victim leaving a missed
/// tech, a roll or a ledge option.
pub const READ_WINDOW: i32 = 30;

/// The per-character signature moves (internal character id -> catalog moves), as data.
fn signature_table() -> &'static BTreeMap<u8, Vec<String>> {
    static T: OnceLock<BTreeMap<u8, Vec<String>>> = OnceLock::new();
    T.get_or_init(|| {
        // Keys that are not character ids (`_note`) are skipped.
        let raw: BTreeMap<String, serde_json::Value> =
            serde_json::from_str(include_str!("signature.json")).expect("signature.json parses");
        raw.into_iter()
            .filter_map(|(k, v)| Some((k.parse::<u8>().ok()?, serde_json::from_value(v).ok()?)))
            .collect()
    })
}

/// Whether catalog move `mv` is a signature finisher of internal character `ch`.
pub fn is_signature(ch: u8, mv: &str) -> bool {
    signature_table().get(&ch).is_some_and(|ms| ms.iter().any(|m| m == mv))
}

/// What the kill detectors need of one killing conversion.
struct Kill<'a> {
    c: &'a Conversion,
    /// Index of the first hit's frame and of the killing hit's frame.
    first: usize,
    hit: usize,
    /// Index of the stock drop.
    end: usize,
    /// The victim's percent on the killing hit.
    kill_percent: f32,
}

fn index_of(frames: &[FrameState], frame: i32) -> usize {
    frames.partition_point(|f| f.frame < frame).min(frames.len() - 1)
}

fn killing<'a>(frames: &[FrameState], convs: &'a [Conversion]) -> Vec<(usize, Kill<'a>)> {
    let mut out = Vec::new();
    for (n, c) in convs.iter().enumerate() {
        let (true, Some(end_frame)) = (c.did_kill, c.end_frame) else { continue };
        let first = index_of(frames, c.start_frame);
        let end = index_of(frames, end_frame);
        // The killing hit: the last frame whose percent stepped up before the drop.
        let mut hit = first;
        for i in (first.max(1)..end).rev() {
            if frames[i].p[c.victim].percent > frames[i - 1].p[c.victim].percent {
                hit = i;
                break;
            }
        }
        out.push((n, Kill { c, first, hit, end, kill_percent: frames[hit].p[c.victim].percent }));
    }
    out
}

fn moment(frames: &[FrameState], k: &Kill, kind: Kind, raw: f32) -> Moment {
    Moment {
        kind,
        from: frames[k.first].frame,
        to: frames[k.end].frame,
        focus: frames[k.hit].frame,
        by_port: frames[k.first].p[k.c.attacker].port,
        raw,
    }
}

/// `1 - percent / 200`, in `0..=1`: an early kill ranks higher.
fn early(percent: f32) -> f32 {
    (1.0 - percent / 200.0).clamp(0.0, 1.0)
}

/// P(kill) the punish model gave the conversion at its start (the frame before its first hit).
fn p_kill(frames: &[FrameState], models: &Models, c: &Conversion) -> Option<f32> {
    let m = models.punish.as_ref()?;
    let i = frames.partition_point(|f| f.frame < c.start_frame).saturating_sub(1);
    Some(m.predict(&frames[i], c.attacker).1)
}

pub(super) fn all(frames: &[FrameState], convs: &[Conversion], models: &Models) -> Vec<Moment> {
    let mut out = Vec::new();
    for (_, k) in killing(frames, convs) {
        let c = k.c;
        let v = c.victim;
        let stage = frames[k.first].stage;

        // Edgeguard: offstage at the first hit, never back on the stage before the drop.
        let regained = frames[k.first..k.end].iter().any(|f| {
            let p = &f.p[v];
            !p.airborne && p.x.abs() <= stage_edge(f.stage) && p.y >= -5.0
        });
        if offstage(&frames[k.first].p[v], stage) && !regained {
            out.push(moment(frames, &k, Kind::Edgeguard, early(k.kill_percent)));
        }

        // Zero to death.
        if c.start_percent <= ZTD_MAX_START && c.moves >= ZTD_MIN_MOVES {
            let raw = p_kill(frames, models, c).map_or((f32::from(c.moves) / 10.0).min(1.0), |p| 1.0 - p);
            out.push(moment(frames, &k, Kind::ZeroToDeath, raw));
        }

        // Spike: offstage at the killing hit and sent downward (within 3 frames of the hit), or a
        // shine.
        let hit_f = &frames[k.hit];
        let attacker = &hit_f.p[c.attacker];
        let down = frames[k.hit..(k.hit + 4).min(frames.len())]
            .iter()
            .map(|f| f.p[v].attack_vy)
            .fold(0.0f32, f32::min);
        let shine = crate::moves::move_of(attacker.char_id, attacker.action) == Some("shine");
        if offstage(&hit_f.p[v], hit_f.stage) && (down < 0.0 || shine) {
            out.push(moment(frames, &k, Kind::Spike, (-down).max(if shine { 1.0 } else { 0.0 })));
        }

        // Signature kill.
        if let Some(mv) = crate::moves::move_of(attacker.char_id, attacker.action) {
            if is_signature(attacker.char_id, mv) {
                out.push(moment(frames, &k, Kind::Signature, early(k.kill_percent)));
            }
        }

        // Read: the victim left a missed tech, a roll or a ledge option just before.
        let left = frames[..=k.first]
            .iter()
            .rev()
            .take(READ_WINDOW as usize + 1)
            .position(|f| is_read_state(f.p[v].action));
        if left.is_some() {
            out.push(moment(frames, &k, Kind::Read, early(k.kill_percent)));
        }
    }
    out
}

/// Missed tech (`DownBound`, `DownWait`), ground or tech rolls, and the ledge options (the
/// action-state classes `habits.rs` counts).
pub fn is_read_state(s: u16) -> bool {
    matches!(s, 0xB7 | 0xB8 | 0xBF | 0xC0 | 0xC8 | 0xC9 | 0xE9 | 0xEA | 0xFE..=0x107)
}

#[cfg(test)]
mod tests {
    use super::super::test_util::G;
    use super::super::{find, GameInfo, Kind};
    use crate::analyse::Models;

    fn kinds(g: &G) -> Vec<(Kind, u8)> {
        let info = GameInfo { start_stocks: 4, winner_port: None };
        find(g.frames(), &Models::default(), None, &info)
            .into_iter()
            .filter(|m| m.kind.is_kill())
            .map(|m| (m.kind, m.by_port))
            .collect()
    }

    /// Port 1 hits port 2 offstage (x = 120, airborne) at `pct` and it loses the stock.
    fn gimp(pct: f32, land: bool) -> G {
        let g = G::new(600).set(1, 0, 299, move |p, _| p.percent = pct);
        let g = g.set(1, 300, 360, |p, _| {
            p.x = 120.0;
            p.airborne = true;
        });
        let g = g.hits(1, 300, 1, 8.0, 0x41);
        let g = if land {
            g.set(1, 330, 335, |p, _| {
                p.x = 80.0;
                p.airborne = false;
            })
        } else {
            g
        };
        g.kill(1, 360)
    }

    #[test]
    fn edgeguard_offstage_kill_with_no_regain() {
        assert!(kinds(&gimp(20.0, false)).contains(&(Kind::Edgeguard, 1)));
        assert!(!kinds(&gimp(20.0, true)).iter().any(|k| k.0 == Kind::Edgeguard));
    }

    fn combo(start_pct: f32) -> G {
        let g = G::new(600).set(1, 0, 99, move |p, _| p.percent = start_pct);
        g.hits(1, 100, 5, 20.0, 0x41).kill(1, 200)
    }

    #[test]
    fn zero_to_death_from_zero_percent() {
        assert!(kinds(&combo(0.0)).contains(&(Kind::ZeroToDeath, 1)));
    }

    #[test]
    fn zero_to_death_not_from_twenty() {
        assert!(!kinds(&combo(20.0)).iter().any(|k| k.0 == Kind::ZeroToDeath));
    }

    #[test]
    fn spike_on_downward_hit() {
        let g = gimp(50.0, false).set(1, 300, 302, |p, _| p.attack_vy = -3.0);
        assert!(kinds(&g).contains(&(Kind::Spike, 1)));
        assert!(!kinds(&gimp(50.0, false)).iter().any(|k| k.0 == Kind::Spike));
    }

    #[test]
    fn shine_spike_counts() {
        // Fox (internal 1) in a down-B state at the hit.
        let shine = (0x155u16..=0x200).find(|&a| crate::moves::move_of(1, a) == Some("shine")).unwrap();
        let g = gimp(50.0, false).set(0, 0, 600, |p, _| p.char_id = 1).set(0, 300, 315, move |p, _| p.action = shine);
        assert!(kinds(&g).contains(&(Kind::Spike, 1)));
    }

    #[test]
    fn signature_needs_a_listed_move() {
        // Captain Falcon (internal 2): the knee is listed, a jab is not.
        let knee = (0x41u16..=0x50).find(|&a| crate::moves::move_of(2, a) == Some("knee")).unwrap();
        let g = combo(40.0).set(0, 148, 160, move |p, _| p.action = knee);
        assert!(kinds(&g).contains(&(Kind::Signature, 1)));
        let jab = (0x2Cu16..=0x40).find(|&a| crate::moves::move_of(2, a) == Some("jab")).unwrap();
        let g = combo(40.0).set(0, 100, 200, move |p, _| p.action = jab);
        assert!(!kinds(&g).iter().any(|k| k.0 == Kind::Signature));
    }

    #[test]
    fn signature_table_loads_every_character() {
        assert!(super::is_signature(2, "knee"));
        assert!(super::is_signature(22, "shine"));
        assert!(!super::is_signature(2, "jab"));
        assert_eq!(super::signature_table().len(), 26);
    }

    #[test]
    fn read_after_missed_tech() {
        let g = combo(60.0).set(1, 80, 85, |p, _| p.action = 0xB8);
        assert!(kinds(&g).contains(&(Kind::Read, 1)));
        let g = combo(60.0).set(1, 30, 35, |p, _| p.action = 0xB8);
        assert!(!kinds(&g).iter().any(|k| k.0 == Kind::Read));
    }
}
