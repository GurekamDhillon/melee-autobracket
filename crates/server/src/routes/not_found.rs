//! The "not found" page: a browser asking for a page path that does not exist gets the site's
//! HTML 404 page; API paths, assets and every non-browser request keep the JSON error.

use axum::extract::Request;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;

use super::{view, HtmlErrorPage};

/// Path prefixes that always answer JSON (or are not pages): the APIs, assets and hooks.
const NOT_PAGES: &[&str] = &[
    "/v1/",
    "/ladder/api/",
    "/cards/api/",
    "/account/api/",
    "/admin/api/",
    "/assets/",
    "/models/",
    "/art/",
    "/pack/",
    "/hooks/",
    "/overlay/",
    "/oauth2/",
];

/// Whether a request is a browser visiting a page: GET or HEAD, `Accept` names `text/html`,
/// and the path is under none of [`NOT_PAGES`].
pub(crate) fn wants_page(method: &Method, path: &str, accept: Option<&HeaderValue>) -> bool {
    (method == Method::GET || method == Method::HEAD)
        && accept.is_some_and(|a| a.to_str().is_ok_and(|a| a.contains("text/html")))
        && !NOT_PAGES.iter().any(|p| path.starts_with(p))
}

/// The `not-found` page: 404, never cached, marked so [`super::json_errors`] lets it through.
pub(crate) fn not_found_page() -> Response {
    let mut res = view::page("not-found");
    *res.status_mut() = StatusCode::NOT_FOUND;
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res.extensions_mut().insert(HtmlErrorPage);
    res
}

/// Replaces a 404 with [`not_found_page`] when the request [`wants_page`] and the response is
/// not already a page of its own. Every other response passes through.
pub(crate) async fn html_not_found(req: Request, next: Next) -> Response {
    let page = wants_page(req.method(), req.uri().path(), req.headers().get(header::ACCEPT));
    let res = next.run(req).await;
    if page && res.status() == StatusCode::NOT_FOUND && res.extensions().get::<HtmlErrorPage>().is_none() {
        return not_found_page();
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wants_page_rules() {
        let html = HeaderValue::from_static("text/html,application/xhtml+xml,*/*;q=0.8");
        let json = HeaderValue::from_static("application/json");
        for method in [Method::GET, Method::HEAD] {
            for path in ["/x", "/events/9", "/ladder/sets/9/recap"] {
                assert!(wants_page(&method, path, Some(&html)), "{method} {path}");
            }
        }
        for prefix in NOT_PAGES {
            let path = format!("{prefix}x");
            assert!(!wants_page(&Method::GET, &path, Some(&html)), "{path}");
        }
        for path in ["/assets/x", "/models/x", "/art/x", "/pack/x", "/hooks/x", "/overlay/x"] {
            assert!(!wants_page(&Method::GET, path, Some(&html)), "{path}");
        }
        assert!(!wants_page(&Method::POST, "/x", Some(&html)));
        assert!(!wants_page(&Method::GET, "/x", Some(&json)));
        assert!(!wants_page(&Method::GET, "/x", None));
    }
}
