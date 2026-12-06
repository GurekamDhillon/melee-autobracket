//! Card packs over HTTP (`crate::packs`): the signed-in player's unopened packs, opening one,
//! their collection, and the prompt a page shows when one of their packs belongs to it. Every
//! route answers 404 when `[ladder]` is not configured.

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqliteConnection;

use super::ApiError;
use crate::db::now_unix;
use crate::identity::WebUser;
use crate::packs::{self, Kind, Pack};
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/packs", get(page))
        .route("/packs/open/{id}", get(page))
        .route("/ladder/api/packs", get(list))
        .route("/ladder/api/packs/prompt", get(prompt))
        .route("/ladder/api/packs/{id}/open", post(open))
        .route("/ladder/api/collection", get(collection))
}

fn off() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such route")
}

fn cfg(state: &AppState) -> Result<(), ApiError> {
    state.cfg.ladder.as_ref().map(|_| ()).ok_or_else(off)
}

/// The signed-in player's answer: never cached, varies by cookie.
fn private(body: impl IntoResponse) -> Response {
    let mut res = body.into_response();
    res.headers_mut().insert(header::VARY, HeaderValue::from_static("Cookie"));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// `GET /packs` and `GET /packs/open/{id}`: the pack page (`view::packs`), whose policy alone
/// lets the pack opener run.
async fn page(State(state): State<AppState>) -> Result<Response, ApiError> {
    cfg(&state)?;
    Ok(crate::art::with_art(&state, super::view::packs()).await)
}

/// The ISO week number of the week starting `monday` (unix seconds).
fn iso_week(monday: i64) -> i64 {
    // The week's Thursday decides its year.
    let thursday = monday.div_euclid(86_400) + 3;
    // Days since 1970-01-01 to the civil year (Howard Hinnant's algorithm).
    let z = thursday + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    // Day of the year of `thursday` (0-based): days since January 1st of `year`.
    let jan1 = days_from_civil(year, 1, 1);
    (thursday - jan1) / 7 + 1
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// What a pack page shows of a pack besides its cards: its kind, where it came from (the event,
/// the season, the week) and its card count.
async fn describe(conn: &mut SqliteConnection, p: &Pack) -> Result<Value, ApiError> {
    let (event, season, week) = match p.kind {
        Kind::Event => {
            let name: Option<String> = sqlx::query_scalar("SELECT name FROM events WHERE id = ?")
                .bind(p.source_id)
                .fetch_optional(&mut *conn)
                .await?;
            (json!({"id": p.source_id, "name": name}), Value::Null, Value::Null)
        }
        Kind::Season => (Value::Null, season_json(conn, p.source_id).await?, Value::Null),
        Kind::Collection => (Value::Null, Value::Null, json!({"start": p.source_id, "no": iso_week(p.source_id)})),
    };
    // The season the cards are of (an event or collection pack's first card's).
    let season = if season.is_null() {
        match p.cards.first() {
            Some(c) => season_json(conn, c.season).await?,
            None => Value::Null,
        }
    } else {
        season
    };
    Ok(json!({
        "id": p.id,
        "kind": p.kind,
        "granted_at": p.granted_at,
        "opened_at": p.opened_at,
        "count": p.cards.len(),
        "event": event,
        "season": season,
        "week": week,
    }))
}

async fn season_json(conn: &mut SqliteConnection, id: i64) -> Result<Value, ApiError> {
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM ladder_seasons WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    let no: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_seasons WHERE id <= ?")
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(json!({"id": id, "no": no, "name": name}))
}

/// `GET /ladder/api/packs`: the signed-in player's unopened packs, oldest first.
async fn list(State(state): State<AppState>, user: WebUser) -> Result<Response, ApiError> {
    cfg(&state)?;
    let mut conn = state.db.acquire().await?;
    let mut out = Vec::new();
    for p in packs::unopened(&mut conn, user.account_id).await? {
        out.push(describe(&mut conn, &p).await?);
    }
    Ok(private(Json(json!({"packs": out}))))
}

#[derive(Deserialize)]
struct PromptQuery {
    path: Option<String>,
}

/// How long after its grant a collection pack is offered on every page.
const COLLECTION_PROMPT_SECS: i64 = 7 * 86_400;

/// The unopened pack that belongs to the page at `path`, if any: on an event's page its event
/// pack; on the landing a season pack, else any event pack; on any page a collection pack in
/// the week after its grant. `None` for anything else.
pub fn relevant(packs: &[Pack], path: &str, now: i64) -> Option<i64> {
    let event_page: Option<i64> = path.strip_prefix("/events/").and_then(|r| r.trim_end_matches('/').parse().ok());
    let newest = |kind: Kind, f: &dyn Fn(&Pack) -> bool| {
        packs.iter().filter(|p| p.kind == kind && f(p)).max_by_key(|p| (p.granted_at, p.id)).map(|p| p.id)
    };
    if let Some(e) = event_page {
        if let Some(id) = newest(Kind::Event, &|p| p.source_id == e) {
            return Some(id);
        }
    }
    if path == "/" {
        if let Some(id) = newest(Kind::Season, &|_| true).or_else(|| newest(Kind::Event, &|_| true)) {
            return Some(id);
        }
    }
    newest(Kind::Collection, &|p| now < p.granted_at + COLLECTION_PROMPT_SECS)
}

/// `GET /ladder/api/packs/prompt?path=`: `{"id", "kind"}` of the unopened pack that belongs to
/// the page at `path` ([`relevant`]), else `{"id": null}` (also for a visitor signed out), and
/// `unopened`: how many unopened packs the player holds (the top bar's badge; 0 signed out).
async fn prompt(
    State(state): State<AppState>,
    Query(q): Query<PromptQuery>,
    user: Result<WebUser, ApiError>,
) -> Result<Response, ApiError> {
    cfg(&state)?;
    let Ok(user) = user else { return Ok(private(Json(json!({"id": null, "unopened": 0})))) };
    let mut conn = state.db.acquire().await?;
    let all = packs::unopened(&mut conn, user.account_id).await?;
    let id = relevant(&all, q.path.as_deref().unwrap_or("/"), now_unix());
    let kind = id.and_then(|id| all.iter().find(|p| p.id == id)).map(|p| p.kind);
    Ok(private(Json(json!({"id": id, "kind": kind, "unopened": all.len()}))))
}

/// `POST /ladder/api/packs/{id}/open`: opens the signed-in player's pack (idempotent: a second
/// call returns the same cards and changes nothing) and returns it with its cards: each face's
/// address, rarity, foil, account, season and the player's name. 404 for anyone else's pack.
async fn open(State(state): State<AppState>, Path(id): Path<i64>, user: WebUser) -> Result<Response, ApiError> {
    cfg(&state)?;
    let pack = packs::open(&state, user.account_id, id, now_unix())
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such pack"))?;
    let mut conn = state.db.acquire().await?;
    let mut body = describe(&mut conn, &pack).await?;
    let mut cards = Vec::new();
    for c in &pack.cards {
        cards.push(json!({
            "face": format!("/cards/{}/{}.png", c.account, c.season),
            "rarity": c.rarity,
            "foil": c.foil,
            "account": c.account,
            "season": c.season,
            "name": crate::ladder::display_name(&mut conn, c.account).await?,
        }));
    }
    body["cards"] = Value::Array(cards);
    Ok(private(Json(body)))
}

/// `GET /ladder/api/collection`: the signed-in player's cards, newest first, each with its face
/// address, the player's name, the season's number, the count, rarity and foil.
async fn collection(State(state): State<AppState>, user: WebUser) -> Result<Response, ApiError> {
    cfg(&state)?;
    let mut conn = state.db.acquire().await?;
    let owned = packs::collection(&mut conn, user.account_id).await?;
    let unopened = packs::unopened(&mut conn, user.account_id).await?.len();
    let mut cards = Vec::new();
    for o in owned {
        let no: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_seasons WHERE id <= ?")
            .bind(o.season)
            .fetch_one(&mut *conn)
            .await?;
        cards.push(json!({
            "account": o.account,
            "season": o.season,
            "season_no": no,
            "name": crate::ladder::display_name(&mut conn, o.account).await?,
            "face": format!("/cards/{}/{}.png", o.account, o.season),
            "count": o.count,
            "rarity": o.rarity,
            "foil": o.foil,
        }));
    }
    Ok(private(Json(json!({"cards": cards, "unopened": unopened}))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: i64, kind: Kind, source_id: i64, granted_at: i64) -> Pack {
        Pack { id, kind, source_id, granted_at, opened_at: None, cards: Vec::new() }
    }

    #[test]
    fn iso_weeks() {
        // 2026-12-07 is a Monday of week 50; 2026-12-28 of week 53; 2027-01-04 of week 1.
        assert_eq!(iso_week(1_796_601_600), 50);
        assert_eq!(iso_week(1_798_416_000), 53);
        assert_eq!(iso_week(1_799_020_800), 1);
    }

    #[test]
    fn the_prompt_offers_the_pack_that_belongs_to_the_page() {
        let now = 1_000_000;
        let all = [p(1, Kind::Event, 3, now - 10), p(2, Kind::Season, 1, now - 5), p(3, Kind::Collection, 0, now - 100)];
        assert_eq!(relevant(&all, "/events/3", now), Some(1));
        assert_eq!(relevant(&all, "/events/4", now), Some(3), "another event: the week's pack");
        assert_eq!(relevant(&all, "/", now), Some(2), "the landing: the season pack first");
        assert_eq!(relevant(&all[..1], "/", now), Some(1));
        assert_eq!(relevant(&all, "/ladder", now), Some(3));
        assert_eq!(relevant(&all, "/ladder", now + 8 * 86_400), None, "a week after the grant: not offered");
        assert_eq!(relevant(&all[..2], "/players", now), None);
        assert_eq!(relevant(&[], "/", now), None);
    }
}
