//! The registry binary's provisioning and CORS config, startup step and log lines.

use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Output, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use diesel::{Connection, SqliteConnection, connection::SimpleConnection};
use registry::accounts::{AccountStore, Status};
use serde_json::{Value, json};

mod common;

const TOKEN_MARKER: &str = "token-marker-7f3e9c";
const EMAIL: &str = "zed.provisioning@example.com";
const FAMILY: &str = "Quixotic-Familyname";
const LISTENING: &str = "registry: listening on ";

fn registry() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_registry"));
    command
        .env("REGISTRY_ADDR", "127.0.0.1:0")
        .env("FLY_API_TOKEN", TOKEN_MARKER)
        .env_remove("FLY_API_HOSTNAME")
        .env_remove("REGISTRY_FAMILY_APP_PORT")
        .env_remove("REGISTRY_ALLOWED_ORIGINS");
    command
}

fn assert_clean_failure(output: &Output, variable: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(!stderr.contains("panicked"), "panicked: {stderr}");
    assert!(stderr.contains(variable), "stderr: {stderr}");
    assert!(!stderr.contains(TOKEN_MARKER), "token in stderr: {stderr}");
}

#[test]
fn an_invalid_fly_hostname_exits_naming_the_variable() {
    let db = common::fresh_db("binary-bad-hostname");
    for value in ["not a url", "ftp://example.com"] {
        let output = registry()
            .env("REGISTRY_DB_PATH", &db)
            .env("FLY_API_HOSTNAME", value)
            .output()
            .unwrap();
        assert_clean_failure(&output, "FLY_API_HOSTNAME");
    }
}

#[test]
fn a_bad_machine_port_exits_naming_the_variable() {
    let db = common::fresh_db("binary-bad-port");
    for value in ["abc", "0", "70000"] {
        let output = registry()
            .env("REGISTRY_DB_PATH", &db)
            .env("FLY_API_HOSTNAME", "http://127.0.0.1:9")
            .env("REGISTRY_FAMILY_APP_PORT", value)
            .output()
            .unwrap();
        assert_clean_failure(&output, "REGISTRY_FAMILY_APP_PORT");
    }
}

/// A running registry binary, stopped on drop, with its stderr collected.
struct Running {
    child: Child,
    base_url: String,
    stderr: Arc<Mutex<String>>,
}

impl Running {
    fn start(mut command: Command) -> Self {
        let mut child = command.stderr(Stdio::piped()).spawn().unwrap();
        let stderr = child.stderr.take().unwrap();
        let collected = Arc::new(Mutex::new(String::new()));
        let (addr_tx, addr_rx) = mpsc::channel();
        let sink = collected.clone();
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                {
                    let mut sink = sink.lock().unwrap();
                    sink.push_str(&line);
                    sink.push('\n');
                }
                if let Some(addr) = line.strip_prefix(LISTENING) {
                    let _ = addr_tx.send(addr.to_owned());
                }
            }
        });
        let addr = addr_rx
            .recv_timeout(Duration::from_secs(30))
            .expect("the registry did not start");
        Self {
            child,
            base_url: format!("http://{addr}"),
            stderr: collected,
        }
    }

    async fn graphql(&self, query: &str, variables: Value) -> Value {
        reqwest::Client::new()
            .post(format!("{}/graphql", self.base_url))
            .json(&json!({ "query": query, "variables": variables }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    /// Waits up to a few seconds for stderr to contain `text`.
    async fn wait_for(&self, text: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let stderr = self.stderr();
            if stderr.contains(text) || Instant::now() > deadline {
                return stderr;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn stderr(&self) -> String {
        self.stderr.lock().unwrap().clone()
    }
}

/// SIGTERM first, so the registry exits cleanly and its coverage data is
/// written, then SIGKILL if it is still running after a few seconds.
impl Drop for Running {
    fn drop(&mut self) {
        let _ = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[tokio::test]
async fn startup_fails_interrupted_accounts_and_failures_log_no_personal_data() {
    let db = common::fresh_db("binary-run");
    let store = AccountStore::open(&db).await.unwrap();
    let interrupted = store.create("old@example.com", "Old").await.unwrap();
    drop(store);
    let mut command = registry();
    command
        .env("REGISTRY_DB_PATH", &db)
        .env("FLY_API_HOSTNAME", common::closed_port_url().await);
    let running = Running::start(command);

    let status = running
        .graphql(
            "query($id: ID!) { accountStatus(id: $id) { status address } }",
            json!({ "id": interrupted.id.to_string() }),
        )
        .await;
    assert_eq!(status["data"]["accountStatus"]["status"], "FAILED");

    let created = running
        .graphql(
            "mutation($e: String!, $f: String!) { createAccount(email: $e, familyName: $f) { id } }",
            json!({ "e": EMAIL, "f": FAMILY }),
        )
        .await;
    let id: i64 = created["data"]["createAccount"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let store = AccountStore::open(&db).await.unwrap();
    while store.get(id).await.unwrap().unwrap().status == Status::Provisioning {
        assert!(Instant::now() < deadline, "still provisioning");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let line = format!("provisioning account {id} failed");
    let stderr = running.wait_for(&line).await;

    assert!(stderr.contains(&line), "stderr: {stderr}");
    let checks = [
        ("the new email", EMAIL),
        ("the new family name", FAMILY),
        ("the token marker", TOKEN_MARKER),
        ("the interrupted account's email", "old@example.com"),
    ];
    for (label, value) in checks {
        assert!(!stderr.contains(value), "{label} is in stderr");
    }
}

#[test]
fn without_fly_the_registry_starts_and_says_provisioning_is_disabled() {
    let mut command = registry();
    command.env("REGISTRY_DB_PATH", common::fresh_db("binary-no-fly"));
    let running = Running::start(command);

    let stderr = running.stderr();

    assert!(stderr.contains("provisioning is disabled"), "{stderr}");
    assert!(!stderr.contains(TOKEN_MARKER), "{stderr}");
}

#[tokio::test]
async fn the_binary_reads_the_allowed_origins() {
    const ORIGIN: &str = "http://localhost:5000";
    let mut command = registry();
    command
        .env("REGISTRY_DB_PATH", common::fresh_db("binary-cors"))
        .env("REGISTRY_ALLOWED_ORIGINS", ORIGIN);
    let running = Running::start(command);

    let response = reqwest::Client::new()
        .request(
            reqwest::Method::OPTIONS,
            format!("{}/graphql", running.base_url),
        )
        .header("origin", ORIGIN)
        .header("access-control-request-method", "POST")
        .send()
        .await
        .unwrap();

    assert!(response.status().is_success(), "{}", response.status());
    assert_eq!(response.headers()["access-control-allow-origin"], ORIGIN);
}

/// The store breaks while a Fly call is in flight: provisioning stops at the
/// next store write, and both that failure and the failure to record it are
/// logged, with no personal data.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_that_fails_during_provisioning_is_logged_without_personal_data() {
    let gate = Arc::new(AtomicBool::new(false));
    let open = gate.clone();
    let (fly, log) =
        common::stub(move |_| common::Reply::Gated(open.clone(), 200, "{}".to_owned())).await;
    let db = common::fresh_db("binary-store-fails");
    let mut command = registry();
    command
        .env("REGISTRY_DB_PATH", &db)
        .env("FLY_API_HOSTNAME", &fly);
    let running = Running::start(command);

    let created = running
        .graphql(
            "mutation($e: String!, $f: String!) { createAccount(email: $e, familyName: $f) { id } }",
            json!({ "e": EMAIL, "f": FAMILY }),
        )
        .await;
    let id = created["data"]["createAccount"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{created}"))
        .to_owned();
    SqliteConnection::establish(db.to_str().unwrap())
        .unwrap()
        .batch_execute("DROP TABLE accounts")
        .unwrap();
    gate.store(true, Ordering::SeqCst);
    let unrecorded = format!("cannot record provisioning of account {id}");
    let stderr = running.wait_for(&unrecorded).await;

    assert!(stderr.contains(&unrecorded), "stderr: {stderr}");
    let failed = format!("provisioning account {id} failed: account database error");
    assert!(stderr.contains(&failed), "stderr: {stderr}");
    assert_eq!(log.lock().unwrap().len(), 1, "only create app was sent");
    for value in [EMAIL, FAMILY, TOKEN_MARKER] {
        assert!(!stderr.contains(value), "{value} is in stderr");
    }
}

/// A CA bundle with no valid certificate leaves the HTTP client unbuildable.
#[test]
fn a_ca_bundle_with_no_valid_certificate_exits_without_the_token() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("binary-bad-ca");
    std::fs::create_dir_all(&dir).unwrap();
    let bundle = dir.join("bad.pem");
    std::fs::write(
        &bundle,
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
    )
    .unwrap();

    let output = registry()
        .env("REGISTRY_DB_PATH", common::fresh_db("binary-bad-ca"))
        .env("FLY_API_HOSTNAME", "http://127.0.0.1:9")
        .env("SSL_CERT_FILE", &bundle)
        .env("SSL_CERT_DIR", dir.join("no-such-dir"))
        .output()
        .unwrap();

    // Exits 1, names the failure and leaves out the token.
    assert_clean_failure(&output, "cannot build the HTTP client");
}
