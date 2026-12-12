//! A ladder player's own game client pushing its live game into the relay (docs/ladder.md,
//! "Watching a ladder set live").
//!
//! Stock Slippi players reach the relay through the ladder viewer ([`super::relay`]), which tails
//! their broadcasts. Our game client does not broadcast: during a ladder game it streams the game's
//! `.slp` event bytes here itself, as the same messages a bracket host's engine streams
//! (docs/design/live-relay.md: `connect_request` / `connect_reply`, `start_game`, `game_event`,
//! `end_game`, `keepalive`, cursors per game from 0), and they go into the same
//! [`crate::live::LiveSet`] under event [`super::relay::LADDER_EVENT`]: a viewer of
//! `/v1/live/0/{set}` cannot tell the source.
//!
//! `GET /ladder/api/sets/{set}/games/{n}/live`, a WebSocket. Checked before the upgrade:
//! - `Authorization: Bearer` (the game's sign-in token, as every ladder API call; a browser's
//!   session cookie is not enough: 401 `bearer_required`);
//! - the account plays the set (404 `no such set` otherwise, one answer for an unknown set and
//!   for someone else's), the set is a ladder set (409 `bracket_set`) and in play (409
//!   `not_active`), and `1 <= n <= max_uploads(best_of)` (400 `bad_game`);
//! - at most [`PUSH_CONNECTS_PER_MINUTE`] connection attempts per set (429);
//! - **first source wins**: one feeder per set at a time. While the viewer follows a broadcast of
//!   the set, or the other player's client pushes, the push is refused (409 `fed_elsewhere`); a
//!   game number another source already fed is refused too (409 `fed_elsewhere`), so no game is
//!   fed twice. The same account's newer connection replaces its older one (a reconnect), and
//!   the viewer's next game is not followed while a push holds the set.
//!
//! After the upgrade: messages over [`crate::live::MAX_MESSAGE_BYTES`] end the connection, as
//! do a game over [`crate::live::MAX_GAME_EVENT_BYTES`] or [`crate::live::MAX_GAME_MESSAGES`];
//! more than [`PUSH_MESSAGES_PER_SEC`] messages a second are slowed (not read until the budget
//! refills); 30 s with nothing ends it; the set leaving play ends it.
//!
//! Display only, like the rest of the relay: nothing here is read by ingest or ratings.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::json;

use super::relay::LADDER_EVENT;
use crate::db::now_unix;
use crate::identity::LadderUser;
use crate::live::{Ingest, LiveSet, Source, MAX_MESSAGE_BYTES};
use crate::routes::ApiError;
use crate::state::AppState;

/// Push connection attempts per set per minute (a client reconnects with backoff from 500 ms).
pub const PUSH_CONNECTS_PER_MINUTE: usize = 30;
/// Messages a second one push connection may send before it is slowed (a game is 60 a second;
/// a resend after a reconnect catches up at this rate).
pub const PUSH_MESSAGES_PER_SEC: f64 = 2000.0;
/// A connection with nothing for this long is closed (keepalives come every 2 s).
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a connection checks that its set is still in play.
const SET_CHECK: Duration = Duration::from_secs(5);

/// Lets the set go when the connection ends, or when the upgrade never completes.
struct Hold {
    state: AppState,
    set: i64,
    conn: u64,
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.state.ladder.relay.release_push(self.set, self.conn);
    }
}

/// `GET /ladder/api/sets/{set}/games/{n}/live`: see the module doc.
pub async fn push(State(state): State<AppState>, req: Request) -> Result<Response, ApiError> {
    if state.cfg.ladder.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such route"));
    }
    if !state.cfg.live_relay {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "live relay is off on this server"));
    }
    let (mut parts, _body) = req.into_parts();
    let Path((set, n)) = Path::<(i64, i64)>::from_request_parts(&mut parts, &state)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.to_string()))?;
    let bearer = parts
        .headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("Bearer "));
    if !bearer {
        return Err(ApiError::coded(StatusCode::UNAUTHORIZED, "bearer_required", "sign in from the game"));
    }
    let LadderUser(user) = LadderUser::from_request_parts(&mut parts, &state).await?;
    let account = user.account_id;
    let row: Option<(i64, i64, String, i64, Option<i64>)> =
        sqlx::query_as("SELECT a, b, state, best_of, event_id FROM ladder_sets WHERE id = ?")
            .bind(set)
            .fetch_optional(&state.db)
            .await?;
    let Some((_, _, st, best_of, event)) = row.filter(|r| r.0 == account || r.1 == account) else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such set"));
    };
    if event.is_some() {
        return Err(ApiError::coded(StatusCode::CONFLICT, "bracket_set", "a bracket set is not pushed here"));
    }
    if st != "active" {
        return Err(ApiError::coded(StatusCode::CONFLICT, "not_active", "the set is not in play"));
    }
    if n < 1 || n > super::upload::max_uploads(best_of) {
        return Err(ApiError::coded(StatusCode::BAD_REQUEST, "bad_game", "no such game in this set"));
    }
    let ws = WebSocketUpgrade::from_request_parts(&mut parts, &state)
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.body_text()))?;
    if !state.ladder.relay.attempt(set) {
        return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "too many connections; try again later"));
    }
    let fed_elsewhere = || ApiError::coded(StatusCode::CONFLICT, "fed_elsewhere", "this set's game is already live");
    let Some(conn) = state.ladder.relay.claim_push(set, account) else {
        tracing::info!(set, game = n, account, "ladder push: refused, another source feeds the set");
        return Err(fed_elsewhere());
    };
    let hold = Hold { state: state.clone(), set, conn };
    let live = state.live.set(LADDER_EVENT, set);
    let generation = match live.claim(n, Source::Push(account), now_unix()) {
        Ok(g) => g,
        Err(busy) => {
            tracing::info!(set, game = n, account, ?busy, "ladder push: refused, the game is fed by another source");
            return Err(fed_elsewhere());
        }
    };
    tracing::info!(set, game = n, account, generation, "ladder push: connected");
    Ok(ws
        .max_message_size(MAX_MESSAGE_BYTES)
        .max_frame_size(MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            let why = run(socket, &hold.state, live, generation, set).await;
            tracing::info!(set, game = n, account, generation, why, "ladder push: ended");
            drop(hold);
        }))
}

/// The connection after the upgrade: every text message into the set's stream. Returns why it
/// ended.
async fn run(mut socket: WebSocket, state: &AppState, live: Arc<LiveSet>, generation: u64, set: i64) -> &'static str {
    let mut budget = PUSH_MESSAGES_PER_SEC;
    let mut refilled = tokio::time::Instant::now();
    let mut checked = tokio::time::Instant::now();
    loop {
        if checked.elapsed() >= SET_CHECK {
            checked = tokio::time::Instant::now();
            // The tick forgets a set's stream once the set is no longer active.
            if !state.live.get(LADDER_EVENT, set).is_some_and(|l| Arc::ptr_eq(&l, &live)) {
                close(&mut socket, "the set is over").await;
                return "set over";
            }
        }
        let now = tokio::time::Instant::now();
        budget = (budget + now.duration_since(refilled).as_secs_f64() * PUSH_MESSAGES_PER_SEC).min(PUSH_MESSAGES_PER_SEC);
        refilled = now;
        if budget < 1.0 {
            tokio::time::sleep(Duration::from_secs_f64((1.0 - budget) / PUSH_MESSAGES_PER_SEC)).await;
            continue;
        }
        let msg = match tokio::time::timeout(IDLE_TIMEOUT, socket.recv()).await {
            Err(_) => return "idle",
            Ok(None) | Ok(Some(Err(_))) => return "closed",
            Ok(Some(Ok(m))) => m,
        };
        let text = match msg {
            Message::Text(t) => t,
            Message::Close(_) => return "closed",
            Message::Binary(_) => {
                close(&mut socket, "binary message").await;
                return "binary message";
            }
            _ => continue,
        };
        budget -= 1.0;
        match live.ingest(generation, text.as_str()) {
            Ingest::Ok => {}
            Ingest::Reply(cursor) => {
                let reply = json!({ "type": "connect_reply", "cursor": cursor }).to_string();
                if socket.send(Message::Text(reply.into())).await.is_err() {
                    return "closed";
                }
            }
            Ingest::Close(why) => {
                close(&mut socket, why).await;
                return why;
            }
        }
    }
}

async fn close(socket: &mut WebSocket, why: &'static str) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code: 1008,
            reason: why.into(),
        })))
        .await;
}
