//! The family app: the service that runs on each family's Machine.

pub mod cors;
pub mod db;
mod notes;
mod schema;

use axum::{
    Router,
    routing::{MethodRouter, get, post},
};
use cors::AllowedOrigins;

/// Builds the HTTP app on the open database: `GET /healthz`, `POST /notes`
/// and `GET /notes/{id}`, with no CORS.
pub fn app(db: db::Pool) -> Router {
    app_with_cors(db, AllowedOrigins::default())
}

/// Builds the HTTP app with CORS on the note routes for the `allowed`
/// origins. With none allowed, it is the same as [`app`].
pub fn app_with_cors(db: db::Pool, allowed: AllowedOrigins) -> Router {
    // The layer goes on each note route, not the router, so `/healthz` and
    // unknown paths never get CORS headers. A method router's layer also
    // wraps its 405 fallback, so it sees the preflight `OPTIONS`.
    let with_cors = |route: MethodRouter<db::Pool>| match allowed.layer() {
        Some(cors) => route.layer(cors),
        None => route,
    };
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/notes", with_cors(post(notes::create)))
        .route("/notes/{id}", with_cors(get(notes::read)))
        .with_state(db)
}
