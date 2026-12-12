//! One card's page: its canonical address ([`view_path`], [`parse_key`]), the page itself
//! (`GET /cards/view/...`, `routes::view::card`) and its facts as JSON
//! (`GET /cards/api/view/{kind}/{account}/{season}[/{card_ref}]`). A card is one key of the
//! collection: its kind, the player it is about (`card_account`), the season and `card_ref`. The
//! answer is the same for everyone but two things: copies owned (`owned`, a holder's own count)
//! and a moment's source and clip, hidden from outsiders when either player of its set turned
//! public recaps off ([`crate::clips::visible`]). Every route answers 404 without `[ladder]`.
//!
//! A card's page exists when its card does: a player's card that season, a move or whiff key
//! someone holds, a moment a pack gave out or someone holds (under its own account and season
//! only). Only moment cards have a clip. Routes and fields: `docs/api.md` section 9; the page:
//! `docs/ladder.md` "Card pages and clips".

use axum::extract::{Path, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use sqlx::SqliteConnection;

use crate::identity::WebUser;
use crate::packs::CardKind;
use crate::routes::ApiError;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/cards/api/view/{kind}/{account}/{season}", get(view_route))
        .route("/cards/api/view/{kind}/{account}/{season}/{*card_ref}", get(view_route))
        .route("/cards/view/{kind}/{account}/{season}", get(page_route))
        .route("/cards/view/{kind}/{account}/{season}/{*card_ref}", get(page_route))
}

/// `GET /cards/view/{kind}/{account}/{season}[/{card_ref}]`: the card page
/// ([`crate::routes::view::card`]), with the art pack's manifest when there is one. 404 for an
/// address that is not a card key's canonical spelling ([`parse_key`]); whether the card exists
/// is the page's API fetch's to find out. 404 without `[ladder]`.
async fn page_route(
    State(state): State<AppState>,
    key: Result<Path<Key>, axum::extract::rejection::PathRejection>,
) -> Response {
    let ok = state.cfg.ladder.is_some()
        && key.is_ok_and(|Path(k)| {
            plain_id(&k.account) && plain_id(&k.season) && parse_key(&k.kind, &k.card_ref).is_some()
        });
    if !ok {
        return no_card().into_response();
    }
    crate::art::with_art(&state, crate::routes::view::card()).await
}

/// `s` with every byte but the unreserved ones (RFC 3986) percent-encoded.
fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The card page's address: `/cards/view/player/3/2`, `/cards/view/move/3/2/fox/shine/fx`,
/// `/cards/view/whiff/3/2/fox/laser`, `/cards/view/moment/3/2/17`. Each segment of `card_ref`
/// is percent-encoded.
pub fn view_path(kind: CardKind, account: i64, season: i64, card_ref: &str) -> String {
    let mut out = format!("/cards/view/{}/{account}/{season}", kind.as_str());
    if !card_ref.is_empty() {
        for seg in card_ref.split('/') {
            out.push('/');
            out.push_str(&encode_segment(seg));
        }
    }
    out
}

/// Whether `s` is an id in plain decimal: no sign, no leading zero, at most 18 digits.
fn plain_id(s: &str) -> bool {
    (1..=18).contains(&s.len()) && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
}

/// The card key an address names, in its one canonical spelling, else `None`. A player card has
/// no ref. A move or whiff card's is `<character>/<move>` or `<character>/<move>/<variant>`:
/// a fighter (or `any`), a catalog move, the variant `bare` or `fx` (the full card names none).
/// A moment's is its id in plain decimal.
pub fn parse_key(kind: &str, card_ref: &str) -> Option<(CardKind, String)> {
    let kind = CardKind::parse(kind)?;
    let ok = match kind {
        CardKind::Player => card_ref.is_empty(),
        CardKind::Move | CardKind::Whiff => crate::packs::split_ref(card_ref).is_some_and(|(c, m, v)| {
            (c == "any" || crate::movecards::is_character(c))
                && crate::movecards::is_move(m)
                // The full card's ref names no variant: `fox/shine`, never `fox/shine/full`.
                && (v != "full" || card_ref.split('/').count() == 2)
        }),
        CardKind::Moment => plain_id(card_ref),
    };
    ok.then(|| (kind, card_ref.to_owned()))
}

fn no_card() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such card")
}

/// `{ "state", "url" }` of a moment's clip as `viewer` sees it: `ready` with its address, `queued`
/// while it waits or renders, else `none` (also with no job, and for anyone it is hidden from).
/// A ready clip of an older (game, side, frame) than the moment's own is `queued`: the sweep
/// re-queues it, and until then it is never shown as this moment ([`crate::clips`] 404s it too).
async fn clip_json(conn: &mut SqliteConnection, moment: i64, visible: bool) -> Result<Value, sqlx::Error> {
    let none = json!({"state": "none", "url": null});
    if !visible {
        return Ok(none);
    }
    let state: Option<String> = sqlx::query_scalar(
        "SELECT CASE WHEN j.state = 'ready' AND j.file IS NULL THEN 'none'
                     WHEN j.state = 'ready' AND NOT (j.game_id = m.game_id AND j.side = m.side
                          AND j.event_frame = m.frame) THEN 'queued'
                     ELSE j.state END
         FROM clip_jobs j JOIN card_moments m ON m.id = j.ref_id WHERE j.job_kind = 'card' AND j.ref_id = ?",
    )
    .bind(moment)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(match state.as_deref() {
        Some("ready") => json!({"state": "ready", "url": format!("/cards/clip/{moment}.mp4")}),
        Some("queued" | "rendering") => json!({"state": "queued", "url": null}),
        _ => none,
    })
}

/// Where moment `moment` of `account` happened: its set, game number, stage, frame, the
/// opponent and the set's public recap ([`crate::ladder::routes::public_recap_link`]).
async fn source_json(
    conn: &mut SqliteConnection,
    moment: i64,
    account: i64,
    viewer: Option<i64>,
) -> Result<Value, sqlx::Error> {
    let row: Option<(i64, Option<i64>, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT g.set_id, g.game_no, g.stage, m.frame, s.a, s.b FROM card_moments m
             JOIN ladder_games g ON g.id = m.game_id JOIN ladder_sets s ON s.id = g.set_id
         WHERE m.id = ?",
    )
    .bind(moment)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((set, game_no, stage, frame, a, b)) = row else { return Ok(Value::Null) };
    let opp = if a == account { b } else { a };
    Ok(json!({
        "set": set,
        "game_no": game_no,
        "stage": stage,
        "frame": frame,
        "opponent": {"account": opp, "name": crate::ladder::display_name(conn, opp).await?},
        "recap": crate::ladder::routes::public_recap_link(conn, set, viewer).await?,
    }))
}

/// The best rarity and any foil among held copies of the key, `None` when nobody holds it.
async fn held(
    conn: &mut SqliteConnection,
    kind: CardKind,
    account: i64,
    season: i64,
    card_ref: &str,
) -> Result<Option<(&'static str, bool)>, sqlx::Error> {
    let row: (Option<i64>, Option<bool>) = sqlx::query_as(
        "SELECT MAX(instr('common rare ultra secret', rarity)), MAX(foil) FROM card_collection
         WHERE card_kind = ? AND card_account = ? AND season_id = ? AND card_ref = ?",
    )
    .bind(kind.as_str())
    .bind(account)
    .bind(season)
    .bind(card_ref)
    .fetch_one(&mut *conn)
    .await?;
    let rarity = match row.0 {
        Some(1) => "common",
        Some(8) => "rare",
        Some(13) => "ultra",
        Some(19) => "secret",
        _ => return Ok(None),
    };
    Ok(Some((rarity, row.1.unwrap_or(false))))
}

/// `(no, name)` of season `id`; `None` for an unknown season.
async fn season_of(conn: &mut SqliteConnection, id: i64) -> Result<Option<(i64, String)>, sqlx::Error> {
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM ladder_seasons WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(name) = name else { return Ok(None) };
    let no: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_seasons WHERE id <= ?")
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(Some((no, name)))
}

/// `(kind, account, season[, card_ref])` of the route, as strings so a malformed one is a 404.
#[derive(serde::Deserialize)]
struct Key {
    kind: String,
    account: String,
    season: String,
    #[serde(default)]
    card_ref: String,
}

/// `GET /cards/api/view/{kind}/{account}/{season}[/{card_ref}]`: one card's facts (module docs).
/// 404 for any address but the card's canonical one, for a card that does not exist (a player
/// without a rating that season, a move or whiff card nobody holds, a moment of another key or
/// that no pack gave out and nobody holds) and for an anonymised player. `Vary: Cookie`, and
/// `Cache-Control: no-store` when signed in (or `no-cache` for a signed-out moment answer).
async fn view_route(
    State(state): State<AppState>,
    key: Result<Path<Key>, axum::extract::rejection::PathRejection>,
    user: Result<WebUser, ApiError>,
) -> Response {
    let viewer = user.ok().map(|u| u.account_id);
    let moment = key.as_ref().is_ok_and(|Path(k)| k.kind == "moment");
    let body = match key {
        Ok(Path(key)) => view(&state, key, viewer).await,
        Err(_) => Err(no_card()),
    };
    let mut res = match body {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    };
    let private = viewer.is_some() || !res.status().is_success();
    let h = res.headers_mut();
    h.insert(header::VARY, HeaderValue::from_static("Cookie"));
    if private {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    } else if moment {
        // A moment's source and clip follow the players' recap setting: revalidate every time,
        // so a late opt-out is never answered from a cache.
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    res
}

async fn view(state: &AppState, key: Key, viewer: Option<i64>) -> Result<Value, ApiError> {
    let cfg = state.cfg.ladder.as_ref().ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such route"))?;
    if !plain_id(&key.account) || !plain_id(&key.season) {
        return Err(no_card());
    }
    let (account, season): (i64, i64) =
        (key.account.parse().map_err(|_| no_card())?, key.season.parse().map_err(|_| no_card())?);
    let (kind, card_ref) = parse_key(&key.kind, &key.card_ref).ok_or_else(no_card)?;
    let mut conn = state.db.acquire().await?;
    if crate::anonymise::is_anonymised(&mut conn, account).await? {
        return Err(no_card());
    }

    let (mut fighter, mut mv, mut title) = (Value::Null, Value::Null, Value::Null);
    let (mut player, mut source) = (Value::Null, Value::Null);
    let mut clip = json!({"state": "none", "url": null});
    let (rarity, foil): (Value, bool) = match kind {
        CardKind::Player => {
            let card = crate::cards::card(&state.db, &mut conn, cfg, account, season).await?.ok_or_else(no_card)?;
            player = json!({"rank": card.rank, "rating": card.rating});
            (json!(card.rarity()), card.foil)
        }
        CardKind::Move | CardKind::Whiff => {
            let (rarity, foil) = held(&mut conn, kind, account, season, &card_ref).await?.ok_or_else(no_card)?;
            let (c, m, _) = crate::packs::split_ref(&card_ref).ok_or_else(no_card)?;
            fighter = if c == "any" { Value::Null } else { json!(c) };
            mv = json!(m);
            title = json!(crate::movecards::card_title(c, m, kind == CardKind::Whiff));
            (json!(rarity), foil)
        }
        CardKind::Moment => {
            let id: i64 = card_ref.parse().map_err(|_| no_card())?;
            let (owner, of_season, character, moved, _) =
                crate::moments::card(&mut conn, id).await?.ok_or_else(no_card)?;
            if owner != account || of_season != season {
                return Err(no_card());
            }
            // A card once a pack gave it out or someone holds it (as `clips` queues them).
            let given: Option<i64> = sqlx::query_scalar("SELECT granted FROM card_moments WHERE id = ?")
                .bind(id)
                .fetch_optional(&mut *conn)
                .await?;
            let copies = held(&mut conn, kind, account, season, &card_ref).await?;
            if given != Some(1) && copies.is_none() {
                return Err(no_card());
            }
            fighter = json!(character);
            mv = json!(moved);
            let visible = crate::clips::visible(&mut conn, id, viewer).await?.unwrap_or(false);
            if visible {
                source = source_json(&mut conn, id, account, viewer).await?;
            }
            clip = clip_json(&mut conn, id, visible).await?;
            (json!("secret"), copies.is_some_and(|c| c.1))
        }
    };
    let (season_no, season_name) = season_of(&mut conn, season).await?.ok_or_else(no_card)?;
    let owned: Option<i64> = match viewer {
        Some(v) => {
            sqlx::query_scalar(
                "SELECT count FROM card_collection
                 WHERE account_id = ? AND card_kind = ? AND card_account = ? AND season_id = ? AND card_ref = ?",
            )
            .bind(v)
            .bind(kind.as_str())
            .bind(account)
            .bind(season)
            .bind(&card_ref)
            .fetch_optional(&mut *conn)
            .await?
        }
        None => None,
    };
    let fields = crate::routes::packs::card_fields(kind, account, season, &card_ref);
    Ok(json!({
        "kind": kind,
        "account": account,
        "season": season,
        "ref": card_ref,
        "view": view_path(kind, account, season, &card_ref),
        "name": crate::ladder::display_name(&mut conn, account).await?,
        "face": fields["face"],
        "fighter": fighter,
        "move": mv,
        "title": title,
        "rarity": rarity,
        "foil": foil,
        "season_no": season_no,
        "season_name": season_name,
        "owned": owned,
        "player": player,
        "source": source,
        "clip": clip,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_are_percent_encoded() {
        assert_eq!(encode_segment("neutral_b"), "neutral_b");
        assert_eq!(encode_segment("a/b c"), "a%2Fb%20c");
        assert_eq!(encode_segment("é"), "%C3%A9");
    }

    #[test]
    fn plain_ids_only() {
        assert!(plain_id("17") && plain_id("1") && plain_id(&"9".repeat(18)));
        for bad in ["", "0", "017", "+1", "-1", "1x", " 1", &"9".repeat(19)] {
            assert!(!plain_id(bad), "{bad}");
        }
    }
}
