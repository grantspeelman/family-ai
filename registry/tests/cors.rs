//! CORS for `/graphql`: only origins in `REGISTRY_ALLOWED_ORIGINS` get headers.

use std::ffi::OsString;

use axum::{
    body::Body,
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use registry::cors::{ALLOWED_ORIGINS_VAR, AllowedOrigins};
use tower::ServiceExt;

mod common;

const ALLOWED: &str = "http://localhost:5000";
const OTHER_ALLOWED: &str = "https://app.example.com";
const DISALLOWED: &str = "https://evil.example.com";

const CORS_HEADERS: [header::HeaderName; 4] = [
    header::ACCESS_CONTROL_ALLOW_ORIGIN,
    header::ACCESS_CONTROL_ALLOW_METHODS,
    header::ACCESS_CONTROL_ALLOW_HEADERS,
    header::ACCESS_CONTROL_MAX_AGE,
];

fn origins(value: Option<&str>) -> AllowedOrigins {
    AllowedOrigins::from_lookup(|name| {
        assert_eq!(name, ALLOWED_ORIGINS_VAR);
        value.map(OsString::from)
    })
}

async fn send(
    name: &str,
    allowed: AllowedOrigins,
    request: Request<Body>,
) -> (StatusCode, HeaderMap) {
    let store = common::fresh_store(&format!("cors-{name}")).await;
    let app = registry::app_with_cors(store, None, allowed);
    let response = app.oneshot(request).await.unwrap();
    (response.status(), response.headers().clone())
}

fn preflight(origin: &str) -> Request<Body> {
    Request::builder()
        .method(Method::OPTIONS)
        .uri("/graphql")
        .header(header::ORIGIN, origin)
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "content-type")
        .body(Body::empty())
        .unwrap()
}

fn post(origin: &str) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri("/graphql")
        .header(header::ORIGIN, origin)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"query":"{ apiVersion }"}"#))
        .unwrap()
}

fn assert_varies_on_origin(headers: &HeaderMap) {
    let vary = headers[header::VARY].to_str().unwrap();
    assert!(
        vary.split(',').any(|name| name.trim() == "origin"),
        "vary: {vary}"
    );
}

fn assert_no_cors_headers(headers: &HeaderMap) {
    for name in CORS_HEADERS {
        assert!(
            !headers.contains_key(&name),
            "unexpected {name}: {headers:?}"
        );
    }
}

#[test]
fn the_variable_is_a_comma_separated_list() {
    let parsed = origins(Some(&format!(" {ALLOWED} ,, {OTHER_ALLOWED},")));
    assert!(parsed.allows(ALLOWED));
    assert!(parsed.allows(OTHER_ALLOWED));
    assert!(!parsed.allows(DISALLOWED));
    assert!(!parsed.is_empty());
}

#[test]
fn unset_or_blank_allows_no_origin() {
    for value in [None, Some(""), Some(" , ")] {
        let parsed = origins(value);
        assert!(parsed.is_empty(), "{value:?}");
        assert!(!parsed.allows(ALLOWED), "{value:?}");
    }
}

#[test]
fn origins_match_exactly() {
    let parsed = origins(Some(ALLOWED));
    assert!(!parsed.allows("http://localhost:5000/"));
    assert!(!parsed.allows("HTTP://LOCALHOST:5000"));
    assert!(!parsed.allows("http://localhost:50001"));
}

#[tokio::test]
async fn preflight_from_an_allowed_origin_is_answered() {
    let allowed = origins(Some(&format!("{OTHER_ALLOWED},{ALLOWED}")));
    let (status, headers) = send("preflight-allowed", allowed, preflight(ALLOWED)).await;

    assert!(status.is_success(), "status {status}");
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], ALLOWED);
    let methods = headers[header::ACCESS_CONTROL_ALLOW_METHODS]
        .to_str()
        .unwrap();
    assert!(methods.contains("POST"), "methods: {methods}");
    let allowed_headers = headers[header::ACCESS_CONTROL_ALLOW_HEADERS]
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(
        allowed_headers.contains("content-type"),
        "headers: {allowed_headers}"
    );
    assert_varies_on_origin(&headers);
}

#[tokio::test]
async fn post_from_an_allowed_origin_carries_the_origin() {
    let (status, headers) = send("post-allowed", origins(Some(ALLOWED)), post(ALLOWED)).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], ALLOWED);
    assert_varies_on_origin(&headers);
}

#[tokio::test]
async fn a_disallowed_origin_gets_no_allow_origin() {
    let (status, headers) = send(
        "preflight-disallowed",
        origins(Some(ALLOWED)),
        preflight(DISALLOWED),
    )
    .await;
    // CorsLayer answers every preflight itself, but without Allow-Origin, so
    // the browser refuses to send the real request.
    assert!(status.is_success(), "status {status}");
    assert!(
        !headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN),
        "{headers:?}"
    );

    let (status, headers) = send("post-disallowed", origins(Some(ALLOWED)), post(DISALLOWED)).await;
    // The request is still served; the browser withholds the response.
    assert_eq!(status, StatusCode::OK);
    assert_no_cors_headers(&headers);
    assert_varies_on_origin(&headers);
}

#[tokio::test]
async fn unset_sends_no_cors_headers() {
    let (status, headers) = send("preflight-unset", origins(None), preflight(ALLOWED)).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    assert_no_cors_headers(&headers);
    assert!(!headers.contains_key(header::VARY));

    let (status, headers) = send("post-unset", origins(None), post(ALLOWED)).await;
    assert_eq!(status, StatusCode::OK);
    assert_no_cors_headers(&headers);
    assert!(!headers.contains_key(header::VARY));
}

#[tokio::test]
async fn other_paths_get_no_cors_headers() {
    let request = Request::get("/healthz")
        .header(header::ORIGIN, ALLOWED)
        .body(Body::empty())
        .unwrap();
    let (status, headers) = send("healthz", origins(Some(ALLOWED)), request).await;
    assert_eq!(status, StatusCode::OK);
    assert_no_cors_headers(&headers);
}
