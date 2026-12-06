//! TEST ONLY. A stand-in for the production front (nginx + oauth2-proxy + the identity
//! provider) so the real server binary can run a private ladder test with two test accounts and
//! no Discord. Never part of a deployment; the server binary has none of this.
//!
//! `cargo run -p autobracket-server --example xclient_front -- --listen ADDR --backend ADDR
//!  --jwks ADDR --origin URL --key-file PATH`
//!
//! - Serves a fake JWKS on `--jwks` (loopback) with one Ed25519 key, kept in `--key-file` (made
//!   on first start), so the server's `[identity] jwks_url` can point at it.
//! - On `--listen`, proxies every request to `--backend` (the server, loopback, with
//!   `trusted_proxies = ["127.0.0.1/32"]`), adding the headers the auth proxy adds for the
//!   signed-in test account (`X-Auth-Request-User`, a signed `X-Id-Token`,
//!   `X-Autobracket-Proxy`), exactly as `examples/flow_demo.rs` does in-process. Identity
//!   headers from the browser are dropped.
//! - `/xtest` picks the account: `/xtest/as/1` or `/xtest/as/2` (a cookie), `/xtest/out`.
//!   The site's own `/oauth2/sign_in` and `/oauth2/sign_out` go there.
//! - The browser's `Origin` (this front's own) is rewritten to `--origin`, the server's
//!   `[identity] public_origin`.
//! - WebSockets are not proxied (the relay is read on the server's own address).
//!
//! The issuer, client id and proxy secret are the testkit's (`testkit::TEST_*`).

use std::net::SocketAddr;

use autobracket_server::testkit::WebSigner;
use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;

const COOKIE: &str = "xtest_as";
/// The test accounts a tester can sign in as.
const ACCOUNTS: [i64; 2] = [1, 2];

#[derive(Clone)]
struct Front {
    signer: WebSigner,
    backend: String,
    origin: String,
    client: reqwest::Client,
}

fn arg(args: &[String], name: &str) -> String {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_else(|| panic!("missing {name} (see the file's doc comment)"))
}

fn load_key(path: &str) -> [u8; 32] {
    if let Ok(b) = std::fs::read(path) {
        if let Ok(seed) = <[u8; 32]>::try_from(b.as_slice()) {
            return seed;
        }
    }
    let seed: [u8; 32] = rand::random();
    std::fs::write(path, seed).expect("write the key file");
    seed
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let listen: SocketAddr = arg(&args, "--listen").parse().expect("--listen ADDR:PORT");
    let jwks: SocketAddr = arg(&args, "--jwks").parse().expect("--jwks ADDR:PORT");
    assert!(jwks.ip().is_loopback(), "--jwks must be a loopback address");
    let front = Front {
        signer: WebSigner::from_seed(load_key(&arg(&args, "--key-file"))),
        backend: format!("http://{}", arg(&args, "--backend")),
        origin: arg(&args, "--origin"),
        client: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("client"),
    };

    let doc = front.signer.jwks();
    let jwks_app = Router::new().route("/oauth/v2/keys", get(move || async move { axum::Json(doc) }));
    let jwks_listener = tokio::net::TcpListener::bind(jwks).await.expect("bind --jwks");
    tokio::spawn(async move { axum::serve(jwks_listener, jwks_app).await.expect("JWKS server") });

    let app = Router::new()
        .route("/xtest", get(picker))
        .route("/xtest/as/{id}", get(sign_in_as))
        .route("/xtest/out", get(sign_out))
        .fallback(proxy)
        .with_state(front);
    let listener = tokio::net::TcpListener::bind(listen).await.expect("bind --listen");
    println!("xclient front (TEST ONLY) on http://{listen}/xtest, JWKS on http://{jwks}/oauth/v2/keys");
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .await
        .expect("front");
}

fn who(headers: &HeaderMap) -> Option<i64> {
    let cookies = headers.get(header::COOKIE)?.to_str().ok()?;
    let id: i64 = cookies
        .split(';')
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)?
        .1
        .parse()
        .ok()?;
    ACCOUNTS.contains(&id).then_some(id)
}

fn sub(id: i64) -> String {
    format!("xtest-{id}")
}

async fn picker(headers: HeaderMap) -> Html<String> {
    let now = match who(&headers) {
        Some(id) => format!("Signed in as test account {id}."),
        None => "Signed out.".into(),
    };
    let links: String = ACCOUNTS
        .iter()
        .map(|id| format!("<li><a href=\"/xtest/as/{id}\">Sign in as test account {id}</a></li>"))
        .collect();
    Html(format!(
        "<!doctype html><title>Test sign-in</title><h1>Private ladder test: test sign-in only</h1>\
         <p>{now}</p><ul>{links}<li><a href=\"/xtest/out\">Sign out</a></li></ul>\
         <p><a href=\"/ladder/queue\">Ladder queue</a></p>"
    ))
}

fn cookie_redirect(cookie: String, to: &str) -> Response {
    let mut res = Redirect::to(to).into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).expect("cookie"));
    res
}

async fn sign_in_as(Path(id): Path<i64>) -> Response {
    if !ACCOUNTS.contains(&id) {
        return StatusCode::NOT_FOUND.into_response();
    }
    cookie_redirect(format!("{COOKIE}={id}; Path=/; HttpOnly; SameSite=Lax"), "/ladder/queue")
}

async fn sign_out() -> Response {
    cookie_redirect(format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"), "/xtest")
}

const HOP: [&str; 8] = [
    "connection", "keep-alive", "proxy-connection", "transfer-encoding", "te", "trailer", "upgrade", "host",
];

async fn proxy(
    State(front): State<Front>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
) -> Response {
    let path = req.uri().path().to_owned();
    if path.starts_with("/oauth2/sign_in") || path.starts_with("/oauth2/start") {
        return Redirect::to("/xtest").into_response();
    }
    if path.starts_with("/oauth2/sign_out") {
        return Redirect::to("/xtest/out").into_response();
    }
    if req.headers().contains_key(header::UPGRADE) {
        return (StatusCode::NOT_IMPLEMENTED, "WebSockets are not proxied by the test front").into_response();
    }
    let me = who(req.headers());
    let own = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|h| format!("http://{h}"));
    let pq = req.uri().path_and_query().map_or("/".to_owned(), |p| p.as_str().to_owned());
    let (parts, body) = req.into_parts();
    let Ok(body) = axum::body::to_bytes(body, 64 << 20).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let mut out = front.client.request(parts.method.clone(), format!("{}{pq}", front.backend));
    for (name, value) in &parts.headers {
        let n = name.as_str();
        if HOP.contains(&n)
            || matches!(n, "x-auth-request-user" | "x-id-token" | "x-autobracket-proxy" | "x-forwarded-for" | "origin")
        {
            continue;
        }
        out = out.header(name, value);
    }
    if let Some(origin) = parts.headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let origin = if Some(origin) == own.as_deref() { front.origin.as_str() } else { origin };
        out = out.header(header::ORIGIN, origin);
    }
    out = out.header("x-forwarded-for", peer.ip().to_string());
    if let Some(id) = me {
        for (name, value) in front.signer.headers(&sub(id)) {
            out = out.header(name, value);
        }
    }
    let res = match out.body(body).send().await {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_GATEWAY, format!("backend: {e}")).into_response(),
    };
    let mut builder = Response::builder().status(res.status().as_u16());
    for (name, value) in res.headers() {
        if !HOP.contains(&name.as_str()) && name != header::CONTENT_LENGTH {
            builder = builder.header(name, value);
        }
    }
    let bytes = res.bytes().await.unwrap_or_default();
    builder.body(Body::from(bytes)).unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}
