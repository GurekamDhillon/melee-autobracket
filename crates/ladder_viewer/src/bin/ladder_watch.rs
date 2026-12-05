//! `ladder-watch`: operator tool for the Launcher remote-control link.
//!
//! - `probe`: connect, print the broadcast list (counts only), disconnect. Watches nothing.
//! - `watch`: watch every broadcast and print one line per finished game; with `--copy-to`,
//!   copy each game's .slp there.
//! - `fake`: run a fake Launcher (tests and local runs) that plays .slp files as broadcasts.
//!
//! Prints no uids. Connect codes and names appear only with `--show-names`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use ladder_viewer::protocol::DEFAULT_PORT;
use ladder_viewer::{fake::FakeLauncher, ViewerConfig, ViewerEvent, WatchAll};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Connect, list broadcasts once, disconnect.
    Probe {
        #[arg(long, default_value_t = format!("ws://127.0.0.1:{DEFAULT_PORT}"))]
        url: String,
    },
    /// Watch every broadcast and report finished games.
    Watch {
        #[arg(long, default_value_t = format!("ws://127.0.0.1:{DEFAULT_PORT}"))]
        url: String,
        /// The Launcher's spectate folder; default: learned from the Launcher.
        #[arg(long)]
        spectate_dir: Option<PathBuf>,
        /// Copy each finished game's .slp here.
        #[arg(long)]
        copy_to: Option<PathBuf>,
        /// Print connect codes and display names (off by default).
        #[arg(long)]
        show_names: bool,
        /// Stop after this many games.
        #[arg(long)]
        games: Option<usize>,
    },
    /// Run a fake Launcher. Each `--broadcast id=CODE[,UID]` offers a broadcast whose games are the
    /// `--game id=FILE.slp` files given for it, in order.
    Fake {
        #[arg(long, default_value_t = DEFAULT_PORT)]
        port: u16,
        /// Where the fake writes games (its spectate folder).
        #[arg(long)]
        dir: PathBuf,
        #[arg(long = "broadcast")]
        broadcasts: Vec<String>,
        #[arg(long = "game")]
        games: Vec<String>,
        /// Milliseconds between a game's start and end.
        #[arg(long, default_value_t = 500)]
        game_ms: u64,
    },
}

#[tokio::main]
async fn main() -> anyhow_lite::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();
    match Cli::parse().cmd {
        Cmd::Probe { url } => probe(url).await,
        Cmd::Watch { url, spectate_dir, copy_to, show_names, games } => {
            watch(url, spectate_dir, copy_to, show_names, games).await
        }
        Cmd::Fake { port, dir, broadcasts, games, game_ms } => {
            fake(port, dir, broadcasts, games, game_ms).await
        }
    }
}

/// A tiny error alias, to keep the binary free of extra dependencies.
mod anyhow_lite {
    pub type Result = std::result::Result<(), Box<dyn std::error::Error>>;
}

async fn probe(url: String) -> anyhow_lite::Result {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::http::HeaderValue;
    use tokio_tungstenite::tungstenite::Message;
    ladder_viewer::check_url(&url)?;
    let mut req = url.as_str().into_client_request()?;
    req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_static(ladder_viewer::protocol::SUBPROTOCOL),
    );
    let (ws, _) = tokio_tungstenite::connect_async(req).await?;
    let (mut sink, mut stream) = ws.split();
    sink.send(Message::Text(r#"{"op":"list-broadcasts-request"}"#.into()))
        .await?;
    let deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => { println!("no broadcast list within 10 s"); break; }
            m = stream.next() => {
                let Some(Ok(Message::Text(t))) = m else { println!("connection ended"); break };
                match ladder_viewer::protocol::parse_message(&t)? {
                    Some(ladder_viewer::protocol::Message::SpectatingBroadcasts { spectating_broadcasts }) => {
                        println!("connected; launcher is watching {} broadcast(s)", spectating_broadcasts.len());
                    }
                    Some(ladder_viewer::protocol::Message::ListBroadcasts { broadcasts, err }) => {
                        match err {
                            Some(e) => println!("list-broadcasts error: {e}"),
                            None => println!("{} broadcast(s) offered", broadcasts.unwrap_or_default().len()),
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
    let _ = sink.close().await;
    Ok(())
}

async fn watch(
    url: String,
    spectate_dir: Option<PathBuf>,
    copy_to: Option<PathBuf>,
    show_names: bool,
    games: Option<usize>,
) -> anyhow_lite::Result {
    if let Some(d) = &copy_to {
        std::fs::create_dir_all(d)?;
    }
    let cfg = ViewerConfig::new(url, spectate_dir);
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(ladder_viewer::run(cfg, Arc::new(WatchAll), tx, stop_rx));
    let mut seen = 0;
    while let Some(ev) = rx.recv().await {
        match ev {
            ViewerEvent::Connected => println!("connected"),
            ViewerEvent::Disconnected { reason } => println!("disconnected: {reason}"),
            ViewerEvent::Broadcasts(_) => {}
            ViewerEvent::Watching(b) => {
                println!("watching broadcast {}", if show_names { b.name } else { short(&b.id) })
            }
            ViewerEvent::GameStarted { path, .. } => {
                println!("game started: {}", path.file_name().unwrap_or_default().to_string_lossy())
            }
            ViewerEvent::Warning(w) => println!("warning: {w}"),
            ViewerEvent::Game { broadcast, path, bytes } => {
                seen += 1;
                let from = broadcast.map_or("(missed while disconnected)".to_string(), |b| {
                    if show_names { b.name } else { short(&b.id) }
                });
                println!("game {seen} from {from}: {}", describe(&bytes, show_names));
                if let Some(d) = &copy_to {
                    let name = path.file_name().unwrap_or_default();
                    std::fs::write(d.join(name), &bytes)?;
                }
                if games.is_some_and(|n| seen >= n) {
                    break;
                }
            }
        }
    }
    let _ = stop_tx.send(true);
    let _ = task.await;
    Ok(())
}

fn short(id: &str) -> String {
    format!("#{}", &id[..id.len().min(6)])
}

fn describe(bytes: &[u8], show_names: bool) -> String {
    match replay::parse(bytes) {
        Err(e) => format!("unreadable ({e})"),
        Ok(f) => {
            let players: Vec<String> = f
                .players
                .iter()
                .map(|p| {
                    let who = f.online.iter().find(|o| o.port == p.port);
                    let tag = match who {
                        Some(o) if show_names && !o.code.is_empty() => format!(" {}", o.code),
                        Some(o) if !o.code.is_empty() => " (code)".into(),
                        _ => String::new(),
                    };
                    format!("P{} char {} {:?}{tag}", p.port, p.character, p.kind)
                })
                .collect();
            let end = f.end.as_ref().map_or("no game end".into(), |e| format!("end method {}", e.method));
            let winner = replay::winner_port(&f).map_or("no winner".into(), |p| format!("winner P{p}"));
            format!(
                "stage {}, {}, {} frames, {end}, {winner}, online match: {}",
                f.stage,
                players.join(" vs "),
                f.last_frame + 123,
                if f.match_id.is_some() { "yes" } else { "no" }
            )
        }
    }
}

async fn fake(
    port: u16,
    dir: PathBuf,
    broadcasts: Vec<String>,
    games: Vec<String>,
    game_ms: u64,
) -> anyhow_lite::Result {
    let mut launcher = FakeLauncher::start(port, &dir).await?;
    launcher.game_time = Duration::from_millis(game_ms);
    for (n, b) in broadcasts.iter().enumerate() {
        let (id, rest) = b.split_once('=').ok_or("--broadcast wants id=CODE[,UID]")?;
        let (code, uid) = rest
            .split_once(',')
            .map_or((rest, format!("fake-uid-{n}")), |(c, u)| (c, u.to_string()));
        launcher.add_broadcast(id, code, code, &uid);
    }
    for g in &games {
        let (id, file) = g.split_once('=').ok_or("--game wants id=FILE.slp")?;
        launcher.queue_game(id, std::fs::read(file)?);
    }
    println!("fake launcher on {} (spectate folder {})", launcher.url(), dir.display());
    tokio::signal::ctrl_c().await?;
    Ok(())
}
