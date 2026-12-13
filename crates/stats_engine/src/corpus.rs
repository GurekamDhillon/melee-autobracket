//! The replay collection's shared filter and identity key (spec "Upload pipeline"): the browser
//! (Moonwalk's wasm) and the server compute the same answer, so a game is checked before it is
//! sent and once more on arrival, and both players' copies of one game get one key.

use replay::{PlayerKind, ReplayFacts};
use sha2::{Digest, Sha256};

/// At least 60 s of play (frames from 0).
pub const MIN_FRAMES: i32 = 3_600;

/// Whether the game may join the collection: a 1v1 (two players, not teams) of humans, Slippi
/// 3.0.0 or later, at least [`MIN_FRAMES`] of play, and vanilla: no Gecko list, or (when
/// `allowed_gecko` is given, as on the server) a list whose SHA-256 is on it. The browser
/// passes `None` and leaves the list's check to the server. The error is a short reason key.
pub fn eligible(f: &ReplayFacts, allowed_gecko: Option<&[String]>) -> Result<(), &'static str> {
    if f.is_teams || f.players.len() != 2 {
        return Err("not_1v1");
    }
    if f.players.iter().any(|p| p.kind != PlayerKind::Human) {
        return Err("cpu");
    }
    if f.slippi_version[0] < 3 {
        return Err("old");
    }
    if f.last_frame < MIN_FRAMES {
        return Err("short");
    }
    if let (Some(sha), Some(allowed)) = (&f.gecko_sha256, allowed_gecko) {
        if !allowed.iter().any(|a| a == sha) {
            return Err("modded");
        }
    }
    Ok(())
}

/// The game's identity key, SHA-256 lowercase hex. With a match id (3.14.0+): the match id and
/// game number, which both copies share. Otherwise the random seed and the two connect codes
/// in sorted order (the same in either player's copy); `start_at` (the metadata's `startAt`)
/// joins only when there are no codes (an offline game), since each player's machine writes
/// its own clock there.
pub fn identity_key(f: &ReplayFacts, start_at: Option<&str>) -> String {
    let mut h = Sha256::new();
    match (&f.match_id, f.game_number) {
        (Some(m), Some(n)) => h.update(format!("melee.rs/corpus/1|match|{m}|{n}")),
        _ => {
            let mut codes: Vec<String> = f.online.iter().map(|o| o.code.clone()).filter(|c| !c.is_empty()).collect();
            if codes.is_empty() {
                codes = f.codes.iter().map(|(_, c)| c.clone()).collect();
            }
            codes.sort();
            let tail = if codes.is_empty() { start_at.unwrap_or("").to_owned() } else { codes.join("|") };
            h.update(format!("melee.rs/corpus/1|seed|{}|{tail}", f.random_seed));
        }
    }
    hex::encode(h.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use replay::testkit::SlpBuilder;

    fn facts(b: SlpBuilder) -> ReplayFacts {
        replay::parse(&b.build()).unwrap()
    }

    /// Frames for ports 1 and 2 up to `last`.
    fn upto(b: SlpBuilder, last: i32) -> SlpBuilder {
        b.frame(last, 1, 4, 0.0).frame(last, 2, 4, 0.0)
    }

    fn base() -> SlpBuilder {
        upto(SlpBuilder::new().stage(32).player(1, 2, PlayerKind::Human).player(2, 9, PlayerKind::Human), 4000)
    }

    #[test]
    fn eligible_refuses_teams_cpu_gecko_old_short() {
        assert_eq!(eligible(&facts(base()), None), Ok(()));
        let mut f = facts(base());
        f.is_teams = true;
        assert_eq!(eligible(&f, None), Err("not_1v1"));
        let cpu = upto(SlpBuilder::new().player(1, 2, PlayerKind::Human).player(2, 9, PlayerKind::Cpu), 4000);
        assert_eq!(eligible(&facts(cpu), None), Err("cpu"));
        let mut f = facts(base());
        f.slippi_version = [2, 9, 0, 0];
        assert_eq!(eligible(&f, None), Err("old"));
        let mut f = facts(base());
        f.last_frame = 3_599;
        assert_eq!(eligible(&f, None), Err("short"));
        let mut f = facts(base());
        f.has_gecko = true;
        f.gecko_sha256 = Some("ab".repeat(32));
        assert_eq!(eligible(&f, None), Ok(()), "the browser leaves the list to the server");
        assert_eq!(eligible(&f, Some(&[])), Err("modded"));
        assert_eq!(eligible(&f, Some(&["ab".repeat(32)])), Ok(()));
        let three = SlpBuilder::new().player(1, 2, PlayerKind::Human).player(2, 9, PlayerKind::Human).player(3, 9, PlayerKind::Human);
        assert_eq!(eligible(&facts(three), None), Err("not_1v1"));
    }

    #[test]
    fn key_uses_match_id_when_present() {
        let mut f = facts(base());
        f.match_id = Some("mode.unranked-2026-12-12T10:00:00.00-1".into());
        f.game_number = Some(2);
        let k = identity_key(&f, Some("2026-12-12T10:00:00Z"));
        assert_eq!(k.len(), 64);
        assert!(k.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        // The start time and seed do not matter then; the game number does.
        let mut g = f.clone();
        g.random_seed ^= 1;
        assert_eq!(identity_key(&g, Some("other")), k);
        g.game_number = Some(3);
        assert_ne!(identity_key(&g, None), k);
    }

    #[test]
    fn key_same_for_both_players_copies() {
        let a = facts(base().online(1, "Aa", "AAAA#1", "u1").online(2, "Bb", "BBBB#2", "u2"));
        let b = facts(base().online(1, "Bb", "BBBB#2", "u2").online(2, "Aa", "AAAA#1", "u1"));
        assert_eq!(a.random_seed, b.random_seed);
        // Each machine writes its own startAt: the key does not use it when there are codes.
        assert_eq!(identity_key(&a, Some("2026-12-12T10:00:00Z")), identity_key(&b, Some("2026-12-12T10:00:03Z")));
        let mut c = a.clone();
        c.random_seed ^= 7;
        assert_ne!(identity_key(&c, None), identity_key(&a, None));
        // Offline (no codes): the start time separates games with the same seed.
        let o = facts(base());
        assert_ne!(identity_key(&o, Some("x")), identity_key(&o, Some("y")));
    }
}
