//! The channel overlays' state (docs/ladder.md, "Channel overlays"): the channel key from
//! `[stream] channel_overlay_key_file`, and which set the channel shows ("on air").
//!
//! On air is the set a director pinned while it is on the live relay, else the live ladder set
//! (relay event [`crate::ladder::relay::LADDER_EVENT`]) that started most recently, else none.
//! A pin ends when its set leaves the relay (the set is decided). The on-air set that left the
//! relay last is remembered for the recap overlay. All of it lives in memory: a restart clears
//! the pin and the remembered set. Display only, like the relay.

use std::sync::Mutex;

use anyhow::Context;

use crate::config::Config;

/// The shortest accepted channel key.
pub const MIN_KEY_CHARS: usize = 32;

/// How long `director.json`'s `game_live` stays true after the on-air game ended.
pub const GAME_DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(3);

/// A relay set: `(event, set)`.
pub type SetKey = (i64, i64);

pub struct Channel {
    key: Option<String>,
    air: Mutex<Air>,
    /// The on-air set whose game was last seen live on the relay, and when ([`Channel::game_live`]).
    game_seen: Mutex<Option<(SetKey, std::time::Instant)>>,
    /// Seconds the stream stays up after the last on-air set left (`[stream] channel_idle_secs`).
    idle_secs: u64,
}

/// Who is on air.
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Air {
    /// The set a director pinned.
    pub pin: Option<SetKey>,
    /// The set on air when last asked.
    pub current: Option<SetKey>,
    /// The last on-air set that left the relay while on air (its recap is the recap overlay's).
    pub last: Option<SetKey>,
    /// Whether something was on air when last asked.
    pub on_air: bool,
    /// When the last on-air set left (unix seconds); `None` while one is on air or never.
    pub idle_since: Option<i64>,
}

impl std::fmt::Debug for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Channel").field("key", &self.key.as_ref().map(|_| "<redacted>")).finish_non_exhaustive()
    }
}

/// Whether `key` is a usable channel key: at least [`MIN_KEY_CHARS`] of `A-Z a-z 0-9 - _`.
pub fn is_key(key: &str) -> bool {
    key.len() >= MIN_KEY_CHARS && key.len() <= 256 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Channel {
    /// A channel with `key` (none: every channel route is 404).
    pub fn new(key: Option<String>) -> Channel {
        Channel { key, air: Mutex::default(), game_seen: Mutex::default(), idle_secs: 1200 }
    }

    /// The channel of `cfg`: reads `[stream] channel_overlay_key_file` now. A configured file
    /// that cannot be read, or holds no usable key, stops start-up.
    pub fn from_config(cfg: &Config) -> anyhow::Result<Channel> {
        let Some(path) = &cfg.stream.channel_overlay_key_file else {
            return Ok(Channel::new(None));
        };
        let key = std::fs::read_to_string(path)
            .with_context(|| format!("reading stream.channel_overlay_key_file {}", path.display()))?
            .trim()
            .to_owned();
        if !is_key(&key) {
            anyhow::bail!(
                "stream.channel_overlay_key_file {} must hold one token of at least {MIN_KEY_CHARS} \
                 letters, digits, '-' or '_' (e.g. `openssl rand -hex 32`)",
                path.display()
            );
        }
        let mut channel = Channel::new(Some(key));
        channel.idle_secs = cfg.stream.channel_idle_secs;
        Ok(channel)
    }

    /// The same channel with another idle window (seconds).
    pub fn with_idle_secs(mut self, secs: u64) -> Channel {
        self.idle_secs = secs;
        self
    }

    /// Records whether something is on air at `now`, for [`Channel::director`].
    pub fn note(&self, on_air: bool, now: i64) {
        let mut air = self.lock();
        if on_air {
            air.on_air = true;
            air.idle_since = None;
        } else if air.on_air {
            air.on_air = false;
            air.idle_since = Some(now);
        }
    }

    /// `(live, idle_since, idle_secs)` at `now`: live while on air and for the idle window after
    /// the last on-air set left. A restart counts as idle since start: not live until a set shows.
    pub fn director(&self, now: i64) -> (bool, Option<i64>, u64) {
        let air = self.lock();
        let live = air.on_air || air.idle_since.is_some_and(|t| now.saturating_sub(t) < self.idle_secs as i64);
        (live, air.idle_since, self.idle_secs)
    }

    /// Whether a channel key is configured (the channel overlays exist).
    pub fn has_key(&self) -> bool {
        self.key.is_some()
    }

    /// `director.json`'s `game_live` for on-air set `on` whose current game is `playing` on the
    /// relay now (started, not ended): true while it plays and for [`GAME_DEBOUNCE`] after it
    /// ended (the stream box does not cut away on the last hit); false with no set on air.
    pub fn game_live(&self, on: Option<SetKey>, playing: bool) -> bool {
        let mut seen = self.game_seen.lock().unwrap_or_else(|e| e.into_inner());
        let Some(set) = on else {
            *seen = None;
            return false;
        };
        if playing {
            *seen = Some((set, std::time::Instant::now()));
            return true;
        }
        seen.is_some_and(|(s, at)| s == set && at.elapsed() < GAME_DEBOUNCE)
    }

    /// Whether `given` is the channel key (compared in constant time).
    pub fn key_ok(&self, given: &str) -> bool {
        let Some(key) = &self.key else { return false };
        let (a, b) = (key.as_bytes(), given.as_bytes());
        if a.len() != b.len() {
            return false;
        }
        a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Air> {
        self.air.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Who is on air now, given the sets on the relay (`live`) and the automatic choice
    /// (`auto`): a pin whose set left the relay ends, and an on-air set that left the relay is
    /// remembered as `last`. Returns the on-air set and whether it is pinned.
    pub fn resolve(&self, live: &[SetKey], auto: Option<SetKey>) -> (Option<SetKey>, bool, Option<SetKey>) {
        let mut air = self.lock();
        step(&mut air, live, auto)
    }

    /// Pins `set` (on the relay now, checked by the caller); `None` goes back to automatic.
    pub fn pin(&self, set: Option<SetKey>) {
        self.lock().pin = set;
    }

    /// A copy of the state (tests).
    pub fn air(&self) -> Air {
        self.lock().clone()
    }
}

/// One step of [`Channel::resolve`]: `(on air, pinned, last)`.
pub fn step(air: &mut Air, live: &[SetKey], auto: Option<SetKey>) -> (Option<SetKey>, bool, Option<SetKey>) {
    if air.pin.is_some_and(|p| !live.contains(&p)) {
        air.pin = None;
    }
    let on = air.pin.or(auto);
    if air.current != on {
        if let Some(prev) = air.current {
            if !live.contains(&prev) {
                air.last = Some(prev);
            }
        }
        air.current = on;
    }
    (on, air.pin.is_some(), air.last)
}

/// Twitch's title limit.
pub const TITLE_MAX_CHARS: usize = 140;

/// The channel title for a ladder set between `a` and `b` (display names): at most
/// [`TITLE_MAX_CHARS`] characters, the names cut, never the prefix.
pub fn title(a: &str, b: &str) -> String {
    const PREFIX: &str = "melee.rs ladder: ";
    const VS: &str = " vs ";
    let budget = TITLE_MAX_CHARS - PREFIX.chars().count() - VS.chars().count();
    let (la, lb) = (a.chars().count(), b.chars().count());
    let (ka, kb) = if la + lb <= budget {
        (la, lb)
    } else if la <= budget / 2 {
        (la, budget - la)
    } else if lb <= budget - budget / 2 {
        (budget - lb, lb)
    } else {
        (budget / 2, budget - budget / 2)
    };
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    format!("{PREFIX}{}{VS}{}", cut(a, ka), cut(b, kb))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_cut_names_not_the_prefix() {
        assert_eq!(title("A", "B"), "melee.rs ladder: A vs B");
        let long = "x".repeat(300);
        let t = title(&long, "Bee");
        assert_eq!(t.chars().count(), 140);
        assert!(t.starts_with("melee.rs ladder: xxx") && t.ends_with(" vs Bee"));
        let t = title(&long, &long);
        assert_eq!(t.chars().count(), 140);
        let t = title("日本語", &long);
        assert_eq!(t.chars().count(), 140);
        assert!(t.starts_with("melee.rs ladder: 日本語 vs x"));
    }

    #[test]
    fn director_stays_live_for_the_idle_window() {
        let c = Channel::new(None).with_idle_secs(100);
        assert_eq!(c.director(5), (false, None, 100));
        c.note(false, 5);
        assert_eq!(c.director(6), (false, None, 100));
        c.note(true, 10);
        assert_eq!(c.director(11), (true, None, 100));
        c.note(false, 20);
        assert_eq!(c.director(119), (true, Some(20), 100));
        assert_eq!(c.director(120), (false, Some(20), 100));
        c.note(false, 130);
        assert_eq!(c.director(130).1, Some(20));
    }

    #[test]
    fn keys_must_be_long_tokens() {
        assert!(is_key(&"a".repeat(32)));
        assert!(is_key("0123456789abcdef0123456789abcdef-_AZ"));
        assert!(!is_key(&"a".repeat(31)));
        assert!(!is_key(&format!("{}/", "a".repeat(32))));
        assert!(!is_key(&format!("{} ", "a".repeat(32))));
        let c = Channel::new(Some("k".repeat(40)));
        assert!(c.key_ok(&"k".repeat(40)));
        assert!(!c.key_ok(&"k".repeat(39)));
        assert!(!c.key_ok(&format!("{}j", "k".repeat(39))));
        assert!(!Channel::new(None).key_ok(""));
    }

    #[test]
    fn a_pin_ends_with_its_set_and_the_last_set_is_remembered() {
        let mut air = Air::default();
        let (a, b, d) = ((0, 1), (0, 2), (-1, 7));
        // Nothing live.
        assert_eq!(step(&mut air, &[], None), (None, false, None));
        // a goes live: automatic.
        assert_eq!(step(&mut air, &[a], Some(a)), (Some(a), false, None));
        // A director pins d over the newer b.
        air.pin = Some(d);
        assert_eq!(step(&mut air, &[a, b, d], Some(b)), (Some(d), true, None));
        // a ends while not on air: not remembered.
        assert_eq!(step(&mut air, &[b, d], Some(b)), (Some(d), true, None));
        // d ends: the pin ends, b is on air, d is the last on-air set.
        assert_eq!(step(&mut air, &[b], Some(b)), (Some(b), false, Some(d)));
        assert_eq!(air.pin, None);
        // b ends: nothing on air, b remembered.
        assert_eq!(step(&mut air, &[], None), (None, false, Some(b)));
        assert_eq!(step(&mut air, &[], None), (None, false, Some(b)));
    }
}
