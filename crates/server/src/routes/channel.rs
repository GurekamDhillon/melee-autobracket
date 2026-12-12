//! The channel overlays (docs/ladder.md, "Channel overlays"): OBS browser sources for the
//! channel stream, addressed by the one channel key from `[stream] channel_overlay_key_file`
//! (`/overlay/channel/{key}/evalbar|scorebug|swing|recap`), and the JSON they poll: which set
//! is on air (`onair.json`, [`crate::channel`]) and the last on-air set's recap (`recap.json`).
//! The live numbers come from the relay's stats (`/v1/live/{event}/{set}/stats`), as on the
//! stream page.
//!
//! Every route answers 404 without a configured key and for any other key. An answer carries
//! names, ratings, scores and ports, never a connect code, an account id or a recap link.

use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqliteConnection;

use super::overlay::{private_json, recap_overlay_json};
use super::view::overlay;
use super::ApiError;
use crate::channel::SetKey;
use crate::db::now_unix;
use crate::ladder::relay::LADDER_EVENT;
use crate::live_stats::DEMO_EVENT;
use crate::state::AppState;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/overlay/channel/{key}/evalbar", get(|s, k| page(s, k, "overlay-channel-evalbar")))
        .route("/overlay/channel/{key}/scorebug", get(|s, k| page(s, k, "overlay-channel-scorebug")))
        .route("/overlay/channel/{key}/swing", get(|s, k| page(s, k, "overlay-channel-swing")))
        .route("/overlay/channel/{key}/recap", get(|s, k| page(s, k, "overlay-channel-recap")))
        .route("/overlay/channel/{key}/onair.json", get(onair))
        .route("/overlay/channel/{key}/director.json", get(director))
        .route("/overlay/channel/{key}/onair", post(pin))
        .route("/overlay/channel/{key}/recap.json", get(recap_json))
        .route("/overlay/channel/{key}/highlights", get(|s, k| page(s, k, "overlay-channel-highlights")))
        .route("/overlay/channel/{key}/highlights.json", get(highlights_json))
        .route("/overlay/channel/{key}/media/{file}", get(highlight_media))
}

/// `GET /overlay/channel/{key}/highlights.json` → `{"clips": [...]}`: the Idle scene's loop
/// ([`crate::highlights::playlist`]), each clip's `media` relative to this address.
async fn highlights_json(State(state): State<AppState>, Path(key): Path<String>) -> Result<Response, ApiError> {
    check(&state, &key)?;
    let mut conn = state.db.acquire().await?;
    let clips = crate::highlights::playlist(&mut conn).await?;
    Ok(private_json(json!({ "clips": clips }), false))
}

/// `GET /overlay/channel/{key}/media/{share_id}.mp4`: a clip of the loop, while both players
/// allow On Twitch (`private, no-cache`, checked on every request).
async fn highlight_media(
    State(state): State<AppState>,
    Path((key, file)): Path<(String, String)>,
    method: axum::http::Method,
    headers: axum::http::HeaderMap,
) -> Response {
    use axum::response::IntoResponse;
    if let Err(e) = check(&state, &key) {
        return e.into_response();
    }
    if !file.ends_with(".mp4") {
        return crate::highlights::routes::finish(Err(not_found()));
    }
    let get = method == axum::http::Method::GET;
    let uses = [crate::highlights::Use::Twitch];
    crate::highlights::routes::finish(crate::highlights::routes::serve(&state, &file, &uses, None, get, &headers, false).await)
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "no such overlay")
}

/// 404 unless `key` is the channel key.
fn check(state: &AppState, key: &str) -> Result<(), ApiError> {
    if state.channel.key_ok(key) {
        Ok(())
    } else {
        Err(not_found())
    }
}

async fn page(State(state): State<AppState>, Path(key): Path<String>, name: &'static str) -> Result<Response, ApiError> {
    check(&state, &key)?;
    let mut res = crate::art::with_art(&state, overlay(name)).await;
    res.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    Ok(res)
}

/// Whether relay event `event` carries ladder sets (the ladder's own, or the demo's replays).
fn is_ladder(event: i64) -> bool {
    event == LADDER_EVENT || event == DEMO_EVENT
}

/// The automatic choice among the relay's sets `live`: the ladder set (event 0) that started
/// most recently (by its creation, then its id).
async fn auto(conn: &mut SqliteConnection, live: &[SetKey]) -> Result<Option<SetKey>, sqlx::Error> {
    let ids: Vec<i64> = live.iter().filter(|k| k.0 == LADDER_EVENT).map(|k| k.1).collect();
    if ids.is_empty() {
        return Ok(None);
    }
    let newest: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM ladder_sets WHERE id IN (SELECT value FROM json_each(?))
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(serde_json::to_string(&ids).unwrap_or_default())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(Some((LADDER_EVENT, newest.unwrap_or_else(|| ids.iter().copied().max().unwrap_or_default()))))
}

/// Who is on air now: `(set, pinned, last)` ([`crate::channel::Channel::resolve`]). Also read by
/// the organiser page's Live sets.
pub(crate) async fn resolve(state: &AppState, conn: &mut SqliteConnection) -> Result<(Option<SetKey>, bool, Option<SetKey>), ApiError> {
    let live: Vec<SetKey> = if state.cfg.live_relay {
        state.live.list(None).into_iter().map(|i| (i.event_id, i.set_id)).collect()
    } else {
        Vec::new()
    };
    let auto = auto(conn, &live).await?;
    let out = state.channel.resolve(&live, auto);
    state.channel.note(out.0.is_some(), now_unix());
    Ok(out)
}

/// The live game's two players from the relay stats, lower port first: `(port, char, costume)`.
fn live_players(stats: Option<&Value>) -> Option<[(i64, i64, i64); 2]> {
    let ps = stats?.get("players")?.as_array()?;
    let one = |p: &Value| Some((p.get("port")?.as_i64()?, p.get("char")?.as_i64()?, p.get("costume")?.as_i64().unwrap_or(0)));
    Some([one(ps.first()?)?, one(ps.get(1)?)?])
}

/// Whether ladder set `set`'s side a plays the live game's lower port: by the ports its stored
/// games record (this game's first), else by their characters when those differ; a by default.
async fn a_is_lower(
    conn: &mut SqliteConnection,
    set: i64,
    game_no: i64,
    live: &[(i64, i64, i64); 2],
) -> Result<bool, sqlx::Error> {
    // (port a, port b, char a, char b)
    let games: Vec<(Option<i64>, Option<i64>, i64, i64)> = sqlx::query_as(
        "SELECT port_a, port_b, char_a, char_b FROM ladder_games WHERE set_id = ?
         ORDER BY (game_no = ?) DESC, id DESC",
    )
    .bind(set)
    .bind(game_no)
    .fetch_all(&mut *conn)
    .await?;
    let (lo, hi) = (live[0], live[1]);
    for &(pa, pb, _, _) in &games {
        if let (Some(pa), Some(pb)) = (pa, pb) {
            if (pa, pb) == (lo.0, hi.0) {
                return Ok(true);
            }
            if (pa, pb) == (hi.0, lo.0) {
                return Ok(false);
            }
        }
    }
    for &(_, _, ca, cb) in &games {
        if ca != cb {
            if (ca, cb) == (lo.1, hi.1) {
                return Ok(true);
            }
            if (ca, cb) == (hi.1, lo.1) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// The on-air set as the overlays show it. `players` are lower port first once the live game's
/// ports are known (as the relay stats and their `win_now` have them), else side a first.
async fn set_json(state: &AppState, conn: &mut SqliteConnection, (event, set): SetKey) -> Result<Value, ApiError> {
    let info = state.live.list(Some(event)).into_iter().find(|i| i.set_id == set);
    let game_no = info.as_ref().map(|i| i.game_no);
    let stats = state.live_stats.full(event, set);
    let live = live_players(stats.as_ref());
    let port = |i: usize| live.map(|l| json!(l[i].0)).unwrap_or(Value::Null);
    let main = |i: usize| live.map(|l| json!([l[i].1, l[i].2])).unwrap_or(Value::Null);
    let mut out = json!({
        "event": event,
        "set": set,
        "game_no": game_no,
        "ended": info.as_ref().is_some_and(|i| i.ended),
        "replay": event == DEMO_EVENT,
        "state": Value::Null,
        "best_of": Value::Null,
        "season": Value::Null,
        "players": [
            {"name": Value::Null, "rating": Value::Null, "wins": Value::Null, "port": port(0), "main": main(0)},
            {"name": Value::Null, "rating": Value::Null, "wins": Value::Null, "port": port(1), "main": main(1)},
        ],
    });
    if !is_ladder(event) {
        return Ok(out);
    }
    // (season, a, b, state, best of, wins a, wins b, season name)
    type Row = (i64, i64, i64, String, i64, i64, i64, Option<String>);
    let row: Option<Row> = sqlx::query_as(
        "SELECT s.season_id, s.a, s.b, s.state, s.best_of, s.wins_a, s.wins_b,
                (SELECT name FROM ladder_seasons WHERE id = s.season_id)
         FROM ladder_sets s WHERE s.id = ?",
    )
    .bind(set)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((season, a, b, st, best_of, wins_a, wins_b, season_name)) = row else {
        return Ok(out);
    };
    let names = crate::recap::names(conn, &[a, b]).await?;
    let name = |id: i64| names.get(&id).cloned().unwrap_or_else(|| format!("player {id}"));
    let now = now_unix();
    let mut rating = [Value::Null, Value::Null];
    if let Some(cfg) = state.cfg.ladder.as_ref() {
        for (i, id) in [a, b].into_iter().enumerate() {
            rating[i] = json!(crate::ladder::rating::current(conn, cfg, id, season, now).await?.rating.rating);
        }
    }
    // A replay counts the games before the one being shown; a live set has its own score.
    let wins = if event == DEMO_EVENT {
        let won: Vec<(i64,)> = sqlx::query_as(
            "SELECT winner_side FROM ladder_games WHERE set_id = ? AND state = 'counted'
             AND game_no < ? AND winner_side IN (0, 1)",
        )
        .bind(set)
        .bind(game_no.unwrap_or(0))
        .fetch_all(&mut *conn)
        .await?;
        [won.iter().filter(|w| w.0 == 0).count() as i64, won.iter().filter(|w| w.0 == 1).count() as i64]
    } else {
        [wins_a, wins_b]
    };
    let lower_a = match &live {
        Some(l) => a_is_lower(conn, set, game_no.unwrap_or(0), l).await?,
        None => true,
    };
    let order = if lower_a { [0usize, 1] } else { [1, 0] };
    let ids = [a, b];
    for (slot, side) in order.into_iter().enumerate() {
        let p = &mut out["players"][slot];
        p["name"] = json!(name(ids[side]));
        p["rating"] = rating[side].clone();
        p["wins"] = json!(wins[side]);
    }
    out["state"] = json!(st);
    out["best_of"] = json!(best_of);
    out["season"] = json!(season_name);
    Ok(out)
}

/// The recap of ladder set `set` the public may see: its share id and version. `None` when it has
/// none yet or a player turned public recaps off.
async fn channel_recap(conn: &mut SqliteConnection, set: i64) -> Result<Option<(String, i64)>, ApiError> {
    let share = match crate::ladder::routes::public_share(conn, set, None).await {
        Ok((share, _)) => share,
        Err(e) if e.0 == StatusCode::NOT_FOUND => return Ok(None),
        Err(e) => return Err(e),
    };
    let version: i64 = sqlx::query_scalar("SELECT version FROM recaps WHERE share_id = ?")
        .bind(&share)
        .fetch_one(&mut *conn)
        .await?;
    Ok(Some((share, version)))
}

/// Whether on-air set `on`'s current game is on the relay now: started, not ended, and fed
/// within [`crate::live::STALE_AFTER`] (a source that dropped mid-game does not keep it live).
fn playing(state: &AppState, on: Option<SetKey>) -> bool {
    on.is_some_and(|(event, set)| state.cfg.live_relay && state.live.get(event, set).is_some_and(|l| l.playing()))
}

/// The on-air ladder set between its games (`director.json`'s `game_live` false, a counted game
/// in): its score so far, for the recap overlay's between-games card (owner Dec 11). `None`
/// while a game plays, with no set, for a bracket or demo set, or before the first game counts.
/// `players` side a first: name and games won. `games`: each counted game's number, winner side,
/// stage, characters `[a, b]` and stocks left `[a, b]`; empty when a player turned public recaps
/// off (`private`: only the names and the score).
async fn between_json(state: &AppState, conn: &mut SqliteConnection, on: Option<SetKey>) -> Result<Option<Value>, ApiError> {
    let Some((event, set)) = on.filter(|k| k.0 == LADDER_EVENT) else { return Ok(None) };
    if state.channel.game_live(on, playing(state, on)) {
        return Ok(None);
    }
    // (game no, winner side, stage, char a, char b, stocks a, stocks b)
    type Game = (Option<i64>, Option<i64>, i64, i64, i64, Option<i64>, Option<i64>);
    let games: Vec<Game> = sqlx::query_as(
        "SELECT game_no, winner_side, stage, char_a, char_b, stocks_a, stocks_b FROM ladder_games
         WHERE set_id = ? AND state = 'counted' ORDER BY game_no, id",
    )
    .bind(set)
    .fetch_all(&mut *conn)
    .await?;
    if games.is_empty() {
        return Ok(None);
    }
    let row: Option<(i64, i64, i64, i64, i64)> =
        sqlx::query_as("SELECT a, b, best_of, wins_a, wins_b FROM ladder_sets WHERE id = ?")
            .bind(set)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((a, b, best_of, wins_a, wins_b)) = row else { return Ok(None) };
    // TODO(live_onair): the per-use `live_onair` setting (Highlights Task 13) replaces
    // recaps_public here; both players must allow it.
    let private = crate::ladder::routes::recap_privacy(conn, set).await?.is_some_and(|p| p.2);
    let names = crate::recap::names(conn, &[a, b]).await?;
    let name = |id: i64| names.get(&id).cloned().unwrap_or_else(|| format!("player {id}"));
    let list: Vec<Value> = if private {
        Vec::new()
    } else {
        games
            .iter()
            .map(|g| {
                json!({
                    "game_no": g.0,
                    "winner": g.1.map(|w| if w == 0 { "a" } else { "b" }),
                    "stage": g.2,
                    "chars": [g.3, g.4],
                    "stocks": [g.5, g.6],
                })
            })
            .collect()
    };
    Ok(Some(json!({
        "mode": "between",
        "event": event,
        "set_id": set,
        "best_of": best_of,
        "private": private,
        "players": [{"name": name(a), "wins": wins_a}, {"name": name(b), "wins": wins_b}],
        "games": list,
    })))
}

async fn onair_body(state: &AppState) -> Result<Value, ApiError> {
    let mut conn = state.db.acquire().await?;
    let (on, pinned, last) = resolve(state, &mut conn).await?;
    let set = match on {
        Some(k) => set_json(state, &mut conn, k).await?,
        None => Value::Null,
    };
    let mut recap = Value::Null;
    if let Some((event, id)) = last.filter(|k| is_ladder(k.0)) {
        if let Some((_, version)) = channel_recap(&mut conn, id).await? {
            recap = json!({"id": format!("{event}-{id}-{version}"), "set_id": id, "version": version});
        }
    }
    // Between games of the on-air set: which set and how many games are in, so the recap
    // overlay knows when to fetch its between-games card from recap.json.
    let between = between_json(state, &mut conn, on).await?.map(|b| {
        json!({"set_id": b["set_id"], "games": b["players"][0]["wins"].as_i64().unwrap_or(0)
            + b["players"][1]["wins"].as_i64().unwrap_or(0)})
    });
    Ok(json!({"mode": if pinned { "pinned" } else { "auto" }, "set": set, "recap": recap, "between": between}))
}

/// `GET /overlay/channel/{key}/onair.json`: the set the channel shows (`set`, `null` for none),
/// whether a director pinned it (`mode`: `auto` or `pinned`), the recap of the last on-air set
/// that finished (`recap`: `id`, `set_id`, `version`; `null` for none) and, between games of the
/// on-air ladder set, `between` (`set_id`, `games` counted so far; `null` otherwise).
async fn onair(State(state): State<AppState>, Path(key): Path<String>) -> Result<Response, ApiError> {
    check(&state, &key)?;
    Ok(private_json(onair_body(&state).await?, false))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PinBody {
    event: Option<i64>,
    set: Option<i64>,
    #[serde(default)]
    auto: bool,
}

/// `POST /overlay/channel/{key}/onair` with `{"event": e, "set": s}` (a set on the relay now;
/// 404 otherwise) or `{"auto": true}`: pins the on-air set, or goes back to the automatic choice.
/// The pin lasts until that set leaves the relay. Answers as `onair.json`.
async fn pin(
    State(state): State<AppState>,
    Path(key): Path<String>,
    body: Result<Json<PinBody>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, ApiError> {
    check(&state, &key)?;
    let Json(body) = body.map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, e.body_text()))?;
    match (body.auto, body.event, body.set) {
        (true, None, None) => pin_set(&state, None)?,
        (false, Some(event), Some(set)) => pin_set(&state, Some((event, set)))?,
        _ => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "send {\"event\": <id>, \"set\": <id>} or {\"auto\": true}",
            ))
        }
    }
    Ok(private_json(onair_body(&state).await?, false))
}

/// Pins `set` on air (404 unless it is on the relay now), or with `None` goes back to the
/// automatic choice. Shared by the channel key's `POST onair` and the organiser page.
pub(crate) fn pin_set(state: &AppState, set: Option<SetKey>) -> Result<(), ApiError> {
    if let Some(key) = set {
        check_live(state, key)?;
    }
    state.channel.pin(set);
    Ok(())
}

/// 404 unless `(event, set)` is on the relay now (what a pin needs).
pub(crate) fn check_live(state: &AppState, (event, id): SetKey) -> Result<(), ApiError> {
    let live = state.cfg.live_relay && state.live.list(Some(event)).iter().any(|i| i.set_id == id);
    if !live {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "this set is not live"));
    }
    Ok(())
}

/// The Twitch title of ladder set `set`: side a's name first, always (owner Dec 11: the title
/// does not flip when the live game's ports become known; the overlays keep port order).
async fn ladder_title(conn: &mut SqliteConnection, set: i64) -> Result<Option<String>, ApiError> {
    let row: Option<(i64, i64)> = sqlx::query_as("SELECT a, b FROM ladder_sets WHERE id = ?")
        .bind(set)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((a, b)) = row else { return Ok(None) };
    let names = crate::recap::names(conn, &[a, b]).await?;
    let name = |id: i64| names.get(&id).cloned().unwrap_or_else(|| format!("player {id}"));
    Ok(Some(crate::channel::title(&name(a), &name(b))))
}

/// `GET /overlay/channel/{key}/recap.json`: between games of the on-air ladder set, its score so
/// far ([`between_json`], `mode: "between"`); else the recap of the last on-air set that
/// finished, as the player recap overlay's JSON has it (names, season, panels, cards; no share
/// id). 404 when there is none to show.
async fn recap_json(State(state): State<AppState>, Path(key): Path<String>) -> Result<Response, ApiError> {
    check(&state, &key)?;
    let mut conn = state.db.acquire().await?;
    let (on, _, last) = resolve(&state, &mut conn).await?;
    // Between games of the on-air set, its score so far comes first.
    if let Some(b) = between_json(&state, &mut conn, on).await? {
        return Ok(private_json(b, false));
    }
    let (_, set) = last.filter(|k| is_ladder(k.0)).ok_or_else(not_found)?;
    let (share, _) = channel_recap(&mut conn, set).await?.ok_or_else(not_found)?;
    Ok(private_json(recap_overlay_json(&mut conn, &share, set).await?, false))
}

/// `GET /overlay/channel/{key}/director.json`: what the stream box needs to run the channel:
/// `live` (a set is on air, or one was within `[stream] channel_idle_secs`), `set` (`event`,
/// `set` of the on-air set, as `onair.json` chooses it, else `null`), `title` (the Twitch title
/// for an on-air ladder set, else `null`), `idle_since` (unix seconds the last on-air set left;
/// `null` while one is on air or none yet), `idle_secs` (the configured window) and `game_live`
/// (the on-air set's current game is on the relay, started and not ended, or ended within
/// [`crate::channel::GAME_DEBOUNCE`]; false between games and with no set; a reader treats a
/// missing field as true).
async fn director(State(state): State<AppState>, Path(key): Path<String>) -> Result<Response, ApiError> {
    check(&state, &key)?;
    let mut conn = state.db.acquire().await?;
    let (on, _, _) = resolve(&state, &mut conn).await?;
    let mut title = Value::Null;
    if let Some((_, set)) = on.filter(|k| k.0 == LADDER_EVENT) {
        if let Some(t) = ladder_title(&mut conn, set).await? {
            title = json!(t);
        }
    }
    let (live, idle_since, idle_secs) = state.channel.director(now_unix());
    let game_live = state.channel.game_live(on, playing(&state, on));
    Ok(private_json(
        json!({
            "live": live,
            "game_live": game_live,
            "set": on.map(|(event, set)| json!({"event": event, "set": set})),
            "title": title,
            "idle_since": idle_since,
            "idle_secs": idle_secs,
        }),
        false,
    ))
}
