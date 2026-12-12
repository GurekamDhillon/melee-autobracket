//! Account privacy settings (`/account/api/settings`): one setting per use of a player's games,
//! all On by default except `skin_public` (Off), each saved alone.

use autobracket_server::ladder::LadderConfig;
use autobracket_server::testkit::{TestApp, TestWeb};
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

const KEYS: [&str; 8] =
    ["recaps_public", "card_in_packs", "hl_list", "hl_share", "hl_feature", "hl_twitch", "hl_opp_clip", "live_onair"];

async fn app() -> TestApp {
    TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() });
    })
    .await
}

async fn settings(app: &TestApp, sub: &str) -> Value {
    let res = app.web(&TestWeb::player(sub)).get("/account/api/settings").await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "no-store");
    assert_eq!(res.headers()["vary"], "Cookie");
    res.json().await.unwrap()
}

#[tokio::test]
async fn every_setting_defaults_on() {
    let app = app().await;
    let v = settings(&app, "a").await;
    for k in KEYS {
        assert_eq!(v[k], true, "{k}: {v}");
    }
    // "Show my skin publicly" is the one setting that starts Off.
    assert_eq!(v["skin_public"], false, "{v}");
    assert_eq!(v.as_object().unwrap().len(), KEYS.len() + 1, "{v}");
}

#[tokio::test]
async fn each_setting_saves_alone() {
    let app = app().await;
    let me = app.web(&TestWeb::player("a"));
    for k in KEYS {
        assert_eq!(me.post_json("/account/api/settings", &json!({ k: false })).await.status(), StatusCode::NO_CONTENT);
        let v = settings(&app, "a").await;
        for other in KEYS {
            assert_eq!(v[other], other != k, "after {k} off, {other}: {v}");
        }
        assert_eq!(me.post_json("/account/api/settings", &json!({ k: true })).await.status(), StatusCode::NO_CONTENT);
    }
    // Two at once, in one request.
    let res = me.post_json("/account/api/settings", &json!({"hl_list": false, "hl_twitch": false})).await;
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    let v = settings(&app, "a").await;
    assert_eq!((v["hl_list"].clone(), v["hl_twitch"].clone(), v["hl_share"].clone()), (json!(false), json!(false), json!(true)));
    // Another account is untouched.
    assert_eq!(settings(&app, "b").await["hl_list"], true);
}

#[tokio::test]
async fn unknown_or_empty_bodies_are_refused() {
    let app = app().await;
    let me = app.web(&TestWeb::player("a"));
    for body in [json!({}), json!({"hl_nope": true}), json!({"hl_list": "no"}), json!({"hl_list": null}), json!([true])] {
        let res = me.post_json("/account/api/settings", &body).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{body}");
    }
    let res = me
        .request(Method::POST, "/account/api/settings", &["x-ab-csrf"])
        .json(&json!({"hl_list": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let v = settings(&app, "a").await;
    for k in KEYS {
        assert_eq!(v[k], true, "{k} unchanged");
    }
    let res = reqwest::Client::new().get(format!("{}/account/api/settings", app.url)).send().await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}
