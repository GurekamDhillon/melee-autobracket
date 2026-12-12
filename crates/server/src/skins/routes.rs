//! The public skins APIs: the render map for one game (overview section 2) and the approved list
//! (section 4), and the `skin` object pages carry (section 6). Both APIs are read-only, hold no
//! account data (skin facts and port numbers only) and are cacheable.

use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use super::rules::{self, PortShown, Shown};
use super::SkinRow;
use crate::routes::ApiError;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/ladder/api/skins/map", get(map))
        .route("/ladder/api/skins/approved", get(approved))
}

fn cached(max_age: u32, body: Value) -> Response {
    ([(header::CACHE_CONTROL, format!("public, max-age={max_age}"))], Json(body)).into_response()
}

/// The render map document (overview section 2) for `ports`: a retail port is absent.
pub fn map_json(ports: &[PortShown]) -> Value {
    let entries: Vec<Value> = ports
        .iter()
        .filter_map(|p| p.shown.skin().map(|s| s.map_entry(p.port, p.character, p.colour, p.shown.why())))
        .collect();
    json!({ "v": 1, "ports": entries })
}

/// The `skin` object a page or overlay carries for a port: `{sha256, title, author, page_url,
/// art: {css, stock}}`, `null` for retail. `art` is the box's portrait once one is ready and
/// `[skins] portraits_public` is on; otherwise Nucleus's own preview (`csp_url`) for the portrait
/// slot, and nothing for the stock icon.
pub fn skin_json(s: &Shown, portraits_public: bool) -> Value {
    let Some(r) = s.skin() else { return Value::Null };
    let (css, stock) = if r.portrait_ready && portraits_public {
        (Some(format!("/art/skin/{}/css.png", r.skin_key)), Some(format!("/art/skin/{}/stock.png", r.skin_key)))
    } else {
        (r.csp_url.clone(), None)
    };
    json!({
        "sha256": r.sha256,
        "title": r.title,
        "author": r.author,
        "page_url": r.page_url,
        "art": { "css": css, "stock": stock },
    })
}

#[derive(Deserialize)]
struct MapQuery {
    set: Option<i64>,
    game: Option<i64>,
    game_id: Option<i64>,
}

/// `GET /ladder/api/skins/map?set=S&game=N` or `?game_id=G`: which skin each port of a game shows
/// (only approved skins; a player's own only with their "Show my skin publicly" On and, once the game
/// is ingested, a report proven to be their port's). Public, cached for 30 s. Before the game is
/// ingested the reports as sent are used; a port nobody reported is not listed.
async fn map(State(state): State<AppState>, Query(q): Query<MapQuery>) -> Result<Response, ApiError> {
    if state.cfg.ladder.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such route"));
    }
    let bad = || ApiError::coded(StatusCode::BAD_REQUEST, "bad_query", "give game_id, or set and game");
    let mut conn = state.db.acquire().await?;
    let ports = match (q.game_id, q.set, q.game) {
        (Some(g), None, None) => rules::for_game_id(&mut conn, g)
            .await?
            .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such game"))?,
        (None, Some(set), Some(game)) => {
            let exists: Option<i64> =
                sqlx::query_scalar("SELECT 1 FROM ladder_sets WHERE id = ? AND state <> 'pending'")
                    .bind(set)
                    .fetch_optional(&mut *conn)
                    .await?;
            if exists.is_none() {
                return Err(ApiError::new(StatusCode::NOT_FOUND, "no such set"));
            }
            // An ingested game wins over live reports: found by its linked report, else by its number.
            let stored: Option<i64> = sqlx::query_scalar(
                "SELECT game_id FROM skin_reports WHERE set_id = ? AND game_no = ? AND game_id IS NOT NULL LIMIT 1",
            )
            .bind(set)
            .bind(game)
            .fetch_optional(&mut *conn)
            .await?
            .or(sqlx::query_scalar("SELECT id FROM ladder_games WHERE set_id = ? AND game_no = ? LIMIT 1")
                .bind(set)
                .bind(game)
                .fetch_optional(&mut *conn)
                .await?);
            match stored {
                Some(g) => rules::for_game_id(&mut conn, g).await?.unwrap_or_default(),
                None => rules::for_live(&mut conn, set, game).await?,
            }
        }
        _ => return Err(bad()),
    };
    Ok(cached(30, map_json(&ports)))
}

/// The approved skins as overview section 4 lists them, with `list_version`.
pub async fn approved_json(conn: &mut sqlx::SqliteConnection) -> Result<Value, sqlx::Error> {
    let rows: Vec<SkinRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM skins s WHERE s.state = 'approved' ORDER BY s.id",
        super::cols("s")
    )))
    .fetch_all(&mut *conn)
    .await?;
    let skins: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "nucleus_mod": r.nucleus_mod,
                "nucleus_file": r.nucleus_file,
                "sha256": r.sha256,
                "partner_file": r.partner_file,
                "partner_sha256": r.partner_sha256,
                "character": r.character,
                "colour": r.colour,
                "title": r.title,
                "author": r.author,
                "page_url": r.page_url,
                "seed": r.seed != 0,
            })
        })
        .collect();
    Ok(json!({ "v": 1, "list_version": super::list_version(conn).await?, "skins": skins }))
}

/// `GET /ladder/api/skins/approved`: public, cached for 300 s.
async fn approved(State(state): State<AppState>) -> Result<Response, ApiError> {
    if state.cfg.ladder.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such route"));
    }
    let mut conn = state.db.acquire().await?;
    Ok(cached(300, approved_json(&mut conn).await?))
}
