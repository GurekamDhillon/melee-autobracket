//! A stand-in for Slippi Launcher's Spectate Remote Control, for tests and local runs.
//!
//! It speaks the same protocol ([`crate::protocol`]) on a loopback port, accepts one client at a
//! time (like the Launcher), offers the broadcasts it is given, and when asked to watch one,
//! "plays" that broadcast's queued games: it writes each .slp into its spectate folder (first a
//! partial file with a `new-file-event`, then the whole file with a `game-end-event`). A game
//! that ends while no client is connected is still written, as the Launcher would.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, Notify};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request as HsRequest, Response as HsResponse};
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::protocol::{Broadcast, Broadcaster, Message, OpenBroadcast, Request, SUBPROTOCOL};

#[derive(Default)]
struct Inner {
    broadcasts: Vec<Broadcast>,
    queued: HashMap<String, VecDeque<Vec<u8>>>,
    /// broadcast id -> (dolphin id, file being written)
    watching: HashMap<String, (String, Option<PathBuf>)>,
    client: Option<mpsc::UnboundedSender<Message>>,
    requests: Vec<Request>,
    next_dolphin: u32,
    next_file: u32,
    /// Bumped to drop the current client.
    kick: u32,
}

/// A running fake Launcher. Dropping it stops nothing on its own: tests end with the runtime.
#[derive(Clone)]
pub struct FakeLauncher {
    addr: SocketAddr,
    dir: PathBuf,
    inner: Arc<Mutex<Inner>>,
    wake: Arc<Notify>,
    kicked: Arc<Notify>,
    /// Delay between a game's new-file and game-end events.
    pub game_time: Duration,
}

impl FakeLauncher {
    /// Starts on `127.0.0.1:port` (0 picks a free port), writing games into `dir`.
    pub async fn start(port: u16, dir: impl Into<PathBuf>) -> std::io::Result<Self> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir)?;
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        let fake = FakeLauncher {
            addr: listener.local_addr()?,
            dir,
            inner: Arc::default(),
            wake: Arc::new(Notify::new()),
            kicked: Arc::new(Notify::new()),
            game_time: Duration::from_millis(50),
        };
        let accept = fake.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let f = accept.clone();
                tokio::spawn(async move { f.serve(tcp).await });
            }
        });
        let player = fake.clone();
        tokio::spawn(async move { player.play_loop().await });
        Ok(fake)
    }

    pub fn url(&self) -> String {
        format!("ws://{}", self.addr)
    }

    pub fn spectate_dir(&self) -> &Path {
        &self.dir
    }

    /// Offers a broadcast. `name` is the broadcast name (a connect code for Launcher
    /// broadcasts); `display` and `uid` are the broadcaster's.
    pub fn add_broadcast(&self, id: &str, name: &str, display: &str, uid: &str) {
        let mut i = self.inner.lock().unwrap();
        i.broadcasts.retain(|b| b.id != id);
        i.broadcasts.push(Broadcast {
            id: id.into(),
            name: name.into(),
            broadcaster: Broadcaster { name: display.into(), uid: uid.into() },
        });
        drop(i);
        self.wake.notify_one();
    }

    /// Ends a broadcast (it leaves the list; a watch of it stops).
    pub fn remove_broadcast(&self, id: &str) {
        let mut i = self.inner.lock().unwrap();
        i.broadcasts.retain(|b| b.id != id);
        i.watching.remove(id);
    }

    /// Queues a game on a broadcast; it is played once the broadcast is watched.
    pub fn queue_game(&self, broadcast_id: &str, slp: Vec<u8>) {
        self.inner
            .lock()
            .unwrap()
            .queued
            .entry(broadcast_id.into())
            .or_default()
            .push_back(slp);
        self.wake.notify_one();
    }

    /// Drops the connected client, as a Launcher restart would.
    pub fn kick(&self) {
        let mut i = self.inner.lock().unwrap();
        i.kick += 1;
        i.client = None;
        i.watching.clear();
        drop(i);
        self.kicked.notify_waiters();
    }

    /// Closes a broadcast's playback Dolphin (the user closed the window).
    pub fn close_dolphin(&self, broadcast_id: &str) {
        let mut i = self.inner.lock().unwrap();
        if let Some((dolphin, _)) = i.watching.remove(broadcast_id) {
            if let Some(c) = &i.client {
                let _ = c.send(Message::DolphinClosed { dolphin_id: dolphin });
            }
        }
    }

    /// Requests received so far.
    pub fn requests(&self) -> Vec<Request> {
        self.inner.lock().unwrap().requests.clone()
    }

    /// Broadcast ids being watched.
    pub fn watching(&self) -> Vec<String> {
        let mut v: Vec<String> = self.inner.lock().unwrap().watching.keys().cloned().collect();
        v.sort();
        v
    }

    /// Games still queued on a broadcast.
    pub fn queued(&self, broadcast_id: &str) -> usize {
        self.inner
            .lock()
            .unwrap()
            .queued
            .get(broadcast_id)
            .map_or(0, VecDeque::len)
    }

    fn send(&self, m: Message) {
        if let Some(c) = &self.inner.lock().unwrap().client {
            let _ = c.send(m);
        }
    }

    async fn serve(&self, tcp: tokio::net::TcpStream) {
        let busy = self.inner.lock().unwrap().client.is_some();
        let callback = |req: &HsRequest, mut resp: HsResponse| -> Result<HsResponse, ErrorResponse> {
            let wants = req
                .headers()
                .get_all("Sec-WebSocket-Protocol")
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(','))
                .any(|p| p.trim() == SUBPROTOCOL);
            if busy || !wants {
                let mut e = ErrorResponse::new(Some("rejected".into()));
                *e.status_mut() = StatusCode::FORBIDDEN;
                return Err(e);
            }
            resp.headers_mut()
                .insert("Sec-WebSocket-Protocol", HeaderValue::from_static(SUBPROTOCOL));
            Ok(resp)
        };
        let Ok(ws) = tokio_tungstenite::accept_hdr_async(tcp, callback).await else {
            return;
        };
        let (mut sink, mut stream) = ws.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
        let kick_at = {
            let mut i = self.inner.lock().unwrap();
            if i.client.is_some() {
                return;
            }
            i.client = Some(tx.clone());
            let open = i
                .watching
                .iter()
                .map(|(b, (d, f))| OpenBroadcast {
                    broadcast_id: b.clone(),
                    dolphin_id: d.clone(),
                    file_path: f.as_ref().map(|p| p.display().to_string()),
                })
                .collect();
            let _ = tx.send(Message::SpectatingBroadcasts { spectating_broadcasts: open });
            i.kick
        };
        loop {
            let kicked = self.kicked.notified();
            tokio::select! {
                _ = kicked => {
                    if self.inner.lock().unwrap().kick != kick_at { break; }
                }
                m = rx.recv() => {
                    let Some(m) = m else { break };
                    let text = serde_json::to_string(&m).expect("encodes");
                    if sink.send(WsMessage::Text(text.into())).await.is_err() { break; }
                }
                m = stream.next() => {
                    let text = match m {
                        Some(Ok(WsMessage::Text(t))) => t.to_string(),
                        Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                        Some(Ok(_)) => continue,
                    };
                    match serde_json::from_str::<Request>(&text) {
                        Ok(r) => self.request(r),
                        Err(_) => {
                            let op = serde_json::from_str::<serde_json::Value>(&text)
                                .ok()
                                .and_then(|v| v.get("op").and_then(|o| o.as_str()).map(String::from))
                                .unwrap_or_default();
                            let echo = serde_json::json!({"op": op, "err": "unknown op"});
                            let _ = sink.send(WsMessage::Text(echo.to_string().into())).await;
                        }
                    }
                }
            }
        }
        let _ = sink.close().await;
        let mut i = self.inner.lock().unwrap();
        if i.kick == kick_at {
            i.client = None;
        }
    }

    fn request(&self, r: Request) {
        let mut i = self.inner.lock().unwrap();
        i.requests.push(r.clone());
        let reply = match r {
            Request::ListBroadcasts => Message::ListBroadcasts {
                broadcasts: Some(i.broadcasts.clone()),
                err: None,
            },
            Request::SpectateBroadcast { broadcast_id, dolphin_id } => {
                if !i.broadcasts.iter().any(|b| b.id == broadcast_id) {
                    Message::SpectateBroadcast {
                        broadcast_id: None,
                        dolphin_id: None,
                        path: None,
                        err: Some("broadcast not found".into()),
                    }
                } else {
                    let dolphin = match (dolphin_id, i.watching.get(&broadcast_id)) {
                        (_, Some((d, _))) => d.clone(),
                        (Some(d), None) => d,
                        (None, None) => {
                            i.next_dolphin += 1;
                            format!("spectate-remote{}", i.next_dolphin)
                        }
                    };
                    i.watching.insert(broadcast_id.clone(), (dolphin.clone(), None));
                    self.wake.notify_one();
                    Message::SpectateBroadcast {
                        broadcast_id: Some(broadcast_id),
                        dolphin_id: Some(dolphin),
                        path: Some(self.dir.display().to_string()),
                        err: None,
                    }
                }
            }
            Request::StopBroadcast { broadcast_id } => {
                i.watching.remove(&broadcast_id);
                Message::StopBroadcast { broadcast_id: Some(broadcast_id), err: None }
            }
        };
        if let Some(c) = &i.client {
            let _ = c.send(reply);
        }
    }

    /// Plays queued games of watched broadcasts, one at a time per broadcast.
    async fn play_loop(&self) {
        loop {
            let next = {
                let mut i = self.inner.lock().unwrap();
                let ids: Vec<String> = i.watching.keys().cloned().collect();
                let mut found = None;
                for id in ids {
                    if let Some(game) = i.queued.get_mut(&id).and_then(VecDeque::pop_front) {
                        i.next_file += 1;
                        let path = self.dir.join(format!("Game_fake_{:04}.slp", i.next_file));
                        let dolphin = i.watching[&id].0.clone();
                        i.watching.get_mut(&id).unwrap().1 = Some(path.clone());
                        found = Some((id, dolphin, path, game));
                        break;
                    }
                }
                found
            };
            let Some((id, dolphin, path, game)) = next else {
                tokio::select! {
                    _ = self.wake.notified() => {}
                    _ = tokio::time::sleep(Duration::from_millis(100)) => {}
                }
                continue;
            };
            let half = game.len() / 2;
            let _ = std::fs::write(&path, &game[..half]);
            self.send(Message::NewFile {
                broadcast_id: id.clone(),
                dolphin_id: dolphin.clone(),
                file_path: path.display().to_string(),
            });
            tokio::time::sleep(self.game_time).await;
            let _ = std::fs::write(&path, &game);
            {
                let mut i = self.inner.lock().unwrap();
                if let Some(w) = i.watching.get_mut(&id) {
                    w.1 = None;
                }
            }
            self.send(Message::GameEnd {
                broadcast_id: id,
                dolphin_id: dolphin,
                file_path: path.display().to_string(),
            });
        }
    }
}
