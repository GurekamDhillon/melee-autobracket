//! The viewer against the fake Launcher: listing, watching, game files, reconnects.

use std::sync::Arc;
use std::time::Duration;

use ladder_viewer::fake::FakeLauncher;
use ladder_viewer::protocol::Request;
use ladder_viewer::{ViewerConfig, ViewerEvent, WatchAll};
use replay::testkit::SlpBuilder;
use replay::PlayerKind;
use tokio::sync::{mpsc, watch};

fn game(seed: u32) -> Vec<u8> {
    SlpBuilder::new()
        .player(1, 2, PlayerKind::Human)
        .player(2, 20, PlayerKind::Human)
        .online(1, "One", "TEST#001", "uid-1")
        .online(2, "Two", "TEST#002", "uid-2")
        .seed(seed)
        .frame(100, 1, 4, 0.0)
        .frame(100, 2, 0, 80.0)
        .end(2, None)
        .build()
}

struct Run {
    rx: mpsc::Receiver<ViewerEvent>,
    _stop: watch::Sender<bool>,
}

fn start(fake: &FakeLauncher, cfg_edit: impl FnOnce(&mut ViewerConfig), policy: Arc<dyn ladder_viewer::WatchPolicy>) -> Run {
    let mut cfg = ViewerConfig::new(fake.url(), Some(fake.spectate_dir().to_path_buf()));
    cfg.list_interval = Duration::from_millis(50);
    cfg.reconnect_min = Duration::from_millis(50);
    cfg.reconnect_max = Duration::from_millis(200);
    cfg_edit(&mut cfg);
    let (tx, rx) = mpsc::channel(64);
    let (stop, stop_rx) = watch::channel(false);
    tokio::spawn(ladder_viewer::run(cfg, policy, tx, stop_rx));
    Run { rx, _stop: stop }
}

async fn next_game(rx: &mut mpsc::Receiver<ViewerEvent>) -> (Option<ladder_viewer::Broadcast>, Vec<u8>) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let ev = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .expect("timed out waiting for a game")
            .expect("viewer ended");
        if let ViewerEvent::Game { broadcast, bytes, .. } = ev {
            return (broadcast, bytes);
        }
    }
}

#[tokio::test]
async fn watches_every_broadcast_and_reports_games() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeLauncher::start(0, dir.path().join("Spectate")).await.unwrap();
    fake.set_unique_names(true);
    fake.add_broadcast("b1", "TEST#001", "One", "uid-1");
    fake.add_broadcast("b2", "TEST#002", "Two", "uid-2");
    fake.queue_game("b1", game(1));
    fake.queue_game("b2", game(1));
    let mut run = start(&fake, |_| {}, Arc::new(WatchAll));
    let mut from = Vec::new();
    for _ in 0..2 {
        let (b, bytes) = next_game(&mut run.rx).await;
        assert_eq!(bytes, game(1));
        from.push(b.unwrap().broadcaster.uid);
    }
    from.sort();
    assert_eq!(from, ["uid-1", "uid-2"]);
    assert_eq!(fake.watching(), ["b1", "b2"]);
}

#[tokio::test]
async fn policy_limits_what_is_watched_and_ended_broadcasts_are_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeLauncher::start(0, dir.path().join("Spectate")).await.unwrap();
    fake.add_broadcast("b1", "TEST#001", "One", "uid-1");
    fake.add_broadcast("b9", "OTHR#999", "Other", "uid-9");
    let policy = Arc::new(|b: &ladder_viewer::Broadcast, _: &[ladder_viewer::Broadcast]| b.name.starts_with("TEST#"));
    let mut run = start(&fake, |_| {}, policy);
    fake.queue_game("b1", game(2));
    let _ = next_game(&mut run.rx).await;
    assert_eq!(fake.watching(), ["b1"]);
    fake.remove_broadcast("b1");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(fake
        .requests()
        .contains(&Request::StopBroadcast { broadcast_id: "b1".into() }));
}

#[tokio::test]
async fn reconnects_and_reports_games_that_ended_while_disconnected() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeLauncher::start(0, dir.path().join("Spectate")).await.unwrap();
    // Two games within a second on one broadcast: real games last minutes, so keep names apart.
    fake.set_unique_names(true);
    fake.add_broadcast("b1", "TEST#001", "One", "uid-1");
    fake.queue_game("b1", game(3));
    let mut run = start(&fake, |c| c.reconnect_min = Duration::from_millis(400), Arc::new(WatchAll));
    let (_, first) = next_game(&mut run.rx).await;
    assert_eq!(first, game(3));

    // The Launcher restarts; its watch survives (the fake keeps none, the viewer re-asks).
    fake.kick();
    tokio::time::sleep(Duration::from_millis(150)).await;
    // A game is written while nobody is connected: re-watched only after reconnecting, so
    // simulate the Launcher having finished one on disk meanwhile.
    std::fs::write(fake.spectate_dir().join("Game_missed.slp"), game(4)).unwrap();
    let (b, bytes) = next_game(&mut run.rx).await;
    assert_eq!(bytes, game(4));
    assert!(b.is_none(), "a file found by the scan has no known broadcast");

    fake.queue_game("b1", game(5));
    let (b, bytes) = next_game(&mut run.rx).await;
    assert_eq!(bytes, game(5));
    assert_eq!(b.unwrap().id, "b1");
}

#[tokio::test]
async fn closed_dolphin_is_not_rewatched_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeLauncher::start(0, dir.path().join("Spectate")).await.unwrap();
    fake.add_broadcast("b1", "TEST#001", "One", "uid-1");
    let _run = start(&fake, |c| c.rewatch_after = Duration::from_secs(60), Arc::new(WatchAll));
    for _ in 0..100 {
        if fake.watching() == ["b1"] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(fake.watching(), ["b1"]);
    fake.close_dolphin("b1");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(fake.watching().is_empty());
    let asks = fake
        .requests()
        .iter()
        .filter(|r| matches!(r, Request::SpectateBroadcast { .. }))
        .count();
    assert_eq!(asks, 1);
}

#[tokio::test]
async fn second_client_is_refused_like_the_launcher() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeLauncher::start(0, dir.path().join("Spectate")).await.unwrap();
    let mut run = start(&fake, |_| {}, Arc::new(WatchAll));
    loop {
        if let Some(ViewerEvent::Connected) = run.rx.recv().await {
            break;
        }
    }
    let mut req = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
        fake.url().as_str(),
    )
    .unwrap();
    req.headers_mut()
        .insert("Sec-WebSocket-Protocol", "spectate-protocol".parse().unwrap());
    assert!(tokio_tungstenite::connect_async(req).await.is_err());
}

/// The real-test failure (Dec 4): both players' broadcasts of one game, watched at once, start
/// in the same second; the Launcher writes both into one file. The viewer reports the game as
/// lost (never as a game) for both broadcasts.
#[tokio::test]
async fn two_broadcasts_of_one_game_collide_in_one_file_and_are_reported_lost() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeLauncher::start(0, dir.path().join("Spectate")).await.unwrap();
    fake.set_game_time(Duration::from_millis(300));
    fake.add_broadcast("b1", "TEST#001", "One", "uid-1");
    fake.add_broadcast("b2", "TEST#002", "Two", "uid-2");
    let mut run = start(&fake, |_| {}, Arc::new(WatchAll));
    for _ in 0..200 {
        if fake.watching().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Same game, slightly different copies (as two real streams are).
    let mut other = game(9);
    other.extend_from_slice(&[0u8; 7]);
    // Start both in the same second.
    loop {
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_millis();
        if ms < 500 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    fake.queue_game("b1", game(9));
    fake.queue_game("b2", other);
    let mut lost = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while lost < 2 {
        let ev = tokio::time::timeout_at(deadline, run.rx.recv()).await.expect("timed out").unwrap();
        match ev {
            ViewerEvent::Lost { .. } => lost += 1,
            ViewerEvent::Game { .. } => panic!("a clashed file was reported as a game"),
            _ => {}
        }
    }
    let files: Vec<_> = std::fs::read_dir(fake.spectate_dir()).unwrap().collect();
    assert_eq!(files.len(), 1, "both streams wrote one file");
}

/// A policy that picks one broadcast of a pair avoids the clash, and switching the pick
/// between games moves the watch without cutting a game.
#[tokio::test]
async fn one_broadcast_per_pair_and_switching_between_games() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeLauncher::start(0, dir.path().join("Spectate")).await.unwrap();
    fake.set_game_time(Duration::from_millis(200));
    fake.add_broadcast("b1", "TEST#001", "One", "uid-1");
    fake.add_broadcast("b2", "TEST#002", "Two", "uid-2");
    let pick = Arc::new(std::sync::Mutex::new("b1".to_string()));
    let p = pick.clone();
    let policy = Arc::new(move |b: &ladder_viewer::Broadcast, _: &[ladder_viewer::Broadcast]| {
        *p.lock().unwrap() == b.id
    });
    let mut run = start(&fake, |_| {}, policy);
    fake.queue_game("b1", game(10));
    let (b, _) = next_game(&mut run.rx).await;
    assert_eq!(b.unwrap().id, "b1");
    assert_eq!(fake.watching(), ["b1"]);
    // Switch: b1 is stopped (between games) and b2 watched.
    *pick.lock().unwrap() = "b2".into();
    for _ in 0..200 {
        if fake.watching() == ["b2"] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(fake.watching(), ["b2"]);
    // The next game starts in a later second (real games last minutes; names are by second).
    tokio::time::sleep(Duration::from_millis(1100)).await;
    fake.queue_game("b2", game(10));
    let (b, _) = next_game(&mut run.rx).await;
    assert_eq!(b.unwrap().id, "b2");
    assert_eq!(fake.watching(), ["b2"]);
    assert!(fake.requests().contains(&Request::StopBroadcast { broadcast_id: "b1".into() }));
}
