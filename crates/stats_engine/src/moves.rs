//! Move events from a 1v1 game: every use of a catalog move by each player, whether it
//! connected, and the numbers the move cards show (the opponent's percent, the launch angle,
//! ledgedash frames).
//!
//! Which action states are which move comes from `move_states.json` (generated from the
//! silhouette corpus): `common` attack states shared by every fighter, then per internal
//! character id its `specials` (the B moves) and `extra` (its own states of other moves).
//! Captain Falcon's `fair` is named `knee`, Fox's and Falco's `down_b` `shine`.

use replay::{FrameState, PlayerFrame};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

/// One use of a move in a game.
#[derive(Debug, Clone, PartialEq)]
pub struct MoveEvent {
    /// Catalog move name.
    pub mv: &'static str,
    /// The game frame the move started (its first action-state frame).
    pub frame: i32,
    pub hit: bool,
    /// A hit that was the opponent's last hit before losing that stock.
    pub kill: bool,
    /// Attacks: the opponent's percent at that moment (before the damage); ledgedash: frames
    /// from leaving the ledge to standing on stage (0 for a missed one); tech: 1.
    pub value: f32,
    /// A hit's launch angle of the opponent in degrees, 0 = forward, 90 = up (mirrored by the
    /// attacker's facing), from the opponent's knockback on the first frame after hitlag.
    pub angle: Option<f32>,
}

/// Every catalog move name, so the table's names become `&'static str`.
pub const MOVES: &[&str] = &[
    "jab",
    "ftilt",
    "utilt",
    "dtilt",
    "dash_attack",
    "fsmash",
    "usmash",
    "dsmash",
    "nair",
    "fair",
    "bair",
    "uair",
    "dair",
    "grab",
    "neutral_b",
    "side_b",
    "up_b",
    "down_b",
    "knee",
    "shine",
    "ledgedash",
    "tech",
];

const FALCON: u8 = 2;
const FOX: u8 = 1;
const FALCO: u8 = 22;

/// Frames after a use ends in which the opponent's percent rising still counts as its hit.
const HIT_AFTER: usize = 8;
/// A projectile's window after the use ends (cut short by the thrower's next use).
const PROJECTILE_AFTER: usize = 60;
/// Frames from leaving the ledge in which a ledgedash must stand on stage.
const LEDGEDASH_WINDOW: usize = 60;
/// Frames after a hit in which the opponent's hitlag must end for the angle to count.
const ANGLE_LOOKAHEAD: usize = 40;

const AIR_DODGE: u16 = 0xEC;
const CLIFF_CATCH: u16 = 0xFC;
const CLIFF_WAIT: u16 = 0xFD;

/// Moves whose hit lands after the thrower has moved on, by internal character id.
const PROJECTILES: &[(u8, &[&str])] = &[
    (0, &["neutral_b"]),                      // Mario: fireball
    (1, &["neutral_b"]),                      // Fox: laser
    (6, &["neutral_b", "side_b", "down_b"]),  // Link: arrow, boomerang, bomb
    (7, &["neutral_b"]),                      // Sheik: needles
    (8, &["neutral_b", "side_b", "up_b"]),    // Ness: PK Flash, PK Fire, PK Thunder
    (9, &["down_b"]),                         // Peach: turnip
    (10, &["neutral_b"]),                     // Ice Climbers: ice shot
    (12, &["neutral_b"]),                     // Pikachu: thunder jolt
    (13, &["neutral_b", "side_b", "down_b"]), // Samus: charge shot, missile, bomb
    (14, &["up_b"]),                          // Yoshi: egg toss
    (16, &["neutral_b"]),                     // Mewtwo: shadow ball
    (17, &["neutral_b"]),                     // Luigi: fireball
    (19, &["side_b"]),                        // Zelda: Din's Fire
    (20, &["neutral_b", "side_b", "down_b"]), // Young Link: arrow, boomerang, bomb
    (21, &["neutral_b"]),                     // Dr. Mario: pill
    (22, &["neutral_b"]),                     // Falco: laser
    (23, &["neutral_b"]),                     // Pichu: thunder jolt
    (24, &["neutral_b"]),                     // Game & Watch: chef
];

#[derive(Deserialize)]
struct RawChar {
    #[serde(default)]
    specials: BTreeMap<String, Vec<u16>>,
    #[serde(default)]
    extra: BTreeMap<String, Vec<u16>>,
}

#[derive(Deserialize)]
struct RawTable {
    common: BTreeMap<String, Vec<u16>>,
    chars: BTreeMap<String, RawChar>,
}

struct Table {
    common: HashMap<u16, &'static str>,
    chars: HashMap<u8, HashMap<u16, &'static str>>,
}

fn name(s: &str) -> &'static str {
    MOVES.iter().copied().find(|m| *m == s).unwrap_or_else(|| panic!("move_states.json: unknown move {s}"))
}

/// The catalog name of `mv` for internal character `ch`.
fn named(ch: u8, mv: &'static str) -> &'static str {
    match (ch, mv) {
        (FALCON, "fair") => "knee",
        (FOX | FALCO, "down_b") => "shine",
        _ => mv,
    }
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let raw: RawTable = serde_json::from_str(include_str!("move_states.json")).expect("move_states.json parses");
        let common: HashMap<u16, &'static str> =
            raw.common.iter().flat_map(|(m, ids)| ids.iter().map(move |&id| (id, name(m)))).collect();
        let chars = raw
            .chars
            .iter()
            .map(|(id, c)| {
                let ch: u8 = id.parse().expect("move_states.json: character id");
                let mut map: HashMap<u16, &'static str> = common.iter().map(|(&s, &m)| (s, named(ch, m))).collect();
                for (m, ids) in c.extra.iter().chain(&c.specials) {
                    for &s in ids {
                        map.insert(s, named(ch, name(m)));
                    }
                }
                (ch, map)
            })
            .collect();
        Table { common, chars }
    })
}

/// The catalog move of action state `action` for internal character `ch`, if it is one.
pub fn move_of(ch: u8, action: u16) -> Option<&'static str> {
    let t = table();
    match t.chars.get(&ch) {
        Some(m) => m.get(&action).copied(),
        None => t.common.get(&action).map(|&m| named(ch, m)),
    }
}

fn is_projectile(ch: u8, mv: &str) -> bool {
    PROJECTILES.iter().any(|(c, ms)| *c == ch && ms.contains(&mv))
}

fn is_dead(s: u16) -> bool {
    s <= 0x0A
}

fn is_grabbed(s: u16) -> bool {
    (0xDF..=0xE8).contains(&s)
}

fn is_cliff(s: u16) -> bool {
    (CLIFF_CATCH..=0x107).contains(&s)
}

/// Fall, jump and ledge-jump states: what may come between leaving the ledge and the air dodge.
fn is_ledgedash_air(s: u16) -> bool {
    (0x19..=0x22).contains(&s) || (0x104..=0x107).contains(&s)
}

fn rose(frames: &[FrameState], j: usize, o: usize) -> bool {
    j > 0 && frames[j].p[o].stocks == frames[j - 1].p[o].stocks && frames[j].p[o].percent > frames[j - 1].p[o].percent
}

/// A use: frames `start..end` in one move.
struct Use {
    mv: &'static str,
    ch: u8,
    start: usize,
    end: usize,
}

fn uses(frames: &[FrameState], k: usize) -> Vec<Use> {
    let mut out: Vec<Use> = Vec::new();
    let mut prev: Option<&'static str> = None;
    for (i, f) in frames.iter().enumerate() {
        let me = &f.p[k];
        let mv = move_of(me.char_id, me.action);
        match (mv, prev) {
            (Some(m), Some(p)) if m == p => {
                if let Some(u) = out.last_mut() {
                    u.end = i + 1;
                }
            }
            (Some(m), _) => out.push(Use { mv: m, ch: me.char_id, start: i, end: i + 1 }),
            (None, _) => {}
        }
        prev = mv;
    }
    out
}

/// The launch angle after a hit on frame `h`, mirrored by `facing`.
fn angle(frames: &[FrameState], h: usize, o: usize, facing: f32) -> Option<f32> {
    let end = (h + 1 + ANGLE_LOOKAHEAD).min(frames.len());
    let opp: &PlayerFrame = frames.get(h + 1..end)?.iter().map(|f| &f.p[o]).find(|p| p.hitlag <= 0.0)?;
    let (vx, vy) = (opp.attack_vx, opp.attack_vy);
    if vx.hypot(vy) < 1e-4 {
        return None;
    }
    let dir = if facing < 0.0 { -1.0 } else { 1.0 };
    Some(vy.atan2(vx * dir).to_degrees())
}

/// Whether the opponent's stocks drop after frame `h` before their percent next rises.
fn killed(frames: &[FrameState], h: usize, o: usize) -> bool {
    let stocks = frames[h].p[o].stocks;
    for j in h + 1..frames.len() {
        if frames[j].p[o].stocks < stocks {
            return true;
        }
        if rose(frames, j, o) {
            return false;
        }
    }
    false
}

fn attack_events(frames: &[FrameState], k: usize, out: &mut Vec<MoveEvent>) {
    let o = 1 - k;
    let all = uses(frames, k);
    for (n, u) in all.iter().enumerate() {
        let next = all.get(n + 1).map_or(frames.len(), |v| v.start);
        let after = if is_projectile(u.ch, u.mv) { PROJECTILE_AFTER } else { HIT_AFTER };
        let window = u.start..(u.end + after).min(next).min(frames.len());
        let facing = frames[u.start].p[k].facing;
        let start_pct = frames[u.start].p[o].percent;
        let event = if u.mv == "grab" {
            // A grab does no damage: it connects when the opponent is held.
            let held = window.clone().find(|&j| is_grabbed(frames[j].p[o].action));
            MoveEvent {
                mv: u.mv,
                frame: frames[u.start].frame,
                hit: held.is_some(),
                kill: false,
                value: held.map_or(start_pct, |j| frames[j].p[o].percent),
                angle: None,
            }
        } else {
            let rises: Vec<usize> = window.clone().filter(|&j| rose(frames, j, o)).collect();
            match (rises.first(), rises.last()) {
                (Some(&first), Some(&last)) => MoveEvent {
                    mv: u.mv,
                    frame: frames[u.start].frame,
                    hit: true,
                    kill: killed(frames, last, o),
                    value: frames[first - 1].p[o].percent,
                    angle: angle(frames, last, o, facing),
                },
                _ => MoveEvent {
                    mv: u.mv,
                    frame: frames[u.start].frame,
                    hit: false,
                    kill: false,
                    value: start_pct,
                    angle: None,
                },
            }
        };
        out.push(event);
    }
}

fn tech_events(frames: &[FrameState], k: usize, out: &mut Vec<MoveEvent>) {
    for i in 1..frames.len() {
        let (was, now) = (frames[i - 1].p[k].action, frames[i].p[k].action);
        if was == now {
            continue;
        }
        let hit = match now {
            0xC7..=0xC9 => true,
            0xB7 | 0xBF => false,
            _ => continue,
        };
        out.push(MoveEvent { mv: "tech", frame: frames[i].frame, hit, kill: false, value: 1.0, angle: None });
    }
}

fn ledgedash_events(frames: &[FrameState], k: usize, out: &mut Vec<MoveEvent>) {
    for i in 1..frames.len() {
        let (was, now) = (frames[i - 1].p[k].action, frames[i].p[k].action);
        if !matches!(was, CLIFF_CATCH | CLIFF_WAIT) || !is_ledgedash_air(now) {
            continue;
        }
        // Left the ledge by dropping or jumping on frame `i`: an attempt once it air dodges with
        // nothing but falling or jumping before.
        let end = (i + LEDGEDASH_WINDOW + 1).min(frames.len());
        let mut dodged = false;
        let mut landed = None;
        for (j, f) in frames.iter().enumerate().take(end).skip(i) {
            let me = &f.p[k];
            if !dodged {
                if me.action == AIR_DODGE {
                    dodged = true;
                } else if !is_ledgedash_air(me.action) {
                    break;
                }
                continue;
            }
            if is_dead(me.action) || matches!(me.action, CLIFF_CATCH | CLIFF_WAIT) {
                break;
            }
            if !me.airborne && !is_cliff(me.action) {
                landed = Some(j);
                break;
            }
        }
        if !dodged {
            continue;
        }
        out.push(MoveEvent {
            mv: "ledgedash",
            frame: frames[i].frame,
            hit: landed.is_some(),
            kill: false,
            value: landed.map_or(0.0, |j| (j - i) as f32),
            angle: None,
        });
    }
}

/// Every move event of each player, in game order; index = the `FrameState.p` side.
pub fn move_events(frames: &[FrameState]) -> [Vec<MoveEvent>; 2] {
    std::array::from_fn(|k| {
        let mut out = Vec::new();
        attack_events(frames, k, &mut out);
        tech_events(frames, k, &mut out);
        ledgedash_events(frames, k, &mut out);
        out.sort_by_key(|e| e.frame);
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use replay::testkit::SlpBuilder;
    use replay::PlayerKind;

    const WAIT: u16 = 0x0E;
    const FALL: u16 = 0x1D;
    const LANDING: u16 = 0x2B;
    const NESS: u8 = 8;
    const MARTH: u8 = 18;

    /// One frame of both players: `(attacker, opponent)`.
    type Step = (PlayerFrame, PlayerFrame);

    fn pf(ch: u8, action: u16, percent: f32) -> PlayerFrame {
        PlayerFrame { char_id: ch, action, stocks: 4, percent, facing: 1.0, ..PlayerFrame::default() }
    }

    /// Builds a real `.slp` from the steps (P1 = side 0) and reads its frames back.
    fn game(steps: &[Step]) -> Vec<FrameState> {
        let mut b = SlpBuilder::new().player(1, steps[0].0.char_id, PlayerKind::Human).player(
            2,
            steps[0].1.char_id,
            PlayerKind::Human,
        );
        for (t, (a, o)) in steps.iter().enumerate() {
            let f = t as i32;
            b = b.pre_frame(f, 1).frame_state(f, 1, *a).pre_frame(f, 2).frame_state(f, 2, *o);
        }
        replay::frames(&b.end(7, None).build()).expect("frames")
    }

    /// `n` frames of the attacker in `action` while the opponent stands at `pct`.
    fn run(ch: u8, action: u16, n: usize, pct: f32) -> Vec<Step> {
        vec![(pf(ch, action, 0.0), pf(MARTH, WAIT, pct)); n]
    }

    fn events(steps: &[Step]) -> Vec<MoveEvent> {
        move_events(&game(steps))[0].clone()
    }

    #[test]
    fn table_covers_named_moves() {
        assert_eq!(move_of(FALCON, 66), Some("knee"));
        assert_eq!(move_of(MARTH, 66), Some("fair"));
        assert_eq!(move_of(FOX, 360), Some("shine"));
        assert_eq!(move_of(FALCO, 361), Some("shine"));
        assert_eq!(move_of(NESS, 342), Some("usmash"));
        assert_eq!(move_of(MARTH, WAIT), None);
    }

    #[test]
    fn a_hit() {
        // Marth's ftilt; the opponent goes from 20% to 33% on its 4th frame.
        let mut s = run(MARTH, WAIT, 3, 20.0);
        s.extend(run(MARTH, 51, 3, 20.0));
        let mut hit = run(MARTH, 51, 5, 33.0);
        hit[0].1.hitlag = 5.0;
        hit[1].1.hitlag = 4.0;
        hit[2].1.attack_vx = -1.0; // launched backward and up, attacker facing left
        hit[2].1.attack_vy = 1.0;
        for st in &mut hit {
            st.0.facing = -1.0;
        }
        s[3].0.facing = -1.0;
        s.extend(hit);
        s.extend(run(MARTH, WAIT, 20, 33.0));
        let e = events(&s);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].mv, "ftilt");
        assert_eq!(e[0].frame, 3);
        assert!(e[0].hit && !e[0].kill);
        assert_eq!(e[0].value, 20.0);
        let a = e[0].angle.expect("angle");
        assert!((a - 45.0).abs() < 1e-3, "{a}");
    }

    #[test]
    fn a_whiff() {
        let mut s = run(MARTH, WAIT, 3, 50.0);
        s.extend(run(MARTH, 63, 30, 50.0));
        s.extend(run(MARTH, WAIT, 9, 50.0));
        // Damage after the 8-frame window is not the usmash's.
        s.extend(run(MARTH, WAIT, 10, 60.0));
        let e = events(&s);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].mv, "usmash");
        assert!(!e[0].hit && !e[0].kill && e[0].angle.is_none());
        assert_eq!(e[0].value, 50.0);
    }

    #[test]
    fn a_kill() {
        let mut s = run(MARTH, WAIT, 2, 120.0);
        s.extend(run(MARTH, 58, 4, 120.0));
        s.extend(run(MARTH, 58, 10, 140.0));
        s.extend(run(MARTH, WAIT, 30, 140.0));
        let mut dead = run(MARTH, WAIT, 10, 0.0);
        for st in &mut dead {
            st.1.stocks = 3;
        }
        s.extend(dead);
        let e = events(&s);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].mv, "fsmash");
        assert!(e[0].hit && e[0].kill);
        assert_eq!(e[0].value, 120.0);

        // A hit followed by another hit before the stock goes is not a kill.
        let mut s = run(MARTH, WAIT, 2, 120.0);
        s.extend(run(MARTH, 58, 4, 120.0));
        s.extend(run(MARTH, 58, 10, 140.0));
        s.extend(run(MARTH, WAIT, 30, 140.0));
        s.extend(run(MARTH, WAIT, 5, 150.0));
        let mut dead = run(MARTH, WAIT, 10, 0.0);
        for st in &mut dead {
            st.1.stocks = 3;
        }
        s.extend(dead);
        let e = events(&s);
        assert!(e[0].hit && !e[0].kill);
    }

    #[test]
    fn falcon_fair_is_knee() {
        let mut s = run(FALCON, WAIT, 2, 0.0);
        s.extend(run(FALCON, 66, 20, 0.0));
        s.extend(run(FALCON, WAIT, 2, 0.0));
        let e = events(&s);
        assert_eq!(e.iter().map(|e| e.mv).collect::<Vec<_>>(), ["knee"]);
    }

    #[test]
    fn fox_and_falco_down_b_is_shine() {
        for ch in [FOX, FALCO] {
            let mut s = run(ch, WAIT, 2, 0.0);
            s.extend(run(ch, 360, 3, 0.0));
            s.extend(run(ch, 361, 3, 10.0));
            s.extend(run(ch, 0x18, 3, 10.0));
            s.extend(run(ch, 362, 3, 10.0));
            s.extend(run(ch, WAIT, 20, 10.0));
            let e = events(&s);
            assert_eq!(e.iter().map(|e| (e.mv, e.hit)).collect::<Vec<_>>(), [("shine", true), ("shine", false)]);
        }
    }

    #[test]
    fn ness_usmash_state() {
        let mut s = run(NESS, WAIT, 2, 0.0);
        s.extend(run(NESS, 342, 20, 0.0));
        s.extend(run(NESS, WAIT, 2, 0.0));
        let e = events(&s);
        assert_eq!(e.iter().map(|e| e.mv).collect::<Vec<_>>(), ["usmash"]);
    }

    #[test]
    fn projectile_hit_lands_later() {
        let mut s = run(FOX, WAIT, 2, 0.0);
        s.extend(run(FOX, 341, 5, 0.0));
        s.extend(run(FOX, WAIT, 30, 0.0));
        s.extend(run(FOX, WAIT, 10, 3.0));
        let e = events(&s);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].mv, "neutral_b");
        assert!(e[0].hit);
    }

    /// A ledge sequence: on the ledge, drop, air dodge, then `after` frames airborne before
    /// standing (`land`) or not.
    fn ledge(after: usize, land: bool) -> Vec<Step> {
        let mut s = run(MARTH, CLIFF_WAIT, 5, 0.0);
        let air = |a: u16| {
            let mut st = pf(MARTH, a, 0.0);
            st.airborne = true;
            (st, pf(MARTH, WAIT, 0.0))
        };
        s.push(air(FALL));
        s.push(air(0x1B)); // jump
        s.extend(std::iter::repeat_n(air(AIR_DODGE), 1 + after));
        if land {
            s.extend(run(MARTH, LANDING, 10, 0.0));
        }
        s.extend(run(MARTH, WAIT, 5, 0.0));
        s
    }

    #[test]
    fn a_ledgedash() {
        let e = events(&ledge(2, true));
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].mv, "ledgedash");
        assert!(e[0].hit);
        assert_eq!(e[0].frame, 5);
        // drop (1) + jump (1) + air dodge (3) frames, then standing.
        assert_eq!(e[0].value, 5.0);
    }

    #[test]
    fn a_missed_ledgedash() {
        // Airborne for over 60 frames after leaving the ledge.
        let mut s = ledge(70, false);
        // Then regrabbing; the second air dodge never lands either.
        s.extend(ledge(70, false));
        let e = events(&s);
        assert_eq!(e.len(), 2);
        assert!(e.iter().all(|e| e.mv == "ledgedash" && !e.hit));
        // Dropping and landing without an air dodge is no ledgedash at all.
        let mut s = run(MARTH, CLIFF_WAIT, 5, 0.0);
        let mut st = pf(MARTH, FALL, 0.0);
        st.airborne = true;
        s.push((st, pf(MARTH, WAIT, 0.0)));
        s.extend(run(MARTH, LANDING, 5, 0.0));
        assert!(events(&s).is_empty());
    }

    #[test]
    fn tech_and_missed_tech() {
        let mut s = run(MARTH, WAIT, 2, 0.0);
        s.extend(run(MARTH, 0xC8, 10, 0.0));
        s.extend(run(MARTH, WAIT, 2, 0.0));
        s.extend(run(MARTH, 0xB7, 10, 0.0));
        s.extend(run(MARTH, WAIT, 2, 0.0));
        let e = events(&s);
        assert_eq!(
            e.iter().map(|e| (e.mv, e.hit, e.value)).collect::<Vec<_>>(),
            [("tech", true, 1.0), ("tech", false, 1.0)]
        );
    }

    #[test]
    fn grab_connects_when_held() {
        let mut s = run(MARTH, WAIT, 2, 30.0);
        s.extend(run(MARTH, 212, 5, 30.0));
        let mut held = run(MARTH, 0xD9, 10, 30.0);
        for st in &mut held {
            st.1.action = 0xDF;
        }
        s.extend(held);
        let e = events(&s);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].mv, "grab");
        assert!(e[0].hit);
        assert_eq!(e[0].value, 30.0);
    }

    #[test]
    fn sides_are_separate() {
        let mut s = run(MARTH, 57, 5, 0.0);
        for st in &mut s {
            st.1.action = 56;
        }
        let ev = move_events(&game(&s));
        assert_eq!(ev[0][0].mv, "dtilt");
        assert_eq!(ev[1][0].mv, "utilt");
    }
}
