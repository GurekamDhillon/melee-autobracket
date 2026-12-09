//! Zitadel Actions v2 hooks (design: docs/superpowers/specs/2026-11-16-identity-and-ingame.md
//! section 4): `idp-intent` records the Discord profile at sign-in and shapes the new Zitadel
//! user; `token` puts the organiser groups in the token and binds the account's Discord id
//! (which the ladder's members-only check reads). The user-event hook is not built yet.
//!
//! Every hook: no proxy headers (`identity.hook_refuse_forwarded`, else 404), peer in
//! `identity.hook_peers` (else 404), body at most 256 KiB, signature over the raw bytes first;
//! any of those failing is 400 `{"error":"bad request"}`. A (t, v1) pair runs the hook once: a
//! retried delivery (the same signed bytes, still fresh) gets the first delivery's answer, see
//! [`HookReplayCache`]. Hook bodies are never logged (the intent carries Discord's access token).

use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use serde_json::{json, Value};
use tokio::sync::watch;

use crate::accounts::{bind_discord, BindOutcome};
use crate::db::{begin_write, now_unix};
use crate::identity::{verify_hook, HOOK_MAX_SKEW_SECS};
use crate::routes::ApiError;
use crate::state::AppState;

const MAX_HOOK_BODY: usize = 256 * 1024;

/// How long a retry waits for the first delivery of the same signature to finish.
const RETRY_WAIT: Duration = Duration::from_secs(10);

/// Headers a reverse proxy adds: a hook request carrying one came through the public proxy.
const FORWARDED: [&str; 3] = ["forwarded", "x-forwarded-for", "x-real-ip"];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/hooks/zitadel/idp-intent", post(idp_intent_hook))
        .route("/hooks/zitadel/token", post(token_hook))
}

fn bad() -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad request")
}

/// A hook's answer as sent: status and the exact JSON bytes.
#[derive(Clone, Debug, PartialEq)]
struct Answer {
    status: StatusCode,
    body: Bytes,
}

impl Answer {
    fn new(status: StatusCode, body: &Value) -> Self {
        Answer { status, body: Bytes::from(body.to_string()) }
    }
}

impl IntoResponse for Answer {
    fn into_response(self) -> Response {
        (self.status, [(header::CONTENT_TYPE, "application/json")], self.body).into_response()
    }
}

enum Slot {
    /// The first delivery is still running; its answer arrives on the channel.
    Running(watch::Receiver<Option<Answer>>),
    Done(Answer),
}

struct Seen {
    /// When the pair was first seen: entries go after `2 * HOOK_MAX_SKEW_SECS`, by which time
    /// `verify_hook` refuses the pair as stale anyway.
    at: i64,
    slot: Slot,
}

/// Each verified (hook, t, v1) seen in the last `2 * HOOK_MAX_SKEW_SECS`, with the answer its
/// first delivery got. Zitadel retries a delivery with the same signed bytes; the retry gets
/// that answer verbatim and the hook (its database writes, the Discord repair) does not run
/// again.
///
/// - Still running: the retry waits up to [`RETRY_WAIT`] for the answer, then gets 503 (Zitadel
///   may try again).
/// - A 4xx answer depends only on the signed bytes and is replayed like a 200. A 5xx answer
///   (a database failure) is not kept: the pair is forgotten and a retry runs the hook again,
///   which is what a retry after a transient failure is for. Both hooks' writes are idempotent
///   upserts, so a rerun after a failed or abandoned first run changes nothing it should not.
/// - A first delivery dropped before it answered (the caller went away) is forgotten the same
///   way, and a waiting retry runs the hook itself.
///
/// Threat model: an answer can carry identity data (the intent's shaped user, the token's
/// groups). It is only sent to a request that passed every check the first one did, the peer
/// and proxy-header checks, the body limit and the HMAC with the hook's own key over these exact
/// bytes, inside the freshness window: i.e. to whoever holds the signed request, which already
/// contains the data the answer is built from. A signature on other bytes, another hook's key
/// or a stale timestamp is refused by `verify_hook` before this cache is read. Memory is bounded
/// as before: one entry per verified delivery, kept for `2 * HOOK_MAX_SKEW_SECS`.
#[derive(Default)]
pub struct HookReplayCache(Mutex<HashMap<HookId, Seen>>);

type HookId = (&'static str, i64, String);

enum Admission {
    /// The first delivery: run the hook and [`Claim::finish`] with its answer.
    Run(Claim),
    /// A retry: the first delivery's answer.
    Answered(Answer),
}

/// The right to run a hook for one (hook, t, v1); dropping it unfinished forgets the pair.
struct Claim {
    cache: Arc<HookReplayCache>,
    id: HookId,
    tx: Option<watch::Sender<Option<Answer>>>,
}

impl HookReplayCache {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<HookId, Seen>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Admits a verified delivery: the first runs the hook, a retry gets the first's answer.
    async fn enter(
        self: &Arc<Self>,
        id: HookId,
        now: i64,
        wait: Duration,
    ) -> Result<Admission, ApiError> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let mut rx = {
                let mut seen = self.lock();
                seen.retain(|_, s| now - s.at <= 2 * HOOK_MAX_SKEW_SECS);
                match seen.get(&id) {
                    None => {
                        let (tx, rx) = watch::channel(None);
                        seen.insert(id.clone(), Seen { at: now, slot: Slot::Running(rx) });
                        return Ok(Admission::Run(Claim { cache: self.clone(), id, tx: Some(tx) }));
                    }
                    Some(Seen { slot: Slot::Done(answer), .. }) => {
                        return Ok(Admission::Answered(answer.clone()))
                    }
                    Some(Seen { slot: Slot::Running(rx), .. }) => rx.clone(),
                }
            };
            let waited = tokio::time::timeout_at(deadline, rx.wait_for(Option::is_some))
                .await
                .map(|got| got.ok().and_then(|answer| answer.clone()));
            match waited {
                Ok(Some(answer)) => return Ok(Admission::Answered(answer)),
                // The first delivery ended without an answer to share: take its place.
                Ok(None) => {}
                Err(_) => return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "busy")),
            }
        }
    }
}

impl Claim {
    /// Whether the pair's entry is still this claim's running one.
    fn ours(&self, seen: &HashMap<HookId, Seen>) -> bool {
        match (seen.get(&self.id), &self.tx) {
            (Some(Seen { slot: Slot::Running(rx), .. }), Some(tx)) => rx.same_channel(&tx.subscribe()),
            _ => false,
        }
    }

    /// Records the hook's answer for retries (a 5xx is forgotten instead) and wakes waiting ones.
    fn finish(mut self, answer: &Answer) {
        let cache = self.cache.clone();
        let mut seen = cache.lock();
        if self.ours(&seen) {
            if answer.status.is_server_error() {
                seen.remove(&self.id);
            } else if let Some(entry) = seen.get_mut(&self.id) {
                entry.slot = Slot::Done(answer.clone());
            }
        }
        drop(seen);
        if let Some(tx) = self.tx.take() {
            if !answer.status.is_server_error() {
                let _ = tx.send(Some(answer.clone()));
            }
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if self.tx.is_some() {
            let cache = self.cache.clone();
            let mut seen = cache.lock();
            if self.ours(&seen) {
                seen.remove(&self.id);
            }
        }
    }
}

/// The checks every hook makes before reading its body. `key` picks the hook's key.
async fn admit(
    state: &AppState,
    peer: SocketAddr,
    headers: &HeaderMap,
    body: &[u8],
    hook: &'static str,
    key: impl Fn(&crate::config::HookKeys) -> &str,
) -> Result<Admission, ApiError> {
    let Some(cfg) = state.cfg.identity.as_ref() else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such route"));
    };
    if cfg.hook_refuse_forwarded && FORWARDED.iter().any(|h| headers.contains_key(*h)) {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such route"));
    }
    let peers = crate::net::parse_cidrs(&cfg.hook_peers).map_err(|_| bad())?;
    if !peers.is_empty() && !peers.iter().any(|c| c.contains(peer.ip())) {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such route"));
    }
    if body.len() > MAX_HOOK_BODY {
        return Err(bad());
    }
    let now = now_unix();
    let sig = headers.get("zitadel-signature").and_then(|v| v.to_str().ok());
    let (t, v1) = verify_hook(sig, body, key(&cfg.hook_keys), now).ok_or_else(bad)?;
    state.hook_seen.enter((hook, t, v1), now, RETRY_WAIT).await
}

/// Admits a delivery and runs `run` for the first one only; a retry gets the first answer.
async fn once(
    state: &AppState,
    peer: SocketAddr,
    headers: &HeaderMap,
    body: &[u8],
    hook: &'static str,
    key: impl Fn(&crate::config::HookKeys) -> &str,
    run: impl Future<Output = Result<Json<Value>, ApiError>>,
) -> Response {
    match admit(state, peer, headers, body, hook, key).await {
        Err(e) => e.into_response(),
        Ok(Admission::Answered(answer)) => {
            tracing::info!(hook, status = answer.status.as_u16(), "retried delivery: first answer");
            answer.into_response()
        }
        Ok(Admission::Run(claim)) => {
            let answer = match run.await {
                Ok(Json(v)) => Answer::new(StatusCode::OK, &v),
                Err(ApiError(status, v)) => Answer::new(status, &v),
            };
            claim.finish(&answer);
            answer.into_response()
        }
    }
}

/// `POST /hooks/zitadel/idp-intent`.
async fn idp_intent_hook(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let run = idp_intent(&state, &body);
    once(&state, peer, &headers, &body, "idp-intent", |k| &k.idp_intent, run).await
}

/// `POST /hooks/zitadel/token`.
async fn token_hook(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let run = token(&state, &body);
    once(&state, peer, &headers, &body, "token", |k| &k.token, run).await
}

/// Discord strings: control characters removed, cut to `max` characters.
fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// The Discord user object inside `rawInformation`: itself when it has a string `id`, else the
/// first object value inside it that has one.
fn discord_user(raw: &Value) -> Option<&Value> {
    if raw.get("id").and_then(Value::as_str).is_some() {
        return Some(raw);
    }
    raw.as_object()?
        .values()
        .find(|v| v.get("id").and_then(Value::as_str).is_some())
}

fn b64(text: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
}

/// The idp-intent hook, once admitted.
async fn idp_intent(state: &AppState, body: &[u8]) -> Result<Json<Value>, ApiError> {
    let cfg = state.cfg.identity.as_ref().ok_or_else(bad)?;
    let doc: Value = serde_json::from_slice(body).map_err(|_| bad())?;
    let mut response = doc.get("response").cloned().ok_or_else(bad)?;
    let info = response.get("idpInformation").ok_or_else(bad)?;
    if info.get("idpId").and_then(Value::as_str) != Some(cfg.discord_idp_id.as_str()) {
        return Err(bad());
    }
    let user = info
        .get("rawInformation")
        .and_then(discord_user)
        .ok_or_else(bad)?;
    let id = user.get("id").and_then(Value::as_str).ok_or_else(bad)?.to_string();
    if id.is_empty() || id.len() > 20 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let username = clean(user.get("username").and_then(Value::as_str).unwrap_or(""), 32);
    let global = user
        .get("global_name")
        .and_then(Value::as_str)
        .map(|g| clean(g, 64))
        .filter(|g| !g.is_empty());
    let avatar = user
        .get("avatar")
        .and_then(Value::as_str)
        .map(|a| clean(a, 64))
        .filter(|a| a.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
    let mut tx = begin_write(&state.db).await?;
    sqlx::query(
        "INSERT INTO discord_profiles (discord_id, username, global_name, avatar, updated_at)
         VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (discord_id) DO UPDATE SET username = excluded.username,
             global_name = excluded.global_name, avatar = excluded.avatar,
             updated_at = excluded.updated_at",
    )
    .bind(&id)
    .bind(&username)
    .bind(&global)
    .bind(&avatar)
    .bind(now_unix())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    // A Discord account with no username left: the id, so no name is empty (an empty given name
    // sends the login app to its "complete your registration" form; an empty link name fails
    // CreateUser).
    let link_name = if username.is_empty() { id.clone() } else { username.clone() };
    let shown = global.clone().unwrap_or_else(|| link_name.clone());
    let profile = json!({
        "givenName": shown, "familyName": "(Discord)", "displayName": shown, "nickName": username,
    });
    let avatar_url = match &avatar {
        Some(a) => format!("https://cdn.discordapp.com/avatars/{id}/{a}.png"),
        None => {
            let n = id.parse::<u64>().map_or(0, |v| (v >> 22) % 6);
            format!("https://cdn.discordapp.com/embed/avatars/{n}.png")
        }
    };
    let email = json!({"email": format!("{id}@users.invalid"), "isVerified": true});
    let metadata = json!([
        {"key": "discord_id", "value": b64(&id)},
        {"key": "discord_username", "value": b64(&username)},
        {"key": "discord_avatar_url", "value": b64(&avatar_url)},
    ]);
    // Zitadel v4 fills both the deprecated `addHumanUser` (AddHumanUserRequest, flat) and the
    // `user_action` oneof's `createUser` (CreateUserRequest: profile and email under `human`,
    // metadata at the top level). The v4 login app reads `createUser` first and falls back to
    // `addHumanUser` only without it (apps/login/src/lib/actions/idp-intent.ts,
    // `resolveCreateUser` / `buildCreateUserRequest`): shaping only `addHumanUser` left
    // `createUser` without a given/family name, so the login app showed its "complete your
    // registration" form and created the user without our metadata. Shape both.
    //
    // Discord is a generic OAuth IdP, whose user mapper has no preferred username
    // (internal/idp/providers/oauth/mapper.go), so Zitadel builds the IdP links with an empty
    // `userName`, the login app passes them to CreateUser unchanged, and CreateUser refuses an
    // empty `IDPLink.UserName` ("value length must be between 1 and 200 runes"): the new player
    // got no account. Name the Discord link.
    let name_links = |links: Option<&mut Value>| {
        for link in links.and_then(Value::as_array_mut).into_iter().flatten() {
            let ours = link.get("idpId").and_then(Value::as_str) == Some(cfg.discord_idp_id.as_str());
            let unnamed = link.get("userName").and_then(Value::as_str).is_none_or(str::is_empty);
            if let (true, true, Some(link)) = (ours, unnamed, link.as_object_mut()) {
                link.insert("userName".into(), json!(link_name));
            }
        }
    };
    if let Some(add) = response.get_mut("addHumanUser").and_then(Value::as_object_mut) {
        add.insert("username".into(), json!(format!("discord-{id}")));
        add.insert("profile".into(), profile.clone());
        add.insert("email".into(), email.clone());
        add.insert("metadata".into(), metadata.clone());
        name_links(add.get_mut("idpLinks"));
    }
    if let Some(create) = response.get_mut("createUser").and_then(Value::as_object_mut) {
        create.insert("username".into(), json!(format!("discord-{id}")));
        create.insert("metadata".into(), metadata.clone());
        let human = create.entry("human").or_insert_with(|| json!({}));
        if let Some(human) = human.as_object_mut() {
            human.insert("profile".into(), profile.clone());
            human.insert("email".into(), email.clone());
            // The deprecated per-human metadata and the top-level one together fail validation.
            human.remove("metadata");
            name_links(human.get_mut("idpLinks"));
        }
    }
    // `updateHumanUser` (UpdateHumanUserRequest) carries the profile at its top level; Zitadel v4's
    // `updateUser` (UpdateUserRequest) nests it under `human` and rejects a top-level `profile`
    // ("unknown field"), which failed a returning user's sign-in.
    if let Some(update) = response.get_mut("updateHumanUser").and_then(Value::as_object_mut) {
        update.insert("profile".into(), profile.clone());
    }
    if let Some(update) = response.get_mut("updateUser").and_then(Value::as_object_mut) {
        let human = update.entry("human").or_insert_with(|| json!({}));
        if let Some(human) = human.as_object_mut() {
            human.insert("profile".into(), profile.clone());
        }
    }
    tracing::info!(hook = "idp-intent", "discord profile recorded");
    Ok(Json(response))
}

/// The token hook, once admitted: groups from this project's grants; binds the Discord id.
async fn token(state: &AppState, body: &[u8]) -> Result<Json<Value>, ApiError> {
    let cfg = state.cfg.identity.as_ref().ok_or_else(bad)?;
    let doc: Value = serde_json::from_slice(body).map_err(|_| bad())?;
    let mut groups: Vec<String> = Vec::new();
    for grant in doc.get("user_grants").and_then(Value::as_array).into_iter().flatten() {
        // Zitadel v4 sends snake_case (`project_id`, the grant's org as `resource_owner`); older
        // payloads used `projectId` / `orgId`. Read either.
        let field = |a: &str, b: &str| {
            grant.get(a).or_else(|| grant.get(b)).and_then(Value::as_str)
        };
        let project = field("project_id", "projectId");
        let org = field("resource_owner", "orgId");
        if project != Some(cfg.project_id.as_str()) || org != Some(cfg.org_id.as_str()) {
            continue;
        }
        for role in grant.get("roles").and_then(Value::as_array).into_iter().flatten() {
            if let Some(r) = role.as_str() {
                if !groups.iter().any(|g| g == r) {
                    groups.push(r.to_string());
                }
            }
        }
    }
    // Shape only (field names and counts, never values): Zitadel has renamed these fields across
    // versions, and an unmatched name leaves `groups` empty without any other sign.
    let grants = doc.get("user_grants").and_then(Value::as_array);
    let grant_fields: Vec<&str> = grants
        .and_then(|g| g.first())
        .and_then(Value::as_object)
        .map(|o| o.keys().map(String::as_str).collect())
        .unwrap_or_default();
    let top_fields: Vec<&str> =
        doc.as_object().map(|o| o.keys().map(String::as_str).collect()).unwrap_or_default();
    tracing::info!(
        hook = "token",
        grants = grants.map_or(0, Vec::len),
        groups = groups.len(),
        ?top_fields,
        ?grant_fields,
        "token claims"
    );
    // Side effect: bind the Discord id from the user's metadata. Errors are logged only.
    let sub = doc.pointer("/user/id").and_then(Value::as_str);
    let discord = doc
        .get("user_metadata")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|m| m.get("key").and_then(Value::as_str) == Some("discord_id"))
        .and_then(|m| m.get("value").and_then(Value::as_str))
        .and_then(|v| base64::engine::general_purpose::STANDARD.decode(v).ok())
        .and_then(|b| String::from_utf8(b).ok())
        .filter(|d| !d.is_empty() && d.len() <= 20 && d.bytes().all(|b| b.is_ascii_digit()));
    // No `discord_id` metadata (a user created without our idp-intent profile): with a
    // service token, look the Discord id up from the user's Discord IdP link in the background,
    // bind it and write the metadata back. The token response does not wait for it.
    if let (Some(sub), None) = (sub, discord.as_ref()) {
        if state.zitadel.is_some() && crate::zitadel::path_ok(sub) {
            tokio::spawn(crate::zitadel::repair_discord_binding(state.clone(), sub.to_string()));
        }
    }
    if let (Some(sub), Some(discord)) = (sub, discord) {
        let bound = async {
            let mut tx = begin_write(&state.db).await?;
            let outcome = bind_discord(&mut tx, sub, &discord).await?;
            tx.commit().await?;
            Ok::<_, sqlx::Error>(outcome)
        }
        .await;
        match bound {
            Ok(BindOutcome::Conflict) => {
                tracing::warn!(hook = "token", "discord id not bound: conflicts with another binding")
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(hook = "token", error = %e, "binding the discord id failed"),
        }
    }
    Ok(Json(json!({"append_claims": [{"key": "groups", "value": groups}]})))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;
    const WAIT: Duration = Duration::from_secs(5);

    fn id(n: &str) -> HookId {
        ("token", NOW, n.to_string())
    }

    fn answer(status: u16) -> Answer {
        Answer::new(StatusCode::from_u16(status).unwrap(), &json!({"n": status}))
    }

    async fn run(cache: &Arc<HookReplayCache>, n: &str, wait: Duration) -> Result<Claim, Answer> {
        match cache.enter(id(n), NOW, wait).await {
            Ok(Admission::Run(claim)) => Ok(claim),
            Ok(Admission::Answered(a)) => Err(a),
            Err(e) => Err(Answer::new(e.0, &e.1)),
        }
    }

    #[tokio::test]
    async fn a_retry_waits_for_the_first_answer() {
        let cache = Arc::new(HookReplayCache::default());
        let first = run(&cache, "a", WAIT).await.ok().unwrap();
        let waiter = tokio::spawn({
            let cache = cache.clone();
            async move { run(&cache, "a", WAIT).await.err() }
        });
        tokio::task::yield_now().await;
        first.finish(&answer(200));
        assert_eq!(waiter.await.unwrap(), Some(answer(200)));
        assert_eq!(run(&cache, "a", WAIT).await.err(), Some(answer(200)));
    }

    #[tokio::test]
    async fn a_4xx_is_replayed_and_a_5xx_is_forgotten() {
        let cache = Arc::new(HookReplayCache::default());
        run(&cache, "b", WAIT).await.ok().unwrap().finish(&answer(400));
        assert_eq!(run(&cache, "b", WAIT).await.err(), Some(answer(400)));
        run(&cache, "c", WAIT).await.ok().unwrap().finish(&answer(500));
        assert!(run(&cache, "c", WAIT).await.is_ok(), "a retry after a 5xx runs the hook");
    }

    #[tokio::test]
    async fn an_abandoned_first_delivery_hands_over_to_the_retry() {
        let cache = Arc::new(HookReplayCache::default());
        let first = run(&cache, "d", WAIT).await.ok().unwrap();
        let waiter = tokio::spawn({
            let cache = cache.clone();
            async move { run(&cache, "d", WAIT).await.is_ok() }
        });
        tokio::task::yield_now().await;
        drop(first);
        assert!(waiter.await.unwrap(), "the waiting retry runs the hook itself");
    }

    #[tokio::test]
    async fn a_retry_gives_up_on_a_slow_first_delivery_with_503() {
        let cache = Arc::new(HookReplayCache::default());
        let _first = run(&cache, "e", WAIT).await.ok().unwrap();
        let got = run(&cache, "e", Duration::from_millis(10)).await.err().unwrap();
        assert_eq!(got.status, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn entries_go_after_the_retention_window() {
        let cache = Arc::new(HookReplayCache::default());
        run(&cache, "f", WAIT).await.ok().unwrap().finish(&answer(200));
        let later = NOW + 2 * HOOK_MAX_SKEW_SECS + 1;
        let fresh = cache.enter(id("g"), later, WAIT).await;
        assert!(matches!(fresh, Ok(Admission::Run(_))));
        assert_eq!(cache.lock().len(), 1, "the old entry was dropped, the new one kept");
    }
}
