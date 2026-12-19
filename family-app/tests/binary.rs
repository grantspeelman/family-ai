//! Tests that run the built `family-app` binary from outside. They cover startup
//! with `FAMILY_APP_DATA_DIR`, and `GET /healthz` and the note round trip over a
//! real socket.

mod common;

use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use common::TempDir;
use diesel::{
    Connection, QueryableByName, RunQueryDsl, SqliteConnection, sql_query,
    sql_types::{BigInt, Text},
};
use family_app::cors::ALLOWED_ORIGINS_VAR;
use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_family-app");
const START_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// How long the app gets to exit after a stop signal.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// Stops the child on drop, so a failing assertion does not leak it: SIGTERM
/// first, so the app exits cleanly and its coverage data is written, then
/// SIGKILL if it is still running after `STOP_TIMEOUT`.
struct Running(Child);

impl Running {
    /// Sends `signal`, such as `TERM`, and waits up to `STOP_TIMEOUT` for the
    /// app to exit. `None` if it is still running then.
    fn stop_with(&mut self, signal: &str) -> Option<ExitStatus> {
        if let Ok(Some(status)) = self.0.try_wait() {
            return Some(status);
        }
        let _ = Command::new("kill")
            .args([format!("-{signal}"), self.0.id().to_string()])
            .status();
        let deadline = Instant::now() + STOP_TIMEOUT;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = self.0.try_wait() {
                return Some(status);
            }
            thread::sleep(Duration::from_millis(20));
        }
        None
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.stop_with("TERM").is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn free_addr() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().to_string()
}

/// Starts the binary and waits for its "listening" line, which comes after the
/// database is open. Panics with the log so far if the app exits first or
/// `START_TIMEOUT` passes; `Running` then kills the child as the panic unwinds.
/// Returns the running app and the log.
fn start(data_dir: &Path, addr: &str) -> (Running, String) {
    start_with_origins(data_dir, addr, None)
}

/// [`start`], with `FAMILY_APP_ALLOWED_ORIGINS` set to `origins`, or unset
/// for `None` even if the test run's own environment sets it.
fn start_with_origins(data_dir: &Path, addr: &str, origins: Option<&str>) -> (Running, String) {
    let mut command = Command::new(BIN);
    command
        .env("FAMILY_APP_DATA_DIR", data_dir)
        .env("FAMILY_APP_ADDR", addr)
        .env_remove(ALLOWED_ORIGINS_VAR)
        .stderr(Stdio::piped());
    if let Some(origins) = origins {
        command.env(ALLOWED_ORIGINS_VAR, origins);
    }
    let mut running = Running(command.spawn().unwrap());
    let deadline = Instant::now() + START_TIMEOUT;
    let chunks = read_in_background(running.0.stderr.take().unwrap());
    let mut log = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            panic!(
                "timed out after {START_TIMEOUT:?} waiting for the app to listen; stderr: {}",
                String::from_utf8_lossy(&log)
            );
        }
        match chunks.recv_timeout(remaining) {
            Ok(chunk) => {
                log.extend_from_slice(&chunk);
                let text = String::from_utf8_lossy(&log);
                if text.contains("listening on") {
                    return (running, text.into_owned());
                }
            }
            // Go round again: the check above decides whether time is up.
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => panic!(
                "the app exited before listening; stderr: {}",
                String::from_utf8_lossy(&log)
            ),
        }
    }
}

/// Reads `pipe` to its end on a new thread and sends what it reads. The thread
/// keeps reading after the receiver is gone, so the app's stderr stays open and
/// never fills up. It ends when the app exits.
fn read_in_background(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut chunk = [0; 4096];
        loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let _ = sender.send(chunk[..n].to_vec());
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    });
    receiver
}

/// Sends raw HTTP bytes over a new connection and returns the whole response.
/// Panics with the partial response if it has not ended within `REQUEST_TIMEOUT`.
fn request(addr: &str, raw: &str) -> String {
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut stream = loop {
        match TcpStream::connect(addr) {
            Ok(stream) => break stream,
            Err(err) if Instant::now() > deadline => panic!("connect: {err}"),
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    };
    stream.write_all(raw.as_bytes()).unwrap();
    let mut response = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            panic!(
                "timed out after {REQUEST_TIMEOUT:?} reading the response; so far: {}",
                String::from_utf8_lossy(&response)
            );
        }
        stream.set_read_timeout(Some(remaining)).unwrap();
        match stream.read(&mut chunk) {
            Ok(0) => return String::from_utf8_lossy(&response).into_owned(),
            Ok(n) => response.extend_from_slice(&chunk[..n]),
            // Go round again: the check above decides whether time is up.
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(err) => panic!(
                "reading the response: {err}; so far: {}",
                String::from_utf8_lossy(&response)
            ),
        }
    }
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[derive(QueryableByName)]
struct Body {
    #[diesel(sql_type = Text)]
    body: String,
}

/// Opens the database file read-only, so the check cannot create or migrate
/// anything itself.
fn read_only_db(path: &Path) -> SqliteConnection {
    SqliteConnection::establish(&format!("file:{}?mode=ro", path.display())).unwrap()
}

/// Counts the rows `sql` returns from the database file.
fn count(path: &Path, sql: &str) -> i64 {
    sql_query(format!("SELECT count(*) AS count FROM ({sql})"))
        .get_result::<Count>(&mut read_only_db(path))
        .unwrap()
        .count
}

/// The JSON body of a response.
fn json_body(response: &str) -> Value {
    let (_, body) = response.split_once("\r\n\r\n").unwrap();
    serde_json::from_str(body).unwrap()
}

#[test]
fn unset_data_dir_exits_non_zero_naming_the_variable() {
    let output = Command::new(BIN)
        .env_remove("FAMILY_APP_DATA_DIR")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("FAMILY_APP_DATA_DIR"), "stderr: {stderr}");
}

#[test]
fn missing_data_dir_exits_non_zero_naming_the_path() {
    let dir = TempDir::new("missing");
    let missing = dir.path().join("absent");
    let output = Command::new(BIN)
        .env("FAMILY_APP_DATA_DIR", &missing)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&missing.display().to_string()),
        "stderr: {stderr}"
    );
    assert!(!missing.exists());
}

#[test]
fn valid_data_dir_serves_healthz_and_creates_notes_table() {
    let dir = TempDir::new("valid");
    let addr = free_addr();
    let (child, log) = start(dir.path(), &addr);
    assert!(log.contains("family.db"), "stderr: {log}");

    let response = request(
        &addr,
        "GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    );
    drop(child);

    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    assert!(response.ends_with("ok"), "response: {response}");

    let db_path = dir.path().join("family.db");
    assert!(db_path.is_file());
    let notes = "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'notes'";
    assert_eq!(count(&db_path, notes), 1);
    let applied = "SELECT 1 FROM __diesel_schema_migrations WHERE version = '0001'";
    assert_eq!(count(&db_path, applied), 1);
}

#[test]
fn written_note_reads_back_over_the_socket_and_is_in_family_db() {
    let dir = TempDir::new("round-trip");
    let addr = free_addr();
    let (child, _) = start(dir.path(), &addr);

    let payload = r#"{"body": "over the socket"}"#;
    let created = request(
        &addr,
        &format!(
            "POST /notes HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{payload}",
            payload.len()
        ),
    );
    assert!(created.starts_with("HTTP/1.1 201"), "response: {created}");
    let note = json_body(&created);
    assert_eq!(note["body"], "over the socket");

    let read = request(
        &addr,
        &format!(
            "GET /notes/{} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            note["id"]
        ),
    );
    drop(child);
    assert!(read.starts_with("HTTP/1.1 200"), "response: {read}");
    assert_eq!(json_body(&read), note);

    // The row is in the data directory's file, not some other database.
    let stored: Body = sql_query("SELECT body FROM notes WHERE id = ?")
        .bind::<BigInt, _>(note["id"].as_i64().unwrap())
        .get_result(&mut read_only_db(&dir.path().join("family.db")))
        .unwrap();
    assert_eq!(stored.body, "over the socket");
}

#[test]
fn empty_data_dir_is_treated_as_unset() {
    let output = Command::new(BIN)
        .env("FAMILY_APP_DATA_DIR", "")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("FAMILY_APP_DATA_DIR"), "stderr: {stderr}");
}

/// A browser's preflight for `POST /notes` from `origin`, over the socket.
fn preflight_notes(addr: &str, origin: &str) -> String {
    request(
        addr,
        &format!(
            "OPTIONS /notes HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
             Origin: {origin}\r\nAccess-Control-Request-Method: POST\r\n\
             Access-Control-Request-Headers: content-type\r\n\r\n"
        ),
    )
}

#[test]
fn the_allowed_origins_variable_turns_on_cors_for_the_notes_routes() {
    let dir = TempDir::new("cors-on");
    let addr = free_addr();
    let (child, _) = start_with_origins(dir.path(), &addr, Some("http://localhost:5000"));
    let response = preflight_notes(&addr, "http://localhost:5000").to_ascii_lowercase();
    drop(child);

    assert!(response.starts_with("http/1.1 200"), "response: {response}");
    assert!(
        response.contains("access-control-allow-origin: http://localhost:5000\r\n"),
        "response: {response}"
    );
}

#[test]
fn without_the_variable_the_binary_sends_no_cors_headers() {
    let dir = TempDir::new("cors-off");
    let addr = free_addr();
    let (child, log) = start(dir.path(), &addr);
    let response = preflight_notes(&addr, "http://localhost:5000").to_ascii_lowercase();
    drop(child);

    assert!(log.contains(ALLOWED_ORIGINS_VAR), "stderr: {log}");
    assert!(response.starts_with("http/1.1 405"), "response: {response}");
    assert!(
        !response.contains("access-control-"),
        "response: {response}"
    );
}

#[test]
fn sigterm_stops_the_app_cleanly() {
    let dir = TempDir::new("sigterm");
    let (mut running, _) = start(dir.path(), &free_addr());

    let status = running.stop_with("TERM");

    assert_eq!(
        status.and_then(|status| status.code()),
        Some(0),
        "{status:?}"
    );
}

#[test]
fn ctrl_c_stops_the_app_cleanly() {
    let dir = TempDir::new("sigint");
    let (mut running, _) = start(dir.path(), &free_addr());

    let status = running.stop_with("INT");

    assert_eq!(
        status.and_then(|status| status.code()),
        Some(0),
        "{status:?}"
    );
}

#[test]
fn an_address_in_use_exits_non_zero_naming_it() {
    let dir = TempDir::new("in-use");
    let holder = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = holder.local_addr().unwrap().to_string();

    let output = Command::new(BIN)
        .env("FAMILY_APP_DATA_DIR", dir.path())
        .env("FAMILY_APP_ADDR", &addr)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(&format!("cannot listen on {addr}")),
        "stderr: {stderr}"
    );
}

/// Without `FAMILY_APP_ADDR` the app uses 127.0.0.1:8080. Something else may
/// hold that port, so either outcome names the address.
#[test]
fn without_an_address_it_uses_the_default() {
    let dir = TempDir::new("default-addr");
    let mut command = Command::new(BIN);
    command
        .env("FAMILY_APP_DATA_DIR", dir.path())
        .env_remove("FAMILY_APP_ADDR")
        .stderr(Stdio::piped());
    let mut running = Running(command.spawn().unwrap());
    let chunks = read_in_background(running.0.stderr.take().unwrap());
    let deadline = Instant::now() + START_TIMEOUT;
    let mut log = String::new();
    while !log.contains("127.0.0.1:8080") {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match chunks.recv_timeout(remaining) {
            Ok(chunk) => log.push_str(&String::from_utf8_lossy(&chunk)),
            Err(err) => panic!("no address in the log ({err:?}): {log}"),
        }
    }

    assert!(
        log.contains("listening on 127.0.0.1:8080")
            || log.contains("cannot listen on 127.0.0.1:8080:"),
        "{log}"
    );
    let status = running.stop_with("TERM");
    assert!(
        matches!(status.and_then(|status| status.code()), Some(0 | 1)),
        "{status:?}"
    );
}
