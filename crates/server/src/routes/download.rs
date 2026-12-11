//! `/download`: the game's download page, and the update manifests the game reads.
//!
//! The release tool (melee `tools/rust-port/release/release.py`) mirrors signed files into
//! `[download] dir`: `stable/latest.json`, `test/latest.json`, `releases.json` and, on staging
//! only, the archives under `files/`. They are served as they are: the game checks the Ed25519
//! signature inside each manifest against its compiled-in key, so this server is never trusted
//! with an update's content.
use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::state::AppState;

/// `GET /download`: the page (it reads the files below).
pub async fn page() -> Response {
    super::view::page("download")
}

/// `GET /download/{channel}/latest.json`.
pub async fn latest(State(state): State<AppState>, Path(channel): Path<String>) -> Response {
    if channel != "stable" && channel != "test" {
        return StatusCode::NOT_FOUND.into_response();
    }
    serve(&state, &format!("{channel}/latest.json"), "application/json").await
}

/// `GET /download/releases.json`.
pub async fn releases(State(state): State<AppState>) -> Response {
    serve(&state, "releases.json", "application/json").await
}

/// `GET /download/files/{name}`: staging's archives. Only release archive names.
pub async fn file(State(state): State<AppState>, Path(name): Path<String>) -> Response {
    if !archive_name(&name) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let ctype = if name.ends_with(".zip") { "application/zip" } else { "application/gzip" };
    serve(&state, &format!("files/{name}"), ctype).await
}

/// `melee-rs-<a.b.c>-(windows-x64.zip|linux-x64.tar.gz)`, nothing else.
pub fn archive_name(n: &str) -> bool {
    let Some(rest) = n.strip_prefix("melee-rs-") else { return false };
    let Some((ver, tail)) = rest.split_once('-') else { return false };
    let parts: Vec<&str> = ver.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.len() <= 6 && p.bytes().all(|b| b.is_ascii_digit()))
        && matches!(tail, "windows-x64.zip" | "linux-x64.tar.gz")
}

async fn serve(state: &AppState, rel: &str, ctype: &'static str) -> Response {
    let Some(dir) = state.cfg.download.as_ref().map(|d| d.dir.clone()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match tokio::fs::read(dir.join(rel)).await {
        Ok(b) => (
            [
                (header::CONTENT_TYPE, ctype),
                (header::CACHE_CONTROL, "public, max-age=300"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
            ],
            b,
        )
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn archive_names() {
        assert!(super::archive_name("melee-rs-0.1.1-windows-x64.zip"));
        assert!(super::archive_name("melee-rs-10.0.200-linux-x64.tar.gz"));
        for bad in ["melee-rs-0.1-windows-x64.zip", "../x", "melee-rs-0.1.1-windows-x64.exe", "melee-rs-0.1.1.1-linux-x64.tar.gz", "latest.json"] {
            assert!(!super::archive_name(bad), "{bad}");
        }
    }
}
