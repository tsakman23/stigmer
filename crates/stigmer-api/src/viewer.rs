//! The board viewer (ADR 0019): a page and its two files, built from `web/viewer` and embedded
//! in the binary. They are served at `/` and under `/viewer/` with a strict content security
//! policy, and a strong `ETag` so a reload costs a 304.
//!
//! The routes carry no state and need no credential: the page asks the API who the caller is.
//! They sit behind the same layers as every other route (peer guard, host guard, body limits).

use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, IF_NONE_MATCH, REFERRER_POLICY,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use sha2::{Digest, Sha256};

/// Scripts, styles and connections from this server only; nothing inline, no plugins, no
/// framing, no forms posting elsewhere.
const CONTENT_SECURITY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
     connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; \
     frame-ancestors 'none'";

/// One embedded file and how it is served.
#[derive(Clone)]
struct Asset {
    body: &'static [u8],
    content_type: &'static str,
    /// Strong validator: the quoted lowercase hex sha256 of `body`.
    etag: HeaderValue,
}

impl Asset {
    fn new(body: &'static [u8], content_type: &'static str) -> Self {
        let hex: String = Sha256::digest(body)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Self {
            body,
            content_type,
            // Invariant: quotes and hex digits are always a valid header value.
            etag: HeaderValue::from_str(&format!("\"{hex}\""))
                .expect("quoted hex is a header value"),
        }
    }

    fn respond(&self, request: &HeaderMap) -> Response {
        let mut headers = HeaderMap::new();
        headers.insert(ETAG, self.etag.clone());
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
        headers.insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CONTENT_SECURITY),
        );
        headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
        headers.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
        if self.matches(request) {
            return (StatusCode::NOT_MODIFIED, headers).into_response();
        }
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(self.content_type));
        (StatusCode::OK, headers, self.body).into_response()
    }

    /// True when any `If-None-Match` header lists `*` or this file's tag. `If-None-Match`
    /// compares weakly, so `W/"tag"` matches too.
    fn matches(&self, request: &HeaderMap) -> bool {
        let ours = self.etag.as_bytes();
        request
            .get_all(IF_NONE_MATCH)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .any(|tag| tag == "*" || tag.strip_prefix("W/").unwrap_or(tag).as_bytes() == ours)
    }
}

/// `GET` (and so `HEAD`) for `/`, `/viewer/app.js` and `/viewer/app.css`. Other methods and
/// paths fall through to the router's own 405 and 404.
pub(crate) fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    let page = Asset::new(
        include_bytes!("../assets/viewer/index.html"),
        "text/html; charset=utf-8",
    );
    let script = Asset::new(
        include_bytes!("../assets/viewer/app.js"),
        "text/javascript; charset=utf-8",
    );
    let style = Asset::new(
        include_bytes!("../assets/viewer/app.css"),
        "text/css; charset=utf-8",
    );
    Router::new()
        .route("/", serve(page))
        .route("/viewer/app.js", serve(script))
        .route("/viewer/app.css", serve(style))
}

fn serve<S: Clone + Send + Sync + 'static>(asset: Asset) -> axum::routing::MethodRouter<S> {
    get(move |headers: HeaderMap| async move { asset.respond(&headers) })
}
