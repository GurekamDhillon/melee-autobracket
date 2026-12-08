//! Addresses people guess (`/login`, `/brackets`, `/me`, ...): each answers a redirect to the
//! page that has the thing. Later phases edit [`GUESSES`] when a target moves.

use axum::extract::{RawQuery, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;

use super::links::pct_encode;
use super::not_found::not_found_page;
use super::ApiError;
use crate::identity::{is_not_signed_in, WebUser};
use crate::state::AppState;

/// `(from, to, status)`. 302 while the target may move in a later phase; 301 only when final.
pub(crate) const GUESSES: &[(&str, &str, StatusCode)] = &[
    ("/events", "/schedule", StatusCode::FOUND),
    ("/brackets", "/schedule", StatusCode::FOUND),
    ("/bracket", "/schedule", StatusCode::FOUND),
    ("/results", "/schedule", StatusCode::FOUND),
    ("/live", "/stream", StatusCode::FOUND),
    ("/cards", "/players", StatusCode::FOUND),
    ("/binder", "/players", StatusCode::FOUND),
    ("/collection", "/players", StatusCode::FOUND),
    ("/account/packs", "/packs", StatusCode::FOUND),
    ("/settings", "/account/", StatusCode::MOVED_PERMANENTLY),
    ("/login", "/oauth2/sign_in", StatusCode::FOUND),
    ("/signin", "/oauth2/sign_in", StatusCode::FOUND),
];

pub fn router() -> Router<AppState> {
    let mut r = Router::new().route("/me", get(me)).route("/profile", get(me));
    for &(from, to, status) in GUESSES {
        r = r.route(
            from,
            get(move |RawQuery(q): RawQuery| async move {
                let target = match q {
                    Some(q) if !q.is_empty() => format!("{to}?{q}"),
                    _ => to.to_owned(),
                };
                redirect(status, &target, false)
            }),
        );
    }
    r
}

fn redirect(status: StatusCode, to: &str, no_store: bool) -> Response {
    let Ok(location) = HeaderValue::from_str(to) else {
        return not_found_page();
    };
    let mut res = (status, [(header::LOCATION, location)]).into_response();
    if no_store {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

/// `GET /me` and `/profile`: to the signed-in account's own page. The ladder profile when
/// the account has linked a Slippi code, else its player page, else the account page; signed
/// out, to sign-in and back here; a disabled or deleted account gets its own refusal. Always 302, never cached; 404 without `[identity]`.
async fn me(State(state): State<AppState>, user: Result<WebUser, ApiError>) -> Response {
    if state.cfg.identity.is_none() {
        return not_found_page();
    }
    let user = match user {
        Ok(user) => user,
        // Only a missing session goes to sign-in; a deleted or disabled account would loop
        // back here, and a failure of ours is not "signed out".
        Err(e) if is_not_signed_in(&e) => return redirect(StatusCode::FOUND, "/oauth2/sign_in?rd=%2Fme", true),
        Err(e) => return e.into_response(),
    };
    match target_of(&state, user.account_id).await {
        Ok(to) => redirect(StatusCode::FOUND, &to, true),
        Err(e) => e.into_response(),
    }
}

async fn target_of(state: &AppState, account_id: i64) -> Result<String, ApiError> {
    let mut conn = state.db.acquire().await?;
    let linked: Option<i64> = sqlx::query_scalar("SELECT account_id FROM ladder_links WHERE account_id = ?")
        .bind(account_id)
        .fetch_optional(&mut *conn)
        .await?;
    if linked.is_some() {
        return Ok(format!("/ladder/players/{account_id}"));
    }
    let tag: Option<String> = sqlx::query_scalar("SELECT tag FROM players WHERE account_id = ?")
        .bind(account_id)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(match tag {
        Some(tag) => format!("/players/{}", pct_encode(&tag)),
        None => "/account/".to_owned(),
    })
}
