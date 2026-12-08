//! `GET /l/{*rest}`: the web twin of a `melee://v1/{rest}` link (the link standard is
//! `docs/rust-port/notes/melee-links.md` in the game repo, mirrored here: the server does not
//! depend on the game's `melee_links` crate). The server parses the link into a typed
//! [`Link`]; the page gets only that typed result, as JSON, and the canonical link rebuilt from
//! its fields. Anything that does not validate is a 404 labelled `Unsupported link` that echoes
//! nothing. No lookups: no database, no network.

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use serde_json::{json, Value};

use super::view;
use crate::state::AppState;

/// The longest link accepted, in bytes (`melee://v1/...` as the twin maps it).
pub const MAX_LINK: usize = 2048;
/// The longest path segment or parameter value, in bytes after percent-decoding.
pub const MAX_VALUE: usize = 256;
/// Frames per second of a `t=` time.
pub const FPS: u32 = 60;
/// The largest frame a link may name: 24 hours.
pub const MAX_FRAME: u32 = 24 * 60 * 60 * FPS;

/// Why a link is unsupported (for tests and logs; never shown).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unsupported(pub &'static str);

type R<T> = Result<T, Unsupported>;

fn no<T>(why: &'static str) -> R<T> {
    Err(Unsupported(why))
}

/// A validated link. Every string holds only the characters its shape allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// `replay?sha256=` / `replay?session=&game=[&tb=]`: View.
    Replay { sel: ReplaySel, range: Range },
    /// `replay?url=https://...[&sha256=]`: Download.
    ReplayDownload { url: HttpsUrl, sha256: Option<String>, range: Range },
    /// `ladder/set/mrs:<id>`: Network.
    LadderSet(String),
    /// `recap/<share_id>`: View.
    Recap(String),
    /// `spectate?code=TAG-123`: Network. (tag uppercase, digits)
    Spectate { tag: String, num: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplaySel {
    /// Lowercase hex.
    Sha256(String),
    Game { session: String, game: u32, tb: u32 },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Range {
    pub start: Option<u32>,
    pub end: Option<u32>,
}

/// `https://host[:port]/path`: a DNS name with a dot, no user info, query, fragment or IP literal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpsUrl {
    host: String,
    port: Option<u16>,
    path: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    View,
    Network,
    Download,
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 64 hex digits, either case; lowercase out.
fn sha256(s: &str) -> R<String> {
    if s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()) {
        Ok(s.to_ascii_lowercase())
    } else {
        no("sha256")
    }
}

/// `TAG-123`: 1-4 letters or digits starting with a letter (taken uppercase), `-`, 1-4 digits.
fn code(s: &str) -> R<(String, String)> {
    let Some((tag, num)) = s.split_once('-') else { return no("code") };
    let tag_ok = (1..=4).contains(&tag.len())
        && tag.as_bytes()[0].is_ascii_alphabetic()
        && tag.bytes().all(|c| c.is_ascii_alphanumeric());
    let num_ok = (1..=4).contains(&num.len()) && num.bytes().all(|c| c.is_ascii_digit());
    if tag_ok && num_ok {
        Ok((tag.to_ascii_uppercase(), num.to_owned()))
    } else {
        no("code")
    }
}

/// 1-64 of `[A-Za-z0-9_-]`.
fn plain_id(s: &str) -> R<String> {
    if (1..=64).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-') {
        Ok(s.to_owned())
    } else {
        no("id")
    }
}

/// Decimal digits only, at most 9, within lo..=hi.
fn small_num(s: &str, lo: u32, hi: u32) -> Option<u32> {
    if s.is_empty() || s.len() > 9 || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok().filter(|v| (lo..=hi).contains(v))
}

fn frame(s: &str) -> R<u32> {
    small_num(s, 0, MAX_FRAME).ok_or(Unsupported("frame"))
}

/// `t=`: seconds (`83`), or `[Nh][Nm][Ns]` in that order, each part at most 6 digits; frames out.
fn time(s: &str) -> R<u32> {
    const E: Unsupported = Unsupported("t");
    if s.is_empty() {
        return Err(E);
    }
    let secs: u64 = if s.bytes().all(|c| c.is_ascii_digit()) {
        if s.len() > 6 {
            return Err(E);
        }
        s.parse().map_err(|_| E)?
    } else {
        let (mut total, mut rest, mut last_rank) = (0u64, s, 0);
        while !rest.is_empty() {
            let n = rest.bytes().take_while(u8::is_ascii_digit).count();
            if n == 0 || n > 6 || n == rest.len() {
                return Err(E);
            }
            let v: u64 = rest[..n].parse().map_err(|_| E)?;
            let (rank, mul) = match rest.as_bytes()[n] {
                b'h' => (1, 3600),
                b'm' => (2, 60),
                b's' => (3, 1),
                _ => return Err(E),
            };
            if rank <= last_rank {
                return Err(E);
            }
            last_rank = rank;
            total += v * mul;
            rest = &rest[n + 1..];
        }
        total
    };
    let frames = secs.checked_mul(u64::from(FPS)).filter(|&f| f <= u64::from(MAX_FRAME)).ok_or(E)?;
    Ok(frames as u32)
}

impl HttpsUrl {
    fn parse(s: &str) -> R<HttpsUrl> {
        let Some(rest) = s.strip_prefix("https://") else { return no("url: https only") };
        if rest.bytes().any(|c| matches!(c, b'@' | b'?' | b'#' | b'\\' | b'[' | b']')) {
            return no("url: user info, query, fragment or IP literal");
        }
        let (auth, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        let (host, port) = match auth.split_once(':') {
            Some((h, p)) => (h, Some(small_num(p, 1, 65535).ok_or(Unsupported("url: port"))? as u16)),
            None => (auth, None),
        };
        let host = host.to_ascii_lowercase();
        let labels: Vec<&str> = host.split('.').collect();
        let label_ok = |l: &&str| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        };
        if host.len() > 253
            || labels.len() < 2
            || !labels.iter().all(label_ok)
            || labels.iter().all(|l| l.bytes().all(|c| c.is_ascii_digit()))
        {
            return no("url: host");
        }
        if !path.bytes().all(|c| c.is_ascii_alphanumeric() || b"-._~/%!$&'()*+,;=:".contains(&c)) {
            return no("url: path characters");
        }
        let pb = path.as_bytes();
        for (i, &c) in pb.iter().enumerate() {
            if c == b'%' && !(pb.len() > i + 2 && hex_val(pb[i + 1]).is_some() && hex_val(pb[i + 2]).is_some()) {
                return no("url: path escape");
            }
        }
        let dotty = |seg: &str| {
            [".", "..", "%2e", "%2e%2e", ".%2e", "%2e."].iter().any(|d| seg.eq_ignore_ascii_case(d))
        };
        if path.split('/').any(dotty) {
            return no("url: dot segment");
        }
        Ok(HttpsUrl { host, port, path: path.to_owned() })
    }

    fn as_string(&self) -> String {
        match self.port {
            Some(p) => format!("https://{}:{p}{}", self.host, self.path),
            None => format!("https://{}{}", self.host, self.path),
        }
    }
}

/// Decode `%XX` once (`+` stays `+`): valid UTF-8, no control character, at most [`MAX_VALUE`]
/// bytes.
fn pct_decode(s: &str) -> R<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let (Some(h), Some(l)) =
                (b.get(i + 1).copied().and_then(hex_val), b.get(i + 2).copied().and_then(hex_val))
            else {
                return no("percent escape");
            };
            out.push(h << 4 | l);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
        if out.len() > MAX_VALUE {
            return no("value over 256 bytes");
        }
    }
    let s = String::from_utf8(out).map_err(|_| Unsupported("not UTF-8"))?;
    if s.chars().any(char::is_control) {
        return no("control character");
    }
    Ok(s)
}

/// Everything but `A-Za-z0-9-._~:` percent-encoded.
pub(super) fn pct_encode(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for &c in s.as_bytes() {
        if c.is_ascii_alphanumeric() || b"-._~:".contains(&c) {
            o.push(c as char);
        } else {
            o.push_str(&format!("%{c:02X}"));
        }
    }
    o
}

/// RFC 3986 characters (unreserved, reserved, `%`). `#` is let through to be refused as a
/// fragment.
fn uri_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&c)
}

const REPLAY_PARAMS: &[&str] = &["sha256", "url", "session", "game", "tb", "start", "end", "t"];
const SPECTATE_PARAMS: &[&str] = &["code"];

/// The decoded known parameters, each at most once.
struct Params(Vec<(&'static str, String)>);

impl Params {
    fn get(&self, k: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str())
    }
}

/// Parse and validate a whole `melee://v1/...` link.
pub fn parse(link: &str) -> R<Link> {
    if link.len() > MAX_LINK {
        return no("too long");
    }
    if !link.bytes().all(uri_char) {
        return no("character outside the URI set");
    }
    if link.contains('#') {
        return no("fragment");
    }
    let Some(sep) = link.find("://") else { return no("scheme") };
    if !link[..sep].eq_ignore_ascii_case("melee") {
        return no("scheme");
    }
    let rest = &link[sep + 3..];
    let (path, query) = match rest.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (rest, None),
    };
    let mut segs: Vec<&str> = path.split('/').collect();
    if segs.first() != Some(&"v1") {
        return no("version");
    }
    segs.remove(0);
    if segs.len() > 1 && segs.last() == Some(&"") {
        segs.pop();
    }
    let verb = segs.first().copied().unwrap_or("");
    let known: &[&'static str] = match verb {
        "replay" => REPLAY_PARAMS,
        "spectate" => SPECTATE_PARAMS,
        "ladder" | "recap" => &[],
        _ => return no("verb"),
    };
    let mut decoded = Vec::with_capacity(segs.len());
    for s in &segs[1..] {
        let d = pct_decode(s)?;
        if d.is_empty() || d == "." || d == ".." {
            return no("empty, . or .. segment");
        }
        decoded.push(d);
    }
    let mut params = Params(Vec::new());
    for piece in query.unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        let (k, v) = piece.split_once('=').unwrap_or((piece, ""));
        let Some(&name) = known.iter().find(|&&n| n == k) else {
            continue; // unknown parameter: ignored
        };
        if params.get(name).is_some() {
            return no("parameter given twice");
        }
        params.0.push((name, pct_decode(v)?));
    }
    let path: Vec<&str> = decoded.iter().map(String::as_str).collect();
    build(verb, &path, &params)
}

fn build(verb: &str, path: &[&str], p: &Params) -> R<Link> {
    match (verb, path) {
        ("replay", []) => {
            let range = range_of(p)?;
            let sha = p.get("sha256").map(sha256).transpose()?;
            let has_game = ["session", "game", "tb"].iter().any(|k| p.get(k).is_some());
            match (p.get("url"), sha, has_game) {
                (Some(_), _, true) => no("url with session"),
                (Some(u), sha256, false) => Ok(Link::ReplayDownload { url: HttpsUrl::parse(u)?, sha256, range }),
                (None, Some(_), true) => no("sha256 with session"),
                (None, Some(h), false) => Ok(Link::Replay { sel: ReplaySel::Sha256(h), range }),
                (None, None, true) => {
                    let session = p.get("session").ok_or(Unsupported("session missing"))?;
                    let session_ok = (1..=128).contains(&session.len())
                        && session.bytes().all(|c| c.is_ascii_alphanumeric() || b"._:-".contains(&c))
                        && !session.contains("..");
                    if !session_ok {
                        return no("session");
                    }
                    let game = p.get("game").ok_or(Unsupported("game missing"))?;
                    let game = small_num(game, 1, 9999).ok_or(Unsupported("game"))?;
                    let tb = match p.get("tb") {
                        Some(t) => small_num(t, 0, 9999).ok_or(Unsupported("tb"))?,
                        None => 0,
                    };
                    Ok(Link::Replay { sel: ReplaySel::Game { session: session.to_owned(), game, tb }, range })
                }
                (None, None, false) => no("sha256, url or session missing"),
            }
        }
        ("ladder", ["set", r]) => match r.split_once(':') {
            Some(("mrs", id)) => Ok(Link::LadderSet(plain_id(id)?)),
            _ => no("ladder/set: an mrs: set"),
        },
        ("recap", [id]) => Ok(Link::Recap(plain_id(id)?)),
        ("spectate", []) => {
            let (tag, num) = code(p.get("code").ok_or(Unsupported("code missing"))?)?;
            Ok(Link::Spectate { tag, num })
        }
        _ => no("verb"),
    }
}

fn range_of(p: &Params) -> R<Range> {
    let start = match (p.get("start"), p.get("t")) {
        (Some(_), Some(_)) => return no("start with t"),
        (Some(s), None) => Some(frame(s)?),
        (None, Some(t)) => Some(time(t)?),
        (None, None) => None,
    };
    let end = p.get("end").map(frame).transpose()?;
    if let (Some(s), Some(e)) = (start, end) {
        if e <= s {
            return no("end not after start");
        }
    }
    Ok(Range { start, end })
}

impl Link {
    pub fn class(&self) -> Class {
        match self {
            Link::Replay { .. } | Link::Recap(_) => Class::View,
            Link::ReplayDownload { .. } => Class::Download,
            Link::LadderSet(_) | Link::Spectate { .. } => Class::Network,
        }
    }

    /// The verb's label on the page.
    pub fn label(&self) -> &'static str {
        match self {
            Link::Replay { .. } | Link::ReplayDownload { .. } => "Replay",
            Link::LadderSet(_) => "Ladder set",
            Link::Recap(_) => "Recap",
            Link::Spectate { .. } => "Spectate",
        }
    }

    /// The canonical link, rebuilt from the typed fields only (as the game's `Link::to_uri`).
    pub fn to_uri(&self) -> String {
        let range = |r: &Range| {
            let mut s = String::new();
            if let Some(v) = r.start {
                s.push_str(&format!("&start={v}"));
            }
            if let Some(v) = r.end {
                s.push_str(&format!("&end={v}"));
            }
            s
        };
        let base = "melee://v1/";
        match self {
            Link::Replay { sel: ReplaySel::Sha256(h), range: r } => format!("{base}replay?sha256={h}{}", range(r)),
            Link::Replay { sel: ReplaySel::Game { session, game, tb }, range: r } => {
                format!("{base}replay?session={}&game={game}&tb={tb}{}", pct_encode(session), range(r))
            }
            Link::ReplayDownload { url, sha256, range: r } => format!(
                "{base}replay?url={}{}{}",
                pct_encode(&url.as_string()),
                sha256.as_ref().map_or(String::new(), |h| format!("&sha256={h}")),
                range(r)
            ),
            Link::LadderSet(id) => format!("{base}ladder/set/mrs:{}", pct_encode(id)),
            Link::Recap(id) => format!("{base}recap/{id}"),
            Link::Spectate { tag, num } => format!("{base}spectate?code={tag}-{num}"),
        }
    }

    /// The key fields, as (label, value).
    pub fn fields(&self) -> Vec<(&'static str, String)> {
        let range = |r: &Range, out: &mut Vec<(&'static str, String)>| {
            if let Some(v) = r.start {
                out.push(("Start frame", v.to_string()));
            }
            if let Some(v) = r.end {
                out.push(("End frame", v.to_string()));
            }
        };
        let mut out = Vec::new();
        match self {
            Link::Replay { sel: ReplaySel::Sha256(h), range: r } => {
                out.push(("SHA-256", h.clone()));
                range(r, &mut out);
            }
            Link::Replay { sel: ReplaySel::Game { session, game, tb }, range: r } => {
                out.push(("Session", session.clone()));
                out.push(("Game", game.to_string()));
                out.push(("Tiebreak", tb.to_string()));
                range(r, &mut out);
            }
            Link::ReplayDownload { url, sha256, range: r } => {
                out.push(("Host", url.host.clone()));
                out.push(("URL", url.as_string()));
                if let Some(h) = sha256 {
                    out.push(("SHA-256", h.clone()));
                }
                range(r, &mut out);
            }
            Link::LadderSet(id) => out.push(("Set", format!("mrs:{id}"))),
            Link::Recap(id) => out.push(("ID", id.clone())),
            Link::Spectate { tag, num } => out.push(("Code", format!("{tag}#{num}"))),
        }
        out
    }

    /// The site's own page for what the link names, if it has one: a recap's viewer, a ladder
    /// set's page. Only for ids those pages take, and only while the ladder is on.
    fn web(&self, ladder_on: bool) -> Option<(&'static str, String)> {
        if !ladder_on {
            return None;
        }
        match self {
            Link::Recap(id) if crate::recap::is_share_id(id) => Some(("View recap", format!("/r/{id}"))),
            Link::LadderSet(id) if id.bytes().all(|c| c.is_ascii_digit()) => {
                let n: i64 = id.parse().ok().filter(|n| *n > 0)?;
                Some(("View set", format!("/ladder/sets/{n}")))
            }
            _ => None,
        }
    }
}

/// How long a browser or proxy may keep a valid twin page: it holds nothing but the link.
const CACHE_VALID: &str = "public, max-age=300";

/// `GET /l/{*rest}` (and `/l/`): the twin page of `melee://v1/{rest}?{query}`.
pub async fn twin(State(state): State<AppState>, uri: Uri) -> Response {
    let rest = uri.path().strip_prefix("/l/").unwrap_or("");
    let link = match uri.query() {
        Some(q) => format!("melee://v1/{rest}?{q}"),
        None => format!("melee://v1/{rest}"),
    };
    match parse(&link) {
        Ok(l) => {
            let web = l.web(state.cfg.ladder.is_some());
            let data = json!({
                "label": l.label(),
                "href": l.to_uri(),
                "auto": l.class() == Class::View,
                "class": format!("{:?}", l.class()),
                "fields": l.fields().into_iter().map(|(k, v)| json!([k, v])).collect::<Vec<Value>>(),
                "web": web.map(|(label, href)| json!({"label": label, "href": href})),
            });
            view::link_page(StatusCode::OK, l.label(), Some(&data), CACHE_VALID)
        }
        Err(_) => view::link_page(StatusCode::NOT_FOUND, "Unsupported link", None, "no-store"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_the_standard() {
        let h = "0f".repeat(32);
        let ok = [
            (format!("melee://v1/replay?sha256={h}"), format!("melee://v1/replay?sha256={h}")),
            (format!("MELEE://v1/replay/?sha256={h}&t=90"), format!("melee://v1/replay?sha256={h}&start=5400")),
            ("melee://v1/recap/abc_-1".into(), "melee://v1/recap/abc_-1".into()),
            ("melee://v1/ladder/set/mrs%3A7".into(), "melee://v1/ladder/set/mrs:7".into()),
            ("melee://v1/spectate?code=a1-9&foo=1&foo=2".into(), "melee://v1/spectate?code=A1-9".into()),
            ("melee://v1/replay?url=https://a.example.com:8443/x.slp".into(), "melee://v1/replay?url=https:%2F%2Fa.example.com:8443%2Fx.slp".into()),
        ];
        for (input, canon) in ok {
            let l = parse(&input).unwrap_or_else(|e| panic!("{input}: {e:?}"));
            assert_eq!(l.to_uri(), canon);
            assert_eq!(parse(&canon).unwrap(), l, "{canon} round-trips");
        }
        let bad = [
            "melee://v1/recap/a b".to_owned(),
            "melee://v1/recap/a\"b".into(),
            "melee://v1/recap/a<b".into(),
            "melee://v1/recap/a#b".into(),
            "melee://v1/recap/%ZZ".into(),
            "melee://v1/recap/%E2%80%A8".into(),
            "melee://v1/recap/%7F".into(),
            "melee://v1/recap/%ED%A0%80".into(),
            format!("melee://v1/recap/{}", "a".repeat(65)),
            format!("melee://v1/spectate?code={}", "%41".repeat(257)),
            "melee://v2/recap/a".into(),
            "http://v1/recap/a".into(),
            "melee://v1/Recap/a".into(),
            "melee://v1/spectate?code=AB%23123".into(),
            "melee://v1/spectate?code=ABCD-12345".into(),
            "melee://v1/replay?url=https://localhost/x".into(),
            "melee://v1/replay?url=https://[::1]/x".into(),
            "melee://v1/replay?url=https://1.2.3.4/x".into(),
            "melee://v1/replay?url=https://a.example.com/%2e%2e/x".into(),
            "melee://v1/replay?url=https://a.example.com/x&session=s&game=1".into(),
            "melee://v1/replay?sha256=00&session=s&game=1".into(),
            "melee://v1/replay?session=s&game=0".into(),
            "melee://v1/replay?session=s".into(),
            "melee://v1/replay?t=1m2h&sha256=".into(),
            "melee://v1/ladder/set/mrs:1/extra".into(),
            "melee://v1/x-acme/thing".into(),
        ];
        for b in &bad {
            assert!(parse(b).is_err(), "{b} must be refused");
        }
    }

    #[test]
    fn time_forms() {
        assert_eq!(time("83"), Ok(83 * 60));
        assert_eq!(time("1m23s"), Ok(83 * 60));
        assert_eq!(time("2h"), Ok(7200 * 60));
        assert_eq!(time("24h"), Ok(MAX_FRAME));
        for t in ["", "1m1m", "1s1m", "25h", "1234567", "m", "1d"] {
            assert!(time(t).is_err(), "{t}");
        }
    }
}
