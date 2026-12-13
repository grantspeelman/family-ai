//! CORS on the note routes: only origins in `FAMILY_APP_ALLOWED_ORIGINS` get
//! `Access-Control-Allow-*` headers, and with the variable unset none are sent.

mod common;

use std::ffi::OsString;

use axum::{
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use common::TempDir;
use family_app::cors::{ALLOWED_ORIGINS_VAR, AllowedOrigins};

const APP_ORIGIN: &str = "http://localhost:5000";
const SECOND_ORIGIN: &str = "https://family.example.org";
const STRANGER: &str = "https://stranger.example.net";

/// Every header CORS can add to a response.
const ALL_CORS: [header::HeaderName; 4] = [
    header::ACCESS_CONTROL_ALLOW_ORIGIN,
    header::ACCESS_CONTROL_ALLOW_METHODS,
    header::ACCESS_CONTROL_ALLOW_HEADERS,
    header::ACCESS_CONTROL_MAX_AGE,
];

/// The allowed origins as `main` would read them, with the variable set to
/// `value`, or unset for `None`.
fn env(value: Option<&str>) -> AllowedOrigins {
    AllowedOrigins::from_lookup(|name| {
        assert_eq!(name, ALLOWED_ORIGINS_VAR);
        value.map(OsString::from)
    })
}

/// Sends `request` to an app on a fresh database with CORS from `value`.
async fn call(test: &str, value: Option<&str>, request: Request<Body>) -> (StatusCode, HeaderMap) {
    let dir = TempDir::new(&format!("cors-{test}"));
    let pool = family_app::db::open(dir.path()).await.unwrap();
    let router = family_app::app_with_cors(pool.clone(), env(value));
    let (status, headers, _) = common::send(router, request).await;
    pool.close();
    (status, headers)
}

/// A browser's preflight for `method` on `path`, from `origin` if given.
fn preflight(path: &str, method: &str, origin: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(Method::OPTIONS)
        .uri(path)
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, method)
        .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "content-type");
    if let Some(origin) = origin {
        builder = builder.header(header::ORIGIN, origin);
    }
    builder.body(Body::empty()).unwrap()
}

fn create_note(origin: &str) -> Request<Body> {
    Request::post("/notes")
        .header(header::ORIGIN, origin)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"body":"from the browser"}"#))
        .unwrap()
}

fn get_with_origin(path: &str, origin: &str) -> Request<Body> {
    Request::get(path)
        .header(header::ORIGIN, origin)
        .body(Body::empty())
        .unwrap()
}

fn allow_origin(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .map(|value| value.to_str().unwrap())
}

fn lowercase(headers: &HeaderMap, name: header::HeaderName) -> String {
    headers[name].to_str().unwrap().to_ascii_lowercase()
}

fn assert_without_cors(headers: &HeaderMap, context: &str) {
    let present: Vec<_> = ALL_CORS
        .iter()
        .filter(|name| headers.contains_key(*name))
        .collect();
    assert!(present.is_empty(), "{context}: unexpected {present:?}");
}

#[tokio::test]
async fn preflights_from_an_allowed_origin_are_answered_for_both_routes() {
    let cases = [("/notes", "POST"), ("/notes/1", "GET")];
    for (i, (path, method)) in cases.into_iter().enumerate() {
        let request = preflight(path, method, Some(APP_ORIGIN));
        let (status, headers) = call(&format!("preflight-{i}"), Some(APP_ORIGIN), request).await;

        assert!(status.is_success(), "{path}: {status}");
        assert_eq!(allow_origin(&headers), Some(APP_ORIGIN), "{path}");
        let methods = lowercase(&headers, header::ACCESS_CONTROL_ALLOW_METHODS);
        assert!(
            methods.contains("get") && methods.contains("post"),
            "{path}: {methods}"
        );
        let allowed = lowercase(&headers, header::ACCESS_CONTROL_ALLOW_HEADERS);
        assert!(allowed.contains("content-type"), "{path}: {allowed}");
        let vary = lowercase(&headers, header::VARY);
        assert!(vary.contains("origin"), "{path}: vary {vary}");
    }
}

#[tokio::test]
async fn the_write_and_the_read_from_an_allowed_origin_carry_allow_origin() {
    let (status, headers) = call("write", Some(APP_ORIGIN), create_note(APP_ORIGIN)).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(allow_origin(&headers), Some(APP_ORIGIN));

    // A missing note still answers with CORS, so the browser can see the 404.
    let read = get_with_origin("/notes/42", APP_ORIGIN);
    let (status, headers) = call("read", Some(APP_ORIGIN), read).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(allow_origin(&headers), Some(APP_ORIGIN));
}

#[tokio::test]
async fn a_disallowed_origin_gets_no_allow_origin() {
    let value = Some(APP_ORIGIN);
    let (status, headers) = call(
        "stranger-preflight",
        value,
        preflight("/notes", "POST", Some(STRANGER)),
    )
    .await;
    // The layer answers the preflight itself, but without Allow-Origin the
    // browser never sends the real request.
    assert!(status.is_success(), "{status}");
    assert_eq!(allow_origin(&headers), None);

    // A request sent anyway is served; the browser withholds the response.
    let (status, headers) = call("stranger-write", value, create_note(STRANGER)).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_without_cors(&headers, "stranger write");
}

#[tokio::test]
async fn only_an_exact_origin_matches() {
    let near = [
        "http://localhost:5000/",
        "http://LOCALHOST:5000",
        "http://localhost:5001",
        "https://localhost:5000",
        "http://localhost",
    ];
    for (i, origin) in near.into_iter().enumerate() {
        let request = preflight("/notes", "POST", Some(origin));
        let (_, headers) = call(&format!("near-{i}"), Some(APP_ORIGIN), request).await;
        assert_eq!(allow_origin(&headers), None, "{origin}");
    }
}

#[tokio::test]
async fn the_variable_lists_origins_separated_by_commas() {
    let value = format!("{APP_ORIGIN} , ,{SECOND_ORIGIN} ,");
    for (i, origin) in [APP_ORIGIN, SECOND_ORIGIN].into_iter().enumerate() {
        let request = preflight("/notes", "POST", Some(origin));
        let (_, headers) = call(&format!("list-{i}"), Some(&value), request).await;
        assert_eq!(allow_origin(&headers), Some(origin));
    }
}

#[tokio::test]
async fn star_and_invalid_entries_are_dropped_and_the_rest_apply() {
    for (i, value) in [
        format!("*, {APP_ORIGIN}"),
        format!("http://x\ny,{APP_ORIGIN}"),
    ]
    .iter()
    .enumerate()
    {
        let request = preflight("/notes", "POST", Some(APP_ORIGIN));
        let (_, headers) = call(&format!("drop-{i}"), Some(value), request).await;
        assert_eq!(allow_origin(&headers), Some(APP_ORIGIN), "{value:?}");

        let request = preflight("/notes", "POST", Some(STRANGER));
        let (_, headers) = call(&format!("drop-stranger-{i}"), Some(value), request).await;
        assert_eq!(allow_origin(&headers), None, "{value:?}");
    }
}

#[tokio::test]
async fn unset_or_empty_sends_no_cors_headers() {
    let values = [
        None,
        Some(""),
        Some("  ,  "),
        Some("*"),
        Some("http://x\ny"),
    ];
    for (i, value) in values.into_iter().enumerate() {
        assert!(env(value).is_empty(), "{value:?}");

        let request = preflight("/notes", "POST", Some(APP_ORIGIN));
        let (status, headers) = call(&format!("off-preflight-{i}"), value, request).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{value:?}");
        assert_without_cors(&headers, "preflight");
        assert!(!headers.contains_key(header::VARY), "{value:?}");

        let (status, headers) =
            call(&format!("off-write-{i}"), value, create_note(APP_ORIGIN)).await;
        assert_eq!(status, StatusCode::CREATED, "{value:?}");
        assert_without_cors(&headers, "write");
        assert!(!headers.contains_key(header::VARY), "{value:?}");
    }
}

#[tokio::test]
async fn healthz_and_unknown_paths_never_get_cors_headers() {
    for path in ["/healthz", "/elsewhere"] {
        let (_, headers) = call(
            "other-get",
            Some(APP_ORIGIN),
            get_with_origin(path, APP_ORIGIN),
        )
        .await;
        assert_without_cors(&headers, path);
        let request = preflight(path, "GET", Some(APP_ORIGIN));
        let (_, headers) = call("other-preflight", Some(APP_ORIGIN), request).await;
        assert_without_cors(&headers, path);
    }
}

#[tokio::test]
async fn a_preflight_without_an_origin_gets_no_allow_origin() {
    let request = preflight("/notes", "POST", None);
    let (_, headers) = call("no-origin", Some(APP_ORIGIN), request).await;
    assert_eq!(allow_origin(&headers), None);
}
