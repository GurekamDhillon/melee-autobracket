//! The ladder: identity (Discord binding, members-only, connect-code proof), the queue,
//! set tracking from broadcasts, ratings and result posts. The end-to-end test runs the whole
//! path through the fake Slippi Launcher.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use autobracket_server::db::now_unix;
use autobracket_server::ladder::{self, IngestOutcome, LadderConfig, OneSided};
use autobracket_server::testkit::{TestApp, TestWeb};
use base64::Engine;
use hmac::{Hmac, Mac};
use ladder_viewer::fake::FakeLauncher;
use ladder_viewer::{Broadcast, Broadcaster};
use replay::testkit::SlpBuilder;
use replay::PlayerKind;
use serde_json::{json, Value};
use sha2::Sha256;

const BF: u16 = 31;

/// A game between TEST#001 (port 1, uid-1) and TEST#002 (port 2, uid-2) in online match
/// `m`, game `n`, won by `winner` (1 or 2).
fn game(m: &str, n: u32, winner: u8) -> SlpBuilder {
    let (s1, s2) = if winner == 1 { (2, 0) } else { (0, 3) };
    SlpBuilder::new()
        .stage(BF)
        .player(1, 20, PlayerKind::Human)
        .player(2, 2, PlayerKind::Human)
        .online(1, "Tester One", "TEST#001", "uid-1")
        .online(2, "Tester Two", "TEST#002", "uid-2")
        .match_id(m, n)
        .seed(n)
        .frame(-123, 1, 4, 0.0)
        .frame(-123, 2, 4, 0.0)
        .frame(4000, 1, s1, 40.0)
        .frame(4000, 2, s2, 90.0)
        .end(2, None)
}

fn bc(id: &str, code: &str, uid: &str) -> Broadcast {
    Broadcast {
        id: id.into(),
        name: code.into(),
        broadcaster: Broadcaster { name: code.into(), uid: uid.into() },
    }
}

fn base_ladder() -> LadderConfig {
    LadderConfig {
        members_only: false,
        ..LadderConfig::default()
    }
}

/// Signs a Zitadel hook body as the test hook key does.
async fn hook(app: &TestApp, path: &str, key: &str, body: &Value) -> reqwest::Response {
    let body = body.to_string();
    let t = now_unix();
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).unwrap();
    mac.update(format!("{t}.{body}").as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());
    reqwest::Client::new()
        .post(format!("{}{path}", app.url))
        .header("zitadel-signature", format!("t={t},v1={sig}"))
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap()
}

/// Signs in `sub`, binds Discord id `discord` through the token hook, returns the account id.
async fn sign_in(app: &TestApp, sub: &str, discord: &str) -> i64 {
    let me: Value = app.web(&TestWeb::player(sub)).get("/ladder/api/me").await.json().await.unwrap();
    let id = me["account_id"].as_i64().unwrap();
    // The top bar's account menu draws its avatar's letter from the name.
    assert_eq!(me["name"], format!("player {id}"));
    assert!(me["avatar"].is_null(), "no Discord id bound yet: {me}");
    let res = hook(
        app,
        "/hooks/zitadel/token",
        "k-token",
        &json!({
            "user": {"id": sub},
            "user_metadata": [{"key": "discord_id", "value": base64::engine::general_purpose::STANDARD.encode(discord)}],
            "user_grants": [],
        }),
    )
    .await;
    let status = res.status();
    assert_eq!(status, 200, "{}", res.text().await.unwrap());
    id
}

/// The token hook turns this project's role grants into `groups`, in Zitadel v4's snake_case
/// shape (`project_id`, `resource_owner`) and the older camelCase one; other projects' grants
/// are left out.
#[tokio::test]
async fn token_hook_reads_v4_and_old_grant_fields() {
    let app = TestApp::spawn_identity(|_| {}).await;
    for grants in [
        json!([
            {"project_id": "p1", "resource_owner": "o1", "roles": ["autobracket-admins"]},
            {"project_id": "other", "resource_owner": "o1", "roles": ["x"]},
        ]),
        json!([
            {"projectId": "p1", "orgId": "o1", "roles": ["autobracket-admins"]},
            {"projectId": "p1", "orgId": "other-org", "roles": ["y"]},
        ]),
    ] {
        let res = hook(
            &app,
            "/hooks/zitadel/token",
            "k-token",
            &json!({"user": {"id": "sub-g"}, "user_metadata": [], "user_grants": grants}),
        )
        .await;
        assert_eq!(res.status(), 200);
        let body: Value = res.json().await.unwrap();
        assert_eq!(
            body,
            json!({"append_claims": [{"key": "groups", "value": ["autobracket-admins"]}]}),
            "{grants}"
        );
    }
}

/// The idp-intent hook shapes the new user in both of Zitadel v4's shapes: the deprecated flat
/// `addHumanUser` and the `createUser` (CreateUserRequest) the v4 login app reads first. A
/// `createUser` without a given and family name sends the player to the login app's "complete
/// your registration" form, which creates the user without our metadata.
#[tokio::test]
async fn idp_intent_hook_shapes_create_user_for_the_v4_login() {
    let app = TestApp::spawn_identity(|_| {}).await;
    let body = json!({
        "fullMethod": "/zitadel.user.v2.UserService/RetrieveIdentityProviderIntent",
        "response": {
            "details": {},
            "idpInformation": {
                "idpId": "idp1",
                "userId": "4242",
                "userName": "nana",
                "rawInformation": {"id": "4242", "username": "nana", "global_name": "Nana", "avatar": "abc123"},
            },
            "addHumanUser": {
                "username": "nana",
                "profile": {"givenName": "", "familyName": ""},
                "email": {"email": "", "sendCode": {}},
                "idpLinks": [{"idpId": "idp1", "userId": "4242", "userName": "nana"}],
            },
            "createUser": {
                "username": "nana",
                "human": {
                    "profile": {"givenName": "", "familyName": ""},
                    "email": {"email": "", "sendCode": {}},
                    "idpLinks": [
                        {"idpId": "idp1", "userId": "4242", "userName": "zitadel-name"},
                        {"idpId": "other", "userId": "77"},
                    ],
                },
            },
        },
    });
    let res = hook(&app, "/hooks/zitadel/idp-intent", "k-idp", &body).await;
    assert_eq!(res.status(), 200);
    let out: Value = res.json().await.unwrap();
    let id64 = base64::engine::general_purpose::STANDARD.encode("4242");
    let create = &out["createUser"];
    assert_eq!(create["username"], "discord-4242");
    assert_eq!(create["human"]["profile"]["givenName"], "Nana");
    assert_eq!(create["human"]["profile"]["familyName"], "(Discord)");
    assert_eq!(create["human"]["email"], json!({"email": "4242@users.invalid", "isVerified": true}));
    assert_eq!(create["human"]["idpLinks"][0]["userId"], "4242", "the IdP link is kept");
    assert_eq!(
        create["human"]["idpLinks"][0]["userName"], "zitadel-name",
        "Zitadel's own link name is kept"
    );
    assert_eq!(
        create["human"]["idpLinks"][1],
        json!({"idpId": "other", "userId": "77"}),
        "another IdP's link is left alone"
    );
    assert!(create["human"].get("metadata").is_none());
    assert_eq!(create["metadata"][0], json!({"key": "discord_id", "value": id64}));
    let add = &out["addHumanUser"];
    assert_eq!(add["profile"]["givenName"], "Nana");
    assert_eq!(add["metadata"][0], json!({"key": "discord_id", "value": id64}));
    assert!(out.get("updateUser").is_none(), "no second user_action");
}

/// The intent as Zitadel v4 really sends it for Discord, a generic OAuth IdP: its user mapper has
/// no preferred username, so protojson leaves out `userName` in `idpInformation` and in the IdP
/// links, and `username` in both user shapes. The login app passes the links to `CreateUser`
/// unchanged, and an empty `IDPLink.UserName` fails validation ("value length must be between 1
/// and 200 runes"), so the new player never got an account. The hook names the Discord link.
#[tokio::test]
async fn idp_intent_hook_names_the_discord_idp_link_for_a_generic_oauth_intent() {
    let app = TestApp::spawn_identity(|_| {}).await;
    let body = json!({
        "fullMethod": "/zitadel.user.v2.UserService/RetrieveIdentityProviderIntent",
        "response": {
            "details": {},
            "idpInformation": {
                "idpId": "idp1",
                "userId": "4242",
                "rawInformation": {"id": "4242", "username": "nana", "global_name": "Nana", "avatar": "abc123"},
            },
            "addHumanUser": {
                "profile": {},
                "email": {},
                "idpLinks": [{"idpId": "idp1", "userId": "4242"}],
            },
            "createUser": {
                "human": {
                    "profile": {},
                    "email": {},
                    "idpLinks": [{"idpId": "idp1", "userId": "4242"}],
                },
            },
        },
    });
    let res = hook(&app, "/hooks/zitadel/idp-intent", "k-idp", &body).await;
    assert_eq!(res.status(), 200);
    let out: Value = res.json().await.unwrap();
    let link = json!([{"idpId": "idp1", "userId": "4242", "userName": "nana"}]);
    assert_eq!(out["createUser"]["human"]["idpLinks"], link);
    assert_eq!(out["addHumanUser"]["idpLinks"], link);
    assert_eq!(out["createUser"]["username"], "discord-4242");
    assert_eq!(out["createUser"]["human"]["profile"]["familyName"], "(Discord)");
}

/// A Discord user object with no username and no global name: the link name and the given name
/// fall back to the Discord id, so CreateUser has no empty name and the login app no reason to
/// show its "complete your registration" form.
#[tokio::test]
async fn idp_intent_hook_falls_back_to_the_discord_id_without_a_username() {
    let app = TestApp::spawn_identity(|_| {}).await;
    let body = json!({
        "fullMethod": "/zitadel.user.v2.UserService/RetrieveIdentityProviderIntent",
        "response": {
            "details": {},
            "idpInformation": {"idpId": "idp1", "userId": "4242", "rawInformation": {"id": "4242"}},
            "createUser": {
                "human": {"profile": {}, "email": {}, "idpLinks": [{"idpId": "idp1", "userId": "4242"}]},
            },
        },
    });
    let res = hook(&app, "/hooks/zitadel/idp-intent", "k-idp", &body).await;
    assert_eq!(res.status(), 200);
    let out: Value = res.json().await.unwrap();
    let human = &out["createUser"]["human"];
    assert_eq!(human["idpLinks"][0]["userName"], "4242");
    assert_eq!(human["profile"]["givenName"], "4242");
}

/// Signs `signed` at time `t` with `key` and sends `sent` (the same text unless a test tampers
/// with it); returns the status and the raw body.
async fn hook_raw(
    app: &TestApp,
    path: &str,
    key: &str,
    t: i64,
    signed: &str,
    sent: &str,
) -> (u16, Vec<u8>) {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).unwrap();
    mac.update(format!("{t}.{signed}").as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());
    let res = reqwest::Client::new()
        .post(format!("{}{path}", app.url))
        .header("zitadel-signature", format!("t={t},v1={sig}"))
        .header("content-type", "application/json")
        .body(sent.to_string())
        .send()
        .await
        .unwrap();
    (res.status().as_u16(), res.bytes().await.unwrap().to_vec())
}

fn retry_intent(discord: &str) -> String {
    json!({
        "fullMethod": "/zitadel.user.v2.UserService/RetrieveIdentityProviderIntent",
        "response": {
            "details": {},
            "idpInformation": {
                "idpId": "idp1",
                "userId": discord,
                "rawInformation": {"id": discord, "username": "nana", "global_name": "Nana"},
            },
            "createUser": {
                "human": {"profile": {}, "email": {}, "idpLinks": [{"idpId": "idp1", "userId": discord}]},
            },
        },
    })
    .to_string()
}

/// Zitadel retries a delivery with the same signed body (task 1.11: the retry used to get 400
/// and the sign-in failed): the retry gets the first delivery's answer byte for byte, and the
/// hook's side effects do not run again.
#[tokio::test]
async fn hook_retry_gets_the_first_answer_without_running_again() {
    let app = TestApp::spawn_identity(|_| {}).await;
    let t = now_unix();
    // idp-intent: the Discord profile is written by the first delivery only.
    let intent = retry_intent("4242");
    let first = hook_raw(&app, "/hooks/zitadel/idp-intent", "k-idp", t, &intent, &intent).await;
    assert_eq!(first.0, 200, "{}", String::from_utf8_lossy(&first.1));
    sqlx::query("UPDATE discord_profiles SET username = 'later' WHERE discord_id = '4242'")
        .execute(&app.state.db)
        .await
        .unwrap();
    let again = hook_raw(&app, "/hooks/zitadel/idp-intent", "k-idp", t, &intent, &intent).await;
    assert_eq!(again, first, "the retry gets the first answer verbatim");
    let name: String =
        sqlx::query_scalar("SELECT username FROM discord_profiles WHERE discord_id = '4242'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(name, "later", "the retry did not write the profile again");

    // token: the Discord id is bound by the first delivery only.
    let token = json!({
        "user": {"id": "sub-retry"},
        "user_metadata": [{"key": "discord_id", "value": base64::engine::general_purpose::STANDARD.encode("777")}],
        "user_grants": [{"project_id": "p1", "resource_owner": "o1", "roles": ["autobracket-admins"]}],
    })
    .to_string();
    let first = hook_raw(&app, "/hooks/zitadel/token", "k-token", t, &token, &token).await;
    assert_eq!(first.0, 200, "{}", String::from_utf8_lossy(&first.1));
    sqlx::query("UPDATE accounts SET discord_id = NULL WHERE sub = 'sub-retry'")
        .execute(&app.state.db)
        .await
        .unwrap();
    let again = hook_raw(&app, "/hooks/zitadel/token", "k-token", t, &token, &token).await;
    assert_eq!(again, first, "the retry gets the first answer verbatim");
    let bound: Option<String> =
        sqlx::query_scalar("SELECT discord_id FROM accounts WHERE sub = 'sub-retry'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(bound, None, "the retry did not bind the Discord id again");
}

/// What a retry does not cover stays refused: a stale timestamp, a signature reused on another
/// body, another hook's path; a first delivery refused for its content gets the same refusal
/// again.
#[tokio::test]
async fn hook_retry_does_not_open_real_replays() {
    let app = TestApp::spawn_identity(|_| {}).await;
    let bad = br#"{"error":"bad request"}"#.to_vec();
    let intent = retry_intent("4343");

    // Stale (outside the freshness window): refused, and nothing was recorded.
    let stale = now_unix() - 301;
    let res = hook_raw(&app, "/hooks/zitadel/idp-intent", "k-idp", stale, &intent, &intent).await;
    assert_eq!(res, (400, bad.clone()));

    // A signature reused on another body: refused before and after the signed body's delivery.
    let t = now_unix();
    let tampered = retry_intent("4444");
    let res = hook_raw(&app, "/hooks/zitadel/idp-intent", "k-idp", t, &intent, &tampered).await;
    assert_eq!(res, (400, bad.clone()), "tampered before the first delivery");
    let first = hook_raw(&app, "/hooks/zitadel/idp-intent", "k-idp", t, &intent, &intent).await;
    assert_eq!(first.0, 200);
    let res = hook_raw(&app, "/hooks/zitadel/idp-intent", "k-idp", t, &intent, &tampered).await;
    assert_eq!(res, (400, bad.clone()), "tampered after the first delivery");
    // The same signed body at another hook (another key): refused, not the cached answer.
    let res = hook_raw(&app, "/hooks/zitadel/token", "k-idp", t, &intent, &intent).await;
    assert_eq!(res, (400, bad.clone()), "another hook's key");
    let profiles: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM discord_profiles WHERE discord_id IN ('4343', '4444')",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(profiles, 1, "only the signed body's profile");

    // A first delivery refused for its content (another IdP): the retry gets the same refusal.
    let other = intent.replace("\"idp1\"", "\"not-discord\"");
    let first = hook_raw(&app, "/hooks/zitadel/idp-intent", "k-idp", t, &other, &other).await;
    assert_eq!(first, (400, bad.clone()));
    let again = hook_raw(&app, "/hooks/zitadel/idp-intent", "k-idp", t, &other, &other).await;
    assert_eq!(again, first);
}

/// A user created without the `discord_id` metadata (the login app's registration form) is
/// bound from their Discord IdP link through Zitadel's API, and the metadata is written back.
#[tokio::test]
async fn token_hook_binds_discord_from_the_idp_link_without_metadata() {
    let calls = Arc::new(Mutex::new(Vec::<(String, String, Value)>::new()));
    let seen = calls.clone();
    let seen2 = calls.clone();
    let zitadel = axum::Router::new()
        .route(
            "/v2/users/{id}/links/_search",
            axum::routing::post(
                move |axum::extract::Path(id): axum::extract::Path<String>,
                      headers: axum::http::HeaderMap,
                      axum::Json(body): axum::Json<Value>| {
                    let seen = seen.clone();
                    async move {
                        let auth = headers["authorization"].to_str().unwrap().to_string();
                        seen.lock().unwrap().push((format!("links {id}"), auth, body));
                        let result = if id == "sub-linked" {
                            json!([
                                {"idpId": "other", "userId": "999", "userName": "x"},
                                {"idpId": "idp1", "userId": "5150", "userName": "nana"},
                            ])
                        } else {
                            json!([])
                        };
                        axum::Json(json!({"details": {}, "result": result}))
                    }
                },
            ),
        )
        .route(
            "/v2/users/{id}/metadata",
            axum::routing::post(
                move |axum::extract::Path(id): axum::extract::Path<String>,
                      headers: axum::http::HeaderMap,
                      axum::Json(body): axum::Json<Value>| {
                    let seen = seen2.clone();
                    async move {
                        let auth = headers["authorization"].to_str().unwrap().to_string();
                        seen.lock().unwrap().push((format!("metadata {id}"), auth, body));
                        axum::Json(json!({}))
                    }
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, zitadel).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let pat = dir.path().join("pat");
    std::fs::write(&pat, "test-pat\n").unwrap();
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(base_ladder());
        let id = cfg.identity.as_mut().unwrap();
        id.zitadel_api_url = Some(format!("http://{addr}"));
        id.zitadel_pat_file = Some(pat.clone());
    })
    .await;
    let discord_of = |sub: &'static str| {
        let db = app.state.db.clone();
        async move {
            sqlx::query_scalar::<_, Option<String>>("SELECT discord_id FROM accounts WHERE sub = ?")
                .bind(sub)
                .fetch_optional(&db)
                .await
                .unwrap()
                .flatten()
        }
    };
    for sub in ["sub-linked", "sub-unlinked"] {
        let _ = app.web(&TestWeb::player(sub)).get("/ladder/api/me").await;
        let res = hook(
            &app,
            "/hooks/zitadel/token",
            "k-token",
            &json!({"user": {"id": sub}, "user_metadata": [], "user_grants": []}),
        )
        .await;
        assert_eq!(res.status(), 200, "the token response never waits on the repair");
    }
    // The repairs run in the background: wait until both users' links lookups and the one
    // metadata write have happened (the unlinked user's lookup can land after the linked
    // user's write), not for a fixed number of polls.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let bound = loop {
        let bound = discord_of("sub-linked").await;
        let (links, metadata) = {
            let seen = calls.lock().unwrap();
            (
                seen.iter().filter(|c| c.0.starts_with("links")).count(),
                seen.iter().filter(|c| c.0.starts_with("metadata")).count(),
            )
        };
        if bound.is_some() && links >= 2 && metadata >= 1 {
            break bound;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the repairs did not finish in 10s: bound={bound:?} calls={:?}",
            calls.lock().unwrap()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(bound.as_deref(), Some("5150"));
    assert_eq!(discord_of("sub-unlinked").await, None);
    let got = calls.lock().unwrap().clone();
    assert!(got.iter().all(|c| c.1 == "Bearer test-pat"), "{got:?}");
    assert_eq!(got.iter().filter(|c| c.0.starts_with("links")).count(), 2, "{got:?}");
    let meta: Vec<_> = got.iter().filter(|c| c.0.starts_with("metadata")).collect();
    assert_eq!(meta.len(), 1, "{got:?}");
    assert_eq!(meta[0].0, "metadata sub-linked");
    assert_eq!(
        meta[0].2,
        json!({"metadata": [{"key": "discord_id",
            "value": base64::engine::general_purpose::STANDARD.encode("5150")}]})
    );
    // Already bound: a later token makes no Zitadel call.
    let before = got.len();
    let res = hook(
        &app,
        "/hooks/zitadel/token",
        "k-token",
        // A different body: the same one in the same second is a retry, answered from the
        // first delivery without running the hook.
        &json!({"user": {"id": "sub-linked"}, "user_metadata": [], "user_grants": [], "again": 1}),
    )
    .await;
    assert_eq!(res.status(), 200);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(calls.lock().unwrap().len(), before);
}

async fn link(app: &TestApp, sub: &str, code: &str) -> u16 {
    app.web(&TestWeb::player(sub))
        .post_json("/ladder/api/link", &json!({"code": code}))
        .await
        .status()
        .as_u16()
}

async fn join(app: &TestApp, sub: &str) -> reqwest::Response {
    app.web(&TestWeb::player(sub))
        .request(reqwest::Method::POST, "/ladder/api/queue", &[])
        .send()
        .await
        .unwrap()
}

/// The ready check: both clients are seen again, so a fresh pairing becomes an active set.
async fn activate(app: &TestApp) {
    let rows: Vec<(i64, i64)> = sqlx::query_as("SELECT a, b FROM ladder_sets WHERE state = 'pending'")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    for (a, b) in rows {
        for acc in [a, b] {
            ladder::queue::touch(&app.state, acc, now_unix(), false).await.unwrap();
        }
    }
}

/// Two linked players paired into a set; returns (set id, account a, account b).
async fn paired(app: &TestApp) -> (i64, i64, i64) {
    let a = sign_in(app, "sub-1", "111").await;
    let b = sign_in(app, "sub-2", "222").await;
    assert_eq!(link(app, "sub-1", "test#001").await, 204);
    assert_eq!(link(app, "sub-2", "TEST#002").await, 204);
    assert_eq!(join(app, "sub-1").await.status(), 204);
    assert_eq!(join(app, "sub-2").await.status(), 204);
    // These tests are about what happens after pairing, not the broadcast gate
    // (ladder_broadcast_gate.rs): the page joins pair as if no broadcast were needed.
    sqlx::query("UPDATE ladder_queue SET web = 0").execute(&app.state.db).await.unwrap();
    let sets = ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    let id = match sets[..] {
        [id] => id,
        // The background tick paired them first.
        [] => sqlx::query_scalar("SELECT id FROM ladder_sets ORDER BY id DESC LIMIT 1")
            .fetch_one(&app.state.db)
            .await
            .unwrap(),
        _ => panic!("{sets:?}"),
    };
    activate(app).await;
    (id, a, b)
}

async fn set_json(app: &TestApp, id: i64) -> Value {
    reqwest::get(format!("{}/ladder/api/sets/{id}", app.url)).await.unwrap().json().await.unwrap()
}

#[tokio::test]
async fn token_hook_binds_discord_and_members_only_gates_the_queue() {
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig {
            members_only: true,
            discord: Some(autobracket_server::ladder::config::DiscordSection {
                guild_id: "9".into(),
                bot_token_file: "/nonexistent".into(),
                member_role: None,
                sync_secs: 100000,
                api_base: "http://127.0.0.1:9".into(),
            }),
            ..LadderConfig::default()
        });
    })
    .await;
    let a = sign_in(&app, "sub-1", "111").await;
    let discord: Option<String> = sqlx::query_scalar("SELECT discord_id FROM accounts WHERE id = ?")
        .bind(a)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(discord.as_deref(), Some("111"));
    // Not a member yet: no linking, no queue.
    assert_eq!(link(&app, "sub-1", "TEST#001").await, 403);
    ladder::members::replace(&app.state, &["111".into()], now_unix()).await.unwrap();
    assert_eq!(link(&app, "sub-1", "TEST#001").await, 204);
    assert_eq!(join(&app, "sub-1").await.status(), 204);
    // A bad hook signature is refused.
    let res = hook(&app, "/hooks/zitadel/token", "wrong", &json!({})).await;
    assert_eq!(res.status(), 400);
}

#[tokio::test]
async fn member_sync_reads_the_guild_through_the_bot() {
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = calls.clone();
    let discord = axum::Router::new().route(
        "/guilds/{g}/members",
        axum::routing::get(move |headers: axum::http::HeaderMap| {
            let seen = seen.clone();
            async move {
                seen.lock().unwrap().push(headers["authorization"].to_str().unwrap().to_string());
                axum::Json(json!([
                    {"user": {"id": "111"}, "roles": ["r1"]},
                    {"user": {"id": "222"}, "roles": []},
                    {"user": {"id": "333", "bot": true}, "roles": ["r1"]},
                ]))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, discord).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("bot-token");
    std::fs::write(&token, "test-token\n").unwrap();
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig {
            discord: Some(autobracket_server::ladder::config::DiscordSection {
                guild_id: "9".into(),
                bot_token_file: token,
                member_role: Some("r1".into()),
                sync_secs: 100000,
                api_base: format!("http://{addr}"),
            }),
            ..LadderConfig::default()
        });
    })
    .await;
    let n = ladder::members::sync_once(&app.state, &reqwest::Client::new()).await.unwrap();
    assert_eq!(n, 1, "role filter and bots");
    let ids: Vec<String> = sqlx::query_scalar("SELECT discord_id FROM ladder_members")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    assert_eq!(ids, ["111"]);
    assert_eq!(calls.lock().unwrap()[0], "Bot test-token");
}

#[tokio::test]
async fn first_broadcast_proves_the_code_and_impostors_are_refused() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, a, _) = paired(&app).await;
    let now = now_unix();
    let g1 = game("mode.direct-1", 1, 1).build();
    let out = ladder::ingest(&app.state, Some(&bc("b1", "TEST#001", "uid-1")), &g1, now).await.unwrap();
    assert!(matches!(out, IngestOutcome::Recorded { set_id, .. } if set_id == set), "{out:?}");
    let uid: Option<String> = sqlx::query_scalar("SELECT slippi_uid FROM ladder_links WHERE account_id = ?")
        .bind(a)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(uid.as_deref(), Some("uid-1"));
    // Another Slippi account broadcasting under the proven code is refused.
    let out = ladder::ingest(&app.state, Some(&bc("bx", "TEST#001", "uid-evil")), &g1, now).await.unwrap();
    assert!(matches!(out, IngestOutcome::Refused(_)), "{out:?}");
    // A broadcast whose uid is not the game's uid for that code proves nothing.
    let out = ladder::ingest(&app.state, Some(&bc("b2", "TEST#002", "uid-other")), &g1, now).await.unwrap();
    assert!(matches!(out, IngestOutcome::Recorded { .. }), "{out:?}");
    let verified: Option<i64> = sqlx::query_scalar("SELECT verified_at FROM ladder_links WHERE code = 'TEST#002'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(verified, None);
}

#[tokio::test]
async fn both_streams_count_a_game_and_a_set_rates_both_players() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, a, b) = paired(&app).await;
    let now = now_unix();
    let (b1, b2) = (bc("b1", "TEST#001", "uid-1"), bc("b2", "TEST#002", "uid-2"));
    for n in 1..=2 {
        let g = game("mode.direct-7", n, 2).build();
        let out = ladder::ingest(&app.state, Some(&b1), &g, now).await.unwrap();
        assert!(matches!(&out, IngestOutcome::Recorded { state, .. } if state == "pending"), "{out:?}");
        let out = ladder::ingest(&app.state, Some(&b2), &g, now).await.unwrap();
        assert!(matches!(&out, IngestOutcome::Recorded { state, .. } if state == "counted"), "{out:?}");
    }
    let s = set_json(&app, set).await;
    assert_eq!(s["state"], "done");
    assert_eq!(s["wins"], json!([0, 2]));
    assert_eq!(s["winner"], b);
    let pa: Value = reqwest::get(format!("{}/ladder/api/players/{a}", app.url)).await.unwrap().json().await.unwrap();
    let pb: Value = reqwest::get(format!("{}/ladder/api/players/{b}", app.url)).await.unwrap().json().await.unwrap();
    assert!(pa["rating"].as_f64().unwrap() < 1500.0);
    assert!(pb["rating"].as_f64().unwrap() > 1500.0);
    assert_eq!(pb["provisional"], true);
    assert_eq!(pb["history"].as_array().unwrap().len(), 1);
    let posts: Vec<String> = sqlx::query_scalar("SELECT body FROM ladder_posts")
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    assert_eq!(posts.len(), 1);
    assert!(posts[0].contains("beat") && posts[0].contains("2-0"), "{posts:?}");
    let board: Value = reqwest::get(format!("{}/ladder/api/leaderboard", app.url)).await.unwrap().json().await.unwrap();
    assert_eq!(board["players"][0]["account_id"], b);
    // The season's id beside its name: the binder links each card to its page by it.
    let season: i64 = sqlx::query_scalar("SELECT id FROM ladder_seasons WHERE name = ?")
        .bind(board["season"].as_str().unwrap())
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(board["season_id"], season);
}

/// The card's medal and foil: a ladder player's best event finish this season (top 3 only),
/// and the achievement flag for an event win (`ladder::finish::achievement`).
#[tokio::test]
async fn cards_carry_the_best_event_finish_and_the_foil_for_a_win() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (_, a, b) = paired(&app).await;
    let now = now_unix();
    let (b1, b2) = (bc("b1", "TEST#001", "uid-1"), bc("b2", "TEST#002", "uid-2"));
    for n in 1..=2 {
        let g = game("mode.direct-7", n, 2).build();
        ladder::ingest(&app.state, Some(&b1), &g, now).await.unwrap();
        ladder::ingest(&app.state, Some(&b2), &g, now).await.unwrap();
    }
    let player = |id: i64| format!("{}/ladder/api/players/{id}", app.url);
    let pa: Value = reqwest::get(player(a)).await.unwrap().json().await.unwrap();
    assert_eq!((&pa["best_finish"], &pa["achievement"]), (&Value::Null, &json!(false)));
    // A four-player bracket this season: b wins it, a is second; Cy and Di have no account.
    for (key, tag, acct) in [("k-a", "Ava", Some(a)), ("k-b", "Bo", Some(b)), ("k-c", "Cy", None), ("k-d", "Di", None)] {
        sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES (?, ?, 1, ?)")
            .bind(key)
            .bind(tag)
            .bind(acct)
            .execute(&app.state.db)
            .await
            .unwrap();
    }
    let mut br = bracket::build(bracket::Format::SingleElim, 4).unwrap();
    while let Some(&set) = br.ready_sets().first() {
        let id = |i: usize| match br.sets[set as usize].slots[i] {
            bracket::Slot::Entrant(e) => e,
            _ => u32::MAX,
        };
        let w = u8::from(id(1) < id(0));
        br.report(set, w).unwrap();
    }
    sqlx::query(
        "INSERT INTO events (id, name, format, ruleset_json, state, bracket_json, created_at)
         VALUES (1, 'Cup', 'single_elim', '{}', 'complete', ?, ?)",
    )
    .bind(serde_json::to_string(&br).unwrap())
    .bind(now + 1)
    .execute(&app.state.db)
    .await
    .unwrap();
    for (seed, key) in ["k-b", "k-a", "k-c", "k-d"].iter().enumerate() {
        sqlx::query("INSERT INTO entrants (event_id, player_key, seed, engine_build) VALUES (1, ?, ?, 'x')")
            .bind(key)
            .bind(seed as i64)
            .execute(&app.state.db)
            .await
            .unwrap();
    }
    let pa: Value = reqwest::get(player(a)).await.unwrap().json().await.unwrap();
    let pb: Value = reqwest::get(player(b)).await.unwrap().json().await.unwrap();
    assert_eq!(pa["best_finish"], json!({"place": 2, "event_id": 1, "event": "Cup"}));
    assert_eq!(pa["achievement"], false, "second place keeps the plain sheen");
    assert_eq!(pb["best_finish"]["place"], 1);
    assert_eq!(pb["achievement"], true, "an event win earns the foil");
    let board: Value = reqwest::get(format!("{}/ladder/api/leaderboard", app.url)).await.unwrap().json().await.unwrap();
    let row = board["players"].as_array().unwrap().iter().find(|r| r["account_id"] == b).unwrap();
    assert_eq!((&row["best_finish"]["place"], &row["achievement"]), (&json!(1), &json!(true)));
}

/// A bracket entrant reaches its ladder row (stock icon, podium card, medal) through the account
/// that owns its player, never by its name: the event view's `accounts` and the history's
/// placings carry the account; a look-alike tag of no account links to nobody, and a removed
/// user's account is withheld.
#[tokio::test]
async fn event_entrants_link_to_ladder_players_by_account() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (_, a, b) = paired(&app).await;
    // "Cy" is no account's player, but a ladder account goes by "Cy" (its Discord name): the old
    // name match took the one for the other.
    sqlx::query("INSERT INTO discord_profiles (discord_id, username, global_name, updated_at) VALUES ('333', 'cy', 'Cy', 1)")
        .execute(&app.state.db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO accounts (sub, discord_id, created_at, last_seen_at) VALUES ('sub-3', '333', 1, 1)")
        .execute(&app.state.db)
        .await
        .unwrap();
    for (key, tag, acct) in [("k-a", "Ava", Some(a)), ("k-b", "Bo", Some(b)), ("k-c", "Cy", None), ("k-d", "Di", None)] {
        sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES (?, ?, 1, ?)")
            .bind(key)
            .bind(tag)
            .bind(acct)
            .execute(&app.state.db)
            .await
            .unwrap();
    }
    let mut br = bracket::build(bracket::Format::SingleElim, 4).unwrap();
    while let Some(&set) = br.ready_sets().first() {
        let id = |i: usize| match br.sets[set as usize].slots[i] {
            bracket::Slot::Entrant(e) => e,
            _ => u32::MAX,
        };
        br.report(set, u8::from(id(1) < id(0))).unwrap();
    }
    sqlx::query(
        "INSERT INTO events (id, name, format, ruleset_json, state, bracket_json, created_at)
         VALUES (1, 'Cup', 'single_elim', '{}', 'complete', ?, ?)",
    )
    .bind(serde_json::to_string(&br).unwrap())
    .bind(now_unix() + 1)
    .execute(&app.state.db)
    .await
    .unwrap();
    for (seed, key) in ["k-c", "k-a", "k-b", "k-d"].iter().enumerate() {
        sqlx::query("INSERT INTO entrants (event_id, player_key, seed, engine_build) VALUES (1, ?, ?, 'x')")
            .bind(key)
            .bind(seed as i64)
            .execute(&app.state.db)
            .await
            .unwrap();
    }
    let view = get_json(&app, "/v1/events/1").await;
    assert_eq!(view["tags"], json!(["Cy", "Ava", "Bo", "Di"]));
    assert_eq!(view["accounts"], json!([null, a, b, null]));
    let history = get_json(&app, "/v1/history").await;
    let placings = &history[0]["placings"];
    let of = |tag: &str| placings.as_array().unwrap().iter().find(|p| p["tag"] == tag).unwrap()["account_id"].clone();
    assert_eq!((of("Cy"), of("Ava"), of("Bo")), (Value::Null, json!(a), json!(b)));
    // Medals follow the account too: Ava (second) wears silver, Bo (third) bronze.
    let pa = get_json(&app, &format!("/ladder/api/players/{a}")).await;
    assert_eq!(pa["best_finish"]["place"], 2, "{pa}");

    // A removed user's account is withheld from the bracket's pages.
    let sub: String = sqlx::query_scalar("SELECT sub FROM accounts WHERE id = ?").bind(b).fetch_one(&app.state.db).await.unwrap();
    sqlx::query("INSERT INTO account_tombstones (sub_sha256, removed_at) VALUES (?, 1)")
        .bind(autobracket_server::identity::sha256_hex(&sub))
        .execute(&app.state.db)
        .await
        .unwrap();
    assert_eq!(get_json(&app, "/v1/events/1").await["accounts"], json!([null, a, null, null]));

    // The pages key ladder rows by account, never by a lower-cased name.
    for (name, html) in autobracket_server::routes::assembled_pages() {
        assert!(!html.contains("String(p.name).toLowerCase(), p]"), "{name} keys ladder rows by name");
    }
}

#[tokio::test]
async fn disagreeing_streams_hold_the_set_for_an_organiser() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, _, _) = paired(&app).await;
    let now = now_unix();
    let honest = game("mode.direct-3", 1, 1).build();
    let forged = game("mode.direct-3", 1, 2).build();
    ladder::ingest(&app.state, Some(&bc("b1", "TEST#001", "uid-1")), &honest, now).await.unwrap();
    let out = ladder::ingest(&app.state, Some(&bc("b2", "TEST#002", "uid-2")), &forged, now).await.unwrap();
    assert!(matches!(&out, IngestOutcome::Recorded { state, .. } if state == "disputed"), "{out:?}");
    assert_eq!(set_json(&app, set).await["state"], "disputed");
    // An organiser decides.
    let admin = app.web(&TestWeb::admin("sub-admin"));
    let res = admin
        .post_json(&format!("/ladder/api/admin/sets/{set}/resolve"), &json!({"outcome": "a"}))
        .await;
    assert_eq!(res.status(), 204);
    let s = set_json(&app, set).await;
    assert_eq!(s["state"], "done");
    assert_eq!(s["reason"], "decided by an organiser");
}

#[tokio::test]
async fn one_sided_games_wait_then_count_or_are_rejected() {
    for (mode, expect) in [(OneSided::Wait, "counted"), (OneSided::Reject, "excluded"), (OneSided::Accept, "counted")] {
        let app = TestApp::spawn_identity(|cfg| {
            cfg.ladder = Some(LadderConfig { one_sided: mode, one_sided_wait_secs: 300, ..base_ladder() })
        })
        .await;
        let (set, _, _) = paired(&app).await;
        let now = now_unix();
        let g = game("mode.direct-4", 1, 1).build();
        let out = ladder::ingest(&app.state, Some(&bc("b1", "TEST#001", "uid-1")), &g, now).await.unwrap();
        let first = if mode == OneSided::Accept { "counted" } else { "pending" };
        assert!(matches!(&out, IngestOutcome::Recorded { state, .. } if state == first), "{mode:?} {out:?}");
        ladder::tick(&app.state, now + 301).await.unwrap();
        let s = set_json(&app, set).await;
        assert_eq!(s["games"][0]["state"], expect, "{mode:?}");
    }
}

#[tokio::test]
async fn ruleset_and_disconnects_exclude_games_with_reasons() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, _, _) = paired(&app).await;
    let now = now_unix();
    let b1 = bc("b1", "TEST#001", "uid-1");
    let cases = [
        game("mode.direct-5", 1, 1).stage(1).build(),          // not a ladder stage
        game("mode.direct-5", 2, 1).stocks(3).build(),         // not 4 stocks
        game("mode.direct-5", 3, 1).end(7, None).build(),      // no contest
        {
            // A disconnect: no Game End.
            SlpBuilder::new()
                .stage(BF)
                .player(1, 20, PlayerKind::Human)
                .player(2, 2, PlayerKind::Human)
                .online(1, "One", "TEST#001", "uid-1")
                .online(2, "Two", "TEST#002", "uid-2")
                .match_id("mode.direct-5", 4)
                .frame(900, 1, 4, 10.0)
                .frame(900, 2, 4, 20.0)
                .build()
        },
    ];
    for g in &cases {
        let out = ladder::ingest(&app.state, Some(&b1), g, now).await.unwrap();
        assert!(matches!(&out, IngestOutcome::Recorded { state, .. } if state == "excluded"), "{out:?}");
    }
    let s = set_json(&app, set).await;
    let reasons: Vec<&str> = s["games"].as_array().unwrap().iter().map(|g| g["reason"].as_str().unwrap()).collect();
    assert!(reasons[0].contains("stage"), "{reasons:?}");
    assert!(reasons[1].contains("stock"), "{reasons:?}");
    assert!(reasons[2].contains("no contest"), "{reasons:?}");
    assert!(reasons[3].contains("did not finish"), "{reasons:?}");
    assert_eq!(s["state"], "active");
    // LRAS counts as the quitter's loss.
    let g = game("mode.direct-5", 5, 1).end(7, Some(2)).build();
    let out = ladder::ingest(&app.state, Some(&b1), &g, now).await.unwrap();
    assert!(matches!(&out, IngestOutcome::Recorded { state, .. } if state == "pending"), "{out:?}");
    // A game between other codes, or offline, is not a ladder game.
    let offline = SlpBuilder::new().player(1, 2, PlayerKind::Human).player(2, 20, PlayerKind::Cpu).end(2, None).build();
    let out = ladder::ingest(&app.state, Some(&b1), &offline, now).await.unwrap();
    assert!(matches!(out, IngestOutcome::Ignored(_)), "{out:?}");
}

#[tokio::test]
async fn no_show_voids_the_set_and_cools_down_the_missing_player() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, _, b) = paired(&app).await;
    app.state.ladder.set_broadcasts(vec![bc("b1", "TEST#001", "uid-1")]);
    let now = now_unix();
    ladder::tick(&app.state, now + 601).await.unwrap();
    let s = set_json(&app, set).await;
    assert_eq!(s["state"], "void");
    assert!(s["reason"].as_str().unwrap().starts_with("no-show"));
    let until: i64 = sqlx::query_scalar("SELECT until FROM ladder_cooldowns WHERE account_id = ?")
        .bind(b)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert!(until > now + 601);
    let res = join(&app, "sub-2").await;
    assert_eq!(res.status(), 409);
    assert_eq!(join(&app, "sub-1").await.status(), 204);
}

#[tokio::test]
async fn pairing_waits_for_the_window_to_cover_the_gap() {
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig {
            window_base: 100.0,
            window_per_sec: 10.0,
            window_max: 1000.0,
            // The rating window alone (not the only-two-waiters rule).
            solo_pair_secs: 0,
            ..base_ladder()
        })
    })
    .await;
    let a = sign_in(&app, "sub-1", "111").await;
    let b = sign_in(&app, "sub-2", "222").await;
    link(&app, "sub-1", "TEST#001").await;
    link(&app, "sub-2", "TEST#002").await;
    let now = now_unix();
    let mut conn = app.state.db.acquire().await.unwrap();
    let season = ladder::current_season(&mut conn, now).await.unwrap();
    for (acc, r) in [(a, 1500.0), (b, 1800.0)] {
        sqlx::query("INSERT INTO ladder_ratings (account_id, season_id, rating, rd, vol, rated_at) VALUES (?, ?, ?, 60, 0.06, ?)")
            .bind(acc).bind(season).bind(r).bind(now)
            .execute(&mut *conn).await.unwrap();
    }
    drop(conn);
    // Queue directly with a known join time (the background tick uses the real clock).
    for acc in [a, b] {
        // Alive (queue liveness) past the pairing times below.
        sqlx::query("INSERT INTO ladder_queue (account_id, joined_at, client_until) VALUES (?, ?, ?)")
            .bind(acc).bind(now + 1000).bind(now + 100_000)
            .execute(&app.state.db).await.unwrap();
    }
    assert!(ladder::queue::pair(&app.state, now + 1000 + 10).await.unwrap().is_empty(), "gap 300 > window 200");
    let sets = ladder::queue::pair(&app.state, now + 1000 + 25).await.unwrap();
    assert_eq!(sets.len(), 1, "window 350 covers 300");
    // The ready check: sub-1's poll alone leaves the pairing waiting; sub-2's starts the set.
    let status: Value = app.web(&TestWeb::player("sub-1")).post_json("/ladder/api/presence", &json!({})).await.json().await.unwrap();
    assert_eq!(status["state"], "waiting", "{status}");
    // A web GET is not presence (security audit L9); the queue page's POST is.
    app.web(&TestWeb::player("sub-2")).get("/ladder/api/queue").await;
    app.web(&TestWeb::player("sub-2")).get("/ladder/api/me").await;
    let status: Value = app.web(&TestWeb::player("sub-1")).get("/ladder/api/queue").await.json().await.unwrap();
    assert_eq!(status["state"], "waiting", "{status}");
    // Without the CSRF header and Origin a web POST is refused, and nothing changes.
    let r = app.web(&TestWeb::player("sub-2")).request(reqwest::Method::POST, "/ladder/api/presence", &["x-ab-csrf"]).send().await.unwrap();
    assert_eq!(r.status(), 403);
    let status: Value = app.web(&TestWeb::player("sub-1")).get("/ladder/api/queue").await.json().await.unwrap();
    assert_eq!(status["state"], "waiting", "{status}");
    app.web(&TestWeb::player("sub-2")).post_json("/ladder/api/presence", &json!({})).await;
    let status: Value = app.web(&TestWeb::player("sub-1")).get("/ladder/api/queue").await.json().await.unwrap();
    assert_eq!(status["state"], "matched");
    assert_eq!(status["opponent_code"], "TEST#002");
}

/// A signed-in player enters an open bracket from the website: no command line. Signed out is
/// told so; a sign-up without signing in is refused; an account without a player, a closed bracket and a second sign-up are refused by code.
#[tokio::test]
async fn website_sign_up_enters_the_accounts_player() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let a = sign_in(&app, "sub-a", "1001").await;
    sign_in(&app, "sub-b", "1002").await;
    for (id, st) in [(1, "signup"), (2, "running")] {
        sqlx::query(
            "INSERT INTO events (id, name, format, ruleset_json, state, created_at) VALUES (?, 'Cup', 'single_elim', '{}', ?, 1)",
        )
        .bind(id)
        .bind(st)
        .execute(&app.state.db)
        .await
        .unwrap();
    }
    sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES ('k-a', 'Ava', 1, ?)")
        .bind(a)
        .execute(&app.state.db)
        .await
        .unwrap();
    assert_eq!(get_json(&app, "/v1/events/1/signup").await, json!({"signed_in": false, "entered": false, "player": false, "checkin": null, "checked_in": false}));
    assert_eq!(get_as(&app, "sub-a", "/v1/events/1/signup").await, json!({"signed_in": true, "entered": false, "player": true, "checkin": null, "checked_in": false}));
    assert_eq!(get_as(&app, "sub-b", "/v1/events/1/signup").await, json!({"signed_in": true, "entered": false, "player": false, "checkin": null, "checked_in": false}));
    let post = |sub: &'static str, id: i64| {
        let app = &app;
        async move {
            let res = app
                .web(&TestWeb::player(sub))
                .request(reqwest::Method::POST, &format!("/v1/events/{id}/signup"), &[])
                .send()
                .await
                .unwrap();
            let status = res.status().as_u16();
            let code = res.json::<Value>().await.ok().and_then(|v| v["code"].as_str().map(str::to_owned));
            (status, code)
        }
    };
    let anon = reqwest::Client::new().post(format!("{}/v1/events/1/signup", app.url)).send().await.unwrap();
    assert!(matches!(anon.status().as_u16(), 401 | 403), "{}", anon.status());
    assert_eq!(post("sub-a", 1).await, (201, None));
    assert_eq!(get_as(&app, "sub-a", "/v1/events/1/signup").await, json!({"signed_in": true, "entered": true, "player": true, "checkin": null, "checked_in": false}));
    assert_eq!(post("sub-a", 1).await, (409, Some("entered".into())));
    assert_eq!(post("sub-a", 2).await, (409, Some("not_open".into())));
    assert_eq!(post("sub-b", 1).await, (409, Some("no_player".into())));
    let view: Value = get_json(&app, "/v1/events/1").await;
    assert!(view.to_string().contains("Ava"), "{view}");
}

/// A signed-up player withdraws from the website while sign-ups are open: the entry goes, the
/// count drops, the seeds stay contiguous and they can sign up again. Once the bracket is
/// drawn a withdrawal is refused; signed out or without the CSRF header it is refused too.
#[tokio::test]
async fn website_withdraw_removes_the_entry_while_signups_are_open() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let a = sign_in(&app, "sub-a", "1001").await;
    let b = sign_in(&app, "sub-b", "1002").await;
    sqlx::query(
        "INSERT INTO events (id, name, format, ruleset_json, state, created_at) VALUES (1, 'Cup', 'single_elim', '{}', 'signup', 1)",
    )
    .execute(&app.state.db)
    .await
    .unwrap();
    for (key, tag, account) in [("k-a", "Ava", a), ("k-b", "Bo", b)] {
        sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES (?, ?, 1, ?)")
            .bind(key)
            .bind(tag)
            .bind(account)
            .execute(&app.state.db)
            .await
            .unwrap();
    }
    let call = |method: reqwest::Method, sub: &'static str, omit: &'static [&'static str]| {
        let app = &app;
        async move {
            let res = app
                .web(&TestWeb::player(sub))
                .request(method, "/v1/events/1/signup", omit)
                .send()
                .await
                .unwrap();
            let status = res.status().as_u16();
            let code = res.json::<Value>().await.ok().and_then(|v| v["code"].as_str().map(str::to_owned));
            (status, code)
        }
    };
    let entrants = || async {
        let view: Value = get_json(&app, "/v1/events/1").await;
        view["summary"]["entrants"].as_u64().unwrap()
    };
    let seeds = || async {
        sqlx::query_as::<_, (String, i64)>("SELECT player_key, seed FROM entrants WHERE event_id = 1 ORDER BY seed")
            .fetch_all(&app.state.db)
            .await
            .unwrap()
    };
    use reqwest::Method;
    assert_eq!(call(Method::POST, "sub-a", &[]).await, (201, None));
    assert_eq!(call(Method::POST, "sub-b", &[]).await, (201, None));
    assert_eq!(entrants().await, 2);

    // Signed out, or without the CSRF header: refused, nothing changes.
    let anon = reqwest::Client::new().delete(format!("{}/v1/events/1/signup", app.url)).send().await.unwrap();
    assert!(matches!(anon.status().as_u16(), 401 | 403), "{}", anon.status());
    assert_eq!(call(Method::DELETE, "sub-a", &["x-ab-csrf"]).await.0, 403);
    assert_eq!(entrants().await, 2);

    // Withdraw: the count drops, Bo moves up to seed 0, the status says not entered.
    assert_eq!(call(Method::DELETE, "sub-a", &[]).await, (204, None));
    assert_eq!(entrants().await, 1);
    assert_eq!(seeds().await, [("k-b".to_owned(), 0)]);
    assert_eq!(get_as(&app, "sub-a", "/v1/events/1/signup").await, json!({"signed_in": true, "entered": false, "player": true, "checkin": null, "checked_in": false}));
    assert_eq!(call(Method::DELETE, "sub-a", &[]).await, (409, Some("not_entered".into())));

    // And sign up again, at the back.
    assert_eq!(call(Method::POST, "sub-a", &[]).await, (201, None));
    assert_eq!(entrants().await, 2);
    assert_eq!(seeds().await, [("k-b".to_owned(), 0), ("k-a".to_owned(), 1)]);

    // Once the bracket is drawn, no withdrawal from the website.
    autobracket_server::lifecycle::start_event(&app.state, 1).await.unwrap();
    assert_eq!(call(Method::DELETE, "sub-a", &[]).await, (409, Some("not_open".into())));
    assert_eq!(seeds().await.len(), 2);
}

#[tokio::test]
async fn ladder_routes_are_404_when_off() {
    let app = TestApp::spawn(|_| {}).await;
    let res = reqwest::get(format!("{}/ladder/api/leaderboard", app.url)).await.unwrap();
    assert_eq!(res.status(), 404);
}

/// End to end: both players broadcast every game of a best of 3 live; the ladder Launcher (a
/// fake with the real Launcher's start-second file names) watches one of the two streams at a
/// time, alternating between games, so the two copies never clash in one file. The set is
/// recorded, both codes are proven, ratings move and the result reaches the (fake) Discord
/// webhook.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn end_to_end_fake_launcher_to_discord_post() {
    // Fake Discord webhook.
    let posted = Arc::new(Mutex::new(Vec::<Value>::new()));
    let sink = posted.clone();
    let hook_app = axum::Router::new().route(
        "/api/webhooks/1/x",
        axum::routing::post(move |axum::Json(v): axum::Json<Value>| {
            let sink = sink.clone();
            async move {
                sink.lock().unwrap().push(v);
                axum::http::StatusCode::NO_CONTENT
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hook_addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, hook_app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let launcher = FakeLauncher::start(0, dir.path().join("Spectate")).await.unwrap();
    launcher.set_game_time(Duration::from_millis(200));
    let webhook_file = dir.path().join("webhook-url");
    std::fs::write(&webhook_file, format!("http://{hook_addr}/api/webhooks/1/x")).unwrap();
    let (url, spectate) = (launcher.url(), launcher.spectate_dir().to_path_buf());
    let app = TestApp::spawn_identity(move |cfg| {
        cfg.ladder = Some(LadderConfig {
            viewer: Some(autobracket_server::ladder::config::ViewerSection {
                url,
                spectate_dir: Some(spectate),
                max_watching: 8,
                one_per_set: true,
                alternate: true,
                list_interval_ms: 100,
                source: autobracket_server::ladder::config::ViewerSource::Launcher,
                ..Default::default()
            }),
            webhook_url_file: Some(webhook_file),
            webhook_url_prefix: format!("http://{hook_addr}/api/webhooks/"),
            ..base_ladder()
        })
    })
    .await;
    let (set, a, b) = paired(&app).await;

    // Both players broadcast to the ladder account.
    launcher.add_broadcast("b1", "TEST#001", "TEST#001", "uid-1");
    launcher.add_broadcast("b2", "TEST#002", "TEST#002", "uid-2");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut watched_ids = Vec::new();
    // Player 1 wins 2-1. Each game is played live on both broadcasts at once.
    for (n, w) in [(1u32, 1u8), (2, 2), (3, 1)] {
        // Wait until exactly one of the two is watched: player 1's first, then alternating.
        let expect = if n % 2 == 1 { "b1" } else { "b2" };
        let id = loop {
            let w = launcher.watching();
            if w.len() == 1 && w[0] == expect {
                break w[0].clone();
            }
            assert!(w.len() < 2, "both broadcasts of one match watched: {w:?}");
            assert!(tokio::time::Instant::now() < deadline, "nothing watched");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        watched_ids.push(id);
        let g = game("mode.direct-e2e", n, w).build();
        let p1 = launcher.play_live("b1", g.clone());
        let p2 = launcher.play_live("b2", g);
        assert!(p1 ^ p2, "exactly one stream records the game");
        // Wait for the game to count.
        loop {
            let s = set_json(&app, set).await;
            let counted = s["games"].as_array().unwrap().iter().filter(|g| g["state"] == "counted").count();
            if counted == n as usize {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "game {n} not counted: {s}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // Real games last minutes; keep the Launcher's start-second file names apart.
        tokio::time::sleep(Duration::from_millis(1100)).await;
    }
    assert!(watched_ids.contains(&"b1".to_string()) && watched_ids.contains(&"b2".to_string()),
        "the watched stream alternates: {watched_ids:?}");

    let s = set_json(&app, set).await;
    assert_eq!(s["state"], "done", "{s}");
    assert_eq!(s["wins"], json!([2, 1]));
    assert_eq!(s["winner"], a);
    // Both codes proven by their broadcasts.
    let proven: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ladder_links WHERE slippi_uid IS NOT NULL")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(proven, 2);
    let pa: Value = reqwest::get(format!("{}/ladder/api/players/{a}", app.url)).await.unwrap().json().await.unwrap();
    let pb: Value = reqwest::get(format!("{}/ladder/api/players/{b}", app.url)).await.unwrap().json().await.unwrap();
    assert!(pa["rating"].as_f64().unwrap() > 1500.0 && pb["rating"].as_f64().unwrap() < 1500.0);
    // The result post reaches the webhook.
    loop {
        if let Some(v) = posted.lock().unwrap().first().cloned() {
            let text = v["content"].as_str().unwrap().to_string();
            assert!(text.contains("beat") && text.contains("2-1"), "{text}");
            assert_eq!(v["allowed_mentions"], json!({"parse": []}));
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "no post");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // The pages are served.
    for page in ["/ladder", "/ladder/queue", &format!("/ladder/players/{a}"), &format!("/ladder/sets/{set}")] {
        let res = reqwest::get(format!("{}{page}", app.url)).await.unwrap();
        assert_eq!(res.status(), 200, "{page}");
    }
}

#[tokio::test]
async fn present_opponent_counts_a_single_stream_game_at_once() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, _, _) = paired(&app).await;
    let b1 = bc("b1", "TEST#001", "uid-1");
    // Both broadcasting; the Launcher watched only player 1's.
    app.state.ladder.set_broadcasts(vec![b1.clone(), bc("b2", "TEST#002", "uid-2")]);
    let g = game("mode.direct-8", 1, 1).build();
    let out = ladder::ingest(&app.state, Some(&b1), &g, now_unix()).await.unwrap();
    assert!(matches!(&out, IngestOutcome::Recorded { state, .. } if state == "counted"), "{out:?}");
    assert_eq!(set_json(&app, set).await["wins"], json!([1, 0]));
}

#[tokio::test]
async fn lost_games_are_noted_for_a_replay() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, _, _) = paired(&app).await;
    ladder::ingest::lost(&app.state, Some(&bc("b1", "TEST#001", "uid-1")), "clash", now_unix()).await.unwrap();
    let s = set_json(&app, set).await;
    assert_eq!(s["games"][0]["state"], "excluded");
    assert!(s["games"][0]["reason"].as_str().unwrap().contains("replay"));
}

#[test]
fn no_show_cooldowns_double_up_to_the_cap() {
    let cfg = LadderConfig { no_show_cooldown_secs: 900, no_show_cooldown_max_secs: 3 * 3600, ..LadderConfig::default() };
    let v: Vec<i64> = (1..=6).map(|n| ladder::queue::cooldown_secs(&cfg, n)).collect();
    assert_eq!(v, [900, 1800, 3600, 7200, 10800, 10800]);
}

#[tokio::test]
async fn ingest_stores_final_damage() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (_set, _a, _b) = paired(&app).await;
    let g = game("mode.direct-9", 1, 2)
        .frame(4000, 1, 0, 37.0)
        .frame(4000, 2, 3, 112.0)
        .build();
    let b1 = bc("b1", "TEST#001", "uid-1");
    ladder::ingest(&app.state, Some(&b1), &g, now_unix()).await.unwrap();
    let (a, b): (Option<f64>, Option<f64>) =
        sqlx::query_as("SELECT damage_a, damage_b FROM ladder_games")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!((a, b), (Some(37.0), Some(112.0)));
}

/// A best-of-3 set between TEST#001 (a) and TEST#002 (b) that b wins 2–0 through both streams,
/// rated, with its recaps built; returns (set id, account a, account b).
async fn finished_set(app: &TestApp) -> (i64, i64, i64) {
    let (set, a, b) = paired(app).await;
    let now = now_unix();
    let (b1, b2) = (bc("b1", "TEST#001", "uid-1"), bc("b2", "TEST#002", "uid-2"));
    for n in 1..=2 {
        let g = game("mode.direct-7", n, 2).build();
        ladder::ingest(&app.state, Some(&b1), &g, now).await.unwrap();
        ladder::ingest(&app.state, Some(&b2), &g, now).await.unwrap();
    }
    assert_eq!(set_json(app, set).await["state"], "done");
    (set, a, b)
}

async fn share_of(app: &TestApp, set: i64, account: i64) -> String {
    sqlx::query_scalar("SELECT share_id FROM recaps WHERE scope = 'set' AND subject_id = ? AND account_id = ?")
        .bind(set)
        .bind(account)
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

async fn get_json(app: &TestApp, path: &str) -> Value {
    reqwest::get(format!("{}{path}", app.url)).await.unwrap().json().await.unwrap()
}

/// `path` as signed-in `sub` sees it.
async fn get_as(app: &TestApp, sub: &str, path: &str) -> Value {
    app.web(&TestWeb::player(sub)).get(path).await.json().await.unwrap()
}

/// Every `share_id` anywhere in `v`, as strings (nulls skipped).
fn share_ids(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                if k == "share_id" {
                    if let Some(s) = x.as_str() {
                        out.push(s.to_owned());
                    }
                } else {
                    out.extend(share_ids(x));
                }
            }
        }
        Value::Array(xs) => xs.iter().for_each(|x| out.extend(share_ids(x))),
        _ => {}
    }
    out
}

#[tokio::test]
async fn player_api_includes_rating_history_and_share_ids() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, a, b) = finished_set(&app).await;
    // Charts for both games (synthetic), then the recaps rebuilt with them.
    let games: Vec<i64> = sqlx::query_scalar("SELECT id FROM ladder_games WHERE set_id = ? ORDER BY id")
        .bind(set)
        .fetch_all(&app.state.db)
        .await
        .unwrap();
    for g in &games {
        sqlx::query(
            "INSERT INTO game_winprob (game_id, state, series_json, at)
             VALUES (?, 'done', '{\"lower_port\":1,\"points\":[[0,0.5],[60,0.3],[120,0.1]]}', 1)",
        )
        .bind(g)
        .execute(&app.state.db)
        .await
        .unwrap();
    }
    {
        let mut c = app.state.db.acquire().await.unwrap();
        autobracket_server::recap::build_set_recaps(&mut c, set, now_unix()).await.unwrap();
    }

    // b, signed in, on their own page.
    let pb = get_as(&app, "sub-2", &format!("/ladder/api/players/{b}")).await;
    let line = pb["rating_history"].as_array().unwrap();
    assert_eq!(line.len(), 2, "{pb}");
    assert_eq!(line[0]["rating"], 1500.0);
    assert_eq!(line[0]["set_id"], Value::Null);
    assert_eq!(line[1]["set_id"], set);
    assert!(line[1]["rating"].as_f64().unwrap() > 1500.0);
    assert_eq!(pb["rank"], 1);
    assert!(pb["last_delta"].as_f64().unwrap() > 0.0);
    let row = &pb["sets"][0];
    assert_eq!(row["result"], "won");
    assert_eq!(row["wins"], json!([2, 0]));
    assert_eq!(row["share_id"], share_of(&app, set, b).await);
    assert!(row["delta"].as_f64().unwrap() > 0.0);
    // b is port 2, so b's line is 1 − p: 0.5, 0.7, 0.9 per game.
    let wp: Vec<f64> = row["winprob"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    assert_eq!(wp.len(), 6, "{wp:?}");
    assert!((wp[2] - 0.9).abs() < 1e-3, "{wp:?}");

    let pa = get_as(&app, "sub-1", &format!("/ladder/api/players/{a}")).await;
    assert_eq!(pa["sets"][0]["result"], "lost");
    assert_eq!(pa["sets"][0]["share_id"], share_of(&app, set, a).await);
    assert!(pa["sets"][0]["delta"].as_f64().unwrap() < 0.0);
    assert!(pa["last_delta"].as_f64().unwrap() < 0.0);
    assert_eq!(pa["rank"], 2);
}

/// Recap links are the player's own: nobody else sees them, signed in or not.
#[tokio::test]
async fn share_ids_go_only_to_their_own_player() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, a, b) = finished_set(&app).await;
    sign_in(&app, "sub-3", "333").await;
    let (share_a, share_b) = (share_of(&app, set, a).await, share_of(&app, set, b).await);
    for path in [format!("/ladder/api/players/{a}"), format!("/ladder/api/players/{b}"), format!("/ladder/api/sets/{set}"),
        "/ladder/api/leaderboard".to_owned()]
    {
        assert_eq!(share_ids(&get_json(&app, &path).await), Vec::<String>::new(), "anonymous {path}");
        assert_eq!(share_ids(&get_as(&app, "sub-3", &path).await), Vec::<String>::new(), "a bystander {path}");
    }
    // Each player sees none on the other's page.
    assert_eq!(share_ids(&get_as(&app, "sub-1", &format!("/ladder/api/players/{b}")).await), Vec::<String>::new());
    assert_eq!(share_ids(&get_as(&app, "sub-2", &format!("/ladder/api/players/{a}")).await), Vec::<String>::new());
    // On the set, each sees their own side's and never the opponent's.
    let sa = get_as(&app, "sub-1", &format!("/ladder/api/sets/{set}")).await;
    assert_eq!(share_ids(&sa), vec![share_a.clone()]);
    assert_eq!(sa["a"]["share_id"], share_a);
    assert_eq!(sa["b"]["share_id"], Value::Null);
    let sb = get_as(&app, "sub-2", &format!("/ladder/api/sets/{set}")).await;
    assert_eq!(share_ids(&sb), vec![share_b]);
    assert_eq!(sb["a"]["share_id"], Value::Null);
}

/// What a signed-in viewer is answered (their own `share_id`, their own row, their code) is
/// never cached, and every answer that reads the session says so with `Vary: Cookie`.
#[tokio::test]
async fn signed_in_ladder_json_is_never_cached() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, a, _) = finished_set(&app).await;
    let paths = [
        format!("/ladder/api/players/{a}"),
        format!("/ladder/api/sets/{set}"),
        "/ladder/api/leaderboard".to_owned(),
        "/ladder/api/me".to_owned(),
        "/ladder/api/queue".to_owned(),
    ];
    for path in &paths {
        let res = app.web(&TestWeb::player("sub-1")).get(path).await;
        assert_eq!(res.status(), 200, "{path}");
        assert_eq!(res.headers()["cache-control"], "no-store", "{path}");
        assert_eq!(res.headers()["vary"], "Cookie", "{path}");
    }
    // Signed out, the public answer may be cached, but only for requests without the cookie.
    for path in &paths[..3] {
        let res = reqwest::get(format!("{}{path}", app.url)).await.unwrap();
        assert_eq!(res.status(), 200, "{path}");
        assert!(res.headers().get("cache-control").is_none(), "{path}");
        assert_eq!(res.headers()["vary"], "Cookie", "{path}");
    }
}

/// A removed user (their `sub` tombstoned) is "player {id}" in the leaderboard, player and set
/// JSON, as on recaps and overlays.
#[tokio::test]
async fn anonymised_players_are_hidden_in_ladder_json() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, a, b) = finished_set(&app).await;
    let hidden = format!("player {b}");
    for (key, tag, id) in [("ka", "Player One", a), ("kb", "Player Two", b)] {
        sqlx::query("INSERT INTO players (key, tag, created_at, account_id) VALUES (?, ?, 1, ?)")
            .bind(key)
            .bind(tag)
            .bind(id)
            .execute(&app.state.db)
            .await
            .unwrap();
    }
    let s = get_json(&app, &format!("/ladder/api/sets/{set}")).await;
    assert_ne!(s["b"]["name"], hidden, "named before removal");
    let sub: String = sqlx::query_scalar("SELECT sub FROM accounts WHERE id = ?")
        .bind(b)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO account_tombstones (sub_sha256, removed_at) VALUES (?, 1)")
        .bind(autobracket_server::identity::sha256_hex(&sub))
        .execute(&app.state.db)
        .await
        .unwrap();

    let s = get_json(&app, &format!("/ladder/api/sets/{set}")).await;
    assert_eq!(s["b"]["name"], hidden);
    assert_ne!(s["a"]["name"], format!("player {a}"), "the other player keeps their name");
    let pa = get_json(&app, &format!("/ladder/api/players/{a}")).await;
    assert_eq!(pa["sets"][0]["opponent"], hidden);
    let pb = get_json(&app, &format!("/ladder/api/players/{b}")).await;
    assert_eq!(pb["name"], hidden);
    let board = get_json(&app, "/ladder/api/leaderboard").await;
    let row = board["players"].as_array().unwrap().iter().find(|r| r["account_id"] == b).unwrap();
    assert_eq!(row["name"], hidden);
    assert_eq!(row["card"], false, "an anonymised player's card page is a 404: no link to it");
    let other = board["players"].as_array().unwrap().iter().find(|r| r["account_id"] == a).unwrap();
    assert_eq!(other["card"], true);
    assert_eq!(board["recent"][0]["b"]["name"], hidden);
    assert_ne!(board["recent"][0]["a"]["name"], format!("player {a}"));
}

#[tokio::test]
async fn player_api_rows_without_a_recap_have_no_share_id() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, a, _b) = paired(&app).await;
    let pa = get_as(&app, "sub-1", &format!("/ladder/api/players/{a}")).await;
    assert_eq!(pa["sets"][0]["id"], set);
    assert_eq!(pa["sets"][0]["share_id"], Value::Null);
    assert_eq!(pa["sets"][0]["winprob"], Value::Null);
    assert_eq!(pa["sets"][0]["delta"], Value::Null);
    assert_eq!(pa["rating_history"], json!([]));
    assert_eq!(pa["last_delta"], Value::Null);
}

#[tokio::test]
async fn set_api_includes_share_id_for_each_player() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, a, b) = paired(&app).await;
    // Not finished yet: no recap, no rating change.
    let s = get_as(&app, "sub-1", &format!("/ladder/api/sets/{set}")).await;
    assert_eq!(s["a"]["share_id"], Value::Null);
    assert_eq!(s["b"]["rating_after"], Value::Null);

    let now = now_unix();
    let (b1, b2) = (bc("b1", "TEST#001", "uid-1"), bc("b2", "TEST#002", "uid-2"));
    for n in 1..=2 {
        let g = game("mode.direct-7", n, 2).build();
        ladder::ingest(&app.state, Some(&b1), &g, now).await.unwrap();
        ladder::ingest(&app.state, Some(&b2), &g, now).await.unwrap();
    }
    // Each player, signed in, gets their own side's link.
    let sa = get_as(&app, "sub-1", &format!("/ladder/api/sets/{set}")).await;
    let sb = get_as(&app, "sub-2", &format!("/ladder/api/sets/{set}")).await;
    assert_eq!(sa["state"], "done");
    assert_eq!(sa["a"]["account_id"], a);
    assert_eq!(sa["a"]["share_id"], share_of(&app, set, a).await);
    assert_eq!(sb["b"]["share_id"], share_of(&app, set, b).await);
    assert_ne!(sa["a"]["share_id"], sb["b"]["share_id"]);
    // Ratings are public.
    let s = set_json(&app, set).await;
    assert_eq!(s["a"]["rating_before"], 1500.0);
    assert!(s["a"]["rating_after"].as_f64().unwrap() < 1500.0);
    assert!(s["b"]["rating_after"].as_f64().unwrap() > 1500.0);
}

#[tokio::test]
async fn leaderboard_rows_carry_last_ten_trend_and_delta() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let (set, a, b) = finished_set(&app).await;
    let board = get_json(&app, "/ladder/api/leaderboard").await;
    assert_eq!(board["total"], 2);
    assert_eq!(board["sets"], 1);
    assert_eq!(board["queued"], 0);
    let top = &board["players"][0];
    assert_eq!(top["account_id"], b);
    assert_eq!(top["rank"], 1);
    assert_eq!(top["last10"], json!([1, 0]));
    let trend = top["trend"].as_array().unwrap();
    assert_eq!(trend.len(), 2);
    assert_eq!(trend[0], 1500.0);
    assert!(top["delta"].as_f64().unwrap() > 0.0);
    let low = &board["players"][1];
    assert_eq!(low["account_id"], a);
    assert_eq!(low["rank"], 2);
    assert_eq!(low["last10"], json!([0, 1]));
    assert!(low["delta"].as_f64().unwrap() < 0.0);
    assert_eq!(board["recent"][0]["id"], set);
    assert_eq!(board["recent"][0]["wins"], json!([0, 2]));
    assert_eq!(board["recent"][0]["b"]["account_id"], b);
    assert_eq!(board["recent"][0]["b"]["name"], board_name(&board, b));
}

/// The name the board gives account `id`.
fn board_name(board: &Value, id: i64) -> Value {
    board["players"].as_array().unwrap().iter().find(|p| p["account_id"] == id).unwrap()["name"].clone()
}

/// Queue and link refusals carry a stable `code` for the page's label.
#[tokio::test]
async fn refusals_carry_a_code() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    sign_in(&app, "sub-1", "111").await;
    let no_code: Value = join(&app, "sub-1").await.json().await.unwrap();
    assert_eq!(no_code["code"], "no_code");
    let res = app.web(&TestWeb::player("sub-1")).post_json("/ladder/api/link", &json!({"code": "nope"})).await;
    assert_eq!(res.json::<Value>().await.unwrap()["code"], "bad_code");
    assert_eq!(link(&app, "sub-1", "TEST#001").await, 204);
    sign_in(&app, "sub-2", "222").await;
    let res = app.web(&TestWeb::player("sub-2")).post_json("/ladder/api/link", &json!({"code": "TEST#001"})).await;
    assert_eq!(res.status(), 409);
    assert_eq!(res.json::<Value>().await.unwrap()["code"], "code_in_use");
}

// ---- the copy rule: every page carries labels and numbers, no sentences -------------------

#[path = "common/copy_rule.rs"]
mod copy_rule;
use copy_rule::{js_built, prose_in, sentence_like};

#[test]
fn the_prose_check_catches_a_sentence() {
    // An empty-state sentence, as a page script would add it: caught.
    let page = "<body><p>Ladder</p><script>\nrows.append(el(\"li\", null, \"No rated sets yet.\"));\n</script></body>";
    assert_eq!(prose_in(page), vec!["No rated sets yet.".to_owned()]);
    let page = "<body><p>Sign in with Discord to play</p><script></script></body>";
    assert_eq!(prose_in(page).len(), 1);
    // A short sentence with no full stop: caught.
    let page = "<body><p>Nothing on air</p><script></script></body>";
    assert_eq!(prose_in(page), vec!["Nothing on air".to_owned()]);
    let page = "<body><script>setNotice(\"status\", \"Nobody entered yet\");</script></body>";
    assert_eq!(prose_in(page), vec!["Nobody entered yet".to_owned()]);
    // A sentence in an attribute: caught.
    let page = "<body><img alt=\"The fighters on stage\"><input value=\"Type your code here\"></body>";
    assert_eq!(prose_in(page).len(), 2);
    // A sentence put together from pieces, none of which is one alone: caught.
    let page = "<body><script>p.textContent = \"Game \" + n + \" is \" + \"over\";</script></body>";
    assert_eq!(prose_in(page), vec!["Game  is over".to_owned()]);
    let page = "<body><script>p.textContent = [\"Next\", \"set\", \"soon\"].join(\" \");</script></body>";
    assert_eq!(prose_in(page), vec![".join(\" \")".to_owned()]);
    let page = "<body><script>p.textContent = names.join(\" and \");</script></body>";
    assert_eq!(prose_in(page), vec![".join(\" and \")".to_owned()]);
    // One-letter and hyphenated words count: a three-word sentence is caught.
    let page = "<body><p>Watch a set</p><script></script></body>";
    assert_eq!(prose_in(page), vec!["Watch a set".to_owned()]);
    let page = "<body><p>Sign-ups open soon</p><script></script></body>";
    assert_eq!(prose_in(page), vec!["Sign-ups open soon".to_owned()]);
    // A sentence a ternary puts together: caught, whichever branch is taken.
    let js = "t.textContent = a + (won ? \" beat \" : \" lost to \") + b;";
    assert_eq!(js_built(js), vec!["\" beat \" : \" lost to \"".to_owned()]);
    let page = format!("<body><script>{js}</script></body>");
    assert_eq!(prose_in(&page), vec!["\" beat \" : \" lost to \"".to_owned()]);
    // However the branches and the ternary are spaced.
    for js in [
        "t.textContent = a + \" \" + (won ? \"beat\" : \"lost to\") + \" \" + b;",
        "t.textContent = a + \" \"+(won?\"beat\":\"lost to\")+\" \" + b;",
    ] {
        let page = format!("<body><script>{js}</script></body>");
        assert_eq!(prose_in(&page), vec!["\"beat\" : \"lost to\"".to_owned()], "{js}");
    }
    // Labels pass, and so do computed joins, label pieces, label ternaries and the page's own
    // class lists.
    for label in ["Locked · until ", "Recap ▸", "Members only", "Rating · last 10", "vs Five",
        "Data from Lunar Melee (lunarmelee.com)", "Best of 3", "Error 500",
        "autobracket-client register --server", "Sign-ups open", "Grand final reset", "W 2–1"] {
        assert!(!sentence_like(label), "{label}");
    }
    let page = "<body><script>a.textContent = \"Season · \" + s + \" · \" + n; pts.map(f).join(\" \"); k.join(\",\"); \
        u.textContent = n === 1 ? \"Set\" : \"Sets\"; v.textContent = n + (one ? \" set\" : \" sets\");</script></body>";
    assert_eq!(prose_in(page), Vec::<String>::new());
    let page = "<html><style>.ld-box {} .ld-below {} .ld-full {} .n, .q {} .wide {}</style><body><script>\
        el(\"div\", \"ld-box ld-below ld-full\"); el(\"td\", \"n q wide\");</script></body></html>";
    assert_eq!(prose_in(page), Vec::<String>::new());
    // A class list only passes when the page defines every class in it.
    let page = "<html><style>.ld-box {}</style><body><script>el(\"div\", \"ld-box is here\");</script></body></html>";
    assert_eq!(prose_in(page).len(), 1);
}

/// Every page the server can serve, site.js and the shell included, is labels and numbers.
#[test]
fn every_page_carries_no_prose() {
    let pages = autobracket_server::routes::assembled_pages();
    assert!(pages.len() >= 17);
    let mut found = Vec::new();
    for (name, html) in pages {
        assert!(html.contains("AB.showQueue();"), "{name}: the page script follows site.js");
        found.extend(prose_in(&html).into_iter().map(|p| format!("{name}: {p}")));
    }
    assert_eq!(found, Vec::<String>::new());
}

/// The served ladder pages as the routes answer them (the shell's placeholders filled).
#[tokio::test]
async fn ladder_pages_carry_no_prose() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    // The player and set pages are 404s for ids that do not exist: seed one of each.
    sqlx::query("INSERT INTO ladder_links (account_id, code, linked_at) VALUES (1, 'TEST#001', 1)")
        .execute(&app.state.db)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO ladder_sets (id, season_id, a, b, code_a, code_b, best_of, state, created_at, last_activity_at)
         VALUES (1, 1, 1, 2, 'TEST#001', 'TEST#002', 3, 'active', 1, 1)",
    )
    .execute(&app.state.db)
    .await
    .unwrap();
    for path in ["/ladder", "/ladder/queue", "/ladder/players/1", "/ladder/sets/1"] {
        let html = reqwest::get(format!("{}{path}", app.url)).await.unwrap().text().await.unwrap();
        assert!(html.contains("AB.showQueue();"), "{path}: the page script follows site.js");
        assert_eq!(prose_in(&html), Vec::<String>::new(), "{path}");
    }
}

/// The queue page's code box: signed out it is disabled and offers Sign in (the auth proxy's
/// sign-in, back to the queue); a refused save shows inline under the box as a label. The
/// save route answers a signed-out visitor 401 (`/me` answers `account_id: null`): the page keys on both.
#[tokio::test]
async fn queue_code_box_signed_out_offers_sign_in() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let html = reqwest::get(format!("{}/ladder/queue", app.url)).await.unwrap().text().await.unwrap();
    assert!(
        html.contains(r#"<a id="sign-in" class="btn btn-accent" href="/oauth2/sign_in?rd=/ladder/queue" hidden>Sign in</a>"#),
        "a hidden Sign in button in the code box"
    );
    assert!(html.contains(r#"id="code-error" role="status""#), "an inline error slot under the box");
    // The script disables the box when /me has no account, and on a 401 save; the inline label.
    for needle in [
        "$(\"code\").disabled = !signedIn;",
        "$(\"save-code\").disabled = !signedIn;",
        "$(\"sign-in\").hidden = signedIn;",
        "function signedOut() {\n    codeBox(false);",
        "if (m.account_id === null) signedOut();",
        "\"Not saved · \" + refusal(e)",
        ".catch((e) => codeError(saveRefusal(e)))",
    ] {
        assert!(html.contains(needle), "{needle}");
    }
    let res = reqwest::Client::new()
        .post(format!("{}/ladder/api/link", app.url))
        .header("x-ab-csrf", "1")
        .json(&json!({"code": "MAPL#1"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    assert!(prose_in(&html).is_empty());
}

/// `/ladder/api/me` carries the account's Discord avatar URL: its own picture when the profile has
/// a hash, Discord's default avatar when it has none, and a URL only ever built from a numeric id
/// and a checked hash.
#[tokio::test]
async fn me_carries_the_discord_avatar() {
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let hash = "0123456789abcdef0123456789abcdef";
    sign_in(&app, "av-1", "4194304").await;
    sign_in(&app, "av-2", "8388608").await;
    sign_in(&app, "av-3", "12582912").await;
    for (id, avatar) in [("4194304", Some(hash)), ("8388608", None), ("12582912", Some("x/../evil"))] {
        sqlx::query(
            "INSERT INTO discord_profiles (discord_id, username, global_name, avatar, updated_at)
             VALUES (?, 'u', NULL, ?, 0)
             ON CONFLICT(discord_id) DO UPDATE SET avatar = excluded.avatar",
        )
        .bind(id)
        .bind(avatar)
        .execute(&app.state.db)
        .await
        .unwrap();
    }
    let me = |sub: &'static str| {
        let app = &app;
        async move {
            let r: Value = app.web(&TestWeb::player(sub)).get("/ladder/api/me").await.json().await.unwrap();
            r["avatar"].clone()
        }
    };
    assert_eq!(me("av-1").await, format!("https://cdn.discordapp.com/avatars/4194304/{hash}.png?size=64"));
    // 8388608 >> 22 = 2.
    assert_eq!(me("av-2").await, "https://cdn.discordapp.com/embed/avatars/2.png?size=64");
    // A hash that is not one is not used; the default avatar stands (12582912 >> 22 = 3).
    assert_eq!(me("av-3").await, "https://cdn.discordapp.com/embed/avatars/3.png?size=64");
}

/// The game's own sign-in (identity.native_client_id): a bearer token of the native app.
fn game_token(app: &TestApp, sub: &str, aud: &str, exp_in: i64) -> String {
    let now = now_unix();
    app.sign_id_token(
        "t1",
        &json!({
            "iss": autobracket_server::testkit::TEST_ISSUER,
            "aud": [aud, "p1"],
            "sub": sub,
            "iat": now,
            "exp": now + exp_in,
            "groups": ["autobracket-admins"],
            "amr": ["mfa"],
            "auth_time": now,
        }),
    )
}

/// A request with only `Authorization` (no proxy headers, no Origin, no CSRF header): what the
/// game sends.
async fn game_req(app: &TestApp, method: reqwest::Method, path: &str, auth: &str) -> reqwest::Response {
    reqwest::Client::new()
        .request(method, format!("{}{path}", app.url))
        .header("authorization", auth)
        .send()
        .await
        .unwrap()
}

/// The game signs in once and queues by itself: a native-app bearer token reaches `me`, `link`
/// and the queue as the same account as the web session, a matched set carries the ruleset the
/// game sets up, and a token for anything else is refused without falling back.
#[tokio::test]
async fn game_bearer_token_reaches_the_ladder_api() {
    use autobracket_server::testkit::{TEST_CLIENT_ID, TEST_NATIVE_CLIENT_ID};
    use reqwest::Method;
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    let web_a = sign_in(&app, "sub-1", "111").await;
    let bearer = |sub: &str| format!("Bearer {}", game_token(&app, sub, TEST_NATIVE_CLIENT_ID, 3600));

    // Same account as the web session; a new sub gets its account on first sight.
    let me: Value = game_req(&app, Method::GET, "/ladder/api/me", &bearer("sub-1")).await.json().await.unwrap();
    assert_eq!(me["account_id"], web_a, "{me}");
    let me_b: Value = game_req(&app, Method::GET, "/ladder/api/me", &bearer("sub-2")).await.json().await.unwrap();
    let b = me_b["account_id"].as_i64().unwrap();

    // Writes need no Origin or CSRF header with a bearer token.
    for (sub, code) in [("sub-1", "TEST#001"), ("sub-2", "TEST#002")] {
        let res = reqwest::Client::new()
            .post(format!("{}/ladder/api/link", app.url))
            .header("authorization", bearer(sub))
            .json(&json!({ "code": code }))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), 204, "{}", res.text().await.unwrap());
    }
    assert_eq!(game_req(&app, Method::POST, "/ladder/api/queue", &bearer("sub-1")).await.status(), 204);
    let st: Value = game_req(&app, Method::GET, "/ladder/api/queue", &bearer("sub-1")).await.json().await.unwrap();
    assert_eq!(st["state"], "queued", "{st}");
    assert_eq!(game_req(&app, Method::DELETE, "/ladder/api/queue", &bearer("sub-1")).await.status(), 204);
    let st: Value = game_req(&app, Method::GET, "/ladder/api/queue", &bearer("sub-1")).await.json().await.unwrap();
    assert_eq!(st["state"], "idle", "{st}");

    // Both queue from the game and are paired: the status names the opponent and the rules.
    for sub in ["sub-1", "sub-2"] {
        assert_eq!(game_req(&app, Method::POST, "/ladder/api/queue", &bearer(sub)).await.status(), 204);
    }
    ladder::queue::pair(&app.state, now_unix()).await.unwrap();
    let st: Value = game_req(&app, Method::GET, "/ladder/api/queue", &bearer("sub-1")).await.json().await.unwrap();
    assert_eq!(st["state"], "waiting", "{st}");
    game_req(&app, Method::GET, "/ladder/api/queue", &bearer("sub-2")).await;
    let st: Value = game_req(&app, Method::GET, "/ladder/api/queue", &bearer("sub-1")).await.json().await.unwrap();
    assert_eq!(st["state"], "matched", "{st}");
    assert_eq!(st["opponent_code"], "TEST#002");
    assert_eq!(
        st["ruleset"],
        json!({"best_of": 3, "stocks": 4, "timer_secs": 480, "legal_stages": [2, 3, 8, 28, 31, 32]})
    );
    let me_b: Value = game_req(&app, Method::GET, "/ladder/api/me", &bearer("sub-2")).await.json().await.unwrap();
    assert_eq!(me_b["queue"]["opponent_code"], "TEST#001", "{me_b}");
    assert_eq!(me_b["account_id"], b);

    // Refused, never falling back to anything else: the web client's audience, expired, not
    // Bearer, garbage. `me` answers signed-out; the queue is 401.
    let web_aud = format!("Bearer {}", game_token(&app, "sub-1", TEST_CLIENT_ID, 3600));
    let expired = format!("Bearer {}", game_token(&app, "sub-1", TEST_NATIVE_CLIENT_ID, -3600));
    for auth in [web_aud.as_str(), expired.as_str(), "Basic c3ViLTE6eA==", "Bearer not.a.jwt"] {
        assert_eq!(game_req(&app, Method::GET, "/ladder/api/queue", auth).await.status(), 401, "{auth}");
        let me: Value = game_req(&app, Method::GET, "/ladder/api/me", auth).await.json().await.unwrap();
        assert!(me["account_id"].is_null(), "{auth}: {me}");
    }
    // A bad bearer token next to a valid web session is still refused.
    let res = app
        .web(&TestWeb::player("sub-1"))
        .request(Method::GET, "/ladder/api/queue", &[])
        .header("authorization", "Bearer not.a.jwt")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    // The bearer token is for the ladder API only: never the organiser routes, even with the
    // admin group and mfa in its claims.
    let res = game_req(&app, Method::GET, "/ladder/api/admin/reports", &bearer("sub-1")).await;
    assert_eq!(res.status(), 401);
}

/// Without `identity.native_client_id` the ladder API takes the web session only.
#[tokio::test]
async fn bearer_tokens_are_refused_without_a_native_app() {
    use autobracket_server::testkit::TEST_NATIVE_CLIENT_ID;
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(base_ladder());
        cfg.identity.as_mut().unwrap().native_client_id = None;
    })
    .await;
    let auth = format!("Bearer {}", game_token(&app, "sub-1", TEST_NATIVE_CLIENT_ID, 3600));
    assert_eq!(game_req(&app, reqwest::Method::GET, "/ladder/api/queue", &auth).await.status(), 401);
    // The web session still works.
    sign_in(&app, "sub-1", "111").await;
}

/// Security audit M3: a hook request that came through a reverse proxy (a forwarding header) is
/// refused as if the route did not exist, before its signature is read; the switch turns it off.
#[tokio::test]
async fn hooks_refuse_requests_that_came_through_a_proxy() {
    let send = |app: &TestApp, header: Option<(&'static str, &'static str)>| {
        let mut r = reqwest::Client::new()
            .post(format!("{}/hooks/zitadel/token", app.url))
            .header("zitadel-signature", "t=1,v1=00")
            .body("{}");
        if let Some((k, v)) = header {
            r = r.header(k, v);
        }
        async move { r.send().await.unwrap().status().as_u16() }
    };
    let app = TestApp::spawn_identity(|cfg| cfg.ladder = Some(base_ladder())).await;
    assert_eq!(send(&app, None).await, 400, "direct: the signature decides");
    for h in [("x-forwarded-for", "203.0.113.9"), ("x-real-ip", "203.0.113.9"), ("forwarded", "for=203.0.113.9")] {
        assert_eq!(send(&app, Some(h)).await, 404, "{h:?}");
    }
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(base_ladder());
        cfg.identity.as_mut().unwrap().hook_refuse_forwarded = false;
    })
    .await;
    assert_eq!(send(&app, Some(("x-forwarded-for", "203.0.113.9"))).await, 400);
}
