//! The message shapes of Slippi Launcher's Spectate Remote Control API (Launcher setting
//! "Spectate Remote Control", default port 49809, WebSocket subprotocol `spectate-protocol`,
//! loopback only, one client at a time). Written from the documented message shapes; no
//! Launcher code is used.
//!
//! Requests (client to Launcher), JSON with an `op`:
//! - `list-broadcasts-request` {}
//! - `spectate-broadcast-request` {broadcastId, dolphinId?}
//! - `stop-broadcast-request` {broadcastId}
//!
//! Messages (Launcher to client):
//! - `spectating-broadcasts-event` {spectatingBroadcasts: [{broadcastId, dolphinId, filePath?}]}
//!   once, right after the connection opens
//! - `list-broadcasts-response` {broadcasts: [BroadcasterItem]} or {err}, also unsolicited
//!   whenever the Launcher's list refreshes
//! - `spectate-broadcast-response` {broadcastId, dolphinId, path} or {err}
//! - `stop-broadcast-response` {broadcastId} or {err}
//! - `new-file-event` {broadcastId, dolphinId, filePath}: a game started, its .slp is being written
//! - `game-end-event` {broadcastId, dolphinId, filePath}: that .slp is complete
//! - `dolphin-closed-event` {dolphinId}: a playback Dolphin closed (its broadcast is no longer watched)
//! - `{op, err: "unknown op"}` for an op the Launcher does not know

use serde::{Deserialize, Serialize};

/// The WebSocket subprotocol both sides must name.
pub const SUBPROTOCOL: &str = "spectate-protocol";
/// The Launcher's default remote-control port.
pub const DEFAULT_PORT: u16 = 49809;

/// The broadcaster of a broadcast, as Slippi reports it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Broadcaster {
    pub name: String,
    pub uid: String,
}

/// One broadcast offered to the Launcher's account (a `BroadcasterItem`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Broadcast {
    pub id: String,
    /// The broadcast's name (the broadcaster's connect code for Slippi Launcher broadcasts).
    pub name: String,
    pub broadcaster: Broadcaster,
}

/// A broadcast the Launcher is already watching.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenBroadcast {
    pub broadcast_id: String,
    pub dolphin_id: String,
    #[serde(default)]
    pub file_path: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "op")]
pub enum Request {
    #[serde(rename = "list-broadcasts-request")]
    ListBroadcasts,
    #[serde(rename = "spectate-broadcast-request", rename_all = "camelCase")]
    SpectateBroadcast {
        broadcast_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dolphin_id: Option<String>,
    },
    #[serde(rename = "stop-broadcast-request", rename_all = "camelCase")]
    StopBroadcast { broadcast_id: String },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "op")]
pub enum Message {
    #[serde(rename = "spectating-broadcasts-event", rename_all = "camelCase")]
    SpectatingBroadcasts {
        spectating_broadcasts: Vec<OpenBroadcast>,
    },
    #[serde(rename = "list-broadcasts-response")]
    ListBroadcasts {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        broadcasts: Option<Vec<Broadcast>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        err: Option<String>,
    },
    #[serde(rename = "spectate-broadcast-response", rename_all = "camelCase")]
    SpectateBroadcast {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        broadcast_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dolphin_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        err: Option<String>,
    },
    #[serde(rename = "stop-broadcast-response", rename_all = "camelCase")]
    StopBroadcast {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        broadcast_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        err: Option<String>,
    },
    #[serde(rename = "new-file-event", rename_all = "camelCase")]
    NewFile {
        broadcast_id: String,
        dolphin_id: String,
        file_path: String,
    },
    #[serde(rename = "game-end-event", rename_all = "camelCase")]
    GameEnd {
        broadcast_id: String,
        dolphin_id: String,
        file_path: String,
    },
    #[serde(rename = "dolphin-closed-event", rename_all = "camelCase")]
    DolphinClosed { dolphin_id: String },
}

/// Parses a Launcher message. `Ok(None)` for a well-formed JSON object with an op this
/// client does not know (including an `unknown op` error echo), so new Launcher events never
/// break the connection.
pub fn parse_message(text: &str) -> Result<Option<Message>, serde_json::Error> {
    let value: serde_json::Value = serde_json::from_str(text)?;
    match serde_json::from_value::<Message>(value.clone()) {
        Ok(m) => Ok(Some(m)),
        Err(e) => {
            if value.get("op").and_then(|o| o.as_str()).is_some() {
                Ok(None)
            } else {
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_shapes() {
        assert_eq!(
            serde_json::to_string(&Request::ListBroadcasts).unwrap(),
            r#"{"op":"list-broadcasts-request"}"#
        );
        assert_eq!(
            serde_json::to_string(&Request::SpectateBroadcast {
                broadcast_id: "b1".into(),
                dolphin_id: None
            })
            .unwrap(),
            r#"{"op":"spectate-broadcast-request","broadcastId":"b1"}"#
        );
        assert_eq!(
            serde_json::to_string(&Request::StopBroadcast { broadcast_id: "b1".into() }).unwrap(),
            r#"{"op":"stop-broadcast-request","broadcastId":"b1"}"#
        );
    }

    #[test]
    fn message_shapes() {
        let m = parse_message(
            r#"{"op":"list-broadcasts-response","broadcasts":[{"id":"b1","name":"TEST#001","broadcaster":{"name":"Tester","uid":"u1"}}]}"#,
        )
        .unwrap()
        .unwrap();
        let Message::ListBroadcasts { broadcasts: Some(b), err: None } = m else { panic!("{m:?}") };
        assert_eq!(b[0].broadcaster.uid, "u1");
        let m = parse_message(
            r#"{"op":"game-end-event","broadcastId":"b1","dolphinId":"d","filePath":"C:/x/Game_1.slp"}"#,
        )
        .unwrap()
        .unwrap();
        assert!(matches!(m, Message::GameEnd { .. }));
        let m = parse_message(r#"{"op":"spectating-broadcasts-event","spectatingBroadcasts":[{"broadcastId":"b","dolphinId":"d"}]}"#)
            .unwrap()
            .unwrap();
        assert!(matches!(m, Message::SpectatingBroadcasts { .. }));
        assert_eq!(parse_message(r#"{"op":"something-new","x":1}"#).unwrap(), None);
        assert!(parse_message("[]").is_err());
    }
}
