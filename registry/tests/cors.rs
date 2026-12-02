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

/// Sends a preflight from `origin` with the variable set to `value`, and
/// returns the status and the `Access-Control-Allow-Origin` it got, if any.
async fn preflight_with(
    name: &str,
    value: Option<&str>,
    origin: &str,
) -> (StatusCode, Option<String>) {
    let (status, headers) = send(name, origins(value), preflight(origin)).await;
    let allow_origin = headers
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .map(|value| value.to_str().unwrap().to_owned());
    (status, allow_origin)
}

#[tokio::test]
async fn the_variable_is_a_comma_separated_list() {
    let value = format!(" {ALLOWED} ,, {OTHER_ALLOWED},");
    for (i, origin) in [ALLOWED, OTHER_ALLOWED].into_iter().enumerate() {
        let (_, allow_origin) = preflight_with(&format!("list-{i}"), Some(&value), origin).await;
        assert_eq!(allow_origin.as_deref(), Some(origin));
    }
    let (_, allow_origin) = preflight_with("list-other", Some(&value), DISALLOWED).await;
    assert_eq!(allow_origin, None);
}

#[tokio::test]
async fn origins_match_exactly() {
    let near_misses = [
        "http://localhost:5000/",
        "HTTP://LOCALHOST:5000",
        "http://localhost:50001",
        "https://localhost:5000",
    ];
    for (i, origin) in near_misses.into_iter().enumerate() {
        let (_, allow_origin) = preflight_with(&format!("exact-{i}"), Some(ALLOWED), origin).await;
        assert_eq!(allow_origin, None, "{origin}");
    }
}

#[tokio::test]
async fn unset_blank_or_all_skipped_sends_no_cors_headers() {
    // `*` is not supported and an entry with a newline cannot be a header
    // value, so both are skipped, leaving nothing allowed.
    let values = [
        None,
        Some(""),
        Some(" , "),
        Some("*"),
        Some(" * , "),
        Some("http://a\nb"),
    ];
    for (i, value) in values.into_iter().enumerate() {
        let (status, headers) =
            send(&format!("none-{i}"), origins(value), preflight(ALLOWED)).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{value:?}");
        assert_no_cors_headers(&headers);
        assert!(!headers.contains_key(header::VARY), "{value:?}");
    }
}

#[tokio::test]
async fn a_star_or_invalid_entry_is_skipped_and_the_rest_still_apply() {
    for (i, value) in [format!("*,{ALLOWED}"), format!("http://a\nb,{ALLOWED}")]
        .iter()
        .enumerate()
    {
        let (status, allow_origin) =
            preflight_with(&format!("skip-ok-{i}"), Some(value), ALLOWED).await;
        assert!(status.is_success(), "{value:?}: {status}");
        assert_eq!(allow_origin.as_deref(), Some(ALLOWED), "{value:?}");

        let (_, allow_origin) =
            preflight_with(&format!("skip-other-{i}"), Some(value), DISALLOWED).await;
        assert_eq!(allow_origin, None, "{value:?}");
    }
}

#[tokio::test]
async fn a_preflight_without_an_origin_gets_no_allow_origin() {
    let request = Request::builder()
        .method(Method::OPTIONS)
        .uri("/graphql")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .body(Body::empty())
        .unwrap();
    let (status, headers) = send("preflight-no-origin", origins(Some(ALLOWED)), request).await;
    assert!(status.is_success(), "status {status}");
    assert!(
        !headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN),
        "{headers:?}"
    );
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
