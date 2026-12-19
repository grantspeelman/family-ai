//! A note written to a family's volume is read back by a fresh family app
//! started on the same volume directory, so the row is on disk, not only in
//! the running process. A restart's startup on an existing volume is timed as
//! `restart.family-app`.
//!
//! This is not an idle-persistence check: the Fly mock never stops a Machine
//! or detaches its volume. That is a manual check on Fly staging; see
//! `e2e/README.md`.
//!
//! The live test is ignored by default, because it needs the built services;
//! the `e2e` CI job runs it with `--include-ignored`. The comparison and
//! volume tests need no running services and run in every `cargo test`.
//!
//! Failure messages name the step and give only HTTP statuses, account
//! statuses, GraphQL error codes and the names of fields that differ: never
//! the email, the family name or a response body.

use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use e2e::{Options, Stack, Timings, fly_call_timings, live_processes_in_group, only_volume_dir};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

const STEP_CREATE: &str = "step 1/3 (create account)";
const STEP_WRITE: &str = "step 2/3 (write note)";
const STEP_VOLUME: &str = "step 3/3 (same volume)";

/// The fields a note read back must share with the note written.
const NOTE_FIELDS: [&str; 3] = ["id", "body", "created_at"];

/// The cold boot's resolution, as in the boot timing test.
const POLL_EVERY: Duration = Duration::from_millis(25);
/// Above the registry's own 60-second provisioning limit.
const READY_LIMIT: Duration = Duration::from_secs(90);
/// Bounds any one request, so a hung service fails its step.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

const COLD_BOOT_TOTAL: &str = "cold_boot.total";
const FLY_PREFIX: &str = "cold_boot.fly";
const RESTART_FAMILY_APP: &str = "restart.family-app";

const CREATE_ACCOUNT: &str = "mutation($email: String!, $familyName: String!) { \
    createAccount(email: $email, familyName: $familyName) { id status } }";
const ACCOUNT_STATUS: &str = "query($id: ID!) { accountStatus(id: $id) { status address } }";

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

/// Posts a GraphQL request and returns `data.<field>`. A failure gives only
/// the HTTP status and the number and codes of any GraphQL errors, never the
/// body, which holds account data such as the email.
async fn graphql(
    step: &str,
    client: &Client,
    registry_url: &str,
    query: &str,
    variables: Value,
    field: &str,
) -> Result<Value, String> {
    let response = client
        .post(format!("{registry_url}/graphql"))
        .json(&json!({ "query": query, "variables": variables }))
        .send()
        .await
        .map_err(|err| format!("{step}: {field}: the request failed: {}", err.without_url()))?;
    let status = response.status();
    if status != StatusCode::OK {
        return Err(format!("{step}: {field}: expected HTTP 200, got {status}"));
    }
    let body: Value = response
        .json()
        .await
        .map_err(|_| format!("{step}: {field}: HTTP {status} with no JSON body"))?;
    if let Some(errors) = body.get("errors").and_then(Value::as_array) {
        return Err(format!("{step}: {field}: {}", describe_errors(errors)));
    }
    Ok(body["data"][field].clone())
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
fn status_of(account: &Value) -> &str {
    if account.is_null() {
        return "null (no such account)";
    }
    account["status"].as_str().unwrap_or("no status")
}

/// The address of a `READY` account, or None if it is not `READY` with a
/// non-empty address.
fn ready_address(account: &Value) -> Option<&str> {
    if account["status"].as_str() != Some("READY") {
        return None;
    }
    account["address"]
        .as_str()
        .filter(|address| !address.is_empty())
}

/// Step 1: creates an account, polls until it is `READY`, and returns its
/// address and the time from sending `createAccount` to seeing `READY`.
async fn create_account(
    client: &Client,
    registry_url: &str,
    run: &str,
) -> Result<(String, Duration), String> {
    let email = format!("volume-restart-{run}@example.com");
    let started = Instant::now();
    let created = graphql(
        STEP_CREATE,
        client,
        registry_url,
        CREATE_ACCOUNT,
        json!({ "email": email, "familyName": "Volume Restart Family" }),
        "createAccount",
    )
    .await?;
    let id = created["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            format!(
                "{STEP_CREATE}: createAccount returned no id (status: {})",
                status_of(&created)
            )
        })?
        .to_owned();
    loop {
        let account = graphql(
            STEP_CREATE,
            client,
            registry_url,
            ACCOUNT_STATUS,
            json!({ "id": id }),
            "accountStatus",
        )
        .await?;
        if let Some(address) = ready_address(&account) {
            return Ok((address.to_owned(), started.elapsed()));
        }
        if account["status"].as_str() != Some("PROVISIONING") {
            return Err(format!(
                "{STEP_CREATE}: expected PROVISIONING, or READY with an address, got {}",
                status_of(&account)
            ));
        }
        if started.elapsed() >= READY_LIMIT {
            return Err(format!(
                "{STEP_CREATE}: not READY within {READY_LIMIT:?}, last status: {}",
                status_of(&account)
            ));
        }
        tokio::time::sleep(POLL_EVERY).await;
    }
}

/// The names of [`NOTE_FIELDS`] that are missing, null or different in
/// `read`.
fn differing_fields(written: &Value, read: &Value) -> Vec<&'static str> {
    NOTE_FIELDS
        .into_iter()
        .filter(|key| match (written.get(key), read.get(key)) {
            (Some(w), Some(r)) => w.is_null() || w != r,
            _ => true,
        })
        .collect()
}

/// Step 2: writes a note at `address` and returns it, after checking it has
/// an integer id, the body sent and a `created_at`.
async fn write_note(client: &Client, address: &str, body: &str) -> Result<Value, String> {
    let response = client
        .post(format!("{address}/notes"))
        .json(&json!({ "body": body }))
        .send()
        .await
        .map_err(|err| format!("{STEP_WRITE}: POST /notes failed: {}", err.without_url()))?;
    let status = response.status();
    if status != StatusCode::CREATED {
        return Err(format!(
            "{STEP_WRITE}: POST /notes: expected HTTP 201, got {status}"
        ));
    }
    let note: Value = response
        .json()
        .await
        .map_err(|_| format!("{STEP_WRITE}: POST /notes: HTTP {status} with no JSON body"))?;
    let expected = json!({ "id": note["id"], "body": body, "created_at": note["created_at"] });
    let mut wrong = differing_fields(&expected, &note);
    if !note["id"].is_i64() {
        wrong.push("id (not an integer)");
    }
    if !note["created_at"].is_string() {
        wrong.push("created_at (not a string)");
    }
    if !wrong.is_empty() {
        return Err(format!(
            "{STEP_WRITE}: POST /notes: missing or unexpected fields: {wrong:?}"
        ));
    }
    Ok(note)
}

/// Step 3: reads `written` back from the family app at `base` and
/// checks its `id`, `body` and `created_at` match.
async fn read_note(step: &str, client: &Client, base: &str, written: &Value) -> Result<(), String> {
    let response = client
        .get(format!("{base}/notes/{}", written["id"]))
        .send()
        .await
        .map_err(|err| format!("{step}: GET /notes/{{id}} failed: {}", err.without_url()))?;
    let status = response.status();
    if status != StatusCode::OK {
        return Err(format!(
            "{step}: GET /notes/{{id}}: expected HTTP 200, got {status}"
        ));
    }
    let note: Value = response
        .json()
        .await
        .map_err(|_| format!("{step}: GET /notes/{{id}}: HTTP {status} with no JSON body"))?;
    let differ = differing_fields(written, &note);
    if !differ.is_empty() {
        return Err(format!(
            "{step}: GET /notes/{{id}}: these fields differ from the note written: {differ:?}"
        ));
    }
    Ok(())
}

/// The three steps against a running stack. Each timing is recorded in
/// `timings` as soon as it is known, so a failure still logs the ones before.
async fn write_then_restart(stack: &mut Stack, timings: &mut Timings) -> Result<(), String> {
    let client = client();
    let registry_url = stack.registry_url().to_owned();
    let run = unique();

    let (address, cold_boot) = create_account(&client, &registry_url, &run).await?;
    timings.record(COLD_BOOT_TOTAL, cold_boot);
    timings.extend(fly_call_timings(FLY_PREFIX, &stack.fly_api_calls()));
    timings.extend(stack.startup_timings().clone());

    let note = write_note(&client, &address, &format!("volume restart {run}")).await?;

    let volume = only_volume_dir(stack.fly_mock_data_dir())
        .map_err(|err| format!("{STEP_VOLUME}: {err}"))?;
    let (restarted, startup) = stack
        .start_family_app(&volume)
        .map_err(|err| format!("{STEP_VOLUME}: {err}"))?;
    timings.record(RESTART_FAMILY_APP, startup);
    read_note(STEP_VOLUME, &client, &restarted, &note).await
}

#[tokio::test]
#[ignore = "needs the built services; see e2e/README.md"]
async fn a_fresh_family_app_on_the_volume_reads_the_note_back() {
    let mut stack = Stack::start(&Options::default()).unwrap_or_else(|err| panic!("{err}"));
    let mut timings = Timings::new();
    let result = write_then_restart(&mut stack, &mut timings).await;
    timings.print();

    let groups = stack.process_groups();
    drop(stack);
    for group in groups {
        let left = live_processes_in_group(group);
        assert!(left.is_empty(), "group {group} still has {left:?} running");
    }
    if let Err(err) = result {
        panic!("{err}");
    }
    for name in [COLD_BOOT_TOTAL, RESTART_FAMILY_APP] {
        assert!(timings.get(name).is_some(), "{name} was not recorded");
    }
}

fn expect_err<T: std::fmt::Debug>(result: Result<T, String>) -> String {
    match result {
        Ok(value) => panic!("expected an error, got Ok({value:?})"),
        Err(err) => err,
    }
}

#[test]
fn a_note_matches_only_with_the_same_id_body_and_created_at() {
    let written = json!({ "id": 7, "body": "hi", "created_at": "2026-12-17T10:00:00Z" });
    assert!(differing_fields(&written, &written).is_empty());

    let mut read = written.clone();
    read["body"] = json!("changed");
    read["created_at"] = json!("2026-12-17T10:00:01Z");
    assert_eq!(differing_fields(&written, &read), ["body", "created_at"]);

    assert_eq!(
        differing_fields(&written, &json!({ "id": 7, "body": "hi" })),
        ["created_at"]
    );
    let no_time = json!({ "id": 7, "body": "hi", "created_at": null });
    assert_eq!(differing_fields(&no_time, &no_time), ["created_at"]);
}

#[tokio::test]
async fn reading_from_a_closed_port_names_the_step() {
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("binding a free port");
        listener.local_addr().expect("the bound address").port()
    };
    let note = json!({ "id": 1, "body": "hi", "created_at": "2026-12-17T10:00:00Z" });

    let err = expect_err(
        read_note(
            STEP_VOLUME,
            &client(),
            &format!("http://127.0.0.1:{port}"),
            &note,
        )
        .await,
    );
    assert!(err.starts_with(STEP_VOLUME), "{err}");
    assert!(
        !err.contains(&port.to_string()),
        "the message leaks the URL: {err}"
    );
}

#[test]
fn the_volume_root_must_hold_exactly_one_directory() {
    let root = std::env::temp_dir().join(format!("e2e-volume-root-{}", unique()));
    std::fs::create_dir(&root).expect("creating the root");
    let check = |root: &Path| only_volume_dir(root);

    let none = expect_err(check(&root));
    assert!(none.contains("found 0"), "{none}");

    std::fs::write(root.join("stray-file"), "x").expect("writing a file");
    std::fs::create_dir(root.join("vol_1")).expect("creating a volume");
    assert_eq!(check(&root), Ok(root.join("vol_1")));

    std::fs::create_dir(root.join("vol_2")).expect("creating a second volume");
    let two = expect_err(check(&root));
    assert!(two.contains("found 2"), "{two}");

    std::fs::remove_dir_all(&root).expect("removing the root");
    let missing = expect_err(check(&root));
    assert!(missing.contains("reading the volume root"), "{missing}");
}
