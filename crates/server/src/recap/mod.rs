//! Recaps: a short run of cards per player for a finished set, linked by a public share id.
//! Cards hold account ids; names are resolved when a page is rendered.

use std::collections::{BTreeMap, HashMap};

use rand::RngCore;
use sqlx::SqliteConnection;

mod cards;
pub mod image;
pub mod image_cache;
pub mod worker;

pub use cards::Card;

/// A game's danger as the models pass stores it (`game_models.danger_json`): per side (the
/// lower port is side 0), `(frame, danger)` points, the share of points at or above the
/// danger line, and the first highest point.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StoredDanger {
    pub lower_port: u8,
    pub series: [Vec<(i32, f32)>; 2],
    pub time: [f32; 2],
    pub peak: [(i32, f32); 2],
}

/// A game's conversions as the models pass stores them (`game_models.openings_json`).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StoredOpenings {
    pub lower_port: u8,
    pub openings: Vec<StoredOpening>,
}

/// One conversion: who attacked, from which frame, the damage it did and what was expected.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StoredOpening {
    /// The attacker's side (the lower port is side 0).
    pub attacker: u8,
    pub start_frame: i32,
    pub damage: f32,
    pub expected: Option<f32>,
    pub p_kill: Option<f32>,
    pub kill: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Recap {
    pub share_id: String,
    pub version: i64,
    pub viewer: i64,
    pub cards: Vec<Card>,
}

fn new_share_id() -> String {
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

/// Builds (or rebuilds) both players' recaps of a finished set. A rebuild keeps the share id
/// and raises the version.
pub async fn build_set_recaps(
    conn: &mut SqliteConnection,
    set_id: i64,
    now: i64,
) -> Result<(), sqlx::Error> {
    build_set_recaps_with(conn, set_id, now, &BTreeMap::new()).await
}

/// [`build_set_recaps`] with the site models in use (`kind -> id`, as `Models::ids`): a
/// game's stored danger and openings count only when made by those models.
pub async fn build_set_recaps_with(
    conn: &mut SqliteConnection,
    set_id: i64,
    now: i64,
    models: &BTreeMap<String, String>,
) -> Result<(), sqlx::Error> {
    build_set(conn, set_id, now, models, false).await.map(|_| ())
}

/// Rebuilds the set's recaps under `models` like [`build_set_recaps_with`], but writes only a
/// recap whose cards changed (its version and share image stay otherwise). Returns how many
/// recaps it rewrote.
pub async fn refresh_set_recaps(
    conn: &mut SqliteConnection,
    set_id: i64,
    now: i64,
    models: &BTreeMap<String, String>,
) -> Result<usize, sqlx::Error> {
    build_set(conn, set_id, now, models, true).await
}

async fn build_set(
    conn: &mut SqliteConnection,
    set_id: i64,
    now: i64,
    models: &BTreeMap<String, String>,
    only_changed: bool,
) -> Result<usize, sqlx::Error> {
    let mut written = 0;
    let players: Option<(i64, i64)> =
        sqlx::query_as("SELECT a, b FROM ladder_sets WHERE id = ?")
            .bind(set_id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((a, b)) = players else { return Ok(0) };
    for viewer in [a, b] {
        let Some(cards) = cards::set_cards(conn, set_id, viewer, models).await? else { continue };
        let json = serde_json::to_string(&cards).expect("cards serialise");
        if only_changed {
            let old: Option<String> = sqlx::query_scalar(
                "SELECT cards_json FROM recaps WHERE scope = 'set' AND subject_id = ? AND account_id = ?",
            )
            .bind(set_id)
            .bind(viewer)
            .fetch_optional(&mut *conn)
            .await?;
            if old.as_deref() == Some(json.as_str()) {
                continue;
            }
        }
        written += 1;
        sqlx::query(
            "INSERT INTO recaps (share_id, scope, subject_id, account_id, version, cards_json,
                                 created_at, updated_at)
             VALUES (?, 'set', ?, ?, 1, ?, ?, ?)
             ON CONFLICT (scope, subject_id, account_id) DO UPDATE SET
                 version = version + 1, cards_json = excluded.cards_json,
                 updated_at = excluded.updated_at",
        )
        .bind(new_share_id())
        .bind(set_id)
        .bind(viewer)
        .bind(json)
        .bind(now)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    Ok(written)
}

pub async fn load(conn: &mut SqliteConnection, share_id: &str) -> Result<Option<Recap>, sqlx::Error> {
    let row: Option<(String, i64, i64, String)> = sqlx::query_as(
        "SELECT share_id, version, account_id, cards_json FROM recaps WHERE share_id = ?",
    )
    .bind(share_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.and_then(|(share_id, version, viewer, json)| {
        serde_json::from_str(&json).ok().map(|cards| Recap { share_id, version, viewer, cards })
    }))
}

/// What a recap's share images show, for their cache key and the `v` of their links: its
/// `version` (raised by a rebuild) and a short hash of the `names` it shows (they resolve at
/// render, so a rename or an anonymised player changes them without a rebuild).
pub fn edition(version: i64, names: &HashMap<i64, String>) -> String {
    let mut ids: Vec<&i64> = names.keys().collect();
    ids.sort();
    let mut all = String::new();
    for id in ids {
        all.push_str(&format!("{id}	{}
", names[id]));
    }
    format!("{version}.{}", &crate::identity::sha256_hex(&all)[..8])
}

/// Display names for account ids, as public pages show them: an anonymised player (a removed
/// user) is "player {id}".
pub async fn names(
    conn: &mut SqliteConnection,
    ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    let mut out = HashMap::new();
    for &id in ids {
        let name = if crate::anonymise::is_anonymised(conn, id).await? {
            format!("player {id}")
        } else {
            crate::ladder::display_name(conn, id).await?
        };
        out.insert(id, name);
    }
    Ok(out)
}

/// What a panel of the viewer shows. A set recap has at most six, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelKind {
    Result,
    Turning,
    Swings,
    Openings,
    Games,
    Summary,
}

/// One panel: the indexes of the cards it shows, into the recap's card list.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Panel {
    pub kind: PanelKind,
    pub cards: Vec<usize>,
}

/// Groups a recap's cards into the panels the viewer, the table and the share images show.
/// Result, Turning, Swings (both players' Swing cards), Openings (the Opening cards), Games
/// (every Game card) and Summary
/// (the Summary card, then the Fact cards); a kind with no cards gets no panel.
pub fn panels(cards: &[Card]) -> Vec<Panel> {
    let of = |want: fn(&Card) -> bool| -> Vec<usize> {
        cards.iter().enumerate().filter(|(_, c)| want(c)).map(|(i, _)| i).collect()
    };
    let mut summary = of(|c| matches!(c, Card::Summary { .. }));
    summary.extend(of(|c| matches!(c, Card::Fact { .. })));
    [
        (PanelKind::Result, of(|c| matches!(c, Card::Result { .. }))),
        (PanelKind::Turning, of(|c| matches!(c, Card::Turning { .. }))),
        (PanelKind::Swings, of(|c| matches!(c, Card::Swing { .. }))),
        (PanelKind::Openings, of(|c| matches!(c, Card::Opening { .. }))),
        (PanelKind::Games, of(|c| matches!(c, Card::Game { .. }))),
        (PanelKind::Summary, summary),
    ]
    .into_iter()
    .filter(|(_, cards)| !cards.is_empty())
    .map(|(kind, cards)| Panel { kind, cards })
    .collect()
}

/// The link title of a set recap, a label: the winner, the score, the loser ("A 2–1 B"), from
/// the Result card. `None` when the recap has none.
pub fn share_title(recap: &Recap, names: &HashMap<i64, String>) -> Option<String> {
    let Some(Card::Result { won, score, opponent, .. }) = recap.cards.first() else {
        return None;
    };
    let name = |id: i64| names.get(&id).cloned().unwrap_or_else(|| format!("player {id}"));
    let (winner, loser, w, l) = if *won {
        (recap.viewer, *opponent, score[0], score[1])
    } else {
        (*opponent, recap.viewer, score[1], score[0])
    };
    Some(format!("{} {w}\u{2013}{l} {}", name(winner), name(loser)))
}

/// What sits behind a set recap: the set, its players `(a, b)`, its season's name, and the id
/// of each game in the order its Game cards were built.
pub struct SetInfo {
    pub set_id: i64,
    pub players: (i64, i64),
    pub season: Option<String>,
    pub game_ids: Vec<i64>,
    /// Each game's length in frames, one per entry of `game_ids`, in the same order.
    pub game_frames: Vec<i64>,
    /// The set's season id, and whether the set is finished (`done`).
    pub season_id: i64,
    pub done: bool,
    /// Per entry of `game_ids`: its game number, whether it counted, its replay's SHA-256 and
    /// the ports of `a` and `b`.
    pub games: Vec<SetGame>,
}

/// One game of a [`SetInfo`].
pub struct SetGame {
    pub game_no: Option<i64>,
    pub counted: bool,
    pub replay_sha256: Option<String>,
    pub ports: (Option<i64>, Option<i64>),
}

/// The [`SetInfo`] of the set recap `share_id`; `None` for an unknown id or another scope.
pub async fn set_info(
    conn: &mut SqliteConnection,
    share_id: &str,
) -> Result<Option<SetInfo>, sqlx::Error> {
    let row: Option<(i64, i64, i64, Option<String>, i64, String)> = sqlx::query_as(
        "SELECT s.id, s.a, s.b, (SELECT name FROM ladder_seasons WHERE id = s.season_id), s.season_id, s.state
         FROM recaps r JOIN ladder_sets s ON s.id = r.subject_id
         WHERE r.share_id = ? AND r.scope = 'set'",
    )
    .bind(share_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((set_id, a, b, season, season_id, state)) = row else { return Ok(None) };
    // The same games, in the same order, as the cards builder reads them.
    type GameRow = (i64, i64, Option<i64>, String, Option<String>, Option<i64>, Option<i64>);
    let rows: Vec<GameRow> = sqlx::query_as(
        "SELECT id, last_frame, game_no, state, replay_sha256, port_a, port_b FROM ladder_games
         WHERE set_id = ? AND state <> 'pending' ORDER BY game_no, id",
    )
    .bind(set_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut game_ids = Vec::with_capacity(rows.len());
    let mut game_frames = Vec::with_capacity(rows.len());
    let mut games = Vec::with_capacity(rows.len());
    for (id, last, game_no, gstate, replay_sha256, port_a, port_b) in rows {
        game_ids.push(id);
        game_frames.push(last);
        games.push(SetGame { game_no, counted: gstate == "counted", replay_sha256, ports: (port_a, port_b) });
    }
    Ok(Some(SetInfo {
        set_id,
        players: (a, b),
        season,
        game_ids,
        game_frames,
        season_id,
        done: state == "done",
        games,
    }))
}

/// A share id as the builder makes them: 32 lowercase hex digits.
pub fn is_share_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
