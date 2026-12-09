//! Zitadel Actions v2 hooks (design: docs/superpowers/specs/2026-11-16-identity-and-ingame.md
//! section 4): `idp-intent` records the Discord profile at sign-in and shapes the new Zitadel
//! user; `token` puts the organiser groups in the token and binds the account's Discord id
//! (which the ladder's members-only check reads). The user-event hook is not built yet.
//!
//! Every hook: no proxy headers (`identity.hook_refuse_forwarded`, else 404), peer in
//! `identity.hook_peers` (else 404), body at most 256 KiB, signature over
//! the raw bytes first, a (t, v1) pair used once; any failure is 400 `{"error":"bad request"}`.
//! Hook bodies are never logged (the intent carries Discord's access token).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use serde_json::{json, Value};

use crate::accounts::{bind_discord, BindOutcome};
use crate::db::{begin_write, now_unix};
use crate::identity::{verify_hook, HOOK_MAX_SKEW_SECS};
use crate::routes::ApiError;
use crate::state::AppState;

const MAX_HOOK_BODY: usize = 256 * 1024;

/// Headers a reverse proxy adds: a hook request carrying one came through the public proxy.
const FORWARDED: [&str; 3] = ["forwarded", "x-forwarded-for", "x-real-ip"];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/hooks/zitadel/idp-intent", post(idp_intent))
        .route("/hooks/zitadel/token", post(token))
}

fn bad() -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad request")
}

/// Signatures seen in the last [`HOOK_MAX_SKEW_SECS`] (both ways), refused a second time.
#[derive(Default)]
pub struct HookReplayCache(Mutex<HashMap<(i64, String), i64>>);

/// The checks every hook makes before reading its body. `key` picks the hook's key.
fn admit(
    state: &AppState,
    peer: SocketAddr,
    headers: &HeaderMap,
    body: &[u8],
    key: impl Fn(&crate::config::HookKeys) -> &str,
) -> Result<(), ApiError> {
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
    let mut seen = state.hook_seen.0.lock().unwrap_or_else(|e| e.into_inner());
    seen.retain(|_, at| now - *at <= 2 * HOOK_MAX_SKEW_SECS);
    if seen.insert((t, v1), now).is_some() {
        return Err(bad());
    }
    Ok(())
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

/// `POST /hooks/zitadel/idp-intent`.
async fn idp_intent(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    admit(&state, peer, &headers, &body, |k| &k.idp_intent)?;
    let cfg = state.cfg.identity.as_ref().ok_or_else(bad)?;
    let doc: Value = serde_json::from_slice(&body).map_err(|_| bad())?;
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

/// `POST /hooks/zitadel/token`: groups from this project's grants; binds the Discord id.
async fn token(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    admit(&state, peer, &headers, &body, |k| &k.token)?;
    let cfg = state.cfg.identity.as_ref().ok_or_else(bad)?;
    let doc: Value = serde_json::from_slice(&body).map_err(|_| bad())?;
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
