//! Live model stats: the server reads every set on the live relay ([`crate::live`]) as it is
//! played and runs the win% model and the approved site models (danger, punish) on its frames,
//! for the stream page (`GET /v1/live/stats`, `GET /v1/live/{event}/{set}/stats`).
//!
//! Display only, like the relay: nothing here is a result or read by one. The win% weights stay
//! on the server (they are never served to pages); the page gets numbers. The state is in memory
//! and gone on a restart.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use replay::live::LiveFrames;
use replay::FrameState;
use serde_json::{json, Value};
use stats_engine::winprob::{self, Series, WinProb};
use stats_engine::Models;
use tokio::sync::broadcast::error::RecvError;

use crate::state::AppState;

/// The relay's event id for the staging demo's replayed games ([`crate::live_demo`]).
pub const DEMO_EVENT: i64 = -1;

/// Frames between win% and danger points (as the recaps sample them).
const EVERY: i32 = 10;
/// Frames between snapshots (two a second at 60 fps).
const PUBLISH_EVERY: usize = 30;
/// The most frames one game keeps (20 minutes).
const MAX_FRAMES: usize = 72_000;
/// Danger points the full snapshot carries: the last 60 s.
const DANGER_POINTS: usize = 360;
/// Win% points the full snapshot carries at most (thinned evenly beyond that).
const WIN_POINTS: usize = 900;
/// Openings the full snapshot lists, newest first.
const RECENT_OPENINGS: usize = 6;
/// Frames of history a danger point reads (the GRU's window, with room to spare).
const DANGER_WINDOW: usize = 100;

pub struct LiveStats {
    win: Option<Arc<WinProb>>,
    models: Arc<Models>,
    live_moments: bool,
    sets: Mutex<HashMap<(i64, i64), Arc<Mutex<Option<Snapshot>>>>>,
}

/// What the routes read: the compact line (`/v1/live/stats`) and the full set
/// (`/v1/live/{event}/{set}/stats`).
#[derive(Clone)]
struct Snapshot {
    line: Value,
    full: Value,
}

impl LiveStats {
    pub fn new(win: Option<Arc<WinProb>>, models: Arc<Models>, live_moments: bool) -> LiveStats {
        LiveStats { win, models, live_moments, sets: Mutex::default() }
    }

    pub fn win_model(&self) -> Option<Arc<WinProb>> {
        self.win.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(i64, i64), Arc<Mutex<Option<Snapshot>>>>> {
        self.sets.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Every set's compact line, in set order.
    pub fn lines(&self) -> Vec<Value> {
        let mut keys: Vec<((i64, i64), Arc<Mutex<Option<Snapshot>>>)> =
            self.lock().iter().map(|(k, v)| (*k, v.clone())).collect();
        keys.sort_by_key(|(k, _)| *k);
        keys.into_iter()
            .filter_map(|(_, s)| s.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.line.clone()))
            .collect()
    }

    /// One set's full snapshot.
    pub fn full(&self, event: i64, set: i64) -> Option<Value> {
        let slot = self.lock().get(&(event, set)).cloned()?;
        let s = slot.lock().unwrap_or_else(|e| e.into_inner());
        s.as_ref().map(|s| s.full.clone())
    }
}

impl LiveStats {
    /// Sets one set's full snapshot by hand (tests: a live game's ports without frames). The
    /// supervisor leaves a set that has a slot alone.
    #[doc(hidden)]
    pub fn put_full(&self, event: i64, set: i64, full: Value) {
        let slot = Arc::new(Mutex::new(Some(Snapshot { line: Value::Null, full })));
        self.lock().insert((event, set), slot);
    }
}

/// Starts the supervisor: every second, each set on the relay without a reader gets one.
pub fn start(state: &AppState) {
    if !state.cfg.live_relay {
        return;
    }
    let st = state.clone();
    let task = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        loop {
            tick.tick().await;
            for info in st.live.list(None) {
                let key = (info.event_id, info.set_id);
                if st.live_stats.lock().contains_key(&key) {
                    continue;
                }
                let Some(set) = st.live.get(key.0, key.1) else { continue };
                let (backlog, rx) = set.tap();
                drop(set);
                let slot = Arc::new(Mutex::new(None));
                st.live_stats.lock().insert(key, slot.clone());
                let st2 = st.clone();
                tokio::spawn(async move {
                    read_set(&st2, key, backlog, rx, &slot).await;
                    st2.live_stats.lock().remove(&key);
                });
            }
        }
    });
    state.tasks.add(task.abort_handle());
}

/// Reads one set's stream until its channel closes (the set was forgotten).
async fn read_set(
    state: &AppState,
    key: (i64, i64),
    backlog: Vec<Arc<str>>,
    mut rx: tokio::sync::broadcast::Receiver<Arc<str>>,
    slot: &Mutex<Option<Snapshot>>,
) {
    let stats = &state.live_stats;
    let mut game: Option<Game> = None;
    let handle = |text: &str, game: &mut Option<Game>| {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return };
        let Some(no) = v.get("game_no").and_then(Value::as_i64) else { return };
        if game.as_ref().is_none_or(|g| g.no != no) {
            *game = Some(Game::new(no));
        }
        let g = game.as_mut().expect("set above");
        match v.get("type").and_then(Value::as_str) {
            Some("game_event") => {
                let Some(p) = v.get("payload").and_then(Value::as_str) else { return };
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(p) else { return };
                g.feed(stats, &bytes);
            }
            Some("end_game") => g.ended = true,
            _ => {}
        }
        if g.dirty(stats) {
            let snap = g.snapshot(stats, key);
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = snap;
        }
    };
    for m in backlog {
        handle(&m, &mut game);
    }
    loop {
        match rx.recv().await {
            Ok(m) => handle(&m, &mut game),
            Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => return,
        }
    }
}

struct Game {
    no: i64,
    dec: LiveFrames,
    frames: Vec<FrameState>,
    /// The first frame read: a reader that joined late starts after the game's first frame.
    from_frame: Option<i32>,
    win: Vec<(i32, f32)>,
    danger: Vec<(i32, f32, f32)>,
    ended: bool,
    published_at: usize,
    published_end: bool,
}

impl Game {
    fn new(no: i64) -> Game {
        Game {
            no,
            dec: LiveFrames::new(),
            frames: Vec::new(),
            from_frame: None,
            win: Vec::new(),
            danger: Vec::new(),
            ended: false,
            published_at: 0,
            published_end: false,
        }
    }

    fn feed(&mut self, stats: &LiveStats, bytes: &[u8]) {
        let mut new = Vec::new();
        self.dec.push(bytes, &mut new);
        if self.dec.ended() {
            self.ended = true;
        }
        for f in new {
            if self.frames.len() >= MAX_FRAMES {
                break;
            }
            self.from_frame.get_or_insert(f.frame);
            self.frames.push(f);
            let i = self.frames.len() - 1;
            if f.frame < 0 || f.frame % EVERY != 0 {
                continue;
            }
            if let Some(p) = stats.win.as_ref().and_then(|m| m.eval(&f)) {
                self.win.push((f.frame, p));
            }
            if let Some(m) = &stats.models.danger {
                let s = i.saturating_sub(DANGER_WINDOW);
                let w = &self.frames[s..];
                self.danger.push((f.frame, m.at(w, 0, i - s), m.at(w, 1, i - s)));
            }
        }
    }

    fn dirty(&mut self, _stats: &LiveStats) -> bool {
        let due = self.frames.len() >= self.published_at + PUBLISH_EVERY
            || (self.ended && !self.published_end)
            || (self.published_at == 0 && self.dec.start().is_some());
        if due {
            self.published_at = self.frames.len();
            self.published_end = self.ended;
        }
        due
    }

    fn snapshot(&self, stats: &LiveStats, (event, set): (i64, i64)) -> Option<Snapshot> {
        let start = self.dec.start()?;
        let last = self.frames.last();
        let players: Vec<Value> = (0..2)
            .map(|k| {
                let ps = &start.players[k];
                let now = last.map(|f| f.p[k]);
                json!({
                    "port": ps.port,
                    "char": ps.character,
                    "costume": ps.costume,
                    "stocks": now.map_or(i64::from(ps.start_stocks), |p| i64::from(p.stocks)),
                    "percent": now.map_or(0.0, |p| round1(p.percent)),
                })
            })
            .collect();
        let r3 = |p: f32| (f64::from(p) * 1000.0).round() / 1000.0;
        let win_now = self.win.last().map(|&(_, p)| r3(p));
        let head = json!({
            "event_id": event,
            "set_id": set,
            "game_no": self.no,
            "frame": last.map(|f| f.frame),
            "ended": self.ended,
            "replay": event == DEMO_EVENT,
            "ladder": event == crate::ladder::relay::LADDER_EVENT || event == DEMO_EVENT,
            "stage": start.stage,
            "players": players,
            "win_now": win_now,
        });
        let mut line = head.clone();
        let mut full = head;
        // A finished game's moments, as kind keys (labels for the stream), from the library.
        if stats.live_moments && self.ended && !self.frames.is_empty() {
            let series = Series { lower_port: start.players[0].port, points: self.win.clone() };
            let info = stats_engine::moments::GameInfo {
                start_stocks: start.players[0].start_stocks,
                winner_port: stats_engine::moments::winner_from_frames(&self.frames),
            };
            let series = (self.win.len() > 1).then_some(&series);
            let mut kinds: Vec<&str> = stats_engine::moments::find(&self.frames, &stats.models, series, &info)
                .iter()
                .map(|m| m.kind.key())
                .collect();
            kinds.sort_unstable();
            kinds.dedup();
            line["moments"] = json!(kinds);
            full["moments"] = json!(kinds);
        }

        // Win%: the line (thinned for the page) and the swings, credited as the overlays do.
        let win = stats.win.as_ref().map(|m| {
            let step = self.win.len().div_ceil(WIN_POINTS).max(1);
            let mut pts: Vec<Value> =
                self.win.iter().step_by(step).map(|&(f, p)| json!([f, r3(p)])).collect();
            if let Some(&(f, p)) = self.win.last() {
                if (self.win.len() - 1) % step != 0 {
                    pts.push(json!([f, r3(p)]));
                }
            }
            json!({ "model": m.model_id(), "points": pts })
        });
        full["win"] = win.unwrap_or(Value::Null);
        let lower = start.players[0].port;
        let series = Series { lower_port: lower, points: self.win.clone() };
        let at = |port: u8, frame: i32| {
            let i = self.win.partition_point(|&(f, _)| f < frame).min(self.win.len().saturating_sub(1));
            self.win.get(i).map(|&(_, p)| r3(if port == lower { p } else { 1.0 - p }))
        };
        let swings: Vec<Value> = if self.win.len() > 1 {
            winprob::swings(&series, &self.frames, crate::recap::worker::SWING_MIN_DELTA)
                .into_iter()
                .filter(|s| s.delta.is_finite())
                .map(|s| {
                    json!({
                        "id": format!("{event}-{set}-{}-{}-{}", self.no, s.from_frame, s.by_port),
                        "by": if s.by_port == lower { 0 } else { 1 },
                        "kind": s.kind,
                        "delta": r3(s.delta),
                        "from_frame": s.from_frame,
                        "to_frame": s.to_frame,
                        "from": at(s.by_port, s.from_frame),
                        "to": at(s.by_port, s.to_frame),
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        full["swings"] = Value::from(swings);

        // Danger: both sides now, and the last minute.
        full["danger"] = match &stats.models.danger {
            Some(m) => {
                let tail = &self.danger[self.danger.len().saturating_sub(DANGER_POINTS)..];
                json!({
                    "model": m.id(),
                    "now": self.danger.last().map(|&(_, a, b)| json!([r3(a), r3(b)])),
                    "points": tail.iter().map(|&(f, a, b)| json!([f, r3(a), r3(b)])).collect::<Vec<_>>(),
                })
            }
            None => Value::Null,
        };

        // Punish: every opening so far with the model's expected damage, per side and recent.
        full["punish"] = match &stats.models.punish {
            Some(m) => {
                let mut sides = [(0u32, 0f32, 0f32, 0u32); 2];
                let mut recent = Vec::new();
                for c in stats_engine::conversions(&self.frames) {
                    let i = self.frames.partition_point(|f| f.frame < c.start_frame).saturating_sub(1);
                    let (exp, kill) = m.predict(&self.frames[i], c.attacker);
                    let dmg = c.damage();
                    if !dmg.is_finite() || !exp.is_finite() {
                        continue;
                    }
                    let s = &mut sides[c.attacker.min(1)];
                    s.0 += 1;
                    s.1 += dmg;
                    s.2 += exp;
                    s.3 += u32::from(c.did_kill);
                    recent.push(json!({
                        "by": c.attacker,
                        "frame": c.start_frame,
                        "damage": round1(dmg),
                        "expected": round1(exp),
                        "p_kill": r3(kill),
                        "kill": c.did_kill,
                        "open": c.end_frame.is_none(),
                    }));
                }
                recent.reverse();
                recent.truncate(RECENT_OPENINGS);
                json!({
                    "model": m.id(),
                    "sides": sides.iter().map(|&(n, d, e, k)| json!({
                        "n": n, "damage": round1(d), "expected": round1(e), "kills": k,
                    })).collect::<Vec<_>>(),
                    "recent": recent,
                })
            }
            None => Value::Null,
        };
        full["from_frame"] = json!(self.from_frame);
        Some(Snapshot { line, full })
    }
}

fn round1(x: f32) -> f64 {
    (f64::from(x) * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use replay::testkit::{punish_game, ScriptedPunish};

    #[test]
    fn a_finished_games_line_carries_its_moment_kinds() {
        let edge = ScriptedPunish { attacker: 1, start: 500, hits: 4, damage: 15.0, kill: true, offstage: true };
        let file = punish_game(&[edge], 2000);
        let raw = replay::raw_element(&file).unwrap();
        let stats = LiveStats::new(None, Arc::new(Models::default()), true);
        // Mid-game: no moments yet.
        let mut g = Game::new(1);
        let cut = raw.len() - 400;
        let mut early = Game::new(1);
        early.feed(&stats, &raw[..cut]);
        if let Some(s) = early.snapshot(&stats, (5, 6)) {
            assert!(s.line.get("moments").is_none());
        }
        g.feed(&stats, raw);
        assert!(g.ended);
        let s = g.snapshot(&stats, (5, 6)).unwrap();
        assert_eq!(s.line["moments"], json!(["edgeguard"]));
        assert_eq!(s.full["moments"], json!(["edgeguard"]));
    }

    #[test]
    fn live_moments_opt_out_omits_labels() {
        let edge = ScriptedPunish { attacker: 1, start: 500, hits: 4, damage: 15.0, kill: true, offstage: true };
        let file = punish_game(&[edge], 2000);
        let raw = replay::raw_element(&file).unwrap();
        let stats = LiveStats::new(None, Arc::new(Models::default()), false);
        let mut g = Game::new(1);
        g.feed(&stats, raw);
        assert!(g.ended);
        let s = g.snapshot(&stats, (5, 6)).unwrap();
        assert!(s.line.get("moments").is_none());
        assert!(s.full.get("moments").is_none());
    }
}
