//! The per-client rate limit on `createAccount`: a caller over it gets
//! `RATE_LIMITED`, and nothing is stored or provisioned.

use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{Method, Request, StatusCode, header},
};
use diesel::{Connection, QueryableByName, RunQueryDsl, SqliteConnection, sql_query, sql_types};
use http_body_util::BodyExt;
use registry::{
    accounts::AccountStore,
    cors::AllowedOrigins,
    provisioning::Provisioner,
    rate_limit::{DEFAULT_MAX_CALLS, DEFAULT_WINDOW, FLY_CLIENT_IP, RateLimiter},
};
use serde_json::{Value, json};
use tower::ServiceExt;

mod common;

use common::{Log, Reply};

const CREATE: &str = "mutation($email: String!, $familyName: String!) { \
    createAccount(email: $email, familyName: $familyName) { id status } }";
const FAMILY: &str = "Silva";
const WINDOW: Duration = Duration::from_secs(60);
const CLIENT_A: &str = "203.0.113.1";
const CLIENT_B: &str = "203.0.113.2";
/// Longer than any test here, so started provisioning stays open.
const HOLD_LIMIT: Duration = Duration::from_secs(60);

fn email(n: u32) -> String {
    format!("user{n}@example.com")
}

/// A clock that moves only when the test moves it.
#[derive(Clone)]
struct TestClock(Arc<Mutex<Instant>>);

impl TestClock {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Instant::now())))
    }

    fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
}

/// Where a request comes from: a `Fly-Client-IP` header, a peer address, both
/// or neither.
#[derive(Clone, Copy, Default)]
struct Source {
    header: Option<&'static str>,
    peer: Option<&'static str>,
}

fn fly(ip: &'static str) -> Source {
    Source {
        header: Some(ip),
        peer: None,
    }
}

fn peer(addr: &'static str) -> Source {
    Source {
        header: None,
        peer: Some(addr),
    }
}

struct Setup {
    path: PathBuf,
    app: Router,
    clock: TestClock,
    log: Log,
}

impl Setup {
    /// One app, so one limiter, allowing `max_calls` per [`WINDOW`] on a
    /// test clock, with a Fly API that holds every request open.
    async fn new(name: &str, max_calls: u32) -> Self {
        let path = common::fresh_db(&format!("rate-limit-{name}"));
        let store = AccountStore::open(&path).await.unwrap();
        let (url, log) = common::stub(|_| Reply::Never).await;
        let provisioner = common::provisioner_at(&url, 18096, HOLD_LIMIT);
        Self::build(path, store, Some(provisioner), max_calls, log)
    }

    /// As [`Setup::new`], with a Fly API that cannot be reached, so each
    /// account fails at once and frees its provisioning slot.
    async fn failing(name: &str, max_calls: u32) -> Self {
        let path = common::fresh_db(&format!("rate-limit-{name}"));
        let store = AccountStore::open(&path).await.unwrap();
        Self::build(
            path,
            store,
            common::provisioner(),
            max_calls,
            Log::default(),
        )
    }

    fn build(
        path: PathBuf,
        store: AccountStore,
        provisioner: Option<Provisioner>,
        max_calls: u32,
        log: Log,
    ) -> Self {
        let clock = TestClock::new();
        let now = clock.0.clone();
        let limiter =
            RateLimiter::new(max_calls, WINDOW).with_clock(Arc::new(move || *now.lock().unwrap()));
        let app =
            registry::app_with_rate_limit(store, provisioner, AllowedOrigins::default(), limiter);
        Self {
            path,
            app,
            clock,
            log,
        }
    }

    async fn send(&self, from: Source, body: Value) -> Value {
        let mut request = Request::builder()
            .method(Method::POST)
            .uri("/graphql")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(ip) = from.header {
            request = request.header(FLY_CLIENT_IP, ip);
        }
        let mut request = request.body(Body::from(body.to_string())).unwrap();
        if let Some(addr) = from.peer {
            let addr: SocketAddr = addr.parse().unwrap();
            request.extensions_mut().insert(ConnectInfo(addr));
        }
        let response = self.app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&body).unwrap()
    }

    async fn create(&self, from: Source, email: &str, family: &str) -> Value {
        let variables = json!({ "email": email, "familyName": family });
        self.send(from, json!({ "query": CREATE, "variables": variables }))
            .await
    }

    /// Creates an account that must be accepted.
    async fn accepted(&self, from: Source, email: &str) {
        let json = self.create(from, email, FAMILY).await;
        assert!(json.get("errors").is_none(), "unexpected errors: {json}");
        assert_eq!(json["data"]["createAccount"]["status"], "PROVISIONING");
    }

    fn rows(&self) -> i64 {
        #[derive(QueryableByName)]
        struct Count {
            #[diesel(sql_type = sql_types::BigInt)]
            count: i64,
        }
        let mut connection = SqliteConnection::establish(self.path.to_str().unwrap()).unwrap();
        // Provisioning tasks may be writing; wait for them rather than fail.
        sql_query("PRAGMA busy_timeout = 5000")
            .execute(&mut connection)
            .unwrap();
        sql_query("SELECT COUNT(*) AS count FROM accounts")
            .get_result::<Count>(&mut connection)
            .unwrap()
            .count
    }

    fn fly_calls(&self) -> usize {
        self.log.lock().unwrap().len()
    }
}

/// Checks the response is one `RATE_LIMITED` error, with null data and no
/// echo of the inputs.
fn assert_rate_limited(json: &Value, email: &str) {
    assert!(json["data"].is_null(), "data should be null: {json}");
    let errors = json["errors"].as_array().expect("errors");
    assert_eq!(errors.len(), 1, "{json}");
    assert_eq!(errors[0]["extensions"]["code"], "RATE_LIMITED", "{json}");
    let message = errors[0]["message"].as_str().unwrap();
    assert!(!message.is_empty());
    assert!(
        !message.contains(email) && !message.contains(FAMILY),
        "{message}"
    );
}

fn code(json: &Value) -> &str {
    json["errors"][0]["extensions"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("no error code: {json}"))
}

#[test]
fn the_default_is_ten_calls_per_fifteen_minutes() {
    assert_eq!(DEFAULT_MAX_CALLS, 10);
    assert_eq!(DEFAULT_WINDOW, Duration::from_secs(15 * 60));
}

#[tokio::test]
async fn over_the_limit_nothing_is_stored_or_provisioned() {
    let setup = Setup::new("over", 2).await;
    setup.accepted(fly(CLIENT_A), &email(1)).await;
    setup.accepted(fly(CLIENT_A), &email(2)).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while setup.fly_calls() < 2 {
        assert!(Instant::now() < deadline, "provisioning did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let json = setup.create(fly(CLIENT_A), &email(3), FAMILY).await;

    assert_rate_limited(&json, &email(3));
    assert_eq!(setup.rows(), 2);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(setup.fly_calls(), 2, "a refused call started provisioning");
}

#[tokio::test]
async fn failed_calls_count_toward_the_limit() {
    let setup = Setup::failing("failures", 3).await;
    let invalid = setup.create(fly(CLIENT_A), "not-an-email", FAMILY).await;
    assert_eq!(code(&invalid), "INVALID_EMAIL");
    setup.accepted(fly(CLIENT_A), &email(1)).await;
    let taken = setup.create(fly(CLIENT_A), &email(1), FAMILY).await;
    assert_eq!(code(&taken), "EMAIL_TAKEN");

    let json = setup.create(fly(CLIENT_A), &email(2), FAMILY).await;

    assert_rate_limited(&json, &email(2));
    assert_eq!(setup.rows(), 1);
}

#[tokio::test]
async fn a_refused_call_does_not_reveal_a_taken_email() {
    let setup = Setup::failing("taken", 1).await;
    setup.accepted(fly(CLIENT_A), &email(1)).await;

    let json = setup.create(fly(CLIENT_A), &email(1), FAMILY).await;

    assert_rate_limited(&json, &email(1));
}

#[tokio::test]
async fn other_clients_are_not_affected() {
    let setup = Setup::failing("other-client", 1).await;
    setup.accepted(fly(CLIENT_A), &email(1)).await;
    let refused = setup.create(fly(CLIENT_A), &email(2), FAMILY).await;
    assert_rate_limited(&refused, &email(2));

    setup.accepted(fly(CLIENT_B), &email(3)).await;
    assert_eq!(setup.rows(), 2);
}

#[tokio::test]
async fn after_the_window_the_client_can_call_again() {
    let setup = Setup::failing("window", 1).await;
    setup.accepted(fly(CLIENT_A), &email(1)).await;
    setup.clock.advance(WINDOW - Duration::from_millis(1));
    let refused = setup.create(fly(CLIENT_A), &email(2), FAMILY).await;
    assert_rate_limited(&refused, &email(2));

    setup.clock.advance(Duration::from_millis(1));

    setup.accepted(fly(CLIENT_A), &email(2)).await;
}

#[tokio::test]
async fn without_the_header_peers_are_counted_separately() {
    let setup = Setup::failing("peer", 1).await;
    setup.accepted(peer("198.51.100.1:4000"), &email(1)).await;
    let refused = setup
        .create(peer("198.51.100.1:4001"), &email(2), FAMILY)
        .await;
    assert_rate_limited(&refused, &email(2));

    setup.accepted(peer("198.51.100.2:4000"), &email(3)).await;
}

#[tokio::test]
async fn the_header_comes_before_the_peer() {
    let setup = Setup::failing("header-first", 1).await;
    let proxy = "10.0.0.1:4000";
    let a = Source {
        header: Some(CLIENT_A),
        peer: Some(proxy),
    };
    let b = Source {
        header: Some(CLIENT_B),
        peer: Some(proxy),
    };
    setup.accepted(a, &email(1)).await;
    setup.accepted(b, &email(2)).await;
    let refused = setup.create(a, &email(3), FAMILY).await;
    assert_rate_limited(&refused, &email(3));
}

#[tokio::test]
async fn with_no_address_all_callers_share_one_count() {
    let setup = Setup::failing("unknown", 1).await;
    setup.accepted(Source::default(), &email(1)).await;

    let json = setup.create(Source::default(), &email(2), FAMILY).await;

    assert_rate_limited(&json, &email(2));
}

#[tokio::test]
async fn each_mutation_in_one_request_counts() {
    let setup = Setup::failing("aliases", 2).await;
    let query = "mutation { \
        a: createAccount(email: \"user1@example.com\", familyName: \"Silva\") { id } \
        b: createAccount(email: \"user2@example.com\", familyName: \"Silva\") { id } \
        c: createAccount(email: \"user3@example.com\", familyName: \"Silva\") { id } }";

    let json = setup.send(fly(CLIENT_A), json!({ "query": query })).await;

    assert_eq!(json["errors"].as_array().unwrap().len(), 1, "{json}");
    assert_eq!(json["errors"][0]["extensions"]["code"], "RATE_LIMITED");
    assert_eq!(setup.rows(), 2);
}

#[tokio::test]
async fn each_request_in_a_batch_counts() {
    let setup = Setup::failing("batch", 1).await;
    let one = |n: u32| json!({ "query": CREATE, "variables": { "email": email(n), "familyName": FAMILY } });

    let json = setup.send(fly(CLIENT_A), json!([one(1), one(2)])).await;

    let responses = json.as_array().expect("a batch response");
    assert!(responses[0].get("errors").is_none(), "{json}");
    assert_rate_limited(&responses[1], &email(2));
    assert_eq!(setup.rows(), 1);
}

#[tokio::test]
async fn the_default_app_allows_the_default_number_of_calls() {
    let store = common::fresh_store("rate-limit-default").await;
    let app = registry::app(store, None);
    let variables = json!({ "email": "not-an-email", "familyName": FAMILY });
    for _ in 0..DEFAULT_MAX_CALLS {
        let json = common::graphql(app.clone(), CREATE, variables.clone()).await;
        assert_eq!(code(&json), "INVALID_EMAIL");
    }

    let json = common::graphql(app, CREATE, variables).await;

    assert_eq!(code(&json), "RATE_LIMITED");
}
