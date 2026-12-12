//! `POST /ladder/api/skins/report`: our client says which Nucleus skin a port wore in a game of a
//! ladder set (overview section 1, with amendment A1's `partner_file`), and the link from a report
//! to the ingested game, made only for the reporter's own port ([`link_game`], [`link_stored`]).
//!
//! A report is never trusted for who wears what: it is linked to a game (`verified = 1`) only once
//! the game's own connect codes prove that the reported port carries the reporting account's linked
//! code and the reported game number matches. A report that does not match is deleted.
//! Until then public surfaces keep the port retail ([`super::rules`]).

use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use sqlx::SqliteConnection;

use super::{check_partner, norm_sha, skin_key, MAX_CHARACTER, MAX_COLOUR};
use crate::db::{begin_write, now_unix};
use crate::identity::LadderUser;
use crate::routes::ApiError;
use crate::state::AppState;

/// Report calls one account may make per minute.
pub const CALLS_PER_MINUTE: i64 = 10;
/// New pending skins one account may add per UTC day.
pub const NEW_SKINS_PER_DAY: i64 = 20;
/// Most games a set can have in its game numbering (a generous bound for `game_no`).
const MAX_GAME_NO: i64 = 99;

#[derive(Debug, Deserialize)]
pub struct SkinReq {
    pub nucleus_mod: i64,
    pub nucleus_file: i64,
    pub sha256: String,
    #[serde(default)]
    pub partner_file: Option<i64>,
    #[serde(default)]
    pub partner_sha256: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ReportReq {
    pub v: i64,
    pub set_id: i64,
    pub game_no: i64,
    pub game_key: String,
    pub port: i64,
    pub character: i64,
    pub colour: i64,
    pub skin: SkinReq,
}

fn bad(msg: &str) -> ApiError {
    ApiError::coded(StatusCode::BAD_REQUEST, "bad_report", msg)
}

/// A checked report: hashes lowercased, the partner contract holding.
struct Checked {
    sha: String,
    partner: Option<String>,
    key: String,
}

fn check(r: &ReportReq) -> Result<Checked, ApiError> {
    if r.v != 1 {
        return Err(bad("unknown report version"));
    }
    if !(1..=4).contains(&r.port) {
        return Err(bad("port is 1 to 4"));
    }
    if !(0..=MAX_CHARACTER).contains(&r.character) || !(0..=MAX_COLOUR).contains(&r.colour) {
        return Err(bad("character or colour out of range"));
    }
    if !(1..=MAX_GAME_NO).contains(&r.game_no) || r.set_id < 1 {
        return Err(bad("set or game number out of range"));
    }
    if r.game_key.is_empty() || r.game_key.len() > 200 || !r.game_key.bytes().all(|b| (0x21..0x7f).contains(&b)) {
        return Err(bad("game_key is 1 to 200 printable characters"));
    }
    let s = &r.skin;
    if s.nucleus_mod < 1 || s.nucleus_file < 1 || s.partner_file.is_some_and(|f| f < 1) {
        return Err(bad("nucleus ids are positive"));
    }
    let sha = norm_sha(&s.sha256).ok_or_else(|| bad("sha256 is 64 hex digits"))?;
    let partner = match s.partner_sha256.as_deref() {
        Some(p) => Some(norm_sha(p).ok_or_else(|| bad("partner_sha256 is 64 hex digits"))?),
        None => None,
    };
    check_partner(r.character, s.partner_file, partner.as_deref()).map_err(bad)?;
    let key = skin_key(&sha, partner.as_deref());
    Ok(Checked { sha, partner, key })
}

fn day_start(now: i64) -> i64 {
    now - now.rem_euclid(86_400)
}

/// Convert ingest's side-ordered key to the client's ascending-port order. Only the two
/// character fields of an s-form key move; seed and stage must remain byte-identical.
/// Missing/invalid ports or malformed s-form keys cannot supply an alternate identity.
fn port_ordered_game_key(key: &str, port_a: Option<i64>, port_b: Option<i64>) -> Option<String> {
    if key.starts_with("m:") {
        return Some(key.to_owned());
    }
    let (a, b) = (port_a?, port_b?);
    if !(1..=4).contains(&a) || !(1..=4).contains(&b) || a == b {
        return None;
    }
    let fields: Vec<_> = key.split(':').collect();
    let ["s", seed, stage, ca, cb] = fields.as_slice() else { return None };
    if seed.len() != 8 || !seed.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    // Ingest formats decimal fields without padding. Do not create aliases for other spellings.
    if stage.parse::<u16>().ok()?.to_string() != *stage
        || ca.parse::<u8>().ok()?.to_string() != *ca
        || cb.parse::<u8>().ok()?.to_string() != *cb
    {
        return None;
    }
    let (first, second) = if a < b { (ca, cb) } else { (cb, ca) };
    Some(format!("s:{seed}:{stage}:{first}:{second}"))
}

/// `POST /ladder/api/skins/report` → 204. 400 `bad_report`, 403 `not_your_set` (the account is not
/// side a or b of the set, or the set is not active), 429 `rate`.
///
/// An unknown hash becomes a `pending` skin (its title, author and URLs are filled in by an admin or
/// the box); every report counts in `skins.reports`. At most [`NEW_SKINS_PER_DAY`] new skins per
/// account per UTC day: past it the report is answered 204 and links to nothing.
pub async fn report(
    State(state): State<AppState>,
    user: LadderUser,
    body: Result<Json<ReportReq>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    if state.cfg.ladder.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such route"));
    }
    let Ok(Json(req)) = body else { return Err(bad("malformed report")) };
    let ck = check(&req)?;
    let acc = user.0.account_id;
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;

    sqlx::query("DELETE FROM skin_report_calls WHERE at < ?").bind(now - 86_400).execute(&mut *tx).await?;
    let calls: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skin_report_calls WHERE account_id = ? AND at > ?")
        .bind(acc)
        .bind(now - 60)
        .fetch_one(&mut *tx)
        .await?;
    if calls >= CALLS_PER_MINUTE {
        tx.commit().await?;
        return Err(ApiError::coded(StatusCode::TOO_MANY_REQUESTS, "rate", "too many skin reports; slow down"));
    }
    sqlx::query("INSERT INTO skin_report_calls (account_id, at) VALUES (?, ?)")
        .bind(acc)
        .bind(now)
        .execute(&mut *tx)
        .await?;

    let set: Option<(i64, i64, String)> = sqlx::query_as("SELECT a, b, state FROM ladder_sets WHERE id = ?")
        .bind(req.set_id)
        .fetch_optional(&mut *tx)
        .await?;
    if !set.is_some_and(|(a, b, st)| (a == acc || b == acc) && st == "active") {
        tx.commit().await?;
        return Err(ApiError::coded(StatusCode::FORBIDDEN, "not_your_set", "not your active set"));
    }

    // One row per (set, game, port, account): the other player may claim the same port too (a wrong
    // claim must not block the owner); ingest keeps only the owner's.
    let held: Option<(i64, i64)> = sqlx::query_as(
        "SELECT id, account_id FROM skin_reports WHERE set_id = ? AND game_no = ? AND port = ? AND account_id = ?",
    )
    .bind(req.set_id)
    .bind(req.game_no)
    .bind(req.port)
    .bind(acc)
    .fetch_optional(&mut *tx)
    .await?;

    let skin: Option<i64> = sqlx::query_scalar("SELECT id FROM skins WHERE skin_key = ?")
        .bind(&ck.key)
        .fetch_optional(&mut *tx)
        .await?;
    let skin_id = match skin {
        Some(id) => id,
        None => {
            let today: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM skins WHERE first_seen_by = ? AND created_at >= ?")
                .bind(acc)
                .bind(day_start(now))
                .fetch_one(&mut *tx)
                .await?;
            if today >= NEW_SKINS_PER_DAY {
                tracing::info!(account = acc, "skin report: the daily cap of new skins is reached");
                tx.commit().await?;
                return Ok(StatusCode::NO_CONTENT);
            }
            let s = &req.skin;
            sqlx::query_scalar(
                "INSERT INTO skins (skin_key, sha256, partner_sha256, partner_file, nucleus_mod, nucleus_file,
                     character, colour, title, author, page_url, state, first_seen_by, created_at, updated_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, '', ?, 'pending', ?, ?, ?) RETURNING id",
            )
            .bind(&ck.key)
            .bind(&ck.sha)
            .bind(&ck.partner)
            .bind(s.partner_file)
            .bind(s.nucleus_mod)
            .bind(s.nucleus_file)
            .bind(req.character)
            .bind(req.colour)
            .bind(format!("Nucleus {}/{}", s.nucleus_mod, s.nucleus_file))
            .bind(format!("https://ssbmnucleus.net/post/{}", s.nucleus_mod))
            .bind(acc)
            .bind(now)
            .bind(now)
            .fetch_one(&mut *tx)
            .await?
        }
    };
    sqlx::query("UPDATE skins SET reports = reports + 1 WHERE id = ?").bind(skin_id).execute(&mut *tx).await?;

    let id: i64 = match held {
        Some((id, _)) => {
            sqlx::query(
                "UPDATE skin_reports SET skin_id = ?, game_key = ?, game_id = NULL, verified = 0, created_at = ? WHERE id = ?",
            )
            .bind(skin_id)
            .bind(&req.game_key)
            .bind(now)
            .bind(id)
            .execute(&mut *tx)
            .await?;
            id
        }
        None => {
            sqlx::query_scalar(
                "INSERT INTO skin_reports (account_id, set_id, game_no, game_key, port, skin_id, created_at)
                 VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id",
            )
            .bind(acc)
            .bind(req.set_id)
            .bind(req.game_no)
            .bind(&req.game_key)
            .bind(req.port)
            .bind(skin_id)
            .bind(now)
            .fetch_one(&mut *tx)
            .await?
        }
    };
    // The game may be ingested already (a late report).
    link_stored(&mut tx, id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Links reports matching the side-ordered `game_key` or its port-ordered form to `game_id`
/// in `set_id`, now that ingest holds the game. `ports` is `(port_a, port_b)` in side order.
/// A report is kept (`verified = 1`) only when its canonical game number matches and `codes`
/// (the game's `(1-based port, connect
/// code)`, `ingest::game_codes`) say the reported port carries the reporting account's linked code;
/// any other report of this game is deleted (logged with no code in the line). Returns how many
/// were linked.
pub async fn link_game(
    conn: &mut SqliteConnection,
    set_id: i64,
    game_id: i64,
    game_key: &str,
    ports: (u8, u8),
    codes: &[(u8, String)],
) -> Result<u32, sqlx::Error> {
    let port_key = port_ordered_game_key(game_key, Some(i64::from(ports.0)), Some(i64::from(ports.1)));
    let rows: Vec<(i64, i64, i64, Option<String>, Option<bool>)> = sqlx::query_as(
        "SELECT r.id, r.account_id, r.port, l.code, r.game_no = g.game_no FROM skin_reports r
         JOIN ladder_games g ON g.id = ? AND g.set_id = r.set_id
         LEFT JOIN ladder_links l ON l.account_id = r.account_id
         WHERE r.set_id = ? AND (r.game_key = ? OR r.game_key = ?)",
    )
    .bind(game_id)
    .bind(set_id)
    .bind(game_key)
    .bind(port_key)
    .fetch_all(&mut *conn)
    .await?;
    let mut linked = 0;
    for (id, _acc, port, code, same_game) in rows {
        // Settle assigns canonical numbers after both copies arrive and rechecks all stored
        // candidates. An alias may also be another game's side key; until the number matches,
        // this game's arrival must not delete that game's report.
        if same_game != Some(true) {
            continue;
        }
        let proven = match (&code, u8::try_from(port)) {
            (Some(code), Ok(port)) => codes.iter().any(|(p, c)| *p == port && c.eq_ignore_ascii_case(code)),
            _ => false,
        };
        if proven {
            sqlx::query("UPDATE skin_reports SET game_id = ?, verified = 1 WHERE id = ?")
                .bind(game_id)
                .bind(id)
                .execute(&mut *conn)
                .await?;
            linked += 1;
        } else {
            tracing::warn!(set = set_id, game = game_id, port, "skin report dropped: the port is not the reporter's");
            sqlx::query("DELETE FROM skin_reports WHERE id = ?").bind(id).execute(&mut *conn).await?;
        }
    }
    Ok(linked)
}

/// The same check for one report that arrives after its game was ingested, from what the ingest
/// stored: the game's two ports (`port_a` is the port of the set's side a, whose connect code ingest
/// matched to the set) and the account's linked code agreeing with the set's code for its side. A
/// report whose game is not stored yet stays live, unlinked. One that contradicts the stored ports is
/// deleted.
pub async fn link_stored(conn: &mut SqliteConnection, report: i64) -> Result<bool, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Candidate {
        game: i64,
        acc: i64,
        port: i64,
        port_a: Option<i64>,
        port_b: Option<i64>,
        a: i64,
        b: i64,
        code_a: String,
        code_b: String,
        code: Option<String>,
        same_game: bool,
        game_key: String,
        report_key: String,
    }
    let rows: Vec<Candidate> =
        sqlx::query_as(
            "SELECT g.id AS game, r.account_id AS acc, r.port, g.port_a, g.port_b, s.a, s.b,
                    s.code_a, s.code_b, l.code, r.game_no = g.game_no AS same_game,
                    g.game_key, r.game_key AS report_key
             FROM skin_reports r
             JOIN ladder_games g ON g.set_id = r.set_id
             JOIN ladder_sets s ON s.id = r.set_id
             LEFT JOIN ladder_links l ON l.account_id = r.account_id
             WHERE r.id = ? AND g.game_no IS NOT NULL",
        )
        .bind(report)
        .fetch_all(&mut *conn)
        .await?;
    // Match against each game's own ports, never by blindly swapping the incoming key.
    // Prefer the canonical number if a side key and a port key collide across games.
    let row = rows
        .into_iter()
        .filter(|g| {
            g.report_key == g.game_key
                || port_ordered_game_key(&g.game_key, g.port_a, g.port_b).as_deref() == Some(g.report_key.as_str())
        })
        .min_by_key(|g| !g.same_game);
    let Some(Candidate { game, acc, port, port_a, port_b, a, b, code_a, code_b, code, same_game, .. }) = row else {
        return Ok(false);
    };
    let (own_port, set_code) = if acc == a { (port_a, &code_a) } else if acc == b { (port_b, &code_b) } else { (None, &code_a) };
    let proven = same_game && own_port == Some(port) && code.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(set_code));
    if proven {
        sqlx::query("UPDATE skin_reports SET game_id = ?, verified = 1 WHERE id = ?")
            .bind(game)
            .bind(report)
            .execute(&mut *conn)
            .await?;
    } else {
        tracing::warn!(game, port, "skin report dropped: the port is not the reporter's");
        sqlx::query("DELETE FROM skin_reports WHERE id = ?").bind(report).execute(&mut *conn).await?;
    }
    Ok(proven)
}

#[cfg(test)]
mod tests {
    use super::port_ordered_game_key;

    #[test]
    fn port_ordered_keys_match_shared_vectors() {
        #[derive(serde::Deserialize)]
        struct Vector {
            name: String,
            side_key: String,
            ports: [Option<i64>; 2],
            port_key: Option<String>,
        }
        let vectors: Vec<Vector> = serde_json::from_str(include_str!(
            "../../../../docs/test-vectors/skin-game-keys.json"
        )).unwrap();
        for v in vectors {
            assert_eq!(port_ordered_game_key(&v.side_key, v.ports[0], v.ports[1]), v.port_key, "{}", v.name);
        }
    }

    #[test]
    fn malformed_keys_have_no_port_alias() {
        for key in [
            "", "lost:123", "s:1:31:20:2", "s:1a2b3c4g:31:20:2", "s:1A2B3C4D:31:20:2",
            "s:1a2b3c4d:31:20", "s:1a2b3c4d:31:20:2:0", "s:1a2b3c4d:031:20:2",
            "s:1a2b3c4d:65536:20:2", "s:1a2b3c4d:31:-1:2", "s:1a2b3c4d:31:20:256",
        ] {
            for ports in [(1, 2), (4, 2)] {
                assert_eq!(port_ordered_game_key(key, Some(ports.0), Some(ports.1)), None, "{key}");
            }
        }
    }
}
