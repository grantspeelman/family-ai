//! The account round trip at the API level, with no Flutter or Chrome: create
//! an account on the registry, wait for its Machine to be ready, then write a
//! note at the family app's own address and read it back.
//!
//! The live test is ignored by default, because it needs the built services;
//! the `e2e` CI job runs it with `--include-ignored`. The step checks' own
//! tests need no running services and run in every `cargo test`.

use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use e2e::{Options, Stack, live_processes_in_group};
use reqwest::{Client, StatusCode, Url};
use serde_json::{Value, json};

const STEP_CREATE: &str = "step 1/5 (create account)";
const STEP_WAIT: &str = "step 2/5 (wait for ready)";
const STEP_ADDRESS: &str = "step 3/5 (check address)";
const STEP_WRITE: &str = "step 4/5 (write note)";
const STEP_READ: &str = "step 5/5 (read note)";

/// Above the registry's own 60-second provisioning limit.
const READY_LIMIT: Duration = Duration::from_secs(90);
const POLL_EVERY: Duration = Duration::from_millis(300);
/// Bounds any one request, so a hung service fails its step.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

const CREATE_ACCOUNT: &str = "mutation($email: String!, $familyName: String!) { \
    createAccount(email: $email, familyName: $familyName) { id status address } }";
const ACCOUNT_STATUS: &str = "query($id: ID!) { accountStatus(id: $id) { id status address } }";

/// A plain HTTP client. It sends no `Origin` header, and it bypasses any
/// proxy in the environment, because every service is on loopback.
fn client() -> Client {
    Client::builder()
        .no_proxy()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .expect("building the HTTP client")
}

/// Text unique to this run, for the email and the note.
fn unique() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

/// Sends `request` and returns the status and the body as text, or an error
/// that starts with `step` and says what was expected.
async fn send(
    step: &str,
    expected: &str,
    request: reqwest::RequestBuilder,
) -> Result<(StatusCode, String), String> {
    let response = request
        .send()
        .await
        .map_err(|err| format!("{step}: expected {expected}, but the request failed: {err}"))?;
    let status = response.status();
    let body = response.text().await.map_err(|err| {
        format!("{step}: expected {expected}, got HTTP {status} with an unreadable body: {err}")
    })?;
    Ok((status, body))
}

/// Posts a GraphQL request and returns `data.<field>`, failing on any HTTP
/// status but 200, unparseable JSON or any `errors`.
async fn graphql(
    step: &str,
    client: &Client,
    registry_url: &str,
    query: &str,
    variables: Value,
    field: &str,
) -> Result<Value, String> {
    let expected = format!("HTTP 200 with data.{field} and no errors");
    let request = client
        .post(format!("{registry_url}/graphql"))
        .json(&json!({ "query": query, "variables": variables }));
    let (status, body) = send(step, &expected, request).await?;
    if status != StatusCode::OK {
        return Err(format!(
            "{step}: expected {expected}, got HTTP {status}: {body}"
        ));
    }
    let parsed: Value = serde_json::from_str(&body)
        .map_err(|err| format!("{step}: expected {expected}, got non-JSON ({err}): {body}"))?;
    if parsed.get("errors").is_some_and(|errors| !errors.is_null()) {
        return Err(format!("{step}: expected {expected}, got errors: {body}"));
    }
    parsed
        .get("data")
        .and_then(|data| data.get(field))
        .cloned()
        .ok_or_else(|| format!("{step}: expected {expected}, got no data.{field}: {body}"))
}

/// Step 1: creates an account and returns its id, after checking it is
/// `PROVISIONING` with a null address.
async fn create_account(
    client: &Client,
    registry_url: &str,
    email: &str,
    family_name: &str,
) -> Result<String, String> {
    let account = graphql(
        STEP_CREATE,
        client,
        registry_url,
        CREATE_ACCOUNT,
        json!({ "email": email, "familyName": family_name }),
        "createAccount",
    )
    .await?;
    let expected = "a non-empty id, status PROVISIONING and a null address";
    let id = account.get("id").and_then(Value::as_str).unwrap_or("");
    if id.is_empty()
        || account.get("status") != Some(&json!("PROVISIONING"))
        || !account.get("address").is_some_and(Value::is_null)
    {
        return Err(format!("{STEP_CREATE}: expected {expected}, got {account}"));
    }
    Ok(id.to_owned())
}

/// Step 2, one poll: `data.accountStatus` for `id`, which may be null.
async fn fetch_status(client: &Client, registry_url: &str, id: &str) -> Result<Value, String> {
    graphql(
        STEP_WAIT,
        client,
        registry_url,
        ACCOUNT_STATUS,
        json!({ "id": id }),
        "accountStatus",
    )
    .await
}

/// What one `accountStatus` result means for step 2.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    /// Still provisioning: poll again.
    Provisioning,
    /// Ready at this address.
    Ready(String),
}

/// Step 2, one result: stops on anything but `PROVISIONING` or `READY` with
/// an address.
fn check_status(account: &Value) -> Result<Seen, String> {
    let expected = "status PROVISIONING, or READY with an address";
    if account.is_null() {
        return Err(format!(
            "{STEP_WAIT}: expected {expected}, got a null accountStatus (no such account)"
        ));
    }
    match account.get("status").and_then(Value::as_str) {
        Some("PROVISIONING") => Ok(Seen::Provisioning),
        Some("READY") => match account.get("address").and_then(Value::as_str) {
            Some(address) if !address.is_empty() => Ok(Seen::Ready(address.to_owned())),
            _ => Err(format!(
                "{STEP_WAIT}: expected {expected}, got READY without an address: {account}"
            )),
        },
        _ => Err(format!("{STEP_WAIT}: expected {expected}, got {account}")),
    }
}

/// Step 2: polls with `fetch` every `every` until the account is `READY`,
/// and returns its address. Stops at once on an error or a status other
/// than `PROVISIONING`, and after `limit` with the last status seen.
async fn wait_until_ready(
    mut fetch: impl AsyncFnMut() -> Result<Value, String>,
    limit: Duration,
    every: Duration,
) -> Result<String, String> {
    let deadline = Instant::now() + limit;
    loop {
        let account = fetch().await?;
        if let Seen::Ready(address) = check_status(&account)? {
            return Ok(address);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{STEP_WAIT}: expected READY within {limit:?}, last status seen: {account}"
            ));
        }
        tokio::time::sleep(every).await;
    }
}

/// Step 3: the address is `http://<loopback IP other than 127.0.0.1>:<machine
/// port>`, and is neither the registry's nor the mock's base URL.
fn check_address(
    address: &str,
    machine_port: u16,
    registry_url: &str,
    fly_mock_url: &str,
) -> Result<(), String> {
    let expected = format!(
        "http://<loopback IP other than 127.0.0.1>:{machine_port}, \
         not the registry ({registry_url}) or the mock ({fly_mock_url})"
    );
    let fail = || format!("{STEP_ADDRESS}: expected {expected}, got {address}");
    let url = Url::parse(address).map_err(|_| fail())?;
    let ip = url
        .host_str()
        .and_then(|host| host.parse::<IpAddr>().ok())
        .ok_or_else(fail)?;
    let same_as = |base: &str| address.trim_end_matches('/') == base.trim_end_matches('/');
    if url.scheme() != "http"
        || !ip.is_loopback()
        || ip == IpAddr::V4(Ipv4Addr::LOCALHOST)
        || url.port() != Some(machine_port)
        || same_as(registry_url)
        || same_as(fly_mock_url)
    {
        return Err(fail());
    }
    Ok(())
}

/// Step 4: writes a note at `address` and returns it, after checking it has
/// an integer id and the body sent.
async fn write_note(client: &Client, address: &str, body: &str) -> Result<Value, String> {
    let url = format!("{address}/notes");
    let expected = format!("HTTP 201 from POST {url} with an integer id and the body sent");
    let request = client.post(&url).json(&json!({ "body": body }));
    let (status, text) = send(STEP_WRITE, &expected, request).await?;
    if status != StatusCode::CREATED {
        return Err(format!(
            "{STEP_WRITE}: expected {expected}, got HTTP {status}: {text}"
        ));
    }
    let note: Value = serde_json::from_str(&text).map_err(|err| {
        format!("{STEP_WRITE}: expected {expected}, got non-JSON ({err}): {text}")
    })?;
    if !note.get("id").is_some_and(Value::is_i64) || note.get("body") != Some(&json!(body)) {
        return Err(format!("{STEP_WRITE}: expected {expected}, got {note}"));
    }
    Ok(note)
}

/// Step 5: reads `written` back from `address` and checks its `id`, `body`
/// and `created_at` match.
async fn read_note(client: &Client, address: &str, written: &Value) -> Result<(), String> {
    let url = format!("{address}/notes/{}", written["id"]);
    let expected =
        format!("HTTP 200 from GET {url} with the same id, body and created_at as {written}");
    let (status, text) = send(STEP_READ, &expected, client.get(&url)).await?;
    if status != StatusCode::OK {
        return Err(format!(
            "{STEP_READ}: expected {expected}, got HTTP {status}: {text}"
        ));
    }
    let note: Value = serde_json::from_str(&text)
        .map_err(|err| format!("{STEP_READ}: expected {expected}, got non-JSON ({err}): {text}"))?;
    let same = ["id", "body", "created_at"].iter().all(|key| {
        note.get(key)
            .is_some_and(|v| !v.is_null() && Some(v) == written.get(key))
    });
    if !same {
        return Err(format!("{STEP_READ}: expected {expected}, got {note}"));
    }
    Ok(())
}

/// The five steps against a running stack.
async fn round_trip(stack: &Stack) -> Result<(), String> {
    let client = client();
    let registry_url = stack.registry_url();
    let run = unique();

    let id = create_account(
        &client,
        registry_url,
        &format!("round-trip-{run}@example.com"),
        "Round Trip Family",
    )
    .await?;

    let address = wait_until_ready(
        async || fetch_status(&client, registry_url, &id).await,
        READY_LIMIT,
        POLL_EVERY,
    )
    .await?;

    check_address(
        &address,
        stack.machine_port(),
        registry_url,
        stack.fly_mock_url(),
    )?;

    // Steps 4 and 5 go straight to the family app; nothing goes to the
    // registry.
    let note = write_note(&client, &address, &format!("round trip {run}")).await?;
    read_note(&client, &address, &note).await
}

#[tokio::test]
#[ignore = "needs the built services; see e2e/README.md"]
async fn an_account_reaches_its_family_app_and_round_trips_a_note() {
    let stack = Stack::start(&Options::default()).unwrap_or_else(|err| panic!("{err}"));
    let result = round_trip(&stack).await;
    let groups = stack.process_groups();
    drop(stack);

    if let Err(err) = result {
        panic!("{err}");
    }
    for group in groups {
        let left = live_processes_in_group(group);
        assert!(left.is_empty(), "group {group} still has {left:?} running");
    }
}

/// Runs `wait_until_ready` with `results` as the polls, the last repeated,
/// and returns its result and how many polls it made.
async fn wait_with(results: &[Value], limit: Duration) -> (Result<String, String>, usize) {
    let mut polls = 0;
    let result = wait_until_ready(
        async || {
            let account = results[polls.min(results.len() - 1)].clone();
            polls += 1;
            Ok(account)
        },
        limit,
        Duration::from_millis(20),
    )
    .await;
    (result, polls)
}

fn expect_err<T: std::fmt::Debug>(result: Result<T, String>) -> String {
    match result {
        Ok(value) => panic!("expected an error, got Ok({value:?})"),
        Err(err) => err,
    }
}

#[tokio::test]
async fn waiting_stops_at_once_on_failed() {
    let failed = json!({ "id": "1", "status": "FAILED", "address": null });
    let (result, polls) = wait_with(&[failed], READY_LIMIT).await;

    let err = expect_err(result);
    assert!(err.starts_with(STEP_WAIT), "{err}");
    assert!(err.contains("FAILED"), "{err}");
    assert_eq!(polls, 1);
}

#[tokio::test]
async fn waiting_stops_at_once_on_a_null_account() {
    let provisioning = json!({ "id": "1", "status": "PROVISIONING", "address": null });
    let (result, polls) = wait_with(&[provisioning, Value::Null], READY_LIMIT).await;

    let err = expect_err(result);
    assert!(err.starts_with(STEP_WAIT), "{err}");
    assert!(err.contains("null accountStatus"), "{err}");
    assert_eq!(polls, 2);
}

#[tokio::test]
async fn waiting_times_out_with_the_last_status_seen() {
    let provisioning = json!({ "id": "1", "status": "PROVISIONING", "address": null });
    let (result, polls) = wait_with(&[provisioning], Duration::from_millis(200)).await;

    let err = expect_err(result);
    assert!(err.starts_with(STEP_WAIT), "{err}");
    assert!(err.contains("last status seen"), "{err}");
    assert!(err.contains("PROVISIONING"), "{err}");
    assert!(polls > 1, "polled {polls} times");
}

#[tokio::test]
async fn waiting_returns_the_address_once_ready() {
    let provisioning = json!({ "id": "1", "status": "PROVISIONING", "address": null });
    let ready = json!({ "id": "1", "status": "READY", "address": "http://127.0.1.2:8080" });
    let (result, polls) = wait_with(&[provisioning, ready], READY_LIMIT).await;

    assert_eq!(result, Ok("http://127.0.1.2:8080".to_owned()));
    assert_eq!(polls, 2);
}

#[tokio::test]
async fn writing_to_a_closed_port_names_the_write_step() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").expect("binding a free port");
        listener.local_addr().expect("the bound address").port()
    };

    let err = expect_err(write_note(&client(), &format!("http://127.0.0.1:{port}"), "hi").await);
    assert!(err.starts_with(STEP_WRITE), "{err}");
    assert!(err.contains("request failed"), "{err}");
}

#[test]
fn the_address_must_be_another_loopback_ip_on_the_machine_port() {
    let registry = "http://127.0.0.1:4000";
    let mock = "http://127.0.0.1:4280";
    assert_eq!(
        check_address("http://127.4.5.6:8080", 8080, registry, mock),
        Ok(())
    );
    for address in [
        "http://127.0.0.1:8080",
        "http://10.0.0.1:8080",
        "http://127.4.5.6:9090",
        "http://localhost:8080",
        "not a url",
        "http://127.0.0.1:4000",
    ] {
        let err = expect_err(check_address(address, 8080, registry, mock));
        assert!(err.starts_with(STEP_ADDRESS), "{err}");
    }
}
