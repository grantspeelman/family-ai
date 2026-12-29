//! Starting and stopping the registry binary: startup failures, serving on
//! the bound port, and a clean exit on SIGTERM or Ctrl-C.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

mod common;

/// How long the binary gets to exit. It fails at startup, so it should take
/// well under a second; a binary that starts listening instead is killed.
const EXIT_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Kills the child on drop, so a failing assertion does not leak it.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Exited {
    status: ExitStatus,
    stderr: String,
}

fn registry_command(db_path: Option<&Path>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_registry"));
    // Port 0: should startup get past the store, it must not clash with anything.
    command.env("REGISTRY_ADDR", "127.0.0.1:0");
    match db_path {
        Some(path) => command.env("REGISTRY_DB_PATH", path),
        None => command.env_remove("REGISTRY_DB_PATH"),
    };
    command
}

fn run_registry(db_path: Option<&Path>) -> Exited {
    run_within(registry_command(db_path), EXIT_TIMEOUT)
}

/// Runs `command` and waits up to `timeout` for it to exit. If it is still
/// running then, kills it and panics with a message naming the timeout and
/// the stderr so far.
fn run_within(mut command: Command, timeout: Duration) -> Exited {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut running = Running(command.spawn().expect("run the registry binary"));
    // Read stderr on its own thread so a full pipe can't block the child.
    let mut pipe = running.0.stderr.take().expect("piped stderr");
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = running.0.try_wait().expect("check the registry binary") {
            let stderr = reader.join().expect("read stderr");
            return Exited { status, stderr };
        }
        if Instant::now() >= deadline {
            // Dropping `running` kills the child, which closes the pipe and
            // ends the reader.
            drop(running);
            let stderr = reader.join().expect("read stderr");
            panic!(
                "timed out after {timeout:?} waiting for the registry to exit; killed it; stderr: {stderr}"
            );
        }
        thread::sleep(POLL_INTERVAL);
    }
}

fn assert_clean_failure(exited: &Exited) -> &str {
    let stderr = &exited.stderr;
    assert!(!exited.status.success(), "should fail; stderr: {stderr}");
    assert_eq!(exited.status.code(), Some(1), "stderr: {stderr}");
    assert!(!stderr.contains("panicked"), "panicked: {stderr}");
    stderr
}

#[test]
fn exits_with_an_error_naming_the_variable_when_the_path_is_unset() {
    let exited = run_registry(None);

    let stderr = assert_clean_failure(&exited);
    assert!(stderr.contains("REGISTRY_DB_PATH"), "stderr: {stderr}");
}

#[test]
fn exits_with_an_error_when_the_store_cannot_be_opened() {
    let db_file = common::fresh_db("startup-missing-dir");
    let path = db_file.join("no-such-dir").join("registry.db");

    let exited = run_registry(Some(&path));

    let stderr = assert_clean_failure(&exited);
    assert!(stderr.contains("database"), "stderr: {stderr}");
}

/// With a usable database the registry starts listening and never exits, so
/// the runner must kill it and fail rather than hang.
#[test]
#[should_panic(expected = "timed out after")]
fn kills_the_binary_and_fails_when_it_does_not_exit_in_time() {
    let db_file = common::fresh_db("startup-listens");
    let mut command = registry_command(Some(&db_file));
    // Keep provisioning off, whatever the test run's own environment sets.
    command.env_remove("FLY_API_HOSTNAME");

    run_within(command, Duration::from_secs(2));
}

/// How long a started binary gets to print its address, and to exit after a
/// stop signal.
const SERVE_TIMEOUT: Duration = Duration::from_secs(30);
const LISTENING: &str = "registry: listening on ";

/// A registry binary that is serving, with its stderr read on its own thread.
struct Serving {
    running: Running,
    addr: String,
    lines: mpsc::Receiver<String>,
}

/// Starts the registry on a fresh database and port 0, with provisioning off,
/// and waits for its "listening" line.
fn serve(name: &str) -> Serving {
    let mut command = registry_command(Some(&common::fresh_db(name)));
    command
        .env_remove("FLY_API_HOSTNAME")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut running = Running(command.spawn().expect("run the registry binary"));
    let pipe = running.0.stderr.take().expect("piped stderr");
    let (sender, lines) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            let _ = sender.send(line);
        }
    });
    let deadline = Instant::now() + SERVE_TIMEOUT;
    let mut seen = Vec::new();
    while let Ok(line) = lines.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if let Some(addr) = line.strip_prefix(LISTENING) {
            let addr = addr.to_owned();
            return Serving {
                running,
                addr,
                lines,
            };
        }
        seen.push(line);
    }
    panic!("the registry did not print its address; stderr: {seen:?}");
}

impl Serving {
    /// Sends `signal`, such as `TERM`, and waits up to `SERVE_TIMEOUT` for the
    /// process to exit. Returns its status and the rest of its stderr.
    fn stop_with(mut self, signal: &str) -> Exited {
        let pid = self.running.0.id().to_string();
        let sent = Command::new("kill")
            .args([format!("-{signal}"), pid])
            .status()
            .expect("run kill");
        assert!(sent.success(), "kill -{signal} failed");
        let deadline = Instant::now() + SERVE_TIMEOUT;
        loop {
            if let Some(status) = self.running.0.try_wait().expect("check the registry") {
                let stderr: Vec<String> = self.lines.try_iter().collect();
                return Exited {
                    status,
                    stderr: stderr.join("\n"),
                };
            }
            assert!(
                Instant::now() < deadline,
                "the registry did not exit within {SERVE_TIMEOUT:?} of SIG{signal}"
            );
            thread::sleep(POLL_INTERVAL);
        }
    }
}

/// `GET /healthz` over a plain HTTP/1.1 connection; returns the status line.
fn healthz_status(addr: &str) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect to the registry");
    stream
        .set_read_timeout(Some(SERVE_TIMEOUT))
        .expect("set a read timeout");
    write!(
        stream,
        "GET /healthz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )
    .expect("send the request");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .expect("read the response");
    response.lines().next().unwrap_or_default().to_owned()
}

#[test]
fn serves_on_the_bound_port_and_exits_cleanly_on_sigterm() {
    let serving = serve("startup-sigterm");

    let port = serving.addr.rsplit(':').next().unwrap();
    assert_ne!(port, "0", "logged the requested address, not the bound one");
    assert!(serving.addr.starts_with("127.0.0.1:"), "{}", serving.addr);
    assert_eq!(healthz_status(&serving.addr), "HTTP/1.1 200 OK");

    let exited = serving.stop_with("TERM");
    assert_eq!(exited.status.code(), Some(0), "stderr: {}", exited.stderr);
}

#[test]
fn exits_cleanly_on_ctrl_c() {
    let serving = serve("startup-sigint");

    let exited = serving.stop_with("INT");

    assert_eq!(exited.status.code(), Some(0), "stderr: {}", exited.stderr);
}

#[test]
fn exits_with_an_error_naming_the_address_when_it_is_in_use() {
    let holder = TcpListener::bind("127.0.0.1:0").expect("hold a port");
    let addr = holder.local_addr().unwrap().to_string();
    let mut command = registry_command(Some(&common::fresh_db("startup-in-use")));
    command
        .env_remove("FLY_API_HOSTNAME")
        .env("REGISTRY_ADDR", &addr);

    let exited = run_within(command, EXIT_TIMEOUT);

    let stderr = assert_clean_failure(&exited);
    assert!(
        stderr.contains(&format!("cannot listen on {addr}")),
        "stderr: {stderr}"
    );
}

#[tokio::test]
async fn exits_with_an_error_when_interrupted_accounts_cannot_be_marked_failed() {
    use diesel::{Connection, SqliteConnection, connection::SimpleConnection};
    use registry::accounts::AccountStore;

    let db_file = common::fresh_db("startup-cannot-mark");
    let store = AccountStore::open(&db_file).await.unwrap();
    store.create("ana@example.com", "Silva").await.unwrap();
    drop(store);
    // The database opens, but refuses the update that marks the account.
    SqliteConnection::establish(db_file.to_str().unwrap())
        .unwrap()
        .batch_execute(
            "CREATE TRIGGER refuse_updates BEFORE UPDATE ON accounts \
             BEGIN SELECT RAISE(ABORT, 'updates refused'); END;",
        )
        .unwrap();

    let exited = run_registry(Some(&db_file));

    let stderr = assert_clean_failure(&exited);
    assert!(
        stderr.contains("cannot mark interrupted provisioning as failed"),
        "stderr: {stderr}"
    );
    assert!(!stderr.contains("ana@example.com"), "stderr: {stderr}");
}

/// Without `REGISTRY_ADDR` the registry uses 127.0.0.1:8080. Something else
/// may hold that port, so either outcome names the address.
#[test]
fn without_an_address_it_uses_the_default() {
    let mut command = registry_command(Some(&common::fresh_db("startup-default-addr")));
    command
        .env_remove("REGISTRY_ADDR")
        .env_remove("FLY_API_HOSTNAME")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut running = Running(command.spawn().expect("run the registry binary"));
    let pipe = running.0.stderr.take().expect("piped stderr");
    let mut lines = BufReader::new(pipe).lines().map_while(Result::ok);
    let line = lines
        .find(|line| line.contains("listening on") || line.contains("cannot listen on"))
        .expect("a listening line or a listen error");

    assert!(
        line.ends_with("listening on 127.0.0.1:8080")
            || line.contains("cannot listen on 127.0.0.1:8080:"),
        "{line}"
    );
    let pid = running.0.id().to_string();
    let _ = Command::new("kill").args(["-TERM", &pid]).status();
    let status = running.0.wait().expect("wait for the registry");
    assert!(matches!(status.code(), Some(0 | 1)), "{status:?}");
}
