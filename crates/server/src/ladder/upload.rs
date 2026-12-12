//! The game's direct report: our client uploads each finished ladder game itself, signed by a
//! key made for that install (game repo: docs/rust-port/notes/ladder-client.md, part 3).
//!
//! - `POST /ladder/api/keys` registers an install's Ed25519 public key with the signed-in account
//!   (bearer token); `GET` lists the account's keys; `DELETE /ladder/api/keys/{id}` revokes one
//!   (the game's Sign out does this for its own key).
//! - `POST /ladder/api/games`: the `.slp` as the body, with the `X-Ladder-*` headers below. The
//!   signature covers [`message`]: the file's SHA-256, the set, the client's game number, the time,
//!   a nonce, the opponent as Slippi's matchmaking showed them, and how the game ended. Refused:
//!   unsigned, unknown or revoked key, bad signature, a time off by more than
//!   `upload_skew_secs`, a reused nonce, not the uploader's active set, a replay that is not
//!   this set's game, an opponent other than the one signed for, a uid other than a proven one.
//! - A copy counts like a broadcast copy, with one rule more: a game counts at once only when
//!   both sides delivered agreeing copies (two uploads, an upload and the opponent's broadcast, or
//!   two broadcasts as before). A lone upload counts when the opponent confirms it on the set page,
//!   or after `lone_upload_secs` with no dispute; a dispute goes to the organisers.
//! - An uploader whose uid is not proven yet: the copy is held (the game is kept, not counted)
//!   until the uid is vouched for: by the opponent's signed upload (another account and key)
//!   naming that uid, or the opponent's broadcast of the same game. When a set with such a
//!   vouched uid ends counted, the uid becomes the link's proven uid.
//! - Disconnects follow Slippi: the player who left loses that game (`end = left`, signed by the
//!   one who stayed); a hard desync is never counted (replay it); two disconnects by one player
//!   in a set forfeit the set (ingest::settle).
//! - Disagreements, disputes and `verify_sample_pct` of the rest go to the re-simulation
//!   verifier (`AppState::resim`); a divergence marks the game disputed.
//! - `POST /ladder/api/sets/{set}/replays`: the website's fallback for a player not on our
//!   client (stock Slippi, no Launcher broadcast): a set's player drops their `.slp` files on the
//!   set page (web session; one file per request). The same checks and rules as a signed upload
//!   (the replay must be this set's game, uids against proven ones, the size cap, one copy per
//!   side and game, both-sides-agree or the lone-upload wait), with what a signature adds taken
//!   away: a web copy is recorded with `key_id` 0 and `web` 1, only a finished game is taken,
//!   and it never vouches for the opponent's uid (its "opponent" is only what the file says, not
//!   what the uploader's client saw in matchmaking). Its own uid is vouched for as any upload's:
//!   proven, the opponent's signed upload or the opponent's broadcast; otherwise it is held.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, post};
use axum::{Json, Router};
use ed25519_dalek::{Signature, VerifyingKey};
use proto::ResimOutcome;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;

use super::ingest::{game_codes, game_key, store_replay, winner};

use super::LadderConfig;
use crate::db::{begin_write, now_unix};
use crate::identity::LadderUser;
use crate::routes::ApiError;
use crate::state::AppState;

/// The signed-message prefix; a new layout gets a new version.
pub const MESSAGE_VERSION: &str = "melee-rs ladder upload v1";

/// Largest body any upload route takes; the configured `upload_max_bytes` is checked inside.
const BODY_CAP: usize = 64 << 20;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/ladder/api/keys", post(add_key).get(list_keys))
        .route("/ladder/api/keys/{id}", delete(revoke_key))
        .route(
            "/ladder/api/games",
            post(upload).layer(DefaultBodyLimit::max(BODY_CAP)),
        )
        .route(
            "/ladder/api/sets/{set}/replays",
            post(web_upload).layer(DefaultBodyLimit::max(BODY_CAP)),
        )
        .route("/ladder/api/sets/{set}/games/{game}/confirm", post(confirm))
        .route("/ladder/api/sets/{set}/games/{game}/dispute", post(dispute))
}

/// What an upload's signature covers, one field per line.
#[allow(clippy::too_many_arguments)]
pub fn message(
    sha256_hex: &str,
    set_id: i64,
    game_no: i64,
    time: i64,
    nonce: &str,
    opp_uid: &str,
    opp_code: &str,
    end: &str,
) -> String {
    format!("{MESSAGE_VERSION}\n{sha256_hex}\n{set_id}\n{game_no}\n{time}\n{nonce}\n{opp_uid}\n{opp_code}\n{end}")
}

fn refuse(status: StatusCode, code: &str, msg: &str) -> ApiError {
    ApiError::coded(status, code, msg)
}

fn cfg(state: &AppState) -> Result<&LadderConfig, ApiError> {
    state
        .cfg
        .ladder
        .as_ref()
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such route"))
}

// ---- keys -------------------------------------------------------------------------------

#[derive(Deserialize)]
struct KeyReq {
    public_key: String,
    #[serde(default)]
    label: String,
}

/// `POST /ladder/api/keys {"public_key": <64 hex>, "label"}` → `{"id"}`. Registering a key the
/// account already holds answers its id again; a key another account holds, or a revoked one,
/// is refused (`key_taken`), as is more than `max_client_keys` live keys (`too_many_keys`).
async fn add_key(
    State(state): State<AppState>,
    LadderUser(user): LadderUser,
    Json(req): Json<KeyReq>,
) -> Result<Json<Value>, ApiError> {
    let cfg = cfg(&state)?;
    let key = req.public_key.trim().to_ascii_lowercase();
    let ok = hex::decode(&key)
        .ok()
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .and_then(|b| VerifyingKey::from_bytes(&b).ok())
        // A small-order (weak) key makes signatures that verify for any message.
        .is_some_and(|vk| !vk.is_weak());
    if !ok {
        return Err(refuse(StatusCode::BAD_REQUEST, "bad_key", "public_key: 32 bytes of hex"));
    }
    let label: String = req.label.chars().filter(|c| !c.is_control()).take(64).collect();
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    let held: Option<(i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, account_id, revoked_at FROM ladder_client_keys WHERE public_key = ?",
    )
    .bind(&key)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((id, acc, revoked)) = held {
        if acc == user.account_id && revoked.is_none() {
            return Ok(Json(json!({ "id": id })));
        }
        return Err(refuse(StatusCode::CONFLICT, "key_taken", "that key cannot be registered"));
    }
    let live: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM ladder_client_keys WHERE account_id = ? AND revoked_at IS NULL",
    )
    .bind(user.account_id)
    .fetch_one(&mut *tx)
    .await?;
    if live >= cfg.max_client_keys {
        return Err(refuse(StatusCode::CONFLICT, "too_many_keys", "remove a key first"));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ladder_client_keys (account_id, public_key, label, created_at)
         VALUES (?, ?, ?, ?) RETURNING id",
    )
    .bind(user.account_id)
    .bind(&key)
    .bind(&label)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    tracing::info!(account = user.account_id, key_id = id, "ladder client key registered");
    Ok(Json(json!({ "id": id })))
}

/// `GET /ladder/api/keys`: the account's keys, newest first (public halves only).
async fn list_keys(
    State(state): State<AppState>,
    LadderUser(user): LadderUser,
) -> Result<Json<Value>, ApiError> {
    cfg(&state)?;
    keys_of(&state, user.account_id).await.map(Json)
}

/// `account`'s game install keys, newest first (public halves only): `GET /ladder/api/keys`
/// and the organiser page.
pub(crate) async fn keys_of(state: &AppState, account: i64) -> Result<Value, ApiError> {
    let rows: Vec<(i64, String, String, i64, Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT id, public_key, label, created_at, last_used_at, revoked_at
         FROM ladder_client_keys WHERE account_id = ? ORDER BY id DESC",
    )
    .bind(account)
    .fetch_all(&state.db)
    .await?;
    Ok(json!({
        "keys": rows.iter().map(|r| json!({
            "id": r.0, "public_key": r.1, "label": r.2, "created_at": r.3,
            "last_used_at": r.4, "revoked_at": r.5,
        })).collect::<Vec<_>>(),
    }))
}

/// `DELETE /ladder/api/keys/{id}`: revokes one of the account's keys (204; again: 204).
async fn revoke_key(
    State(state): State<AppState>,
    LadderUser(user): LadderUser,
    Path(id): Path<i64>,
) -> Result<StatusCode, ApiError> {
    cfg(&state)?;
    revoke_key_of(&state, user.account_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Revokes `account`'s key `id` (again: fine). 404 `unknown_key` for a key the account does
/// not hold.
pub(crate) async fn revoke_key_of(state: &AppState, account: i64, id: i64) -> Result<(), ApiError> {
    let done = sqlx::query(
        "UPDATE ladder_client_keys SET revoked_at = COALESCE(revoked_at, ?)
         WHERE id = ? AND account_id = ?",
    )
    .bind(now_unix())
    .bind(id)
    .bind(account)
    .execute(&state.db)
    .await?;
    if done.rows_affected() == 0 {
        return Err(refuse(StatusCode::NOT_FOUND, "unknown_key", "no such key"));
    }
    tracing::info!(account, key_id = id, "ladder client key revoked");
    Ok(())
}

// ---- upload -----------------------------------------------------------------------------

/// The signed request headers.
struct Signed {
    key_id: i64,
    set_id: i64,
    game_no: i64,
    time: i64,
    nonce: String,
    opp_uid: String,
    opp_code: String,
    end: String,
    signature: Signature,
}

fn signed_headers(h: &HeaderMap) -> Option<Signed> {
    let s = |name: &str| h.get(name)?.to_str().ok().map(|v| v.trim().to_string());
    let n = |name: &str| s(name)?.parse::<i64>().ok();
    let sig = hex::decode(s("x-ladder-signature")?).ok()?;
    let nonce = s("x-ladder-nonce")?;
    if nonce.len() < 16 || nonce.len() > 64 || !nonce.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some(Signed {
        key_id: n("x-ladder-key")?,
        set_id: n("x-ladder-set")?,
        game_no: n("x-ladder-game")?,
        time: n("x-ladder-time")?,
        nonce,
        opp_uid: s("x-ladder-opponent-uid")?,
        opp_code: s("x-ladder-opponent-code")?,
        end: s("x-ladder-end")?,
        signature: Signature::from_slice(&sig).ok()?,
    })
}

/// SHA-256 over the per-frame states (both players) of a 1v1 replay: the two clients' copies of
/// one game carry the same stream. `None` when the replay is too old or not 1v1.
fn trace_sha256(bytes: &[u8]) -> Option<String> {
    let frames = replay::frames(bytes).ok()?;
    let mut h = Sha256::new();
    for f in &frames {
        h.update(f.frame.to_le_bytes());
        for p in &f.p {
            h.update([p.port, p.char_id, p.stocks]);
            h.update(p.action.to_le_bytes());
            for v in [p.x, p.y, p.percent, p.shield] {
                h.update(v.to_bits().to_le_bytes());
            }
        }
    }
    Some(hex::encode(h.finalize()))
}

/// `POST /ladder/api/games`: a signed copy of a ladder game. Answers `{"set_id", "game_id",
/// "state", "held", "set": {"state", "wins": [own, opponent]}}`; refusals carry a `code` (see the module docs and docs/ladder.md).
async fn upload(
    State(state): State<AppState>,
    LadderUser(user): LadderUser,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let cfg = cfg(&state)?;
    let now = now_unix();
    let Some(sg) = signed_headers(&headers) else {
        return Err(refuse(StatusCode::UNAUTHORIZED, "unsigned", "a signed upload is required"));
    };
    if body.len() > cfg.upload_max_bytes {
        return Err(refuse(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "replay too large"));
    }
    let key: Option<(i64, String, Option<i64>)> = sqlx::query_as(
        "SELECT account_id, public_key, revoked_at FROM ladder_client_keys WHERE id = ?",
    )
    .bind(sg.key_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((key_acc, public, revoked)) = key.filter(|k| k.0 == user.account_id) else {
        return Err(refuse(StatusCode::UNAUTHORIZED, "unknown_key", "unknown signing key"));
    };
    if revoked.is_some() {
        return Err(refuse(StatusCode::UNAUTHORIZED, "revoked_key", "this signing key was revoked"));
    }
    let vk = hex::decode(&public)
        .ok()
        .and_then(|b| <[u8; 32]>::try_from(b).ok())
        .and_then(|b| VerifyingKey::from_bytes(&b).ok())
        .ok_or_else(|| ApiError::internal("a stored key does not parse"))?;
    let sha = hex::encode(Sha256::digest(&body));
    let msg = message(&sha, sg.set_id, sg.game_no, sg.time, &sg.nonce, &sg.opp_uid, &sg.opp_code, &sg.end);
    if vk.verify_strict(msg.as_bytes(), &sg.signature).is_err() {
        return Err(refuse(StatusCode::UNAUTHORIZED, "bad_signature", "the signature does not match"));
    }
    // `x-ladder-time` is any i64: no arithmetic that can overflow.
    if now.abs_diff(sg.time) > u64::try_from(cfg.upload_skew_secs).unwrap_or(0) {
        return Err(refuse(StatusCode::UNAUTHORIZED, "stale_time", "the signed time is too far from now"));
    }
    let end = match sg.end.as_str() {
        e @ ("game" | "left" | "desync") => e,
        _ => return Err(refuse(StatusCode::BAD_REQUEST, "bad_end", "end: game, left or desync")),
    };

    let mut tx = begin_write(&state.db).await?;
    sqlx::query("DELETE FROM ladder_upload_nonces WHERE seen_at < ?")
        .bind(now - 2 * cfg.upload_skew_secs)
        .execute(&mut *tx)
        .await?;
    let fresh = sqlx::query("INSERT OR IGNORE INTO ladder_upload_nonces (key_id, nonce, seen_at) VALUES (?, ?, ?)")
        .bind(sg.key_id)
        .bind(&sg.nonce)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    if fresh.rows_affected() == 0 {
        return Err(refuse(StatusCode::CONFLICT, "nonce_reused", "this request was sent before"));
    }
    sqlx::query("UPDATE ladder_client_keys SET last_used_at = ? WHERE id = ?")
        .bind(now)
        .bind(sg.key_id)
        .execute(&mut *tx)
        .await?;
    // The nonce is spent even when the upload is refused below: a refused request is never
    // good on a second try.
    tx.commit().await?;

    let origin = Origin {
        set_id: sg.set_id,
        key_id: sg.key_id,
        game_no: Some(sg.game_no),
        claim: Some((&sg.opp_uid, &sg.opp_code)),
    };
    let out = record(&state, cfg, key_acc, &origin, end, &body, &sha, now).await?;
    answer(&state, user.account_id, out, &sha).await
}

/// `POST /ladder/api/sets/{set}/replays`: a set player's own `.slp` from the set page (web
/// session, CSRF header and Origin as every write). Answers as `POST /ladder/api/games`. Refused:
/// `not_in_set` (not a player of this active set), `too_large`, `bad_replay` (unreadable, not
/// finished, no Slippi uids), `wrong_game`, `uid_mismatch`, `too_many_games`,
/// `game_key_conflict`; the same file again answers the stored game.
async fn web_upload(
    State(state): State<AppState>,
    user: crate::identity::WebUser,
    Path(set_id): Path<i64>,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let cfg = cfg(&state)?;
    let now = now_unix();
    if body.len() > cfg.upload_max_bytes {
        return Err(refuse(StatusCode::PAYLOAD_TOO_LARGE, "too_large", "replay too large"));
    }
    let sha = hex::encode(Sha256::digest(&body));
    let origin = Origin { set_id, key_id: 0, game_no: None, claim: None };
    let out = record(&state, cfg, user.account_id, &origin, "game", &body, &sha, now).await?;
    answer(&state, user.account_id, out, &sha).await
}

/// An upload's answer, after the verifier is started when wanted.
async fn answer(state: &AppState, account: i64, out: Recorded, sha: &str) -> Result<Json<Value>, ApiError> {
    if out.verify {
        spawn_verify(state.clone(), out.set_id, out.game_id, sha.to_string());
    }
    // The set as the site has it, from the uploader's side: the client's score and its leaving
    // the set come from here, never from a count of its own.
    let set: Option<(i64, String, i64, i64)> =
        sqlx::query_as("SELECT a, state, wins_a, wins_b FROM ladder_sets WHERE id = ?")
            .bind(out.set_id)
            .fetch_optional(&state.db)
            .await?;
    let set = set.map(|(a, st, wa, wb)| {
        let wins = if a == account { [wa, wb] } else { [wb, wa] };
        json!({ "state": st, "wins": wins })
    });
    Ok(Json(json!({
        "set_id": out.set_id, "game_id": out.game_id, "state": out.state, "held": out.held, "set": set,
    })))
}

/// Where a copy came from: a signed upload (its key, the client's game number and the opponent
/// it signed for) or the website (`key_id` 0, none of those).
struct Origin<'a> {
    set_id: i64,
    key_id: i64,
    game_no: Option<i64>,
    claim: Option<(&'a str, &'a str)>,
}

struct Recorded {
    set_id: i64,
    game_id: i64,
    state: String,
    held: bool,
    verify: bool,
}

/// Records a verified upload: the set, the replay's identity checks, the game row and the copy.
#[allow(clippy::too_many_arguments)]
async fn record(
    state: &AppState,
    cfg: &LadderConfig,
    account: i64,
    sg: &Origin<'_>,
    end: &str,
    body: &[u8],
    sha: &str,
    now: i64,
) -> Result<Recorded, ApiError> {
    let mut tx = begin_write(&state.db).await?;
    let set: Option<(i64, i64, String, String, i64)> = sqlx::query_as(
        "SELECT a, b, code_a, code_b, best_of FROM ladder_sets WHERE id = ? AND state = 'active'",
    )
    .bind(sg.set_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((a, b, code_a, code_b, best_of)) = set.filter(|s| s.0 == account || s.1 == account) else {
        return Err(refuse(StatusCode::CONFLICT, "not_in_set", "not your active set"));
    };
    if sg.game_no.is_some_and(|n| n < 1 || n > 2 * best_of + 4) {
        return Err(refuse(StatusCode::BAD_REQUEST, "bad_game_no", "game number out of range"));
    }
    let side: i64 = i64::from(account == b && account != a);
    let facts = match replay::parse(body) {
        Ok(f) => f,
        Err(_) if end != "game" => replay::parse_unfinished(body)
            .map_err(|_| refuse(StatusCode::UNPROCESSABLE_ENTITY, "bad_replay", "unreadable replay"))?,
        Err(_) => return Err(refuse(StatusCode::UNPROCESSABLE_ENTITY, "bad_replay", "unreadable replay")),
    };
    let codes = game_codes(&facts);
    let (own_code, opp_code) = if side == 0 { (&code_a, &code_b) } else { (&code_b, &code_a) };
    let own_port = codes.iter().find(|(_, c)| c == own_code).map(|(p, _)| *p);
    let opp_port = codes.iter().find(|(_, c)| c == opp_code).map(|(p, _)| *p);
    let (Some(own_port), Some(opp_port)) = (own_port, opp_port) else {
        return Err(refuse(StatusCode::UNPROCESSABLE_ENTITY, "wrong_game", "not this set's game"));
    };
    let uid_of = |port: u8| {
        facts.online.iter().find(|o| o.port == port).map(|o| o.uid.clone()).unwrap_or_default()
    };
    let (own_uid, opp_uid) = (uid_of(own_port), uid_of(opp_port));
    if own_uid.is_empty() || opp_uid.is_empty() {
        return Err(refuse(StatusCode::UNPROCESSABLE_ENTITY, "bad_replay", "the replay carries no Slippi uids"));
    }
    if sg.claim.is_some_and(|(uid, code)| {
        uid != opp_uid || replay::normalize_code(code).as_deref() != Some(opp_code.as_str())
    }) {
        return Err(refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "opponent_mismatch",
            "the signed opponent is not the replay's opponent",
        ));
    }
    let (own_acc, opp_acc) = if side == 0 { (a, b) } else { (b, a) };
    for (acc, uid) in [(own_acc, &own_uid), (opp_acc, &opp_uid)] {
        let proven: Option<String> =
            sqlx::query_scalar("SELECT slippi_uid FROM ladder_links WHERE account_id = ?")
                .bind(acc)
                .fetch_optional(&mut *tx)
                .await?
                .flatten();
        if proven.is_some_and(|p| p != *uid) {
            return Err(refuse(
                StatusCode::FORBIDDEN,
                "uid_mismatch",
                "a uid in the replay is not the linked code's proven uid",
            ));
        }
    }

    let (port_a, port_b) = if side == 0 { (own_port, opp_port) } else { (opp_port, own_port) };
    let key = game_key(&facts, port_a, port_b);
    let trace = if end == "game" { trace_sha256(body) } else { None };
    let final_of = |port: u8| facts.finals.iter().find(|f| f.port == port).map(|f| i64::from(f.stocks));
    let char_of = |port: u8| facts.players.iter().find(|p| p.port == port).map_or(0, |p| i64::from(p.character));
    let costume_of = |port: u8| facts.players.iter().find(|p| p.port == port).map(|p| i64::from(p.costume));
    let damage_of = |port: u8| facts.finals.iter().find(|f| f.port == port).map(|f| f64::from(f.percent));
    // The ladder's rules, or a bracket set's event's (bracket.rs).
    let link = super::bracket::link_of(&mut tx, sg.set_id).await?;
    let rules = |f: &replay::ReplayFacts| super::bracket::check(cfg, link.as_ref(), f).err();
    // How it ended: a disconnect is the leaver's loss; a desync has no winner.
    let (winner_side, left_side, rejected) = match end {
        "left" => {
            let mut why = rules(&facts);
            // The finish checks do not apply to a game cut short.
            if matches!(&why, Some(super::bracket::Rejected::Replay(w)) if w.contains("replay it")) {
                why = None;
            }
            (Some(side), Some(1 - side), why)
        }
        "desync" => (None, None, Some(super::bracket::Rejected::Replay("hard desync; replay it".to_string()))),
        _ => (winner(cfg, &facts).map(|p| i64::from(p != port_a)), None, rules(&facts)),
    };
    // A bracket set's procedure (procedure.rs): the chosen stage and the declared fighters. A
    // desync is replayed anyway.
    let proc_check = if end == "desync" {
        super::procedure::GameCheck::default()
    } else {
        super::procedure::check_game(&mut tx, sg.set_id, facts.stage, [char_of(port_a), char_of(port_b)]).await?
    };
    let rejected = match rejected {
        None => proc_check.wrong_stage.clone().map(super::bracket::Rejected::Replay),
        r => r,
    };
    let excluded = rejected.as_ref().map(super::bracket::Rejected::reason);
    // The copy is written only once the game is recorded (after the commit below): a refused or
    // rolled-back upload leaves no file behind.

    let existing: Option<(i64, String, Option<i64>, Option<i64>, Option<i64>, i64, String)> = sqlx::query_as(
        "SELECT id, state, winner_side, stocks_a, stocks_b, stage, end_kind FROM ladder_games
         WHERE set_id = ? AND game_key = ?",
    )
    .bind(sg.set_id)
    .bind(&key)
    .fetch_optional(&mut *tx)
    .await?;
    let (up_a, up_b) = (i64::from(side == 0), i64::from(side == 1));
    let mut verify = false;
    let new_game = existing.is_none();
    let game_id = match existing {
        Some((id, game_state, w, sa, sb, stage, kind)) => {
            let dup: Option<i64> = sqlx::query_scalar("SELECT id FROM ladder_uploads WHERE game_id = ? AND side = ?")
                .bind(id)
                .bind(side)
                .fetch_optional(&mut *tx)
                .await?;
            if dup.is_some() {
                // The same side sending the key again: only the same copy is a re-send (the spool, a
                // retry). A different copy under one key is not a duplicate of anything; it must
                // not be answered as if it were stored, so it is refused loudly.
                let stored: Option<String> =
                    sqlx::query_scalar("SELECT replay_sha256 FROM ladder_uploads WHERE game_id = ? AND side = ?")
                        .bind(id)
                        .bind(side)
                        .fetch_optional(&mut *tx)
                        .await?;
                if stored.as_deref().is_some_and(|s| s != sha) {
                    tracing::warn!(set = sg.set_id, game = id, side, key = %key, "ladder upload: a different copy under a stored game key");
                    return Err(refuse(
                        StatusCode::CONFLICT,
                        "game_key_conflict",
                        "a different replay was already stored for this game of the set",
                    ));
                }
                let st: String = sqlx::query_scalar("SELECT state FROM ladder_games WHERE id = ?")
                    .bind(id)
                    .fetch_one(&mut *tx)
                    .await?;
                drop(tx);
                // The stored copy itself: written again only if it went missing.
                store_replay(state, sg.set_id, sha, body);
                return Ok(Recorded { set_id: sg.set_id, game_id: id, state: st, held: false, verify: false });
            }
            upload_cap(&mut tx, sg.set_id, side, best_of).await?;
            sqlx::query(
                "UPDATE ladder_games SET uploaded_a = MAX(uploaded_a, ?), uploaded_b = MAX(uploaded_b, ?)
                 WHERE id = ?",
            )
                .bind(up_a)
                .bind(up_b)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            let other_trace: Option<String> = sqlx::query_scalar(
                "SELECT trace_sha256 FROM ladder_uploads WHERE game_id = ? AND side != ?",
            )
            .bind(id)
            .bind(side)
            .fetch_optional(&mut *tx)
            .await?
            .flatten();
            if kind == "left" && end == "left" {
                // Each side says the other left: a broken link, nobody's loss.
                sqlx::query(
                    "UPDATE ladder_games SET state = 'excluded', end_kind = 'desync', left_side = NULL,
                         winner_side = NULL, reason = 'both players lost the connection; replay it'
                     WHERE id = ? AND state = 'pending'",
                )
                .bind(id)
                .execute(&mut *tx)
                .await?;
            } else {
                let same_trace = match (&trace, &other_trace) {
                    (Some(x), Some(y)) => x == y,
                    _ => true,
                };
                let same = kind == end
                    && w == winner_side
                    && stage == i64::from(facts.stage)
                    && (end != "game" || (sa == final_of(port_a) && sb == final_of(port_b)))
                    && same_trace;
                if !same && game_state != "disputed" && !(kind == "desync" && end == "desync") {
                    disputed(&mut tx, sg.set_id, id, "the two players' copies disagree on this game", now).await?;
                    verify = true;
                }
            }
            id
        }
        None => {
            upload_cap(&mut tx, sg.set_id, side, best_of).await?;
            let (st, reason) = match &excluded {
                Some(r) => ("excluded", Some(r.clone())),
                None => ("pending", None),
            };
            verify = st == "pending" && rand::random::<u8>() % 100 < cfg.verify_sample_pct;
            sqlx::query_scalar(
                "INSERT INTO ladder_games (set_id, game_key, state, reason, uploaded_a, uploaded_b, first_seen_at,
                     stage, char_a, char_b, winner_side, stocks_a, stocks_b, end_method, last_frame,
                     client, replay_sha256, damage_a, damage_b, port_a, port_b, costume_a, costume_b,
                     end_kind, left_side, verify_wanted)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'gd-rust (upload)', ?, ?, ?, ?, ?, ?, ?,
                     ?, ?, ?) RETURNING id",
            )
            .bind(sg.set_id)
            .bind(&key)
            .bind(st)
            .bind(reason)
            .bind(up_a)
            .bind(up_b)
            .bind(now)
            .bind(i64::from(facts.stage))
            .bind(char_of(port_a))
            .bind(char_of(port_b))
            .bind(winner_side)
            .bind(final_of(port_a))
            .bind(final_of(port_b))
            .bind(facts.end.as_ref().map(|e| i64::from(e.method)))
            .bind(i64::from(facts.last_frame))
            .bind(sha)
            .bind(damage_of(port_a))
            .bind(damage_of(port_b))
            .bind(i64::from(port_a))
            .bind(i64::from(port_b))
            .bind(costume_of(port_a))
            .bind(costume_of(port_b))
            .bind(end)
            .bind(left_side)
            .bind(i64::from(verify))
            .fetch_one(&mut *tx)
            .await?
        }
    };
    sqlx::query(
        "INSERT INTO ladder_uploads (game_id, set_id, side, account_id, key_id, client_game_no,
             replay_sha256, own_uid, opp_uid, opp_code, end_kind, trace_sha256, created_at, web)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(game_id)
    .bind(sg.set_id)
    .bind(side)
    .bind(account)
    .bind(sg.key_id)
    .bind(sg.game_no.unwrap_or(0))
    .bind(sha)
    .bind(&own_uid)
    .bind(&opp_uid)
    .bind(opp_code)
    .bind(end)
    .bind(&trace)
    .bind(now)
    .bind(i64::from(sg.key_id == 0))
    .execute(&mut *tx)
    .await?;
    // Match both side- and port-ordered skin keys, with the port's proven connect code.
    crate::skins::report::link_game(&mut tx, sg.set_id, game_id, &key, (port_a, port_b), &codes).await?;
    if verify {
        sqlx::query("UPDATE ladder_games SET verify_wanted = 1 WHERE id = ?")
            .bind(game_id)
            .execute(&mut *tx)
            .await?;
    }
    if let Some(r @ super::bracket::Rejected::Illegal(_)) = &rejected {
        let first: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_uploads WHERE game_id = ?")
            .bind(game_id)
            .fetch_one(&mut *tx)
            .await?;
        if first == 1 {
            super::bracket::to_review(&mut tx, sg.set_id, super::bracket::ILLEGAL, &r.reason()).await?;
        }
    }
    super::bracket::touch(&mut tx, sg.set_id, now).await?;
    // The upload is activity, and its side's presence, a client sighting (queue.rs `gone`, `left`).
    sqlx::query(
        "UPDATE ladder_sets SET last_activity_at = ?1,
             alive_a = CASE WHEN ?3 = 0 THEN MAX(alive_a, ?1) ELSE alive_a END,
             alive_b = CASE WHEN ?3 = 1 THEN MAX(alive_b, ?1) ELSE alive_b END,
             client_a = CASE WHEN ?3 = 0 AND ?4 THEN MAX(client_a, ?1) ELSE client_a END,
             client_b = CASE WHEN ?3 = 1 AND ?4 THEN MAX(client_b, ?1) ELSE client_b END
         WHERE id = ?2",
    )
        .bind(now)
        .bind(sg.set_id)
        .bind(side)
        // A signed upload is the game client's; the website's fallback (key 0) is not.
        .bind(sg.key_id != 0)
        .execute(&mut *tx)
        .await?;
    if new_game && rejected.as_ref().is_none_or(|r| matches!(r, super::bracket::Rejected::Replay(_))) {
        super::procedure::after_game(&mut tx, sg.set_id, game_id, &proc_check).await?;
    }
    super::ingest::settle(&mut tx, cfg, sg.set_id, now).await?;
    let (st, held): (String, i64) = sqlx::query_as("SELECT state, held FROM ladder_games WHERE id = ?")
        .bind(game_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    store_replay(state, sg.set_id, sha, body);
    tracing::info!(set = sg.set_id, game = game_id, side, end, state = %st, held, web = sg.key_id == 0, "ladder upload");
    Ok(Recorded { set_id: sg.set_id, game_id, state: st, held: held == 1, verify })
}

/// The most copies one side may upload to one set: every game of a full set, with room for
/// replays (excluded games) and retries. Past it: 409 `too_many_games`. A re-send of a stored
/// copy is answered before this check.
pub fn max_uploads(best_of: i64) -> i64 {
    2 * best_of + 4
}

async fn upload_cap(conn: &mut SqliteConnection, set_id: i64, side: i64, best_of: i64) -> Result<(), ApiError> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_uploads WHERE set_id = ? AND side = ?")
        .bind(set_id)
        .bind(side)
        .fetch_one(&mut *conn)
        .await?;
    if n >= max_uploads(best_of) {
        return Err(refuse(StatusCode::CONFLICT, "too_many_games", "this set holds no more uploads from you"));
    }
    Ok(())
}

/// Marks a game and its set disputed for an organiser, with a post.
async fn disputed(
    conn: &mut SqliteConnection,
    set_id: i64,
    game_id: i64,
    reason: &str,
    now: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE ladder_games SET state = 'disputed', reason = ?, verify_wanted = 1 WHERE id = ?")
        .bind(reason)
        .bind(game_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "UPDATE ladder_sets SET state = 'disputed', reason = ? WHERE id = ? AND state = 'active'",
    )
    .bind(format!("{reason}; an organiser decides"))
    .bind(set_id)
    .execute(&mut *conn)
    .await?;
    super::posts::queue_for_set(conn, set_id, &format!("Ladder set {set_id}: a game is disputed, held for an organiser."), now).await?;
    super::bracket::to_review(conn, set_id, super::bracket::DISPUTED, reason).await
}

// ---- vouching and proof -----------------------------------------------------------------

/// Per side: may that side's uploads count? Its account's uid is proven, or the opponent's
/// signed upload in this set (another account and key) names the uid the side's uploads carry.
/// A web copy (`key_id` 0) never vouches: its opponent uid is only what the file says.
pub(super) async fn vouched(conn: &mut SqliteConnection, set_id: i64) -> Result<[bool; 2], sqlx::Error> {
    let (a, b): (i64, i64) = sqlx::query_as("SELECT a, b FROM ladder_sets WHERE id = ?")
        .bind(set_id)
        .fetch_one(&mut *conn)
        .await?;
    let mut out = [false; 2];
    for (i, acc) in [a, b].into_iter().enumerate() {
        let proven: Option<String> =
            sqlx::query_scalar("SELECT slippi_uid FROM ladder_links WHERE account_id = ?")
                .bind(acc)
                .fetch_optional(&mut *conn)
                .await?
                .flatten();
        let attested: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM ladder_uploads u JOIN ladder_uploads v
                 ON v.set_id = u.set_id AND v.side != u.side AND v.opp_uid = u.own_uid
                    AND v.account_id != u.account_id AND v.key_id != u.key_id AND v.key_id <> 0
             WHERE u.set_id = ? AND u.side = ?",
        )
        .bind(set_id)
        .bind(i as i64)
        .fetch_one(&mut *conn)
        .await?;
        out[i] = proven.is_some() || attested > 0;
    }
    Ok(out)
}

/// A set ended counted: a side whose uid is not proven yet and was vouched for in it by the
/// opponent's signed upload has it proven now (the uid that opponent saw in matchmaking).
pub(super) async fn prove_vouched(conn: &mut SqliteConnection, set_id: i64, now: i64) -> Result<(), sqlx::Error> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT DISTINCT u.account_id, u.own_uid FROM ladder_uploads u
         JOIN ladder_uploads v ON v.set_id = u.set_id AND v.side != u.side AND v.opp_uid = u.own_uid
              AND v.account_id != u.account_id AND v.key_id != u.key_id AND v.key_id <> 0
         JOIN ladder_games g ON g.id = u.game_id AND g.state = 'counted'
         WHERE u.set_id = ?",
    )
    .bind(set_id)
    .fetch_all(&mut *conn)
    .await?;
    for (acc, uid) in rows {
        let done = sqlx::query(
            "UPDATE ladder_links SET slippi_uid = ?, verified_at = ? WHERE account_id = ? AND slippi_uid IS NULL",
        )
        .bind(&uid)
        .bind(now)
        .bind(acc)
        .execute(&mut *conn)
        .await;
        match done {
            Ok(r) if r.rows_affected() > 0 => tracing::info!(account = acc, set = set_id, "ladder uid proven by the opponent's upload"),
            Ok(_) => {}
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
                tracing::warn!(account = acc, "a vouched uid already proves another code");
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

// ---- the opponent's answer to a lone upload --------------------------------------------

/// The game a lone upload made, if `account` is the opponent who may answer it.
async fn answerable(
    conn: &mut SqliteConnection,
    set_id: i64,
    game_id: i64,
    account: i64,
) -> Result<(), ApiError> {
    let row: Option<(i64, i64, String, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT s.a, s.b, g.state, g.uploaded_a, g.uploaded_b, g.seen_a, g.seen_b
         FROM ladder_games g JOIN ladder_sets s ON s.id = g.set_id WHERE g.id = ? AND g.set_id = ?",
    )
    .bind(game_id)
    .bind(set_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((a, b, st, ua, ub, sa, sb)) = row else {
        return Err(refuse(StatusCode::NOT_FOUND, "no_game", "no such game"));
    };
    let opponent = match (ua + sa > 0, ub + sb > 0) {
        (true, false) => b,
        (false, true) => a,
        _ => return Err(refuse(StatusCode::CONFLICT, "not_lone", "this game needs no answer")),
    };
    if account != opponent {
        return Err(refuse(StatusCode::FORBIDDEN, "not_opponent", "only the opponent answers"));
    }
    if st != "pending" || ua + ub == 0 {
        return Err(refuse(StatusCode::CONFLICT, "not_lone", "this game needs no answer"));
    }
    Ok(())
}

/// `POST /ladder/api/sets/{set}/games/{game}/confirm`: the opponent says the lone upload is right.
async fn confirm(
    State(state): State<AppState>,
    LadderUser(user): LadderUser,
    Path((set_id, game_id)): Path<(i64, i64)>,
) -> Result<Json<Value>, ApiError> {
    let cfg = cfg(&state)?;
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    answerable(&mut tx, set_id, game_id, user.account_id).await?;
    sqlx::query("UPDATE ladder_games SET confirmed_at = ? WHERE id = ?")
        .bind(now)
        .bind(game_id)
        .execute(&mut *tx)
        .await?;
    super::ingest::settle(&mut tx, cfg, set_id, now).await?;
    let st: String = sqlx::query_scalar("SELECT state FROM ladder_games WHERE id = ?")
        .bind(game_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({ "state": st })))
}

/// `POST /ladder/api/sets/{set}/games/{game}/dispute`: the opponent says it is wrong: the game
/// and set go to the organisers (`/ladder/api/admin/sets/{id}/resolve`), and to the verifier.
async fn dispute(
    State(state): State<AppState>,
    LadderUser(user): LadderUser,
    Path((set_id, game_id)): Path<(i64, i64)>,
) -> Result<Json<Value>, ApiError> {
    cfg(&state)?;
    let now = now_unix();
    let mut tx = begin_write(&state.db).await?;
    answerable(&mut tx, set_id, game_id, user.account_id).await?;
    disputed(&mut tx, set_id, game_id, "the opponent disputes this upload", now).await?;
    let sha: String = sqlx::query_scalar("SELECT replay_sha256 FROM ladder_games WHERE id = ?")
        .bind(game_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    spawn_verify(state.clone(), set_id, game_id, sha);
    Ok(Json(json!({ "state": "disputed" })))
}

// ---- the verifier -----------------------------------------------------------------------

/// Re-simulates a stored uploaded copy with the server's verifier and keeps the answer. A
/// divergence (or the engine stopping early, or crashing) on a game not yet disputed marks it
/// disputed. With no verifier (`NoResim`) the answer is `skipped` and nothing changes.
fn spawn_verify(state: AppState, set_id: i64, game_id: i64, sha: String) {
    let task = tokio::spawn(async move {
        let path = state.cfg.replay_dir.join("ladder").join(set_id.to_string()).join(format!("{sha}.slp"));
        let last: Option<i64> = sqlx::query_scalar("SELECT last_frame FROM ladder_games WHERE id = ?")
            .bind(game_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
        let last = i32::try_from(last.unwrap_or(0)).unwrap_or(0);
        let (verdict, build) = match state.resim.check_with_build(&path, last).await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(error = %e, game_id, "ladder upload check failed; not checked");
                return;
            }
        };
        let (text, bad) = match &verdict {
            ResimOutcome::Match => ("match".to_string(), false),
            ResimOutcome::Skipped => ("skipped".to_string(), false),
            ResimOutcome::Unavailable(m) => (format!("unavailable: {m}"), false),
            ResimOutcome::Diverged { frame, port, field, .. } => {
                (format!("diverged at frame {frame}, port {port}, {field}"), true)
            }
            ResimOutcome::EarlyEnd { engine_last, replay_last } => {
                (format!("early-end: engine {engine_last}, replay {replay_last}"), true)
            }
            ResimOutcome::Crashed(m) => (format!("crashed: {m}"), true),
        };
        let r: Result<(), sqlx::Error> = async {
            let mut tx = begin_write(&state.db).await?;
            sqlx::query("UPDATE ladder_games SET verify = ? WHERE id = ?")
                .bind(format!("{text} ({build})"))
                .bind(game_id)
                .execute(&mut *tx)
                .await?;
            let st: String = sqlx::query_scalar("SELECT state FROM ladder_games WHERE id = ?")
                .bind(game_id)
                .fetch_one(&mut *tx)
                .await?;
            if bad && st != "disputed" {
                disputed(&mut tx, set_id, game_id, "the re-simulation does not match this upload", now_unix()).await?;
            }
            tx.commit().await
        }
        .await;
        match r {
            Ok(()) => tracing::info!(game_id, verdict = %text, "ladder upload checked"),
            Err(e) => tracing::warn!(error = %e, game_id, "storing a ladder check failed"),
        }
    });
    state.tasks.add(task.abort_handle());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_lists_every_signed_field() {
        let m = message("ab", 7, 2, 1000, "n0nce0000000000000", "uid", "BBBB#002", "left");
        assert_eq!(
            m,
            "melee-rs ladder upload v1\nab\n7\n2\n1000\nn0nce0000000000000\nuid\nBBBB#002\nleft"
        );
    }
}
