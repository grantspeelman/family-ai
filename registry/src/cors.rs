//! CORS for `/graphql`, so a browser app on another origin can call the API.
//!
//! Only origins listed in [`ALLOWED_ORIGINS_VAR`] are allowed. With the
//! variable unset or blank, responses carry no CORS headers at all.

use std::{ffi::OsString, time::Duration};

use axum::http::{HeaderValue, Method, header};
use tower_http::cors::{AllowOrigin, CorsLayer};

/// The variable holding the comma-separated origins allowed to call `/graphql`,
/// such as `http://localhost:5000,https://app.example.com`.
pub const ALLOWED_ORIGINS_VAR: &str = "REGISTRY_ALLOWED_ORIGINS";

/// How long a browser may cache a preflight answer.
const MAX_AGE: Duration = Duration::from_secs(600);

/// The origins allowed to call `/graphql` from a browser. Each must match the
/// request's `Origin` header exactly, such as `http://localhost:5000`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllowedOrigins(Vec<HeaderValue>);

impl AllowedOrigins {
    /// Reads [`ALLOWED_ORIGINS_VAR`] through `lookup`, which in production is
    /// `|name| std::env::var_os(name)`. Entries are split on commas and
    /// trimmed. Blank entries, and entries that cannot be a header value, are
    /// skipped.
    pub fn from_lookup(lookup: impl FnOnce(&str) -> Option<OsString>) -> Self {
        let value = lookup(ALLOWED_ORIGINS_VAR).unwrap_or_default();
        Self(
            value
                .to_string_lossy()
                .split(',')
                .map(str::trim)
                .filter(|origin| !origin.is_empty())
                .filter_map(|origin| HeaderValue::from_str(origin).ok())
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

    /// The CORS layer for `/graphql`, or `None` when no origin is allowed.
    /// It allows `POST` with a `content-type` header from the listed origins.
    pub(crate) fn layer(&self) -> Option<CorsLayer> {
        if self.is_empty() {
            return None;
        }
        Some(
            CorsLayer::new()
                .allow_origin(AllowOrigin::list(self.0.iter().cloned()))
                .allow_methods([Method::POST])
                .allow_headers([header::CONTENT_TYPE])
                .max_age(MAX_AGE),
        )
    }
}
