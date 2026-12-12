//! The owner's seed list: `autobracket admin skins seed FILE` sends a JSON array of rows (as the box's
//! `melee skins info M F` prints them, overview section 5) and every row is inserted or updated as
//! `approved`, `seed = 1`. Re-running with the same file changes nothing, and the approved list's
//! version goes up once per run that changed something.

use std::path::Path;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::Value;
use sqlx::SqlitePool;

use super::{bump_list_version, check_partner, norm_sha, skin_key, MAX_CHARACTER, MAX_COLOUR};
use crate::db::{begin_write, now_unix};
use crate::routes::ApiError;
use crate::state::AppState;

/// One seed row (overview section 5).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeedRow {
    pub nucleus_mod: i64,
    pub nucleus_file: i64,
    pub sha256: String,
    #[serde(default)]
    pub partner_file: Option<i64>,
    #[serde(default)]
    pub partner_sha256: Option<String>,
    pub character: i64,
    pub colour: i64,
    pub title: String,
    pub author: String,
    pub page_url: String,
    #[serde(default)]
    pub csp_url: Option<String>,
}

/// What a seed run changed.
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct SeedOutcome {
    pub inserted: u32,
    pub updated: u32,
    pub unchanged: u32,
}

/// Reads the seed file and applies it ([`apply`]).
pub async fn run(pool: &SqlitePool, file: &Path, by: i64) -> Result<SeedOutcome, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("reading {}: {e}", file.display()))?;
    let rows: Vec<SeedRow> = serde_json::from_str(&text).map_err(|e| format!("seed file: {e}"))?;
    apply(pool, &rows, by).await
}

fn http_url(u: &str) -> bool {
    (u.starts_with("https://") || u.starts_with("http://")) && u.len() <= 500 && !u.contains(char::is_whitespace)
}

struct Checked<'a> {
    row: &'a SeedRow,
    sha: String,
    partner: Option<String>,
    key: String,
}

fn check(rows: &[SeedRow]) -> Result<Vec<Checked<'_>>, String> {
    let mut checked = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let bad = |m: &str| format!("row {i}: {m}");
        let sha = norm_sha(&row.sha256).ok_or_else(|| bad("sha256 is 64 hex digits"))?;
        let partner = match row.partner_sha256.as_deref() {
            Some(p) => Some(norm_sha(p).ok_or_else(|| bad("partner_sha256 is 64 hex digits"))?),
            None => None,
        };
        check_partner(row.character, row.partner_file, partner.as_deref()).map_err(bad)?;
        if !(0..=MAX_CHARACTER).contains(&row.character) || !(0..=MAX_COLOUR).contains(&row.colour) {
            return Err(bad("character or colour out of range"));
        }
        if row.nucleus_mod <= 0 || row.nucleus_file <= 0 || row.partner_file.is_some_and(|f| f <= 0) {
            return Err(bad("nucleus ids are positive"));
        }
        if row.title.trim().is_empty() || row.title.chars().count() > 200 || row.author.chars().count() > 200 {
            return Err(bad("title is 1 to 200 characters"));
        }
        if !http_url(&row.page_url) || row.csp_url.as_deref().is_some_and(|u| !http_url(u)) {
            return Err(bad("page_url and csp_url are http(s) URLs"));
        }
        let key = skin_key(&sha, partner.as_deref());
        checked.push(Checked { row, sha, partner, key });
    }
    Ok(checked)
}

type Old = (i64, String, String, String, String, Option<String>, i64, i64, i64, i64, i64, Option<i64>);

/// Validates every row first (nothing is written if one is bad), then writes all in one transaction.
pub async fn apply(pool: &SqlitePool, rows: &[SeedRow], by: i64) -> Result<SeedOutcome, String> {
    let checked = check(rows)?;
    let now = now_unix();
    let mut tx = begin_write(pool).await.map_err(|e| e.to_string())?;
    let mut out = SeedOutcome::default();
    let mut approved_now: Vec<i64> = Vec::new();
    for c in &checked {
        let r = c.row;
        let old: Option<Old> = sqlx::query_as(
            "SELECT id, title, author, page_url, state, csp_url, nucleus_mod, nucleus_file, seed, character, colour, partner_file FROM skins WHERE skin_key = ?",
        )
        .bind(&c.key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| e.to_string())?;
        match old {
            None => {
                let id: i64 = sqlx::query_scalar(
                    "INSERT INTO skins (skin_key, sha256, partner_sha256, partner_file, nucleus_mod, nucleus_file,
                         character, colour, title, author, page_url, csp_url, state, seed, reviewed_by, reviewed_at,
                         created_at, updated_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'approved', 1, ?, ?, ?, ?) RETURNING id",
                )
                .bind(&c.key)
                .bind(&c.sha)
                .bind(&c.partner)
                .bind(r.partner_file)
                .bind(r.nucleus_mod)
                .bind(r.nucleus_file)
                .bind(r.character)
                .bind(r.colour)
                .bind(&r.title)
                .bind(&r.author)
                .bind(&r.page_url)
                .bind(&r.csp_url)
                .bind(by)
                .bind(now)
                .bind(now)
                .bind(now)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
                approved_now.push(id);
                out.inserted += 1;
            }
            Some((id, title, author, page_url, state, csp, m, f, seed, character, colour, partner_file)) => {
                let same = title == r.title
                    && author == r.author
                    && page_url == r.page_url
                    && csp == r.csp_url
                    && state == "approved"
                    && seed == 1
                    && m == r.nucleus_mod
                    && f == r.nucleus_file
                    && character == r.character
                    && colour == r.colour
                    && partner_file == r.partner_file;
                if same {
                    out.unchanged += 1;
                    continue;
                }
                sqlx::query(
                    "UPDATE skins SET title = ?, author = ?, page_url = ?, csp_url = ?, nucleus_mod = ?, nucleus_file = ?,
                         character = ?, colour = ?, partner_file = ?, state = 'approved', seed = 1, reviewed_by = ?, reviewed_at = ?, updated_at = ? WHERE id = ?",
                )
                .bind(&r.title)
                .bind(&r.author)
                .bind(&r.page_url)
                .bind(&r.csp_url)
                .bind(r.nucleus_mod)
                .bind(r.nucleus_file)
                .bind(r.character)
                .bind(r.colour)
                .bind(r.partner_file)
                .bind(by)
                .bind(now)
                .bind(now)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
                approved_now.push(id);
                out.updated += 1;
            }
        }
    }
    if out.inserted + out.updated > 0 {
        bump_list_version(&mut tx).await.map_err(|e| e.to_string())?;
    }
    for id in approved_now {
        super::portraits::queue(&mut tx, id, now).await.map_err(|e| e.to_string())?;
    }
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(out)
}

/// `POST /v1/admin/skins/seed` (organiser; `autobracket admin skins seed FILE`): the body is the seed
/// file's JSON array, the answer the [`SeedOutcome`]. Nothing is written when a row is bad (400).
pub async fn seed_route(State(state): State<AppState>, to: crate::auth::To) -> Result<Json<Value>, ApiError> {
    let bad = |m: String| ApiError::coded(StatusCode::BAD_REQUEST, "bad_seed", m);
    let rows: Vec<SeedRow> = serde_json::from_slice(&to.body).map_err(|e| bad(format!("seed file: {e}")))?;
    let out = apply(&state.db, &rows, 0).await.map_err(bad)?;
    let body = serde_json::to_value(&out).map_err(ApiError::internal)?;
    let mut conn = state.db.acquire().await?;
    crate::audit::record(&mut conn, &crate::audit::Actor::Key(to.key), "skins.seed", None, Some(body.clone())).await?;
    Ok(Json(body))
}
