//! `GET /ladder/api/spectate/{code}`: a connect code to the player's watchable live set and the
//! relay URL to watch it at. Synthetic players and codes only (`MAPL#1`, ...), hosts on
//! example.com.

use std::time::Duration;

use autobracket_server::ladder::LadderConfig;
use autobracket_server::testkit::{TestApp, TestPlayer};
use bracket::Format;
use futures_util::SinkExt;
use proto::sign_request;
use reqwest::StatusCode;
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

const SITE: &str = "https://ladder.example.com";

fn ladder_on(c: &mut autobracket_server::Config) {
    c.ladder = Some(LadderConfig {
        members_only: false,
        site: SITE.into(),
        ..LadderConfig::default()
    });
}

async fn with_code(app: &TestApp, tag: &str, code: &str) -> TestPlayer {
    let p = app.player(tag).await;
    let res = p.post_json("/v1/players/slippi", &json!({ "code": code })).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT, "setting {code}");
    p
}

/// The host's ingest for game 1 of set 0, with the game started, once the relay holds it.
async fn stream(app: &TestApp, host: &TestPlayer, event: i64) -> Ws {
    let path = format!("/v1/sets/{event}/0/games/1/live");
    let mut req = format!("{}{path}", app.url.replacen("http://", "ws://", 1))
        .into_client_request()
        .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let h = sign_request(&host.sk, "GET", &path, now, b"");
    let hd = req.headers_mut();
    hd.insert("x-ab-key", h.key.parse().unwrap());
    hd.insert("x-ab-time", h.time.parse().unwrap());
    hd.insert("x-ab-nonce", h.nonce.parse().unwrap());
    hd.insert("x-ab-sig", h.sig.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    for m in [
        json!({"type": "connect_request", "cursor": 0, "version": 1}),
        json!({"type": "start_game", "cursor": 0, "next_cursor": 1}),
    ] {
        ws.send(Message::Text(m.to_string().into())).await.unwrap();
    }
    for _ in 0..200 {
        let list: Value = reqwest::get(format!("{}/v1/live?event={event}", app.url))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if list[0]["messages"] == 1 {
            return ws;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the relay never held the game");
}

async fn get(app: &TestApp, path: &str) -> reqwest::Response {
    reqwest::get(format!("{}{path}", app.url)).await.unwrap()
}

/// Status, headers (less `date`) and body: what a caller can compare.
async fn shape(res: reqwest::Response) -> (StatusCode, Vec<(String, String)>, String) {
    let status = res.status();
    let mut headers: Vec<(String, String)> = res
        .headers()
        .iter()
        .filter(|(k, _)| k.as_str() != "date")
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap().to_owned()))
        .collect();
    headers.sort();
    (status, headers, res.text().await.unwrap())
}

fn assert_private(res: &reqwest::Response) {
    assert_eq!(res.headers()["cache-control"], "no-store");
    assert_eq!(res.headers()["x-robots-tag"], "noindex");
}

#[tokio::test]
async fn live_and_watchable_answers_with_the_set_and_relay_url() {
    let app = TestApp::spawn(ladder_on).await;
    let host = with_code(&app, "Maple", "MAPL#1").await;
    let guest = with_code(&app, "Arbour", "ARBR#2").await;
    let event = app.started_event(Format::SingleElim, &[&host, &guest]).await;
    let _ws = stream(&app, &host, event).await;

    let want = json!({
        "event_id": event,
        "set_id": 0,
        "watch_url": format!("wss://ladder.example.com/v1/live/{event}/0"),
    });
    // Either player; the link's `-`, a percent-encoded `#`, any case.
    for path in [
        "/ladder/api/spectate/MAPL-1",
        "/ladder/api/spectate/ARBR-2",
        "/ladder/api/spectate/MAPL%231",
        "/ladder/api/spectate/mapl-1",
    ] {
        let res = get(&app, path).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert_private(&res);
        assert_eq!(res.headers()["content-type"], "application/json");
        assert_eq!(res.json::<Value>().await.unwrap(), want, "{path}");
    }

    // The URL it gives is the relay's public viewer: it upgrades (here on the test server).
    let (_v, _) = tokio_tungstenite::connect_async(format!(
        "{}/v1/live/{event}/0",
        app.url.replacen("http://", "ws://", 1)
    ))
    .await
    .unwrap();
}

#[tokio::test]
async fn unknown_not_live_and_not_watchable_are_one_and_the_same_404() {
    let app = TestApp::spawn(ladder_on).await;
    let host = with_code(&app, "Maple", "MAPL#1").await;
    let guest = with_code(&app, "Arbour", "ARBR#2").await;
    let live = app.started_event(Format::SingleElim, &[&host, &guest]).await;
    let _ws = stream(&app, &host, live).await;
    // In a set that is in play but not streamed (so not watchable).
    let idle_a = with_code(&app, "Cedar", "CDAR#3").await;
    let idle_b = with_code(&app, "Dune", "DUNE#4").await;
    app.started_event(Format::SingleElim, &[&idle_a, &idle_b]).await;
    // Registered, in no set at all.
    with_code(&app, "Elm", "ELMS#5").await;

    // A server whose relay is off: the set has a stream entry, but nobody may watch it.
    let off = TestApp::spawn(|c| {
        ladder_on(c);
        c.live_relay = false;
    })
    .await;
    let o_host = with_code(&off, "Maple", "MAPL#1").await;
    let o_guest = with_code(&off, "Arbour", "ARBR#2").await;
    let o_event = off.started_event(Format::SingleElim, &[&o_host, &o_guest]).await;
    off.state.live.set(o_event, 0);

    let first = shape(get(&app, "/ladder/api/spectate/NOPE-9").await).await;
    assert_eq!(first.0, StatusCode::NOT_FOUND);
    assert!(first.1.contains(&("cache-control".into(), "no-store".into())));
    assert!(first.1.contains(&("x-robots-tag".into(), "noindex".into())));
    // The same as a route that does not exist: nothing says the route knows codes.
    let route = shape(get(&app, "/ladder/api/no-such-route").await).await;
    assert_eq!((route.0, route.2.as_str()), (first.0, first.2.as_str()));

    let cases = [
        (&app, "/ladder/api/spectate/CDAR-3"),  // in a set, not streamed
        (&app, "/ladder/api/spectate/ELMS-5"),  // in no set
        (&app, "/ladder/api/spectate/NOPE-9"),  // unknown
        (&app, "/ladder/api/spectate/not-a-code"),
        (&app, "/ladder/api/spectate/%FF"),
        (&off, "/ladder/api/spectate/MAPL-1"),  // its set is not watchable
    ];
    for (a, path) in cases {
        assert_eq!(shape(get(a, path).await).await, first, "{path}");
    }

    // The ladder off: the same 404 too.
    let no_ladder = TestApp::spawn(|_| {}).await;
    assert_eq!(shape(get(&no_ladder, "/ladder/api/spectate/MAPL-1").await).await, first);
}

#[tokio::test]
async fn rate_limited_with_the_other_public_ladder_json() {
    let app = TestApp::spawn(|c| {
        ladder_on(c);
        c.rate_per_sec = 1;
        c.rate_burst = 3;
    })
    .await;
    let mut statuses = Vec::new();
    for _ in 0..4 {
        statuses.push(get(&app, "/ladder/api/spectate/NOPE-9").await.status());
    }
    assert_eq!(statuses[..3], [StatusCode::NOT_FOUND; 3]);
    assert_eq!(statuses[3], StatusCode::TOO_MANY_REQUESTS);
    // One bucket with the neighbouring public ladder JSON.
    assert_eq!(get(&app, "/ladder/api/leaderboard").await.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(get(&app, "/ladder/api/sets/1").await.status(), StatusCode::TOO_MANY_REQUESTS);
}
