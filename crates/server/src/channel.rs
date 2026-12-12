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

/// A relay set: `(event, set)`.
pub type SetKey = (i64, i64);

pub struct Channel {
    key: Option<String>,
    air: Mutex<Air>,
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
        Channel { key, air: Mutex::default() }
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
        Ok(Channel::new(Some(key)))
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

#[cfg(test)]
mod tests {
    use super::*;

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
