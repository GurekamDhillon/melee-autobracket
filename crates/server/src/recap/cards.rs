//! The cards of a set recap, built from one viewer's side of a finished set.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;
use winprob::{Moment, Series, Swing, SwingKind};

use super::{StoredDanger, StoredOpening, StoredOpenings};

/// One card. Everything is oriented to the viewer: pairs are `[viewer, opponent]`, and
/// `winner_side` is 0 when the viewer won the game, 1 when the opponent did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Card {
    Result {
        won: bool,
        score: [u8; 2],
        opponent: i64,
        rating_before: f64,
        rating_after: f64,
        /// The viewer's lowest win probability in each counted game that has a chart, in game
        /// order. `None` when no game has one.
        set_series: Option<Vec<f32>>,
        /// The viewer's peak danger in each counted game the danger model charted, in game
        /// order. `None` without any. Recaps stored before the models pass lack it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        set_danger: Option<Vec<f32>>,
    },
    Turning {
        game_no: i64,
        frame: i32,
        p_winner: f32,
        stocks_behind: i8,
        viewer_won_game: bool,
    },
    /// A swing in win% credited to the player who made the play. `delta` is that player's gain.
    Swing {
        game_no: i64,
        from_frame: i32,
        to_frame: i32,
        by_viewer: bool,
        kind: SwingKind,
        delta: f32,
    },
    /// One of the viewer's conversions as the attacker, against what the punish model
    /// expected: their best and their worst by `damage - expected`.
    Opening {
        game_no: i64,
        frame: i32,
        damage: f32,
        expected: f32,
        kill: bool,
        best: bool,
    },
    Game {
        game_no: i64,
        state: String,
        stage: i64,
        chars: [i64; 2],
        stocks: [Option<i64>; 2],
        damage: [Option<f64>; 2],
        winner_side: Option<i64>,
        series: Option<Vec<(i32, f32)>>,
    },
    Fact {
        label: String,
        value: String,
    },
    Summary {
        won: bool,
        score: [u8; 2],
        rating_after: f64,
        delta: f64,
    },
}

/// The openings fact needs at least this much expected damage in total, so a near-zero
/// denominator does not show an absurd percentage.
const MIN_EXPECTED_SUM: f32 = 5.0;

fn orient<T>(viewer_is_a: bool, a: T, b: T) -> [T; 2] {
    if viewer_is_a { [a, b] } else { [b, a] }
}

#[derive(sqlx::FromRow)]
struct Row {
    game_no: Option<i64>,
    state: String,
    stage: i64,
    char_a: i64,
    char_b: i64,
    stocks_a: Option<i64>,
    stocks_b: Option<i64>,
    damage_a: Option<f64>,
    damage_b: Option<f64>,
    winner_side: Option<i64>,
    last_frame: i64,
    port_a: Option<i64>,
    port_b: Option<i64>,
    series_json: Option<String>,
    moment_json: Option<String>,
    swings_json: Option<String>,
    wstate: Option<String>,
    mstate: Option<String>,
    danger_json: Option<String>,
    openings_json: Option<String>,
    ids_json: Option<String>,
}

struct GameRow {
    game_no: i64,
    state: String,
    stage: i64,
    chars: [i64; 2],
    stocks: [Option<i64>; 2],
    damage: [Option<f64>; 2],
    /// 0 viewer, 1 opponent.
    winner: Option<i64>,
    last_frame: i64,
    series: Option<Vec<(i32, f32)>>,
    moment: Option<Moment>,
    /// `(by_viewer, swing)` in frame order.
    swings: Vec<(bool, Swing)>,
    /// The viewer's peak danger, from the models pass.
    peak_danger: Option<f32>,
    /// `(frame, damage, expected, kill)` of the viewer's conversions as the attacker that the
    /// punish model valued.
    openings: Vec<(i32, f32, f32, bool)>,
}

/// The cards for `viewer`'s side of the set, or `None` if the set is not a finished two-player
/// set with rating history for the viewer.
pub(super) async fn set_cards(
    conn: &mut SqliteConnection,
    set_id: i64,
    viewer: i64,
    models: &BTreeMap<String, String>,
) -> Result<Option<Vec<Card>>, sqlx::Error> {
    let set: Option<(i64, i64, i64, i64, Option<i64>)> = sqlx::query_as(
        "SELECT a, b, wins_a, wins_b, winner FROM ladder_sets WHERE id = ? AND state = 'done'",
    )
    .bind(set_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((a, b, wins_a, wins_b, winner)) = set else { return Ok(None) };
    let viewer_is_a = viewer == a;
    if !viewer_is_a && viewer != b {
        return Ok(None);
    }
    let opponent = if viewer_is_a { b } else { a };
    let (mine, theirs) = if viewer_is_a { (wins_a, wins_b) } else { (wins_b, wins_a) };
    let score = [mine.clamp(0, 255) as u8, theirs.clamp(0, 255) as u8];
    let won = winner == Some(viewer);
    let Some((rating_before, rating_after)): Option<(f64, f64)> = sqlx::query_as(
        "SELECT rating_before, rating_after FROM ladder_rating_history
         WHERE set_id = ? AND account_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(set_id)
    .bind(viewer)
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(None);
    };

    let rows: Vec<Row> = sqlx::query_as(
        "SELECT g.game_no, g.state, g.stage, g.char_a, g.char_b, g.stocks_a, g.stocks_b,
                g.damage_a, g.damage_b, g.winner_side, g.last_frame, g.port_a, g.port_b,
                w.series_json, w.moment_json, w.swings_json, w.state AS wstate,
                m.state AS mstate, m.danger_json, m.openings_json, m.ids_json
         FROM ladder_games g LEFT JOIN game_winprob w ON w.game_id = g.id
                             LEFT JOIN game_models m ON m.game_id = g.id
         WHERE g.set_id = ? AND g.state <> 'pending'
         ORDER BY g.game_no, g.id",
    )
    .bind(set_id)
    .fetch_all(&mut *conn)
    .await?;

    let mut games = Vec::new();
    for r in rows {
        let (viewer_port, state, wstate) = (if viewer_is_a { r.port_a } else { r.port_b }, r.state, r.wstate);
        let (series, moment) = (r.series_json, r.moment_json);
        let swings_json = r.swings_json;
        // A stored result counts only for the models whose id is still the current one.
        let done = state == "counted" && r.mstate.as_deref() == Some("done");
        let row_ids: BTreeMap<String, String> =
            r.ids_json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        let current = |kind: &str| models.get(kind).is_some_and(|id| row_ids.get(kind) == Some(id));
        let danger_ok = done && current("danger");
        let openings_ok = done && current("punish");
        // The viewer's side in the stored data: the lower port is side 0.
        let side_of = |lower: u8| viewer_port.map(|p| usize::from(i64::from(lower) != p));
        let peak_danger = r
            .danger_json
            .filter(|_| danger_ok)
            .and_then(|j| serde_json::from_str::<StoredDanger>(&j).ok())
            .and_then(|d| side_of(d.lower_port).map(|s| d.peak[s].1))
            .filter(|p| p.is_finite());
        let openings: Vec<(i32, f32, f32, bool)> = r
            .openings_json
            .filter(|_| openings_ok)
            .and_then(|j| serde_json::from_str::<StoredOpenings>(&j).ok())
            .map(|o| match side_of(o.lower_port) {
                Some(side) => o
                    .openings
                    .iter()
                    .filter(|c: &&StoredOpening| usize::from(c.attacker) == side)
                    .filter_map(|c| {
                        let e = c.expected?;
                        (c.damage.is_finite() && e.is_finite()).then_some((c.start_frame, c.damage, e, c.kill))
                    })
                    .collect(),
                None => Vec::new(),
            })
            .unwrap_or_default();
        let usable = state == "counted" && wstate.as_deref() == Some("done");
        let series: Option<Series> =
            series.filter(|_| usable).and_then(|j| serde_json::from_str(&j).ok());
        let oriented = match (series, viewer_port) {
            (Some(s), Some(port)) if !s.points.is_empty() => {
                let lower = i64::from(s.lower_port) == port;
                Some(
                    s.points
                        .iter()
                        .map(|&(f, p)| (f, if lower { p } else { 1.0 - p }))
                        .collect::<Vec<_>>(),
                )
            }
            _ => None,
        };
        let moment: Option<Moment> =
            moment.filter(|_| usable).and_then(|j| serde_json::from_str(&j).ok());
        let swings: Vec<Swing> = swings_json
            .filter(|_| usable)
            .and_then(|j| serde_json::from_str(&j).ok())
            .unwrap_or_default();
        let swings = match viewer_port {
            Some(port) => swings.into_iter().map(|s| (i64::from(s.by_port) == port, s)).collect(),
            None => Vec::new(),
        };
        games.push(GameRow {
            game_no: r.game_no.unwrap_or(0),
            state,
            stage: r.stage,
            chars: orient(viewer_is_a, r.char_a, r.char_b),
            stocks: orient(viewer_is_a, r.stocks_a, r.stocks_b),
            damage: orient(viewer_is_a, r.damage_a, r.damage_b),
            winner: r.winner_side.map(|w| i64::from((w == 0) != viewer_is_a)),
            last_frame: r.last_frame,
            series: oriented,
            moment,
            swings,
            peak_danger,
            openings,
        });
    }

    let set_series: Vec<f32> = games
        .iter()
        .filter_map(|g| g.series.as_ref())
        .filter_map(|s| s.iter().map(|&(_, p)| p).min_by(f32::total_cmp))
        .collect();

    let set_danger: Vec<f32> = games.iter().filter_map(|g| g.peak_danger).collect();

    let mut cards = vec![Card::Result {
        won,
        score,
        opponent,
        rating_before,
        rating_after,
        set_series: (!set_series.is_empty()).then_some(set_series),
        set_danger: (!set_danger.is_empty()).then_some(set_danger),
    }];

    // The viewer's lowest point in a game they won.
    if let Some(g) = games
        .iter()
        .filter(|g| g.winner == Some(0))
        .filter_map(|g| g.moment.as_ref().map(|m| (g, m)))
        .min_by(|x, y| x.1.p_winner.total_cmp(&y.1.p_winner))
    {
        cards.push(Card::Turning {
            game_no: g.0.game_no,
            frame: g.1.frame,
            p_winner: g.1.p_winner,
            stocks_behind: g.1.stocks_behind,
            viewer_won_game: true,
        });
    }

    // The viewer's biggest gain, then the opponent's biggest gain against them (at least 0.15).
    let biggest = |by_viewer: bool| {
        games
            .iter()
            .flat_map(|g| g.swings.iter().filter(move |s| s.0 == by_viewer).map(move |s| (g.game_no, &s.1)))
            .filter(|(_, s)| s.delta.is_finite())
            .max_by(|x, y| x.1.delta.total_cmp(&y.1.delta))
    };
    for (by_viewer, floor) in [(true, f32::MIN_POSITIVE), (false, 0.15)] {
        if let Some((game_no, s)) = biggest(by_viewer).filter(|(_, s)| s.delta >= floor) {
            cards.push(Card::Swing {
                game_no,
                from_frame: s.from_frame,
                to_frame: s.to_frame,
                by_viewer,
                kind: s.kind,
                delta: s.delta,
            });
        }
    }

    // The viewer's best and worst conversions against what the punish model expected.
    let valued: Vec<(i64, i32, f32, f32, bool)> = games
        .iter()
        .flat_map(|g| g.openings.iter().map(move |&(f, d, e, k)| (g.game_no, f, d, e, k)))
        .collect();
    let gap = |o: &(i64, i32, f32, f32, bool)| o.2 - o.3;
    let best = valued.iter().max_by(|x, y| gap(x).total_cmp(&gap(y)));
    let worst = valued.iter().min_by(|x, y| gap(x).total_cmp(&gap(y)));
    if let Some(b) = best {
        let (game_no, frame, damage, expected, kill) = *b;
        cards.push(Card::Opening { game_no, frame, damage, expected, kill, best: true });
        if let Some(&(game_no, frame, damage, expected, kill)) = worst.filter(|w| gap(w) < gap(b)) {
            cards.push(Card::Opening { game_no, frame, damage, expected, kill, best: false });
        }
    }

    for g in &games {
        cards.push(Card::Game {
            game_no: g.game_no,
            state: g.state.clone(),
            stage: g.stage,
            chars: g.chars,
            stocks: g.stocks,
            damage: g.damage,
            winner_side: g.winner,
            series: g.series.clone(),
        });
    }

    // At most two facts, in this order. "Stage record" is dropped: inside one set it says
    // nothing, and a real one needs other sets.
    let counted = || games.iter().filter(|g| g.state == "counted");
    if let Some(g) = counted().max_by_key(|g| (g.last_frame, -g.game_no)) {
        let secs = g.last_frame.max(0) / 60;
        cards.push(Card::Fact {
            label: "Longest game".into(),
            value: format!("{}:{:02}", secs / 60, secs % 60),
        });
    }
    let facts = |cards: &[Card]| cards.iter().filter(|c| matches!(c, Card::Fact { .. })).count();
    let expected_sum: f32 = valued.iter().map(|o| o.3).sum();
    if facts(&cards) < 2 && expected_sum >= MIN_EXPECTED_SUM {
        let over = valued.iter().map(|o| o.2).sum::<f32>() / expected_sum - 1.0;
        cards.push(Card::Fact {
            label: "Openings vs expected".into(),
            value: format!("{:+.0}%", over * 100.0),
        });
    }
    if facts(&cards) < 2 {
        if let Some(d) = counted()
            .filter(|g| g.winner == Some(0))
            .filter_map(|g| g.damage[0])
            .max_by(f64::total_cmp)
        {
            cards.push(Card::Fact {
                label: "Damage taken · win".into(),
                value: format!("{d:.0}%"),
            });
        }
    }

    cards.push(Card::Summary { won, score, rating_after, delta: rating_after - rating_before });
    Ok(Some(cards))
}
