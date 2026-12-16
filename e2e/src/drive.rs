//! The Flutter app in Chrome: chromedriver, then `flutter drive` serving the
//! app on the stack's web port with the registry's URL built in.

use std::fmt;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle, sleep};
use std::time::{Duration, Instant};

use crate::process::{Group, Groups, TICK};
use crate::{Stack, free_port, local_addr};

/// What to run with `flutter drive`.
#[derive(Clone, Debug)]
pub struct Drive {
    /// The Flutter app's directory.
    pub app_dir: PathBuf,
    /// The integration test, relative to `app_dir`.
    pub target: String,
    /// The limit for the whole `flutter drive` run, build included.
    pub time_limit: Duration,
    /// How long chromedriver has to accept connections.
    pub driver_timeout: Duration,
}

impl Default for Drive {
    fn default() -> Self {
        Self {
            app_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../app"),
            target: "integration_test/account_round_trip_test.dart".to_owned(),
            time_limit: Duration::from_secs(600),
            driver_timeout: Duration::from_secs(20),
        }
    }
}

/// How a `flutter drive` run ended.
#[derive(Debug)]
pub enum DriveOutcome {
    Passed,
    /// `flutter drive` exited non-zero.
    Failed(ExitStatus),
    /// The time limit passed and the run was stopped.
    TimedOut(Duration),
    /// chromedriver or `flutter drive` could not start.
    NotStarted(String),
}

/// A finished run: its outcome, the output of `flutter drive`, and the
/// process groups it used, all stopped by the time this is returned.
#[derive(Debug)]
pub struct DriveResult {
    pub outcome: DriveOutcome,
    pub output: String,
    /// The end of chromedriver's log, for diagnosing driver problems.
    pub driver_log: String,
    pub process_groups: Vec<u32>,
}

impl DriveResult {
    #[must_use]
    pub fn passed(&self) -> bool {
        matches!(self.outcome, DriveOutcome::Passed)
    }
}

impl fmt::Display for DriveResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.outcome {
            DriveOutcome::Passed => write!(f, "flutter drive passed")?,
            DriveOutcome::Failed(status) => write!(f, "flutter drive failed ({status})")?,
            DriveOutcome::TimedOut(limit) => write!(
                f,
                "flutter drive did not finish within {}s and was stopped",
                limit.as_secs()
            )?,
            DriveOutcome::NotStarted(why) => write!(f, "{why}")?,
        }
        write!(f, "\n--- flutter drive output ---\n{}", self.output)?;
        write!(f, "\n--- end of chromedriver log ---\n{}", self.driver_log)
    }
}

/// Starts chromedriver on a free port, then runs `flutter drive` with the
/// app served on `stack`'s web port, in Chrome, against `stack`'s registry.
/// Both are stopped before this returns, with SIGTERM then SIGKILL, along
/// with Chrome and anything else they started.
#[must_use]
pub fn drive(stack: &Stack, drive: &Drive) -> DriveResult {
    let mut groups = Groups::new(stack.stop_grace());
    let output = Arc::new(Mutex::new(String::new()));
    let mut readers = Vec::new();
    let driver_log_path = stack
        .run_dir()
        .join(format!("chromedriver-{}.log", next_drive()));
    let outcome = run(
        stack,
        drive,
        &driver_log_path,
        &mut groups,
        &output,
        &mut readers,
    );
    let process_groups = groups.ids();
    // Stop everything before joining the readers: a leftover child could
    // hold the pipes open.
    groups.stop();
    for reader in readers {
        let _ = reader.join();
    }
    let output = output.lock().map(|out| out.clone()).unwrap_or_default();
    DriveResult {
        outcome,
        output,
        driver_log: log_tail(&driver_log_path),
        process_groups,
    }
}

/// A number for each drive in this process, so each has its own log.
fn next_drive() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The last lines of the log at `path`, or a note that there is none.
fn log_tail(path: &Path) -> String {
    const LINES: usize = 100;
    let Ok(log) = std::fs::read_to_string(path) else {
        return format!("(no log at {})\n", path.display());
    };
    let lines: Vec<&str> = log.lines().collect();
    let mut tail = lines[lines.len().saturating_sub(LINES)..].join("\n");
    tail.push('\n');
    tail
}

fn run(
    stack: &Stack,
    drive: &Drive,
    driver_log: &Path,
    groups: &mut Groups,
    output: &Arc<Mutex<String>>,
    readers: &mut Vec<JoinHandle<()>>,
) -> DriveOutcome {
    let driver_port = match free_port() {
        Ok(port) => port,
        Err(err) => return DriveOutcome::NotStarted(format!("chromedriver: {err}")),
    };
    let mut chromedriver = Command::new("chromedriver");
    chromedriver
        .arg(format!("--port={driver_port}"))
        // A log file rather than pipes, so a Chrome process that outlives
        // chromedriver can't hold its output open.
        .arg(format!("--log-path={}", driver_log.display()))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let started = Group::spawn("chromedriver", &mut chromedriver)
        .map(|group| groups.push(group))
        .and_then(|group| wait_listening(group, driver_port, drive.driver_timeout));
    if let Err(err) = started {
        return DriveOutcome::NotStarted(err);
    }

    let mut flutter = Command::new("flutter");
    flutter
        .current_dir(&drive.app_dir)
        .arg("drive")
        .arg("--driver=test_driver/integration_test.dart")
        .arg(format!("--target={}", drive.target))
        .args(["-d", "web-server", "--web-hostname=localhost"])
        .arg(format!("--web-port={}", stack.web_port()))
        .arg(format!("--driver-port={driver_port}"))
        .args(["--browser-name=chrome", "--web-browser-flag=--no-sandbox"])
        .arg(format!(
            "--dart-define=REGISTRY_URL={}",
            stack.registry_url()
        ))
        .arg(format!(
            "--dart-define=E2E_WEB_ORIGIN={}",
            stack.web_origin()
        ))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let group = match Group::spawn("flutter drive", &mut flutter) {
        Ok(group) => groups.push(group),
        Err(err) => return DriveOutcome::NotStarted(err),
    };
    readers.extend(
        group
            .take_output()
            .into_iter()
            .map(|pipe| collect(pipe, output)),
    );

    let deadline = Instant::now() + drive.time_limit;
    loop {
        if let Some(status) = group.exited() {
            return if status.success() {
                DriveOutcome::Passed
            } else {
                DriveOutcome::Failed(status)
            };
        }
        if Instant::now() >= deadline {
            return DriveOutcome::TimedOut(drive.time_limit);
        }
        sleep(TICK * 4);
    }
}

/// Waits for chromedriver to accept connections on `port`.
fn wait_listening(group: &mut Group, port: u16, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = group.exited() {
            return Err(format!(
                "chromedriver: exited before it was ready ({status})"
            ));
        }
        if std::net::TcpStream::connect(local_addr(port)).is_ok() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "chromedriver: did not listen on port {port} within {:.1}s",
                timeout.as_secs_f32()
            ));
        }
        sleep(TICK);
    }
}

/// Appends each line from `pipe` to `output`, on its own thread.
fn collect(pipe: Box<dyn Read + Send>, output: &Arc<Mutex<String>>) -> JoinHandle<()> {
    let output = Arc::clone(output);
    thread::spawn(move || {
        for line in BufReader::new(pipe).lines() {
            let Ok(line) = line else { break };
            if let Ok(mut out) = output.lock() {
                out.push_str(&line);
                out.push('\n');
            }
        }
    })
}
