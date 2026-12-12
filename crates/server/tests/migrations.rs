//! Migrations apply to databases made by earlier versions of the server.

use std::borrow::Cow;

use autobracket_server::db::{self, now_unix};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

/// A database at the 0001 schema with a running event, a set, a game and a queue item, then
/// opened by the current server: 0002 applies and gives the old rows sane values.
#[tokio::test]
async fn migration_0002_applies_to_a_populated_0001_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");

    let mut first = sqlx::migrate!("./migrations");
    assert!(first.migrations.len() >= 2, "expected 0001 and 0002");
    first.migrations = Cow::Owned(vec![first.migrations[0].clone()]);
    assert_eq!(first.migrations[0].version, 1);
    let opts = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
    first.run(&pool).await.unwrap();
    for sql in [
        "INSERT INTO players (key, tag, created_at) VALUES ('k0', 'Alice', 1), ('k1', 'Bob', 1)",
        "INSERT INTO events (id, name, format, ruleset_json, state, bracket_json, created_at)
         VALUES (1, 'Old', 'single_elim', '{}', 'running', NULL, 1)",
        "INSERT INTO entrants (event_id, player_key, seed, engine_build) VALUES (1, 'k0', 0, 'b'),
         (1, 'k1', 1, 'b')",
        "INSERT INTO sets (event_id, set_id, state, room_code, wins0, wins1)
         VALUES (1, 0, 'ready', 'AB12', 1, 0)",
        "INSERT INTO games (id, event_id, set_id, game_no, state, verdict_json, winner_slot,
                            first_upload_at, resim_json, verifier_build)
         VALUES (1, 1, 0, 1, 'counted', '\"Verified\"', 0, 1, '\"Match\"', 'old-build')",
        "INSERT INTO queue (id, event_id, set_id, game_id, reason, state, created_at)
         VALUES (1, 1, 0, NULL, 'Conflicted', 'open', 1)",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    pool.close().await;

    let before = now_unix();
    let pool = db::open(&path).await.unwrap();
    let (updated_at, decided_by, room_code): (Option<i64>, Option<String>, Option<String>) =
        sqlx::query_as("SELECT updated_at, decided_by, room_code FROM sets")
            .fetch_one(&pool)
            .await
            .unwrap();
    let updated_at = updated_at.expect("updated_at");
    assert!(
        updated_at >= before - 1 && updated_at <= now_unix() + 1,
        "{updated_at}"
    );
    assert_eq!(decided_by, None);
    assert_eq!(room_code.as_deref(), Some("AB12"));
    let (judged_at, build): (Option<i64>, Option<String>) =
        sqlx::query_as("SELECT judged_at, verifier_build FROM games")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(judged_at, None);
    assert_eq!(build.as_deref(), Some("old-build"));
    let detail: Option<String> = sqlx::query_scalar("SELECT detail FROM queue")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(detail, None);

    // Opening again is a no-op.
    pool.close().await;
    db::open(&path).await.unwrap();
}

/// A database at the 0002 schema with a game, a queue item and a verifier job, then opened by
/// the current server: 0003 adds the judging attempt count, the evidence and the no-show
/// reporter, and the indexes.
#[tokio::test]
async fn migration_0003_applies_to_a_populated_0002_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");

    let mut old = sqlx::migrate!("./migrations");
    assert!(old.migrations.len() >= 3, "expected 0001 to 0003");
    old.migrations = Cow::Owned(old.migrations[..2].to_vec());
    assert_eq!(old.migrations[1].version, 2);
    let opts = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
    old.run(&pool).await.unwrap();
    for sql in [
        "INSERT INTO events (id, name, format, ruleset_json, state, bracket_json, created_at)
         VALUES (1, 'Old', 'single_elim', '{}', 'running', NULL, 1)",
        "INSERT INTO sets (event_id, set_id, state, room_code, wins0, wins1, updated_at)
         VALUES (1, 0, 'review', NULL, 0, 0, 5)",
        "INSERT INTO games (id, event_id, set_id, game_no, state, verdict_json, first_upload_at,
                            judged_at)
         VALUES (1, 1, 0, 1, 'review', '\"Single\"', 1, 2)",
        "INSERT INTO queue (id, event_id, set_id, game_id, reason, state, created_at, detail)
         VALUES (1, 1, 0, 1, 'Single', 'open', 2, NULL),
                (2, 1, 0, NULL, 'no-show', 'open', 3, 'reported by slot 0 (A)')",
        "INSERT INTO resim_jobs (id, game_id, path, replay_last_frame, state)
         VALUES (1, 1, '/r.slp', 10, 'done')",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    pool.close().await;

    let pool = db::open(&path).await.unwrap();
    let (attempts, evidence, judged_at): (i64, Option<String>, Option<i64>) =
        sqlx::query_as("SELECT judge_attempts, evidence_json, judged_at FROM games")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((attempts, evidence, judged_at), (0, None, Some(2)));
    let reporters: Vec<(i64, Option<i64>, Option<String>)> =
        sqlx::query_as("SELECT id, reporter_slot, detail FROM queue ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        reporters,
        vec![
            (1, None, None),
            (2, None, Some("reported by slot 0 (A)".into()))
        ]
    );
    let indexes: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'index' AND name LIKE 'core_%' ORDER BY name",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        indexes,
        vec![
            "core_games_set",
            "core_games_state",
            "core_queue_state",
            "core_resim_jobs_state"
        ]
    );

    // Opening again is a no-op.
    pool.close().await;
    db::open(&path).await.unwrap();
}

/// A database at the 0004 schema with an event, then opened by the current server: 0005 adds
/// the start time and the description, both empty for the old row.
#[tokio::test]
async fn migration_0005_applies_to_a_populated_0004_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");

    let mut old = sqlx::migrate!("./migrations");
    assert!(old.migrations.len() >= 5, "expected 0001 to 0005");
    old.migrations = Cow::Owned(old.migrations[..4].to_vec());
    assert_eq!(old.migrations[3].version, 4);
    let opts = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
    old.run(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO events (id, name, format, ruleset_json, state, bracket_json, created_at)
         VALUES (1, 'Old', 'single_elim', '{}', 'signup', NULL, 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let pool = db::open(&path).await.unwrap();
    let (starts_at, description): (Option<i64>, Option<String>) =
        sqlx::query_as("SELECT starts_at, description FROM events")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((starts_at, description), (None, None));

    // Opening again is a no-op.
    pool.close().await;
    db::open(&path).await.unwrap();
}

/// A database at the 0005 schema with phase-1 data (players, an invite, a running event with
/// entrants, a set, a game and a queue item), then opened by the current server: 0006 adds
/// the identity tables and columns, and every old row is intact.
#[tokio::test]
async fn migration_0006_applies_to_a_populated_0005_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");

    let mut old = sqlx::migrate!("./migrations");
    assert!(old.migrations.len() >= 6, "expected 0001 to 0006");
    old.migrations = Cow::Owned(old.migrations[..5].to_vec());
    assert_eq!(old.migrations[4].version, 5);
    let opts = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
    old.run(&pool).await.unwrap();
    for sql in [
        "INSERT INTO players (key, tag, created_at) VALUES ('k0', 'Alice', 1), ('k1', 'Bob', 2)",
        "INSERT INTO invites (code, used_by) VALUES ('inv', 'k0')",
        "INSERT INTO events (id, name, format, ruleset_json, state, bracket_json, created_at,
                             starts_at, description)
         VALUES (1, 'Old', 'single_elim', '{}', 'running', NULL, 1, 100, 'weekly')",
        "INSERT INTO entrants (event_id, player_key, seed, engine_build) VALUES (1, 'k0', 0, 'b'),
         (1, 'k1', 1, 'b')",
        "INSERT INTO sets (event_id, set_id, state, room_code, wins0, wins1, updated_at)
         VALUES (1, 0, 'ready', 'AB12', 1, 0, 5)",
        "INSERT INTO games (id, event_id, set_id, game_no, state, verdict_json, winner_slot,
                            first_upload_at)
         VALUES (1, 1, 0, 1, 'counted', '\"Verified\"', 0, 1)",
        "INSERT INTO queue (id, event_id, set_id, game_id, reason, state, created_at)
         VALUES (1, 1, 0, NULL, 'Conflicted', 'open', 1)",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    pool.close().await;

    let pool = db::open(&path).await.unwrap();
    let players: Vec<(String, String, i64, Option<i64>)> =
        sqlx::query_as("SELECT key, tag, created_at, account_id FROM players ORDER BY key")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        players,
        vec![
            ("k0".into(), "Alice".into(), 1, None),
            ("k1".into(), "Bob".into(), 2, None)
        ]
    );
    let used_by: String = sqlx::query_scalar("SELECT used_by FROM invites")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(used_by, "k0");
    let entrants: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM entrants")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(entrants, 2);
    let set: (String, Option<String>, i64, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT state, room_code, wins0, ready0_at, ready1_at FROM sets WHERE set_id = 0",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(set, ("ready".into(), Some("AB12".into()), 1, None, None));
    let (description, games, queue): (Option<String>, i64, i64) = sqlx::query_as(
        "SELECT (SELECT description FROM events), (SELECT COUNT(*) FROM games),
                (SELECT COUNT(*) FROM queue)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (description.as_deref(), games, queue),
        (Some("weekly"), 1, 1)
    );
    for table in [
        "accounts",
        "account_tombstones",
        "discord_profiles",
        "player_keys",
        "link_codes",
        "audit_log",
        "stage_moves",
    ] {
        let n: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(n, 0, "{table}");
    }
    // One player per account.
    sqlx::query("INSERT INTO accounts (id, sub, created_at, last_seen_at) VALUES (1, 's', 1, 1)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE players SET account_id = 1 WHERE key = 'k0'")
        .execute(&pool)
        .await
        .unwrap();
    let second = sqlx::query("UPDATE players SET account_id = 1 WHERE key = 'k1'")
        .execute(&pool)
        .await;
    assert!(second.is_err(), "a second player for one account");

    // Opening again is a no-op.
    pool.close().await;
    db::open(&path).await.unwrap();
}

/// A database at the 0008 schema, then opened by the current server: 0009 adds the per-game
/// final damage and the recap and win% tables.
#[tokio::test]
async fn migration_0009_applies_on_0008_db() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");

    let mut old = sqlx::migrate!("./migrations");
    assert!(old.migrations.len() >= 9, "expected 0001 to 0009");
    old.migrations = Cow::Owned(old.migrations[..8].to_vec());
    assert_eq!(old.migrations[7].version, 8);
    let opts = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
    old.run(&pool).await.unwrap();
    pool.close().await;

    let pool = db::open(&path).await.unwrap();
    for col in ["damage_a", "damage_b"] {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('ladder_games') WHERE name = ? AND type = 'REAL' AND \"notnull\" = 0",
        )
        .bind(col)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1, "{col}");
    }
    let insert_recap = |scope: &'static str, share: &'static str| {
        sqlx::query(
            "INSERT INTO recaps (share_id, scope, subject_id, account_id, version, cards_json,
                                 created_at, updated_at) VALUES (?, ?, 1, 1, 1, '[]', 1, 1)",
        )
        .bind(share)
        .bind(scope)
    };
    insert_recap("game", "s1").execute(&pool).await.unwrap();
    assert!(insert_recap("game", "s2").execute(&pool).await.is_err(), "one recap per subject+account");
    assert!(insert_recap("round", "s3").execute(&pool).await.is_err(), "scope check");
    assert!(insert_recap("set", "s1").execute(&pool).await.is_err(), "share id unique");

    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pragma_table_info('game_winprob') WHERE name = 'swings_json' AND type = 'TEXT' AND \"notnull\" = 0",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 1, "swings_json");
    sqlx::query("INSERT INTO game_winprob (game_id, state, at) VALUES (1, 'unusable', 1)")
        .execute(&pool)
        .await
        .unwrap();
    let bad = sqlx::query("INSERT INTO game_winprob (game_id, state, at) VALUES (2, 'waiting', 1)")
        .execute(&pool)
        .await;
    assert!(bad.is_err(), "state check");

    // Opening again is a no-op.
    pool.close().await;
    db::open(&path).await.unwrap();
}

/// A database at the 0023 schema with a set and a game, then opened by the current server: 0024
/// adds the procedure move log and the per-set and per-game procedure columns, with defaults that
/// leave every existing set without a procedure.
#[tokio::test]
async fn migration_0024_applies_on_0023_db() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");
    let mut old = sqlx::migrate!("./migrations");
    let at = old.migrations.iter().position(|m| m.version == 24).expect("0024");
    old.migrations = Cow::Owned(old.migrations[..at].to_vec());
    assert_eq!(old.migrations.last().unwrap().version, 23);
    let opts = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
    let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
    old.run(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, created_at,
             last_activity_at) VALUES (7, 1, 1, 2, 'A#1', 'B#2', 3, 'active', 1, 1)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO ladder_games (set_id, game_key, state, first_seen_at, stage, char_a, char_b,
             last_frame, client, replay_sha256) VALUES (7, 'k', 'counted', 1, 31, 2, 20, 100, 'c', '')",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let pool = db::open(&path).await.unwrap();
    let row: (i64, i64, i64, Option<i64>, i64, i64, Option<String>) = sqlx::query_as(
        "SELECT proc_rev, proc_game, proc_since, proc_paused_at, proc_paused_total, proc_org_pause, proc_caps
         FROM ladder_sets WHERE id = 7",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row, (0, 0, 0, None, 0, 0, None));
    let game: (Option<i64>, Option<String>, i64, i64) =
        sqlx::query_as("SELECT proc_game, proc_flag, keep_a, keep_b FROM ladder_games WHERE set_id = 7")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(game, (None, None, 0, 0));
    let insert = |seq: i64, by: &'static str| {
        sqlx::query(
            "INSERT INTO procedure_moves (ladder_set, game_no, seq, slot, kind, value, by, at, clock)
             VALUES (7, 1, ?, 0, 'strike', 31, ?, 10, 10)",
        )
        .bind(seq)
        .bind(by)
    };
    insert(0, "player").execute(&pool).await.unwrap();
    assert!(insert(0, "auto").execute(&pool).await.is_err(), "one move per seq");
    assert!(insert(1, "someone").execute(&pool).await.is_err(), "by check");
}

/// A database at the 0025 schema with an opened card in a collection, then opened by the current
/// server: 0026 keeps the card as a player card and lets the collection hold move cards beside it.
#[tokio::test]
async fn migration_0026_keeps_the_collection_as_player_cards() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");

    let mut old = sqlx::migrate!("./migrations");
    let at = old.migrations.iter().position(|m| m.version == 26).expect("0026");
    old.migrations = Cow::Owned(old.migrations[..at].to_vec());
    assert_eq!(old.migrations.last().unwrap().version, 25);
    let opts = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
    let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
    old.run(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO card_collection (account_id, card_account, season_id, count, rarity, foil, first_at, last_at)
         VALUES (1, 2, 3, 2, 'rare', 1, 10, 20)",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let pool = db::open(&path).await.unwrap();
    let row: (String, i64, i64, String, i64, String, bool, i64, i64) = sqlx::query_as(
        "SELECT card_kind, card_account, season_id, card_ref, count, rarity, foil, first_at, last_at FROM card_collection
         WHERE account_id = 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row, ("player".to_owned(), 2, 3, String::new(), 2, "rare".to_owned(), true, 10, 20));
    let insert = |kind: &'static str, r: &'static str| {
        sqlx::query(
            "INSERT INTO card_collection (account_id, card_kind, card_account, season_id, card_ref, count, rarity,
                 first_at, last_at) VALUES (1, ?, 2, 3, ?, 1, 'common', 1, 1)",
        )
        .bind(kind)
        .bind(r)
    };
    insert("move", "fox/shine").execute(&pool).await.unwrap();
    insert("whiff", "fox/shine").execute(&pool).await.unwrap();
    assert!(insert("move", "fox/shine").execute(&pool).await.is_err(), "one row per card");
    assert!(insert("badge", "fox/shine").execute(&pool).await.is_err(), "kind check");
    sqlx::query("INSERT INTO pack_pity (account_id, since_ultra) VALUES (1, 0)").execute(&pool).await.unwrap();

    // Opening again is a no-op.
    pool.close().await;
    db::open(&path).await.unwrap();
}

/// A database at the 0031 schema with a ready card clip (and a not-exact engine) of moment 17,
/// then opened by the current server: 0042 moves it into `clip_jobs` as a `card` job whose id is
/// the moment id (so its file name is already `<job>-<sha12>.mp4`), and drops the old tables.
#[tokio::test]
async fn migration_0042_moves_card_clips_into_clip_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");
    let mut old = sqlx::migrate!("./migrations");
    let at = old.migrations.iter().position(|m| m.version > 31).expect("a migration after 0031");
    old.migrations = Cow::Owned(old.migrations[..at].to_vec());
    assert_eq!(old.migrations.last().unwrap().version, 31);
    let opts = SqliteConnectOptions::new().filename(&path).create_if_missing(true);
    let pool = SqlitePoolOptions::new().connect_with(opts).await.unwrap();
    old.run(&pool).await.unwrap();
    for sql in [
        "INSERT INTO accounts (id, sub, created_at, last_seen_at) VALUES (1, 's1', 1, 1), (2, 's2', 1, 1)",
        "INSERT INTO ladder_seasons (id, name, started_at) VALUES (1, 'Season 1', 1)",
        "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, wins_a, wins_b, winner,
             created_at, last_activity_at, ended_at) VALUES (1, 1, 1, 2, 'A#1', 'B#2', 3, 'done', 2, 0, 1, 1, 1, 1)",
        "INSERT INTO ladder_games (id, set_id, game_key, game_no, state, first_seen_at, stage, char_a, char_b,
             last_frame, client, replay_sha256) VALUES (2, 1, 'g2', 1, 'counted', 1, 31, 0, 2, 3600, 'test', 'x')",
        "INSERT INTO card_moments (id, game_id, side, account_id, season_id, frame, move, value, kill, created_at)
             VALUES (17, 2, 0, 1, 1, 5, 'knee', 120, 1, 1)",
        "INSERT INTO card_clips (moment_id, card_account, season_id, game_id, side, event_frame, from_frame, to_frame,
             state, attempts, engine, file, sha256, bytes, created_at, updated_at)
             VALUES (17, 1, 1, 2, 0, 5, 0, 100, 'ready', 1, 'e1', '17-abababababab.mp4', 'ab', 10, 1, 2)",
        "INSERT INTO card_clip_engines (moment_id, engine, created_at) VALUES (17, 'e0', 1)",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    pool.close().await;

    let pool = db::open(&path).await.unwrap();
    let (id, kind, r, prio, file): (i64, String, i64, i64, String) =
        sqlx::query_as("SELECT id, job_kind, ref_id, prio, file FROM clip_jobs").fetch_one(&pool).await.unwrap();
    assert_eq!((id, kind.as_str(), r, prio, file.as_str()), (17, "card", 17, 2, "17-abababababab.mp4"));
    let rest: (i64, i64, i64, i64, i64, String, i64, String, Option<String>) = sqlx::query_as(
        "SELECT card_account, season_id, game_id, side, event_frame, state, attempts, engine, poster FROM clip_jobs",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(rest, (1, 1, 2, 0, 5, "ready".to_owned(), 1, "e1".to_owned(), None));
    let e: Vec<(i64, String)> =
        sqlx::query_as("SELECT job_id, engine FROM clip_job_engines").fetch_all(&pool).await.unwrap();
    assert_eq!(e, vec![(17, "e0".to_owned())]);
    let gone: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('card_clips','card_clip_engines')")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(gone, 0);
    sqlx::query("DELETE FROM card_moments WHERE id = 17").execute(&pool).await.unwrap();
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM clip_jobs").fetch_one(&pool).await.unwrap(), 0);
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM clip_job_engines").fetch_one(&pool).await.unwrap(), 0);

    // Opening again is a no-op.
    pool.close().await;
    db::open(&path).await.unwrap();
}
