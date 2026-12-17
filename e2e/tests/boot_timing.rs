//! How long a family's cold boot takes: `createAccount` to `READY`, each Fly
//! API call the registry makes on the way, and the family app's own startup.
//! It logs every metric, then fails if the cold boot or the family app's
//! startup is above [`BOOT_CEILING`].
//!
//! Ignored by default, because it needs the built services; the `e2e` CI job
//! runs it with `--include-ignored`.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use e2e::{BOOT_CEILING, Options, Stack, Timings, fly_call_timings, live_processes_in_group};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

/// The cold boot's resolution: well under the round trip's 300 ms, so the
/// total is not inflated by the wait between polls.
const POLL_EVERY: Duration = Duration::from_millis(25);
/// Above the registry's own 60-second provisioning limit.
const READY_LIMIT: Duration = Duration::from_secs(90);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

const TOTAL: &str = "cold_boot.total";
const FAMILY_APP_STARTUP: &str = "startup.family-app";
const FLY_PREFIX: &str = "cold_boot.fly";
const FLY_CALLS: [&str; 3] = [
    "cold_boot.fly.create_app",
    "cold_boot.fly.create_volume",
    "cold_boot.fly.create_machine",
];

const CREATE_ACCOUNT: &str = "mutation($email: String!, $familyName: String!) { \
    createAccount(email: $email, familyName: $familyName) { id status } }";
const ACCOUNT_STATUS: &str = "query($id: ID!) { accountStatus(id: $id) { status } }";

/// Posts a GraphQL request and returns `data.<field>`. A failure says what
/// went wrong without the response body, which holds account data such as
/// the email: only the HTTP status, and the number and codes of any GraphQL
/// errors.
async fn graphql(client: &Client, url: &str, query: &str, variables: Value, field: &str) -> Value {
    let response = client
        .post(format!("{url}/graphql"))
        .json(&json!({ "query": query, "variables": variables }))
        .send()
        .await
        .unwrap_or_else(|err| panic!("{field}: the request failed: {err}"));
    let status = response.status();
    let body: Value = response
        .json()
        .await
        .unwrap_or_else(|err| panic!("{field}: HTTP {status} with no JSON: {err}"));
    assert_eq!(status, StatusCode::OK, "{field}: expected HTTP 200");
    if let Some(errors) = body.get("errors").and_then(Value::as_array) {
        panic!("{field}: {}", describe_errors(errors));
    }
    body["data"][field].clone()
}

/// The number of GraphQL errors and their `extensions.code`s, leaving out
/// the messages, which may repeat what was sent.
fn describe_errors(errors: &[Value]) -> String {
    let codes: Vec<&str> = errors
        .iter()
        .map(|error| error["extensions"]["code"].as_str().unwrap_or("no code"))
        .collect();
    format!("{} GraphQL error(s), codes: {codes:?}", errors.len())
}

/// The account's status for a failure message: the status alone, never the
/// rest of the account.
fn status_of(result: &Value) -> &str {
    if result.is_null() {
        return "null (no such account)";
    }
    result["status"].as_str().unwrap_or("no status")
}

/// Sends `createAccount`, polls `accountStatus` every [`POLL_EVERY`] until
/// `READY`, and returns the time from sending to seeing `READY`.
async fn cold_boot(registry_url: &str) -> Duration {
    let client = Client::builder()
        .no_proxy()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .expect("building the HTTP client");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let email = format!("boot-timing-{}-{nanos}@example.com", std::process::id());

    let started = Instant::now();
    let created = graphql(
        &client,
        registry_url,
        CREATE_ACCOUNT,
        json!({ "email": email, "familyName": "Boot Timing Family" }),
        "createAccount",
    )
    .await;
    let id = created["id"]
        .as_str()
        .unwrap_or_else(|| panic!("createAccount: no id (status: {})", status_of(&created)))
        .to_owned();
    loop {
        let polled = graphql(
            &client,
            registry_url,
            ACCOUNT_STATUS,
            json!({ "id": id }),
            "accountStatus",
        )
        .await;
        match polled["status"].as_str() {
            Some("READY") => return started.elapsed(),
            Some("PROVISIONING") => {}
            _ => panic!(
                "accountStatus: expected PROVISIONING or READY, got {}",
                status_of(&polled)
            ),
        }
        assert!(
            started.elapsed() < READY_LIMIT,
            "not READY within {READY_LIMIT:?}"
        );
        tokio::time::sleep(POLL_EVERY).await;
    }
}

#[tokio::test]
#[ignore = "needs the built services; see e2e/README.md"]
async fn a_cold_boot_and_the_family_app_start_within_the_ceiling() {
    let stack = Stack::start(&Options::default()).unwrap_or_else(|err| panic!("{err}"));
    let total = cold_boot(stack.registry_url()).await;

    let mut timings = Timings::new();
    timings.record(TOTAL, total);
    timings.extend(fly_call_timings(FLY_PREFIX, &stack.fly_api_calls()));
    timings.extend(stack.startup_timings().clone());
    timings.print();

    let groups = stack.process_groups();
    drop(stack);
    for group in groups {
        let left = live_processes_in_group(group);
        assert!(left.is_empty(), "group {group} still has {left:?} running");
    }

    for name in FLY_CALLS {
        let count = timings.iter().filter(|t| t.name == name).count();
        assert_eq!(count, 1, "expected one {name}, got\n{}", timings.lines());
    }
    if let Err(err) = timings.check_ceiling(&[TOTAL, FAMILY_APP_STARTUP], BOOT_CEILING) {
        panic!("{err}\n{}", timings.lines());
    }
}
