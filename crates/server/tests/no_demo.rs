//! The local flow demo's test sign-in and fake set (`examples/flow_demo.rs`) never reach the
//! server: its router has no `/demo` route, and no server source names one.

use autobracket_server::ladder::LadderConfig;
use autobracket_server::testkit::TestApp;

#[tokio::test]
async fn the_server_router_has_no_demo_route() {
    let app = TestApp::spawn_identity(|cfg| {
        cfg.ladder = Some(LadderConfig { members_only: false, ..LadderConfig::default() })
    })
    .await;
    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    for path in ["/demo", "/demo/", "/demo/as/1", "/demo/out", "/demo/match", "/demo/finish-set", "/demo/join", "/demo/reset"] {
        for method in [reqwest::Method::GET, reqwest::Method::POST] {
            let res = client.request(method.clone(), format!("{}{path}", app.url)).send().await.unwrap();
            assert_eq!(res.status(), 404, "{method} {path}");
            assert!(res.headers().get("set-cookie").is_none(), "{method} {path}");
        }
    }
}

#[test]
fn no_server_source_names_a_demo_route() {
    fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                if text.contains("\"/demo") || text.contains("demo_as") {
                    found.push(path.display().to_string());
                }
            }
        }
    }
    let mut found = Vec::new();
    walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
    assert_eq!(found, Vec::<String>::new());
}
