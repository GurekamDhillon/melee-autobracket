//! The anonymiser (spec "Upload pipeline" step 4): a replay's Game Start loses every display
//! name, connect code, Slippi uid and in-game nametag (the bytes are zeroed, so the event keeps
//! its size and every frame is unchanged), and its `metadata` element is replaced by
//! `{lastFrame, playedOn: "melee.rs", skill: <bucket>}`. The input is untrusted: a field the
//! file's Game Start is too short to hold (an older Slippi) is skipped, never written past.

use replay::raw_element;

/// The `raw` element's framing: `{U\x03raw[$U#l` then a big-endian u32 length.
const RAW_HEADER: &[u8] = b"{U\x03raw[$U#l";
const EVENT_PAYLOADS: u8 = 0x35;
const GAME_START: u8 = 0x36;

/// `(offset from the command byte, length per port)` of each per-port identity field in Game
/// Start, four ports each: nametags (1.3.0+), display names and connect codes (3.9.0+), uids
/// (3.11.0+).
const FIELDS: [(usize, usize); 4] = [(0x161, 0x10), (0x1A5, 0x1F), (0x221, 0xA), (0x249, 0x1D)];

/// The skill bucket written into the metadata: short and plain, else `unknown`.
fn clean_bucket(bucket: &str) -> &str {
    let ok = !bucket.is_empty()
        && bucket.len() <= 32
        && bucket.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if ok {
        bucket
    } else {
        "unknown"
    }
}

/// Where Game Start sits in the event stream: `(start, end)` (end exclusive, within `raw`).
fn game_start_span(raw: &[u8]) -> Result<(usize, usize), String> {
    if raw.first() != Some(&EVENT_PAYLOADS) {
        return Err("no event payloads".into());
    }
    let n = usize::from(*raw.get(1).ok_or("truncated")?);
    let table = raw.get(2..1 + n).ok_or("truncated size table")?;
    let size = table
        .chunks_exact(3)
        .find(|c| c[0] == GAME_START)
        .map(|c| usize::from(u16::from_be_bytes([c[1], c[2]])))
        .ok_or("no game start size")?;
    let start = 1 + n;
    if raw.get(start) != Some(&GAME_START) {
        return Err("game start is not first".into());
    }
    let end = (start + 1 + size).min(raw.len());
    Ok((start, end))
}

/// The UBJSON of a key (length-prefixed, no marker) or a string value (`S` marker).
fn ubj_str(out: &mut Vec<u8>, s: &str, value: bool) {
    if value {
        out.push(b'S');
    }
    let n = u8::try_from(s.len()).expect("short string");
    out.extend_from_slice(&[b'U', n]);
    out.extend_from_slice(s.as_bytes());
}

/// The anonymised file: see the module docs. Refuses a file whose framing or Game Start does
/// not read.
pub fn anonymise(file: &[u8], bucket: &str) -> Result<Vec<u8>, String> {
    let facts = replay::parse(file).map_err(|e| e.to_string())?;
    let mut raw = raw_element(file).map_err(|e| e.to_string())?.to_vec();
    let (start, end) = game_start_span(&raw)?;
    for (off, len) in FIELDS {
        for port in 0..4 {
            let from = start + off + len * port;
            let to = (from + len).min(end);
            if from < to {
                raw[from..to].fill(0);
            }
        }
    }
    let mut out = Vec::with_capacity(raw.len() + 96);
    out.extend_from_slice(RAW_HEADER);
    out.extend_from_slice(&u32::try_from(raw.len()).map_err(|_| "too large")?.to_be_bytes());
    out.extend_from_slice(&raw);
    ubj_str(&mut out, "metadata", false);
    out.push(b'{');
    ubj_str(&mut out, "lastFrame", false);
    out.push(b'l');
    out.extend_from_slice(&facts.last_frame.to_be_bytes());
    ubj_str(&mut out, "playedOn", false);
    ubj_str(&mut out, "melee.rs", true);
    ubj_str(&mut out, "skill", false);
    ubj_str(&mut out, clean_bucket(bucket), true);
    out.push(b'}');
    out.push(b'}');
    checked(out)
}

/// The anonymised file, read back before it is kept (review L5): its Game Start and every frame
/// must still read, else it is refused.
fn checked(out: Vec<u8>) -> Result<Vec<u8>, String> {
    replay::parse(&out).map_err(|e| format!("anonymised file does not read: {e}"))?;
    replay::frames(&out).map_err(|e| format!("anonymised frames do not read: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use replay::testkit::SlpBuilder;
    use replay::PlayerKind;

    #[test]
    fn output_is_read_back() {
        let game = SlpBuilder::new()
            .player(1, 2, PlayerKind::Human)
            .player(2, 9, PlayerKind::Human)
            .frame(0, 1, 4, 0.0)
            .frame(0, 2, 4, 0.0)
            .frame(100, 1, 4, 0.0)
            .frame(100, 2, 4, 0.0)
            .build();
        let out = anonymise(&game, "low").unwrap();
        assert_eq!(replay::frames(&out).unwrap(), replay::frames(&game).unwrap());
        // A file that no longer reads is refused, not kept.
        let mut cut = out.clone();
        cut.truncate(cut.len() / 2);
        assert!(checked(cut).is_err());
        assert!(checked(b"{U\x03raw[$U#l\x00\x00\x00\x00}".to_vec()).is_err());
    }

    fn named() -> Vec<u8> {
        let mut b = SlpBuilder::new()
            .stage(32)
            .player(1, 2, PlayerKind::Human)
            .player(2, 9, PlayerKind::Human)
            .online(1, "Alice", "ALIC#123", "uidalice")
            .online(2, "Bob", "BOB#456", "uidbob")
            .code(1, "ALIC#123")
            .code(2, "BOB#456")
            .start_at("2026-12-12T10:00:00Z")
            .seed(77);
        for f in -123..=200 {
            b = b.frame(f, 1, 4, f.max(0) as f32 / 10.0).frame(f, 2, 4, 0.0);
        }
        b.build()
    }

    #[test]
    fn anonymise_blanks_names_codes_uids_and_metadata() {
        let file = named();
        let before = replay::parse(&file).unwrap();
        assert_eq!(before.online[0].display_name, "Alice");
        assert!(!replay::metadata_codes(&file).is_empty());
        let anon = anonymise(&file, "gold").unwrap();
        let f = replay::parse(&anon).unwrap();
        for o in &f.online {
            assert_eq!((o.display_name.as_str(), o.code.as_str(), o.uid.as_str()), ("", "", ""), "{o:?}");
        }
        assert!(f.codes.is_empty());
        assert!(replay::metadata_codes(&anon).is_empty());
        for key in ["lastFrame", "playedOn", "skill"] {
            assert!(replay::metadata_has_key(&anon, key), "{key}");
        }
        for key in ["startAt", "players", "playedOn_"] {
            assert!(!replay::metadata_has_key(&anon, key), "{key}");
        }
        assert_eq!(replay::metadata_start_at(&anon), None);
        let text = String::from_utf8_lossy(&anon);
        for gone in ["Alice", "ALIC", "uidalice", "Bob", "uidbob"] {
            assert!(!text.contains(gone), "{gone}");
        }
        assert!(text.contains("melee.rs") && text.contains("gold"));
        // The seed (the identity key's input) and the rest of the game stay.
        assert_eq!((f.random_seed, f.last_frame, f.stage), (before.random_seed, before.last_frame, before.stage));
        // An odd bucket is written as unknown.
        assert!(String::from_utf8_lossy(&anonymise(&file, "Gold Rank!").unwrap()).contains("unknown"));
    }

    #[test]
    fn anonymised_frames_unchanged() {
        let file = named();
        let anon = anonymise(&file, "unknown").unwrap();
        assert_eq!(replay::frames(&file).unwrap(), replay::frames(&anon).unwrap());
        // Anonymising twice gives the same bytes.
        assert_eq!(anonymise(&anon, "unknown").unwrap(), anon);
    }

    /// `file` with its Game Start cut to `size` bytes after the command byte (an older Slippi).
    fn short_game_start(file: &[u8], size: usize) -> Vec<u8> {
        let mut raw = raw_element(file).unwrap().to_vec();
        let (start, end) = game_start_span(&raw).unwrap();
        let n = usize::from(raw[1]);
        for c in (2..1 + n).step_by(3) {
            if raw[c] == GAME_START {
                raw[c + 1..c + 3].copy_from_slice(&(size as u16).to_be_bytes());
            }
        }
        raw.drain(start + 1 + size..end);
        let mut out = RAW_HEADER.to_vec();
        out.extend_from_slice(&(raw.len() as u32).to_be_bytes());
        out.extend_from_slice(&raw);
        out.push(b'}');
        out
    }

    #[test]
    fn anonymise_short_game_start_is_safe() {
        let file = named();
        // Cut inside the display names (0x1A5 + ...), then before them, then inside the uids.
        for size in [0x1B0, 0x170, 0x260, 0x1A5] {
            let short = short_game_start(&file, size);
            let Ok(_) = replay::parse(&short) else { continue };
            let anon = anonymise(&short, "unknown").unwrap();
            assert_eq!(raw_element(&anon).unwrap().len(), raw_element(&short).unwrap().len(), "{size:#x}");
            assert_eq!(replay::frames(&anon).ok(), replay::frames(&short).ok());
            let text = String::from_utf8_lossy(raw_element(&anon).unwrap()).into_owned();
            assert!(!text.contains("Alice") && !text.contains("ALIC"), "{size:#x}");
        }
        // Not a replay at all: an error, never a panic.
        assert!(anonymise(b"not a replay", "x").is_err());
        assert!(anonymise(&file[..40], "x").is_err());
    }
}
