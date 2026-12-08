//! A finished game from a broadcast: whose stream it came from, which set it belongs to, the
//! ruleset check, matching the two players' copies, and counting.

use ladder_viewer::Broadcast;
use replay::{PlayerKind, ReplayFacts};
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;

use super::{broadcast_code, LadderConfig, OneSided};
use crate::db::begin_write;
use crate::state::AppState;

/// What [`ingest`] did with a game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IngestOutcome {
    /// Not a ladder game (not two linked players in an active set, offline, unreadable).
    Ignored(String),
    /// The broadcast is not who it claims (another uid holds the code).
    Refused(String),
    /// Recorded as game `game_id` of set `set_id`, now in `state`.
    Recorded {
        set_id: i64,
        game_id: i64,
        state: String,
    },
}

/// The side of a set a stream belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    A,
    B,
    Unknown,
}

/// Records a finished game. `broadcast` is the stream it came from (`None`: a file found after
/// a reconnect, stream unknown).
pub async fn ingest(
    state: &AppState,
    broadcast: Option<&Broadcast>,
    bytes: &[u8],
    now: i64,
) -> Result<IngestOutcome, sqlx::Error> {
    let Some(cfg) = state.cfg.ladder.as_ref() else {
        return Ok(IngestOutcome::Ignored("ladder off".into()));
    };
    let facts = match replay::parse(bytes) {
        Ok(f) => f,
        Err(e) => return Ok(IngestOutcome::Ignored(format!("unreadable replay: {e}"))),
    };
    let mut tx = begin_write(&state.db).await?;

    // 1. Whose stream: the account whose linked code names the broadcast. The first broadcast
    // whose broadcaster uid is the uid the game itself records for that code proves ownership.
    let mut source: Option<i64> = None;
    if let Some(b) = broadcast {
        match stream_owner(&mut tx, b, &facts, now).await? {
            Ok(acc) => source = acc,
            Err(refusal) => {
                tx.commit().await?;
                tracing::warn!(%refusal, "ladder broadcast refused");
                return Ok(IngestOutcome::Refused(refusal));
            }
        }
    }

    // 2. Which set: the two connect codes in the game.
    let codes = game_codes(&facts);
    let [(port_x, code_x), (port_y, code_y)] = match &codes[..] {
        [x, y] => [x.clone(), y.clone()],
        _ => {
            return Ok(IngestOutcome::Ignored(
                "not a two-player online game with connect codes".into(),
            ))
        }
    };
    let set: Option<(i64, i64, i64, String, String)> = sqlx::query_as(
        "SELECT id, a, b, code_a, code_b FROM ladder_sets
         WHERE state = 'active' AND ((code_a = ? AND code_b = ?) OR (code_a = ? AND code_b = ?))
         ORDER BY id DESC LIMIT 1",
    )
    .bind(&code_x)
    .bind(&code_y)
    .bind(&code_y)
    .bind(&code_x)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((set_id, a, b, code_a, code_b)) = set else {
        return Ok(IngestOutcome::Ignored("no active set between these codes".into()));
    };
    let side = match source {
        Some(acc) if acc == a => Side::A,
        Some(acc) if acc == b => Side::B,
        Some(_) => {
            return Ok(IngestOutcome::Ignored(
                "the broadcaster is not a player of this set".into(),
            ))
        }
        None => Side::Unknown,
    };
    // The other player broadcasting (live in the Launcher's list) while their opponent's
    // stream delivers the game: not a one-sided broadcast.
    let other_present = match side {
        Side::A => state.ladder.is_broadcasting(&code_b),
        Side::B => state.ladder.is_broadcasting(&code_a),
        Side::Unknown => false,
    };
    if side != Side::Unknown
        && state.cfg.ladder.as_ref().and_then(|l| l.viewer.as_ref()).is_some_and(|v| v.alternate)
    {
        // Watch the other player's stream for the next game.
        state
            .ladder
            .next_b
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(set_id, side == Side::A);
    }
    let (port_a, port_b) = if code_x == code_a {
        (port_x, port_y)
    } else {
        (port_y, port_x)
    };

    // The uids in the game must be the proven uids of the set's codes.
    for (acc, port) in [(a, port_a), (b, port_b)] {
        let uid: Option<String> =
            sqlx::query_scalar("SELECT slippi_uid FROM ladder_links WHERE account_id = ?")
                .bind(acc)
                .fetch_optional(&mut *tx)
                .await?
                .flatten();
        let in_game = facts
            .online
            .iter()
            .find(|o| o.port == port)
            .map(|o| o.uid.as_str())
            .unwrap_or("");
        if let Some(uid) = uid {
            if !in_game.is_empty() && in_game != uid {
                return Ok(IngestOutcome::Refused(format!(
                    "set {set_id}: a game uid does not match the linked code's uid"
                )));
            }
        }
    }

    // 3. The game's facts from side a's point of view, and the ruleset check.
    let char_of = |port| {
        facts
            .players
            .iter()
            .find(|p| p.port == port)
            .map_or(0, |p| i64::from(p.character))
    };
    let costume_of = |port| facts.players.iter().find(|p| p.port == port).map(|p| i64::from(p.costume));
    let final_of = |port| facts.finals.iter().find(|f| f.port == port).map(|f| i64::from(f.stocks));
    let damage_of = |port| facts.finals.iter().find(|f| f.port == port).map(|f| f64::from(f.percent));
    let winner_side = winner(cfg, &facts).map(|p| i64::from(p != port_a));
    let link = super::bracket::link_of(&mut tx, set_id).await?;
    let mut rejected = super::bracket::check(cfg, link.as_ref(), &facts).err();
    // A bracket set's procedure (procedure.rs): the chosen stage and the declared fighters.
    let proc_check =
        super::procedure::check_game(&mut tx, set_id, facts.stage, [char_of(port_a), char_of(port_b)]).await?;
    if rejected.is_none() {
        if let Some(ws) = &proc_check.wrong_stage {
            rejected = Some(super::bracket::Rejected::Replay(ws.clone()));
        }
    }
    let excluded = rejected.as_ref().map(super::bracket::Rejected::reason);
    let key = game_key(&facts, port_a, port_b);
    let sha = hex::encode(Sha256::digest(bytes));
    let client = client_hint(bytes, &facts);

    let existing: Option<(i64, String, Option<i64>, Option<i64>, Option<i64>, i64)> =
        sqlx::query_as(
            "SELECT id, state, winner_side, stocks_a, stocks_b, stage FROM ladder_games
             WHERE set_id = ? AND game_key = ?",
        )
        .bind(set_id)
        .bind(&key)
        .fetch_optional(&mut *tx)
        .await?;
    let seen = (
        i64::from(side == Side::A),
        i64::from(side == Side::B),
        i64::from(side == Side::Unknown),
    );
    let new_game = existing.is_none();
    let game_id = match existing {
        Some((id, game_state, w, sa, sb, stage)) => {
            sqlx::query(
                "UPDATE ladder_games SET seen_a = MAX(seen_a, ?), seen_b = MAX(seen_b, ?),
                     seen_other = MAX(seen_other, ?), other_present = MAX(other_present, ?)
                 WHERE id = ?",
            )
            .bind(seen.0)
            .bind(seen.1)
            .bind(seen.2)
            .bind(i64::from(other_present))
            .bind(id)
                .execute(&mut *tx)
                .await?;
            // Cross-check: both copies must tell the same game.
            let same = w == winner_side
                && sa == final_of(port_a)
                && sb == final_of(port_b)
                && stage == i64::from(facts.stage);
            if !same && game_state != "disputed" {
                sqlx::query(
                    "UPDATE ladder_games SET state = 'disputed',
                         reason = 'the two players'' broadcasts disagree on this game'
                     WHERE id = ?",
                )
                .bind(id)
                .execute(&mut *tx)
                .await?;
                sqlx::query(
                    "UPDATE ladder_sets SET state = 'disputed',
                         reason = 'the two players'' broadcasts disagree; an organiser decides'
                     WHERE id = ? AND state = 'active'",
                )
                .bind(set_id)
                .execute(&mut *tx)
                .await?;
                super::posts::queue_for_set(&mut tx, set_id, &format!("Ladder set {set_id}: broadcasts disagree, held for an organiser."), now).await?;
                super::bracket::to_review(&mut tx, set_id, super::bracket::DISPUTED, "the two players' copies disagree").await?;
            }
            id
        }
        None => {
            let (state_txt, reason) = match &excluded {
                Some(r) => ("excluded", Some(r.clone())),
                None => ("pending", None),
            };
            sqlx::query_scalar(
                "INSERT INTO ladder_games (set_id, game_key, state, reason, seen_a, seen_b,
                     seen_other, other_present, first_seen_at, stage, char_a, char_b, winner_side,
                     stocks_a, stocks_b, end_method, last_frame, client, replay_sha256,
                     damage_a, damage_b, port_a, port_b, costume_a, costume_b)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
            )
            .bind(set_id)
            .bind(&key)
            .bind(state_txt)
            .bind(reason)
            .bind(seen.0)
            .bind(seen.1)
            .bind(seen.2)
            .bind(i64::from(other_present))
            .bind(now)
            .bind(i64::from(facts.stage))
            .bind(char_of(port_a))
            .bind(char_of(port_b))
            .bind(winner_side)
            .bind(final_of(port_a))
            .bind(final_of(port_b))
            .bind(facts.end.as_ref().map(|e| i64::from(e.method)))
            .bind(i64::from(facts.last_frame))
            .bind(&client)
            .bind(&sha)
            .bind(damage_of(port_a))
            .bind(damage_of(port_b))
            .bind(i64::from(port_a))
            .bind(i64::from(port_b))
            .bind(costume_of(port_a))
            .bind(costume_of(port_b))
            .fetch_one(&mut *tx)
            .await?
        }
    };
    if let Some(r @ super::bracket::Rejected::Illegal(_)) = &rejected {
        super::bracket::to_review(&mut tx, set_id, super::bracket::ILLEGAL, &r.reason()).await?;
    }
    sqlx::query("UPDATE ladder_sets SET last_activity_at = ? WHERE id = ?")
        .bind(now)
        .bind(set_id)
        .execute(&mut *tx)
        .await?;
    super::bracket::touch(&mut tx, set_id, now).await?;
    if new_game && rejected.as_ref().is_none_or(|r| matches!(r, super::bracket::Rejected::Replay(_))) {
        super::procedure::after_game(&mut tx, set_id, game_id, &proc_check).await?;
    }
    settle(&mut tx, cfg, set_id, now).await?;
    let game_state: String = sqlx::query_scalar("SELECT state FROM ladder_games WHERE id = ?")
        .bind(game_id)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    // Written once the game is recorded: a rolled-back ingest leaves no file.
    store_replay(state, set_id, &sha, bytes).await;
    Ok(IngestOutcome::Recorded {
        set_id,
        game_id,
        state: game_state,
    })
}

/// The account a broadcast belongs to, proving the code on first sight. `Ok(None)`: no linked
/// account (the game may still be a ladder game, from an unknown stream). `Err`: refused.
async fn stream_owner(
    conn: &mut SqliteConnection,
    b: &Broadcast,
    facts: &ReplayFacts,
    now: i64,
) -> Result<Result<Option<i64>, String>, sqlx::Error> {
    // A proven uid identifies the stream whatever it is named.
    let by_uid: Option<i64> = sqlx::query_scalar(
        "SELECT account_id FROM ladder_links WHERE slippi_uid = ?",
    )
    .bind(&b.broadcaster.uid)
    .fetch_optional(&mut *conn)
    .await?;
    if by_uid.is_some() {
        return Ok(Ok(by_uid));
    }
    let Some(code) = broadcast_code(b) else {
        return Ok(Ok(None));
    };
    let link: Option<(i64, Option<String>)> =
        sqlx::query_as("SELECT account_id, slippi_uid FROM ladder_links WHERE code = ?")
            .bind(&code)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((account, proven)) = link else {
        return Ok(Ok(None));
    };
    if proven.is_some() {
        // The code is proven by another uid.
        return Ok(Err(format!(
            "a broadcast named {code} comes from a uid other than the code's proven one"
        )));
    }
    // Proof: the game records this code with the broadcaster's uid (Slippi 3.11+), or, for an
    // older game with no uid, at least the code itself.
    let in_game = facts
        .online
        .iter()
        .find(|o| replay::normalize_code(&o.code).as_deref() == Some(code.as_str()));
    let proven_now = match in_game {
        Some(o) if !o.uid.is_empty() => o.uid == b.broadcaster.uid,
        Some(_) => true,
        None => false,
    };
    if !proven_now {
        return Ok(Ok(None));
    }
    let done = sqlx::query(
        "UPDATE ladder_links SET slippi_uid = ?, verified_at = ?
         WHERE account_id = ? AND slippi_uid IS NULL",
    )
    .bind(&b.broadcaster.uid)
    .bind(now)
    .bind(account)
    .execute(&mut *conn)
    .await;
    match done {
        Ok(_) => {
            tracing::info!(account, "ladder connect code proven by broadcast");
            Ok(Ok(Some(account)))
        }
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Ok(Err(
            "this Slippi account already proved another connect code".into(),
        )),
        Err(e) => Err(e),
    }
}

/// `(port, normalised code)` of the two human players: Game Start codes, else metadata codes.
pub(super) fn game_codes(f: &ReplayFacts) -> Vec<(u8, String)> {
    let humans: Vec<u8> = f
        .players
        .iter()
        .filter(|p| p.kind == PlayerKind::Human)
        .map(|p| p.port)
        .collect();
    if humans.len() != 2 || f.players.len() != 2 {
        return Vec::new();
    }
    humans
        .into_iter()
        .filter_map(|port| {
            let from_start = f
                .online
                .iter()
                .find(|o| o.port == port)
                .and_then(|o| replay::normalize_code(&o.code));
            let from_meta = f.codes.iter().find(|(p, _)| *p == port).map(|(_, c)| c.clone());
            from_start.or(from_meta).map(|c| (port, c))
        })
        .collect()
}

/// The winning port, with LRAS treated per `lras_is_loss`.
pub(super) fn winner(cfg: &LadderConfig, f: &ReplayFacts) -> Option<u8> {
    match f.end.as_ref() {
        Some(e) if e.method == 7 && !cfg.lras_is_loss => None,
        _ => replay::winner_port(f),
    }
}

/// The ruleset check: what normal Slippi netplay produces passes (Gecko codes, UCF and the
/// stock netplay settings are not checked).
pub(super) fn rule_check(cfg: &LadderConfig, f: &ReplayFacts) -> Result<(), String> {
    if f.is_teams {
        return Err("teams game".into());
    }
    if !cfg.legal_stages.contains(&f.stage) {
        return Err(format!("stage {} is not a ladder stage", f.stage));
    }
    if f.players.iter().any(|p| p.start_stocks != cfg.stocks) {
        return Err(format!("not a {}-stock game", cfg.stocks));
    }
    if f.timer_secs != cfg.timer_secs {
        return Err(format!("timer is not {} seconds", cfg.timer_secs));
    }
    finish_check(cfg, f)
}

/// The finish checks of [`rule_check`], for a bracket set's games too (bracket.rs): a Game End
/// (none means a disconnect: replay it), no No Contest but a counted LRAS, a winner.
pub(super) fn finish_check(cfg: &LadderConfig, f: &ReplayFacts) -> Result<(), String> {
    let Some(end) = &f.end else {
        return Err("the game did not finish (disconnect?); replay it".into());
    };
    if end.method == 7 && (end.lras_initiator.is_none() || !cfg.lras_is_loss) {
        return Err("no contest; replay it".into());
    }
    if winner(cfg, f).is_none() {
        return Err("no winner (a tie); replay it".into());
    }
    Ok(())
}

/// Matches the two players' copies of one game: the online match id and game number (Slippi
/// 3.14+) with the game's random seed, else the seed and setup. Both copies of one game carry the
/// same seed (it is synced, and the Game Start event holds it), so the seed costs nothing for a
/// real duplicate; it keeps two different games apart when a client writes the same match id and
/// game number twice (Dec 6: our client wrote game number 1 for a set's every game, and the second
/// game was taken for the first one's copy and dropped).
pub(super) fn game_key(f: &ReplayFacts, port_a: u8, port_b: u8) -> String {
    match (&f.match_id, f.game_number) {
        (Some(m), Some(n)) => format!("m:{m}#{n}:{:08x}", f.random_seed),
        _ => {
            let ch = |port| f.players.iter().find(|p| p.port == port).map_or(0, |p| p.character);
            format!("s:{:08x}:{}:{}:{}", f.random_seed, f.stage, ch(port_a), ch(port_b))
        }
    }
}

/// What the file says about the client that wrote it. Broadcast copies are written by the
/// watching Launcher, which writes the metadata, so this is usually only `slippi-stream`;
/// our engine's own exports carry a marker.
fn client_hint(bytes: &[u8], f: &ReplayFacts) -> String {
    if replay::metadata_has_key(bytes, "gameplayCodes") {
        return "gd-rust".into();
    }
    let gecko = f.gecko_sha256.as_deref().map_or("none", |g| &g[..8]);
    format!("slippi-stream (gecko {gecko})")
}

/// Keeps the copy under `<replay_dir>/ladder/<set>/<sha>.slp` (written to a hidden temporary file
/// and renamed, so no reader or compression ever sees it half written), then compresses it to a
/// verified `<sha>.slpz` there ([`crate::replay_store`]; on a failure the `.slp` stays). Best
/// effort.
pub(super) async fn store_replay(state: &AppState, set_id: i64, sha: &str, bytes: &[u8]) {
    let dir = state.cfg.replay_dir.join("ladder").join(set_id.to_string());
    let path = dir.join(format!("{sha}.slp"));
    if crate::replay_store::exists(&path).await {
        return;
    }
    let mut nonce = [0u8; 8];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut nonce);
    let tmp = dir.join(format!(".{sha}-{}.slp.tmp", hex::encode(nonce)));
    let written = async {
        tokio::fs::create_dir_all(&dir).await?;
        tokio::fs::write(&tmp, bytes).await?;
        tokio::fs::rename(&tmp, &path).await
    };
    if let Err(e) = written.await {
        let _ = tokio::fs::remove_file(&tmp).await;
        tracing::warn!(error = %e, "storing a ladder replay failed");
        return;
    }
    crate::replay_store::compress_upload(path).await;
}

/// The between-games wait: how long a player who dropped has to come back for the next game
/// (owner Dec 6; the client counts down the same time).
pub const REJOIN_SECS: i64 = 120;

/// Ends set `set_id` as a forfeit by side `loser` (0 = a, 1 = b) with `reason`: a ladder set is
/// rated as the other side's win, a bracket set advances the bracket.
pub async fn forfeit(
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
    set_id: i64,
    loser: i64,
    reason: &str,
    now: i64,
) -> Result<(), sqlx::Error> {
    let bracket_set: Option<i64> = sqlx::query_scalar("SELECT event_id FROM ladder_sets WHERE id = ?")
        .bind(set_id)
        .fetch_one(&mut *conn)
        .await?;
    sqlx::query("UPDATE ladder_sets SET rejoin_by = NULL WHERE id = ?")
        .bind(set_id)
        .execute(&mut *conn)
        .await?;
    if bracket_set.is_some() {
        super::bracket::finish(conn, set_id, loser == 1, reason, now).await?;
    } else {
        super::rating::finish_set(conn, cfg, set_id, loser == 1, now).await?;
        sqlx::query("UPDATE ladder_sets SET reason = ? WHERE id = ?")
            .bind(reason)
            .bind(set_id)
            .execute(&mut *conn)
            .await?;
    }
    super::upload::prove_vouched(conn, set_id, now).await
}

/// Removes stored ladder copies no game or upload names: files a refused upload left behind
/// before copies were written only after the commit. Files younger than `min_age` are kept (a
/// copy is written just after its row commits), and so is every file of a set that took a
/// broadcast copy (the second broadcast copy of a game is kept without a row naming it).
/// Answers how many files were removed.
pub async fn sweep_orphans(state: &AppState, min_age: std::time::Duration) -> Result<usize, sqlx::Error> {
    let root = state.cfg.replay_dir.join("ladder");
    let Ok(dirs) = std::fs::read_dir(&root) else {
        return Ok(0);
    };
    let mut removed = 0;
    for dir in dirs.flatten() {
        let Some(set_id) = dir.file_name().to_str().and_then(|n| n.parse::<i64>().ok()) else {
            continue;
        };
        let broadcast: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM ladder_games WHERE set_id = ? AND seen_a + seen_b + seen_other > 0",
        )
        .bind(set_id)
        .fetch_one(&state.db)
        .await?;
        if broadcast > 0 {
            continue;
        }
        let named: Vec<String> = sqlx::query_scalar(
            "SELECT replay_sha256 FROM ladder_games WHERE set_id = ?
             UNION SELECT replay_sha256 FROM ladder_uploads WHERE set_id = ?",
        )
        .bind(set_id)
        .bind(set_id)
        .fetch_all(&state.db)
        .await?;
        let Ok(files) = std::fs::read_dir(dir.path()) else {
            continue;
        };
        for f in files.flatten() {
            let name = f.file_name();
            let Some(sha) = name.to_str().and_then(|n| n.strip_suffix(".slp").or_else(|| n.strip_suffix(".slpz"))) else {
                continue;
            };
            let old = f
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age >= min_age);
            if !old || named.iter().any(|n| n == sha) {
                continue;
            }
            match std::fs::remove_file(f.path()) {
                Ok(()) => removed += 1,
                Err(e) => tracing::warn!(error = %e, set = set_id, "removing an orphaned ladder copy failed"),
            }
        }
    }
    if removed > 0 {
        tracing::info!(removed, "orphaned ladder copies removed");
    }
    Ok(removed)
}

/// Counts pending games that may count and finishes the set when someone has enough wins.
pub async fn settle(
    conn: &mut SqliteConnection,
    cfg: &LadderConfig,
    set_id: i64,
    now: i64,
) -> Result<(), sqlx::Error> {
    let set_state: String = sqlx::query_scalar("SELECT state FROM ladder_sets WHERE id = ?")
        .bind(set_id)
        .fetch_one(&mut *conn)
        .await?;
    if set_state != "active" {
        return Ok(());
    }
    type Pending = (i64, i64, i64, i64, i64, i64, i64, Option<i64>);
    let pending: Vec<Pending> = sqlx::query_as(
        "SELECT id, seen_a, seen_b, other_present, first_seen_at, uploaded_a, uploaded_b, confirmed_at
         FROM ladder_games WHERE set_id = ? AND state = 'pending' ORDER BY first_seen_at, id",
    )
    .bind(set_id)
    .fetch_all(&mut *conn)
    .await?;
    let vouched = if pending.iter().any(|p| p.5 == 1 || p.6 == 1) {
        super::upload::vouched(conn, set_id).await?
    } else {
        [false; 2]
    };
    for (id, seen_a, seen_b, other_present, first, up_a, up_b, confirmed) in pending {
        if up_a == 1 || up_b == 1 {
            // The game's own uploads (upload.rs). A side's copy is good when it is a broadcast,
            // or an upload whose uid is proven or vouched for (the other side's broadcast of the
            // same game vouches too).
            let ta = seen_a == 1 || (up_a == 1 && (vouched[0] || seen_b == 1));
            let tb = seen_b == 1 || (up_b == 1 && (vouched[1] || seen_a == 1));
            let held = !ta && !tb;
            sqlx::query("UPDATE ladder_games SET held = ? WHERE id = ?")
                .bind(i64::from(held))
                .bind(id)
                .execute(&mut *conn)
                .await?;
            if held {
                continue;
            }
            let verdict = if ta && tb {
                Some(None)
            } else if confirmed.is_some() {
                Some(Some("confirmed by the opponent"))
            } else if now - first >= cfg.lone_upload_secs {
                Some(Some("not disputed in time"))
            } else {
                None
            };
            if let Some(reason) = verdict {
                sqlx::query("UPDATE ladder_games SET state = 'counted', reason = ? WHERE id = ?")
                    .bind(reason)
                    .bind(id)
                    .execute(&mut *conn)
                    .await?;
            }
            continue;
        }
        // Counted at once: a copy from each stream, or a player's stream while the other
        // player was broadcasting too (the Launcher watches one of the two).
        let both = (seen_a == 1 && seen_b == 1) || (other_present == 1 && (seen_a == 1 || seen_b == 1));
        let waited = now - first >= cfg.one_sided_wait_secs;
        let verdict = if both {
            Some(("counted", None))
        } else {
            match cfg.one_sided {
                OneSided::Accept => Some(("counted", Some("one player's broadcast only"))),
                OneSided::Wait if waited => Some(("counted", Some("one player's broadcast only"))),
                OneSided::Reject if waited => Some((
                    "excluded",
                    Some("only one player's broadcast showed this game; replay it"),
                )),
                _ => None,
            }
        };
        if let Some((st, reason)) = verdict {
            sqlx::query("UPDATE ladder_games SET state = ?, reason = ? WHERE id = ?")
                .bind(st)
                .bind(reason)
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
    }
    // Number counted games in order and total the wins.
    let counted: Vec<(i64, Option<i64>)> = sqlx::query_as(
        "SELECT id, winner_side FROM ladder_games WHERE set_id = ? AND state = 'counted'
         ORDER BY first_seen_at, id",
    )
    .bind(set_id)
    .fetch_all(&mut *conn)
    .await?;
    let (mut wa, mut wb) = (0i64, 0i64);
    for (n, (id, w)) in counted.iter().enumerate() {
        sqlx::query("UPDATE ladder_games SET game_no = ? WHERE id = ?")
            .bind(i64::try_from(n).unwrap_or(0) + 1)
            .bind(id)
            .execute(&mut *conn)
            .await?;
        match w {
            Some(0) => wa += 1,
            Some(1) => wb += 1,
            _ => {}
        }
    }
    sqlx::query("UPDATE ladder_sets SET wins_a = ?, wins_b = ? WHERE id = ?")
        .bind(wa)
        .bind(wb)
        .bind(set_id)
        .execute(&mut *conn)
        .await?;
    // A bracket set's procedure: a new counted game starts the next game's steps.
    super::procedure::advance(conn, set_id, counted.len(), now).await?;
    super::procedure::review_counted(conn, set_id).await?;
    // A bracket set's (bracket.rs): its score, best of and end are the bracket's.
    let (bracket_set, best_of): (Option<i64>, i64) =
        sqlx::query_as("SELECT event_id, best_of FROM ladder_sets WHERE id = ?")
            .bind(set_id)
            .fetch_one(&mut *conn)
            .await?;
    let bracket_set = bracket_set.is_some();
    if bracket_set {
        super::bracket::score(conn, set_id, [wa, wb], now).await?;
    }
    // Disconnects follow Slippi: the leaver lost that game (counted above); two in one set
    // forfeit the set.
    let left: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT left_side, COUNT(*) FROM ladder_games
         WHERE set_id = ? AND state = 'counted' AND end_kind = 'left' AND left_side IS NOT NULL
         GROUP BY left_side",
    )
    .bind(set_id)
    .fetch_all(&mut *conn)
    .await?;
    if let Some((quitter, _)) = left.iter().find(|(_, n)| *n >= 2) {
        if bracket_set {
            super::bracket::finish(conn, set_id, *quitter == 1, "forfeit: two disconnects", now).await?;
            return super::upload::prove_vouched(conn, set_id, now).await;
        }
        super::rating::finish_set(conn, cfg, set_id, *quitter == 1, now).await?;
        sqlx::query("UPDATE ladder_sets SET reason = 'forfeit: two disconnects' WHERE id = ?")
            .bind(set_id)
            .execute(&mut *conn)
            .await?;
        return super::upload::prove_vouched(conn, set_id, now).await;
    }
    let need = if bracket_set { best_of / 2 + 1 } else { cfg.wins_needed() };
    if wa >= need || wb >= need {
        if bracket_set {
            super::bracket::finish(conn, set_id, wa >= need, "played", now).await?;
            return super::upload::prove_vouched(conn, set_id, now).await;
        }
        super::rating::finish_set(conn, cfg, set_id, wa >= need, now).await?;

        return super::upload::prove_vouched(conn, set_id, now).await;
    }
    // The set goes on. The between-games wait (owner Dec 6): the latest game was lost to a
    // disconnect, so the set waits for that player to come back for the next game (armed once per
    // dropped game, as soon as the game is in: a lone report of it still waits to be counted, and
    // the one who dropped may never report it); a later game ends the wait; past the deadline the
    // set is forfeited by the side that dropped.
    let last: Option<(i64, Option<String>, Option<i64>)> = sqlx::query_as(
        "SELECT id, end_kind, left_side FROM ladder_games
         WHERE set_id = ? AND state IN ('counted', 'pending')
         ORDER BY first_seen_at DESC, id DESC LIMIT 1",
    )
    .bind(set_id)
    .fetch_optional(&mut *conn)
    .await?;
    match last {
        Some((game, Some(kind), Some(side))) if kind == "left" => {
            sqlx::query(
                "UPDATE ladder_sets SET rejoin_by = ?, rejoin_side = ?, rejoin_game = ?
                 WHERE id = ? AND (rejoin_game IS NULL OR rejoin_game <> ?)",
            )
            .bind(now + REJOIN_SECS)
            .bind(side)
            .bind(game)
            .bind(set_id)
            .bind(game)
            .execute(&mut *conn)
            .await?;
        }
        Some((game, _, _)) => {
            sqlx::query("UPDATE ladder_sets SET rejoin_by = NULL WHERE id = ? AND rejoin_game IS NOT NULL AND rejoin_game <> ?")
                .bind(set_id)
                .bind(game)
                .execute(&mut *conn)
                .await?;
        }
        None => {}
    }
    let wait: Option<(i64, i64)> = sqlx::query_as(
        "SELECT rejoin_by, rejoin_side FROM ladder_sets WHERE id = ? AND rejoin_by IS NOT NULL AND rejoin_side IS NOT NULL",
    )
    .bind(set_id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((by, side)) = wait {
        if now >= by {
            return forfeit(conn, cfg, set_id, side, "forfeit: did not come back", now).await;
        }
    }
    Ok(())
}

/// A game the Launcher could not record cleanly (two watched broadcasts in one file). Noted on
/// the set of the broadcast's player as an excluded game, and posted, so the players replay it.
pub async fn lost(
    state: &AppState,
    broadcast: Option<&Broadcast>,
    reason: &str,
    now: i64,
) -> Result<(), sqlx::Error> {
    let Some(code) = broadcast.and_then(broadcast_code) else {
        tracing::warn!(%reason, "a game from an unknown broadcast was lost");
        return Ok(());
    };
    let mut tx = begin_write(&state.db).await?;
    let set: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM ladder_sets WHERE state = 'active' AND (code_a = ? OR code_b = ?)
         ORDER BY id DESC LIMIT 1",
    )
    .bind(&code)
    .bind(&code)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(set_id) = set else {
        return Ok(());
    };
    sqlx::query(
        "INSERT OR IGNORE INTO ladder_games (set_id, game_key, state, reason, first_seen_at, stage,
             char_a, char_b, last_frame, client, replay_sha256)
         VALUES (?, ?, 'excluded', ?, ?, 0, 0, 0, 0, '', '')",
    )
    .bind(set_id)
    .bind(format!("lost:{now}"))
    .bind(format!("not recorded ({reason}); replay it"))
    .bind(now)
    .execute(&mut *tx)
    .await?;
    super::posts::queue_for_set(
        &mut tx,
        set_id,
        &format!("Ladder set {set_id}: a game was not recorded; please replay it."),
        now,
    )
    .await?;
    tx.commit().await
}
