//! The shared moment library (spec `docs/superpowers/specs/2026-12-12-connected-moments-design.md`):
//! named moment types found in one 1v1 game's frames, ranked within their own type
//! ([`rank`]), and picked with variety under the set caps ([`pick`]).
//!
//! Used by the ladder highlight picker, the recap worker (comebacks), the stream labels and
//! Moonwalk (`wasm_mw::mw_moments`). Detectors read `&[FrameState]` and
//! [`crate::conversions`]; where a type uses the site models ([`Models`]) or a win% series,
//! their outputs are its `raw` measure, never hand weights.

mod game;
mod kills;
mod rank;
#[cfg(test)]
pub(crate) mod test_util;

use replay::{FrameState, PlayerFrame};
use serde::{Deserialize, Serialize};

use crate::analyse::Models;
use crate::winprob::Series;

pub use game::{turning_point, winner_from_frames};
pub use rank::{pick, rank, Caps, Cdf, Ranked, MIN_POINTS};

/// A moment type. [`Kind::label`] is the owner's label (Dec 12); [`Kind::key`] the stable id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "&'static str", try_from = "String")]
pub enum Kind {
    Edgeguard,
    ZeroToDeath,
    Spike,
    Signature,
    Read,
    Comeback,
    Clutch,
    FourStock,
    Survival,
    Recovery,
}

impl TryFrom<String> for Kind {
    type Error = String;
    fn try_from(s: String) -> Result<Kind, String> {
        Kind::from_key(&s).ok_or_else(|| format!("unknown moment kind {s:?}"))
    }
}

impl From<Kind> for &'static str {
    fn from(k: Kind) -> &'static str {
        k.key()
    }
}

impl Kind {
    pub const ALL: [Kind; 10] = [
        Kind::Edgeguard,
        Kind::ZeroToDeath,
        Kind::Spike,
        Kind::Signature,
        Kind::Read,
        Kind::Comeback,
        Kind::Clutch,
        Kind::FourStock,
        Kind::Survival,
        Kind::Recovery,
    ];

    /// The owner's display label (Dec 12 answers, item 6).
    pub fn label(self) -> &'static str {
        match self {
            Kind::Edgeguard => "Edgeguard",
            Kind::ZeroToDeath => "Zero to death",
            Kind::Spike => "Spike",
            Kind::Signature => "Signature kill",
            Kind::Read => "Read",
            Kind::Comeback => "Comeback",
            Kind::Clutch => "Clutch",
            Kind::FourStock => "Four stock",
            Kind::Survival => "Survival",
            Kind::Recovery => "Recovery",
        }
    }

    /// The stable id, for JSON and the database.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Edgeguard => "edgeguard",
            Kind::ZeroToDeath => "zero_to_death",
            Kind::Spike => "spike",
            Kind::Signature => "signature",
            Kind::Read => "read",
            Kind::Comeback => "comeback",
            Kind::Clutch => "clutch",
            Kind::FourStock => "four_stock",
            Kind::Survival => "survival",
            Kind::Recovery => "recovery",
        }
    }

    pub fn from_key(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.key() == s)
    }

    /// Clip frames before and after the moment's own span, by type (spec "Windows by type").
    pub fn window(self) -> (i32, i32) {
        match self {
            Kind::Edgeguard | Kind::Spike => (60, 40),
            Kind::ZeroToDeath => (45, 40),
            Kind::Comeback => (0, 0),
            Kind::Survival => (90, 60),
            _ => (60, 40),
        }
    }

    /// Whether the moment ends in a kill by its player.
    pub fn is_kill(self) -> bool {
        matches!(self, Kind::Edgeguard | Kind::ZeroToDeath | Kind::Spike | Kind::Signature | Kind::Read)
    }
}

/// The longest comeback span, in frames.
pub const COMEBACK_CAP: i32 = 480;

/// One moment: frames `from ..= to` of its game (its own span, before any clip window),
/// `focus` the frame it turns on (the killing hit, the low point), `by_port` the 1-based port
/// whose moment it is, `raw` the type's own measure (higher is better within the type).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Moment {
    pub kind: Kind,
    pub from: i32,
    pub to: i32,
    pub focus: i32,
    pub by_port: u8,
    pub raw: f32,
}

impl Moment {
    /// The clip frames: the type's lead and tail around the span, within `first ..= last`;
    /// when longer than `cap`, the last `cap` frames (the end is kept).
    pub fn clip(&self, first: i32, last: i32, cap: i32) -> (i32, i32) {
        let (lead, tail) = self.kind.window();
        let to = self.to.saturating_add(tail).min(last);
        let mut from = self.from.saturating_sub(lead).max(first);
        if to - from > cap {
            from = to - cap;
        }
        (from, to)
    }
}

/// What a detector needs beyond the frames.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GameInfo {
    /// `PlayerStart.start_stocks` (4 in a normal game).
    pub start_stocks: u8,
    /// The winner's port; `None` for a game with no winner (LRAS, a tie).
    pub winner_port: Option<u8>,
}

/// The stage's edge (`|x|` of the main platform's ledge) for the legal stages; a rough 85 else.
pub fn stage_edge(stage: u16) -> f32 {
    match stage {
        2 => 63.4,  // Fountain of Dreams
        3 => 87.8,  // Pokemon Stadium
        8 => 56.0,  // Yoshi's Story
        28 => 77.3, // Dream Land
        31 => 71.3, // Battlefield
        32 => 85.6, // Final Destination
        _ => 85.0,
    }
}

/// "Offstage": `|x| > edge + 5` or `y < -5`.
pub fn offstage(p: &PlayerFrame, stage: u16) -> bool {
    p.x.abs() > stage_edge(stage) + 5.0 || p.y < -5.0
}

/// Every moment of one 1v1 game, sorted by `from` then kind. `series` is the win% series
/// when the caller has one (the server); the page passes `None` and comebacks are ranked by
/// stock deficit alone (owner, Dec 12).
pub fn find(frames: &[FrameState], models: &Models, series: Option<&Series>, info: &GameInfo) -> Vec<Moment> {
    if frames.is_empty() {
        return Vec::new();
    }
    let convs = crate::conversions(frames);
    let mut out = kills::all(frames, &convs, models);
    out.extend(game::all(frames, &convs, models, series, info));
    out.sort_by(|a, b| a.from.cmp(&b.from).then(a.kind.cmp(&b.kind)).then(a.by_port.cmp(&b.by_port)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_the_owners() {
        let labels: Vec<&str> = Kind::ALL.iter().map(|k| k.label()).collect();
        assert_eq!(
            labels,
            [
                "Edgeguard",
                "Zero to death",
                "Spike",
                "Signature kill",
                "Read",
                "Comeback",
                "Clutch",
                "Four stock",
                "Survival",
                "Recovery"
            ]
        );
    }

    #[test]
    fn keys_round_trip() {
        for k in Kind::ALL {
            assert_eq!(Kind::from_key(k.key()), Some(k));
            assert_eq!(serde_json::to_string(&k).unwrap(), format!("\"{}\"", k.key()));
        }
        assert_eq!(Kind::from_key("nope"), None);
    }

    #[test]
    fn offstage_uses_edge_plus_five() {
        let p = |x: f32, y: f32| PlayerFrame { x, y, ..PlayerFrame::default() };
        assert!(!offstage(&p(85.6 + 4.9, 0.0), 32));
        assert!(offstage(&p(-(85.6 + 5.1), 0.0), 32));
        assert!(offstage(&p(0.0, -5.1), 32));
        assert!(!offstage(&p(60.0, 0.0), 31));
    }

    #[test]
    fn clip_uses_the_kinds_window_and_cap() {
        let m = Moment { kind: Kind::Survival, from: 1000, to: 1100, focus: 1050, by_port: 1, raw: 0.9 };
        assert_eq!(m.clip(-123, 9000, 480), (910, 1160));
        assert_eq!(m.clip(-123, 1120, 480), (910, 1120));
        assert_eq!(m.clip(-123, 9000, 100), (1060, 1160));
    }
}
