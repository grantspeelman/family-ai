//! CORS for the note routes, so the browser app, served from another origin,
//! can call its family's app directly.
//!
//! Only the origins listed in [`ALLOWED_ORIGINS_VAR`] are allowed. With the
//! variable unset or blank, no response carries a CORS header.

use std::{ffi::OsString, time::Duration};

use axum::http::{HeaderValue, Method, header};
use tower_http::cors::{AllowOrigin, CorsLayer};

/// The variable holding the comma-separated origins allowed to call the note
/// routes, such as `http://localhost:5000,https://app.example.com`.
pub const ALLOWED_ORIGINS_VAR: &str = "FAMILY_APP_ALLOWED_ORIGINS";

/// How long a browser may cache a preflight answer.
const PREFLIGHT_MAX_AGE: Duration = Duration::from_secs(600);

/// The origins allowed to call the note routes from a browser. Each must
/// equal the request's `Origin` header byte for byte.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllowedOrigins(Vec<HeaderValue>);

impl AllowedOrigins {
    /// Reads [`ALLOWED_ORIGINS_VAR`] through `lookup`; in production that is
    /// `|name| std::env::var_os(name)`. The value is split on commas and each
    /// entry trimmed. Blank entries, `*` (allowing every origin is not
    /// supported, and `AllowOrigin::list` panics on it) and entries that are
    /// not valid header values are dropped.
    pub fn from_lookup(lookup: impl FnOnce(&str) -> Option<OsString>) -> Self {
        let Some(raw) = lookup(ALLOWED_ORIGINS_VAR) else {
            return Self::default();
        };
        let mut origins = Vec::new();
        for entry in raw.to_string_lossy().split(',') {
            let entry = entry.trim();
            if entry.is_empty() || entry == "*" {
                continue;
            }
            if let Ok(origin) = HeaderValue::from_str(entry) {
                origins.push(origin);
            }
        }
        Self(origins)
    }

    /// Whether no origin is allowed, so the app sends no CORS headers.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The layer for the note routes, or `None` when no origin is allowed.
    /// It allows `GET` and `POST` with a `Content-Type` header.
    pub(crate) fn layer(&self) -> Option<CorsLayer> {
        if self.is_empty() {
            return None;
        }
        let layer = CorsLayer::new()
            .allow_origin(AllowOrigin::list(self.0.clone()))
            .allow_methods([Method::GET, Method::POST])
            .allow_headers([header::CONTENT_TYPE])
            .max_age(PREFLIGHT_MAX_AGE);
        Some(layer)
    }
}
