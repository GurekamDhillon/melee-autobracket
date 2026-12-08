//! The card pack opener (the 3D pack engine, its wasm and Three.js), served same-origin under
//! `/pack/`: the engine's built web files, vendored in `assets/pack/` (see its `README.md`).
//! Only the pack page (`/packs`, `view::packs`) loads them, through its policy's `'self'`
//! script source and `'wasm-unsafe-eval'`; every other page's policy stays as it is.

use std::sync::LazyLock;

use axum::extract::Path;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

/// Every file, by its path under `/pack/`.
const FILES: &[(&str, &[u8])] = &[
    ("b/card-pose.js", include_bytes!("../../assets/pack/b/card-pose.js")),
    ("b/card-view.js", include_bytes!("../../assets/pack/b/card-view.js")),
    ("b/open-pack.js", include_bytes!("../../assets/pack/b/open-pack.js")),
    ("b/pkg/pack_bridge.js", include_bytes!("../../assets/pack/b/pkg/pack_bridge.js")),
    ("b/pkg/pack_bridge_bg.wasm", include_bytes!("../../assets/pack/b/pkg/pack_bridge_bg.wasm")),
    ("b/renderer.js", include_bytes!("../../assets/pack/b/renderer.js")),
    ("b/shaders/card.glsl.js", include_bytes!("../../assets/pack/b/shaders/card.glsl.js")),
    ("b/shaders/common.glsl.js", include_bytes!("../../assets/pack/b/shaders/common.glsl.js")),
    ("b/shaders/wrapper.glsl.js", include_bytes!("../../assets/pack/b/shaders/wrapper.glsl.js")),
    ("shared/art.js", include_bytes!("../../assets/pack/shared/art.js")),
    ("shared/debug.js", include_bytes!("../../assets/pack/shared/debug.js")),
    ("shared/input.js", include_bytes!("../../assets/pack/shared/input.js")),
    ("shared/page.js", include_bytes!("../../assets/pack/shared/page.js")),
    ("shared/styles.js", include_bytes!("../../assets/pack/shared/styles.js")),
    ("vendor/three/LICENSE", include_bytes!("../../assets/pack/vendor/three/LICENSE")),
    ("vendor/three/build/three.core.js", include_bytes!("../../assets/pack/vendor/three/build/three.core.js")),
    ("vendor/three/build/three.module.js", include_bytes!("../../assets/pack/vendor/three/build/three.module.js")),
    ("vendor/three/examples/jsm/postprocessing/EffectComposer.js", include_bytes!("../../assets/pack/vendor/three/examples/jsm/postprocessing/EffectComposer.js")),
    ("vendor/three/examples/jsm/postprocessing/MaskPass.js", include_bytes!("../../assets/pack/vendor/three/examples/jsm/postprocessing/MaskPass.js")),
    ("vendor/three/examples/jsm/postprocessing/OutputPass.js", include_bytes!("../../assets/pack/vendor/three/examples/jsm/postprocessing/OutputPass.js")),
    ("vendor/three/examples/jsm/postprocessing/Pass.js", include_bytes!("../../assets/pack/vendor/three/examples/jsm/postprocessing/Pass.js")),
    ("vendor/three/examples/jsm/postprocessing/RenderPass.js", include_bytes!("../../assets/pack/vendor/three/examples/jsm/postprocessing/RenderPass.js")),
    ("vendor/three/examples/jsm/postprocessing/ShaderPass.js", include_bytes!("../../assets/pack/vendor/three/examples/jsm/postprocessing/ShaderPass.js")),
    ("vendor/three/examples/jsm/postprocessing/UnrealBloomPass.js", include_bytes!("../../assets/pack/vendor/three/examples/jsm/postprocessing/UnrealBloomPass.js")),
    ("vendor/three/examples/jsm/shaders/CopyShader.js", include_bytes!("../../assets/pack/vendor/three/examples/jsm/shaders/CopyShader.js")),
    ("vendor/three/examples/jsm/shaders/LuminosityHighPassShader.js", include_bytes!("../../assets/pack/vendor/three/examples/jsm/shaders/LuminosityHighPassShader.js")),
    ("vendor/three/examples/jsm/shaders/OutputShader.js", include_bytes!("../../assets/pack/vendor/three/examples/jsm/shaders/OutputShader.js")),
];

/// The whole engine's version: the first 12 hex digits of the SHA-256 of every file. Each
/// file's ETag.
pub static VERSION: LazyLock<String> = LazyLock::new(|| {
    let mut h = Sha256::new();
    for (name, bytes) in FILES {
        h.update(name.as_bytes());
        h.update(bytes);
    }
    hex::encode(&h.finalize()[..6])
});

fn content_type(name: &str) -> Option<&'static str> {
    match name.rsplit('.').next()? {
        "js" => Some("text/javascript; charset=utf-8"),
        "wasm" => Some("application/wasm"),
        _ => None,
    }
}

/// `GET /pack/{*path}`: one of the engine's files (scripts and the wasm only; 404 for anything
/// else). The modules import each other by relative address without a version, so each is
/// cached for an hour and revalidated by the engine's version as its ETag.
pub async fn file(Path(path): Path<String>, headers: HeaderMap) -> Response {
    let Some((name, bytes)) = FILES.iter().find(|(n, _)| *n == path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(kind) = content_type(name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let etag = format!("\"{}\"", *VERSION);
    let head = [
        (header::CACHE_CONTROL, "public, max-age=3600"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::ETAG, etag.as_str()),
    ];
    let matches = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').map(str::trim).any(|t| t == "*" || t.trim_start_matches("W/") == etag));
    if matches {
        return (StatusCode::NOT_MODIFIED, head).into_response();
    }
    (head, [(header::CONTENT_TYPE, kind)], *bytes).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_and_its_licence_are_vendored() {
        for want in ["b/open-pack.js", "b/pkg/pack_bridge_bg.wasm", "shared/styles.js", "vendor/three/build/three.module.js", "vendor/three/LICENSE"] {
            assert!(FILES.iter().any(|(n, _)| *n == want), "{want}");
        }
        assert_eq!(content_type("vendor/three/LICENSE"), None, "served: scripts and the wasm only");
    }

    #[tokio::test]
    async fn the_card_viewer_modules_are_served() {
        for path in ["b/card-view.js", "b/card-pose.js"] {
            let res = file(Path(path.to_string()), HeaderMap::new()).await;
            assert_eq!(res.status(), StatusCode::OK, "{path}");
            let kind = res.headers()[header::CONTENT_TYPE].to_str().unwrap();
            assert!(kind.starts_with("text/javascript"), "{path}: {kind}");
        }
    }
}
