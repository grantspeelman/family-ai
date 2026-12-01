//! CORS for `/graphql`, so a browser app on another origin can call the API.
//!
//! Only origins listed in [`ALLOWED_ORIGINS_VAR`] get CORS headers. With the
//! variable unset or blank, responses carry no CORS headers at all.

use std::ffi::OsString;

use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::Response,
};

/// The variable holding the comma-separated origins allowed to call `/graphql`,
/// such as `http://localhost:5000,https://app.example.com`.
pub const ALLOWED_ORIGINS_VAR: &str = "REGISTRY_ALLOWED_ORIGINS";

/// The only path that gets CORS headers.
const GRAPHQL_PATH: &str = "/graphql";
/// How long, in seconds, a browser may cache a preflight answer.
const MAX_AGE_SECS: &str = "600";

/// The origins allowed to call `/graphql` from a browser. Each must match the
/// request's `Origin` header exactly, such as `http://localhost:5000`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllowedOrigins(Vec<String>);

impl AllowedOrigins {
    /// Reads [`ALLOWED_ORIGINS_VAR`] through `lookup`, which in production is
    /// `|name| std::env::var_os(name)`. Entries are split on commas and
    /// trimmed; blank entries are skipped.
    pub fn from_lookup(lookup: impl FnOnce(&str) -> Option<OsString>) -> Self {
        let value = lookup(ALLOWED_ORIGINS_VAR).unwrap_or_default();
        Self(
            value
                .to_string_lossy()
                .split(',')
                .map(str::trim)
                .filter(|origin| !origin.is_empty())
                .map(str::to_owned)
                .collect(),
        )
    }

    /// True when no origin is allowed, so no CORS headers are sent.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// True when `origin` is exactly one of the allowed origins.
    pub fn allows(&self, origin: &str) -> bool {
        self.0.iter().any(|allowed| allowed == origin)
    }
}

/// Adds CORS to `router` for `/graphql`: a preflight `OPTIONS` from an allowed
/// origin gets `204` with the allowed method and header, and every other
/// `/graphql` response to an allowed origin carries `Access-Control-Allow-Origin`.
/// With no allowed origins, `router` is returned unchanged.
pub fn with_cors(router: Router, allowed: AllowedOrigins) -> Router {
    if allowed.is_empty() {
        return router;
    }
    router.layer(middleware::from_fn_with_state(allowed, cors))
}

async fn cors(State(allowed): State<AllowedOrigins>, request: Request, next: Next) -> Response {
    if request.uri().path() != GRAPHQL_PATH {
        return next.run(request).await;
    }
    let origin = request
        .headers()
        .get(header::ORIGIN)
        .filter(|origin| origin.to_str().is_ok_and(|origin| allowed.allows(origin)))
        .cloned();
    let mut response = match &origin {
        Some(_) if request.method() == Method::OPTIONS => preflight(),
        _ => next.run(request).await,
    };
    let headers = response.headers_mut();
    // Responses differ by origin, so caches must key on it.
    headers.append(header::VARY, HeaderValue::from_static("origin"));
    if let Some(origin) = origin {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    }
    response
}

fn preflight() -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    let headers = response.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("POST"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("content-type"),
    );
    headers.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static(MAX_AGE_SECS),
    );
    response
}
