//! Starting the registry binary without a usable database.

use std::{
    io::Read,
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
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
