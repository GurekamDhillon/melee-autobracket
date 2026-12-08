//! The staging demo (`live_demo = true`, needs `allow_test_data`): the stored games of finished
//! ladder sets, replayed into the live relay at real speed under
//! [`crate::live_stats::DEMO_EVENT`] and the ladder set's id, one game after another, on a loop.
//! The stream page shows them marked as a replay. Display only: nothing is written anywhere.

use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};

use crate::ladder::relay::Parser;
use crate::live::Ingest;
use crate::live_stats::DEMO_EVENT;
use crate::state::AppState;

/// One frame's message every 1/60 s.
const FRAME: Duration = Duration::from_micros(16_667);
/// The pause after a game's end, before the next one starts.
const BETWEEN_GAMES: Duration = Duration::from_secs(10);
/// The wait when there is nothing to replay yet.
const NOTHING: Duration = Duration::from_secs(60);

pub fn start(state: &AppState) {
    if !(state.cfg.live_demo && state.cfg.allow_test_data && state.cfg.live_relay) {
        return;
    }
    let st = state.clone();
    let task = tokio::spawn(async move {
        loop {
            let games = stored_games(&st).await;
            if games.is_empty() {
                tokio::time::sleep(NOTHING).await;
                continue;
            }
            let mut last_set = None;
            for (set, game_no, sha) in games {
                if last_set.is_some_and(|s| s != set) {
                    st.live.forget(DEMO_EVENT, last_set.unwrap_or_default());
                }
                last_set = Some(set);
                let path = st.cfg.replay_dir.join("ladder").join(set.to_string()).join(format!("{sha}.slp"));
                match replay_game(&st, set, game_no, &path).await {
                    Ok(()) => tracing::info!(set, game_no, "live demo: game replayed"),
                    Err(e) => tracing::warn!(set, game_no, error = %e, "live demo: game skipped"),
                }
                tokio::time::sleep(BETWEEN_GAMES).await;
            }
            if let Some(s) = last_set {
                st.live.forget(DEMO_EVENT, s);
            }
        }
    });
    state.tasks.add(task.abort_handle());
}

/// `(set, game_no, replay sha)` of every counted game of a finished ladder set, in play order.
async fn stored_games(state: &AppState) -> Vec<(i64, i64, String)> {
    sqlx::query_as(
        "SELECT g.set_id, COALESCE(g.game_no, 0), g.replay_sha256 FROM ladder_games g
         JOIN ladder_sets s ON s.id = g.set_id
         WHERE s.state = 'done' AND g.state = 'counted' ORDER BY g.set_id, g.game_no, g.id",
    )
    .fetch_all(&state.db)
    .await
    .unwrap_or_default()
}

/// The relay messages of the stored replay named `path` (kept as `.slp` or `.slpz`).
async fn messages(path: &std::path::Path) -> Result<Vec<Vec<u8>>, String> {
    let file = crate::replay_store::read(path).await.map_err(|e| e.to_string())?;
    let raw = replay::raw_element(&file).map_err(|e| e.to_string())?;
    Parser::default().take(raw)
}

async fn replay_game(state: &AppState, set: i64, game_no: i64, path: &std::path::Path) -> Result<(), String> {
    if path.file_stem().and_then(|s| s.to_str()).is_none_or(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err("bad replay name".into());
    }
    let messages = messages(path).await?;
    let live = state.live.set(DEMO_EVENT, set);
    let generation = live.connect(game_no, crate::db::now_unix());
    let mut cursor = 0u64;
    let mut send = |kind: &str, payload: Option<&[u8]>| -> Result<(), String> {
        let mut msg = json!({ "type": kind, "cursor": cursor });
        if let Some(p) = payload {
            msg["payload"] = Value::from(base64::engine::general_purpose::STANDARD.encode(p));
        }
        match live.ingest(generation, &msg.to_string()) {
            Ingest::Ok | Ingest::Reply(_) => {
                cursor += 1;
                Ok(())
            }
            Ingest::Close(why) => Err(why.to_string()),
        }
    };
    send("start_game", None)?;
    let mut tick = tokio::time::interval(FRAME);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    for m in &messages {
        tick.tick().await;
        send("game_event", Some(m))?;
    }
    send("end_game", None)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stored game gives the same messages whether it is kept as `.slp` or `.slpz`.
    #[tokio::test]
    async fn messages_from_a_slp_and_a_slpz() {
        let dir = tempfile::tempdir().unwrap();
        let slp = dir.path().join(format!("{}.slp", "a".repeat(64)));
        let bytes = replay::testkit::simple_game(1, "2026-11-15T20:00:00Z");
        std::fs::write(&slp, &bytes).unwrap();
        let want = messages(&slp).await.unwrap();
        assert!(!want.is_empty());
        crate::replay_store::compress(&slp).unwrap();
        assert!(!slp.exists());
        assert_eq!(messages(&slp).await.unwrap(), want);
    }
}
