//! The Flutter app in Chrome: chromedriver, then `flutter drive` serving the
//! app on the stack's web port with the registry's URL built in.

use std::fmt;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle, sleep};
use std::time::{Duration, Instant};

use crate::process::{Group, Groups, TICK};
use crate::{Program, Stack, command, context, free_port, local_addr};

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
    /// chromedriver, found on `PATH` by default. The drive adds its port and
    /// log path arguments.
    pub chromedriver: Program,
    /// Flutter, found on `PATH` by default. The drive adds the `drive`
    /// command and its arguments.
    pub flutter: Program,
}

impl Default for Drive {
    fn default() -> Self {
        Self {
            app_dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("../app"),
            target: "integration_test/account_round_trip_test.dart".to_owned(),
            time_limit: Duration::from_secs(600),
            driver_timeout: Duration::from_secs(20),
            chromedriver: Program::new("chromedriver"),
            flutter: Program::new("flutter"),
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
        let outcome = match &self.outcome {
            DriveOutcome::Passed => "flutter drive passed".to_owned(),
            DriveOutcome::Failed(status) => format!("flutter drive failed ({status})"),
            DriveOutcome::TimedOut(limit) => format!(
                "flutter drive did not finish within {}s and was stopped",
                limit.as_secs()
            ),
            DriveOutcome::NotStarted(why) => why.clone(),
        };
        write!(
            f,
            "{outcome}\n--- flutter drive output ---\n{}\n--- end of chromedriver log ---\n{}",
            self.output, self.driver_log
        )
    }
}

/// Starts chromedriver on a free port, then runs `flutter drive` with the
/// app served on `stack`'s web port, in Chrome, against `stack`'s registry.
/// Both are stopped before this returns, with SIGTERM then SIGKILL, along
/// with Chrome and anything else they started.
#[must_use]
pub fn drive(stack: &Stack, drive: &Drive) -> DriveResult {
    let target = Target {
        run_dir: stack.run_dir(),
        web_port: stack.web_port(),
        registry_url: stack.registry_url(),
        web_origin: stack.web_origin(),
        stop_grace: stack.stop_grace(),
    };
    drive_to(&target, drive)
}

/// What a drive needs from the stack.
struct Target<'a> {
    /// Where chromedriver's log goes.
    run_dir: &'a Path,
    web_port: u16,
    registry_url: &'a str,
    web_origin: &'a str,
    stop_grace: Duration,
}

fn drive_to(target: &Target, drive: &Drive) -> DriveResult {
    let mut groups = Groups::new(target.stop_grace);
    let output = Arc::new(Mutex::new(String::new()));
    let mut readers = Vec::new();
    let driver_log_path = target
        .run_dir
        .join(format!("chromedriver-{}.log", next_drive()));
    let outcome = start_driver(drive, &driver_log_path, &mut groups)
        .map(|port| run_flutter(target, drive, port, &mut groups, &output, &mut readers))
        .unwrap_or_else(DriveOutcome::NotStarted);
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

/// Starts chromedriver on a free port, as one of `groups`, and waits for it
/// to accept connections. Returns the port.
fn start_driver(drive: &Drive, driver_log: &Path, groups: &mut Groups) -> Result<u16, String> {
    let driver_port = context(free_port(), "chromedriver")?;
    let mut chromedriver = command(&drive.chromedriver);
    chromedriver
        .arg(format!("--port={driver_port}"))
        // A log file rather than pipes, so a Chrome process that outlives
        // chromedriver can't hold its output open.
        .arg(format!("--log-path={}", driver_log.display()))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let group = groups.push(Group::spawn("chromedriver", &mut chromedriver)?);
    wait_listening(group, driver_port, drive.driver_timeout)?;
    Ok(driver_port)
}

/// Runs `flutter drive` against the chromedriver on `driver_port`, as one of
/// `groups`, until it exits or the time limit passes. Its output goes to
/// `output`, through `readers`.
fn run_flutter(
    target: &Target,
    drive: &Drive,
    driver_port: u16,
    groups: &mut Groups,
    output: &Arc<Mutex<String>>,
    readers: &mut Vec<JoinHandle<()>>,
) -> DriveOutcome {
    let mut flutter = command(&drive.flutter);
    flutter
        .current_dir(&drive.app_dir)
        .arg("drive")
        .arg("--driver=test_driver/integration_test.dart")
        .arg(format!("--target={}", drive.target))
        .args(["-d", "web-server", "--web-hostname=localhost"])
        .arg(format!("--web-port={}", target.web_port))
        .arg(format!("--driver-port={driver_port}"))
        .args(["--browser-name=chrome", "--web-browser-flag=--no-sandbox"])
        .arg(format!(
            "--dart-define=REGISTRY_URL={}",
            target.registry_url
        ))
        .arg(format!(
            "--dart-define=E2E_WEB_ORIGIN={}",
            target.web_origin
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
        // A connection to itself, which Linux can make to a free local port,
        // is not chromedriver.
        if std::net::TcpStream::connect(local_addr(port))
            .is_ok_and(|stream| stream.local_addr().ok() != stream.peer_addr().ok())
        {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    use crate::process::live_processes_in_group;

    /// A fresh directory for one test's chromedriver log, removed on drop.
    struct RunDir(PathBuf);

    impl RunDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("e2e-drive-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("creating the run directory");
            Self(dir)
        }
    }

    impl Drop for RunDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn target(run_dir: &Path) -> Target<'_> {
        Target {
            run_dir,
            web_port: 1,
            registry_url: "http://127.0.0.1:1",
            web_origin: "http://localhost:1",
            stop_grace: Duration::from_secs(2),
        }
    }

    /// `sh -c script`; the arguments the drive adds become `$0` onwards.
    fn sh(script: &str) -> Program {
        Program::new("sh").arg("-c").arg(script)
    }

    fn with_driver(chromedriver: Program) -> Drive {
        Drive {
            chromedriver,
            driver_timeout: Duration::from_millis(300),
            ..Drive::default()
        }
    }

    fn assert_all_stopped(groups: &[u32]) {
        for &group in groups {
            let left = live_processes_in_group(group);
            assert!(left.is_empty(), "group {group} still has {left:?}");
        }
    }

    #[test]
    fn a_chromedriver_that_cannot_start_is_not_started_and_has_no_log() {
        let dir = RunDir::new("no-driver");
        let drive = with_driver(Program::new(dir.0.join("no-such-chromedriver")));

        let result = drive_to(&target(&dir.0), &drive);

        assert!(
            matches!(&result.outcome, DriveOutcome::NotStarted(why)
                if why.starts_with("chromedriver: could not start")),
            "{:?}",
            result.outcome
        );
        let text = result.to_string();
        assert!(text.starts_with("chromedriver: could not start"), "{text}");
        assert!(text.contains("(no log at "), "{text}");
        assert!(!result.passed());
    }

    #[test]
    fn a_chromedriver_that_exits_early_is_not_started() {
        let dir = RunDir::new("driver-exits");

        let result = drive_to(&target(&dir.0), &with_driver(Program::new("true")));

        assert!(
            matches!(&result.outcome, DriveOutcome::NotStarted(why)
                if why.starts_with("chromedriver: exited before it was ready")),
            "{:?}",
            result.outcome
        );
    }

    #[test]
    fn a_chromedriver_that_never_listens_is_not_started_and_is_stopped() {
        let dir = RunDir::new("driver-silent");

        let drive = Drive {
            // Fails at once, should the wait wrongly end.
            flutter: Program::new(dir.0.join("no-such-flutter")),
            ..with_driver(sh("sleep 30"))
        };

        let result = drive_to(&target(&dir.0), &drive);

        assert!(
            matches!(&result.outcome, DriveOutcome::NotStarted(why)
                if why.starts_with("chromedriver: did not listen on port")),
            "{:?}",
            result.outcome
        );
        assert_eq!(result.process_groups.len(), 1);
        assert_all_stopped(&result.process_groups);
    }

    #[test]
    fn a_chromedriver_whose_port_takes_connections_is_ready() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("binding");
        let port = listener.local_addr().expect("address").port();
        let mut groups = Groups::new(Duration::from_secs(2));
        let group = Group::spawn("chromedriver", &mut command(&sh("sleep 30"))).expect("spawn");

        let ready = wait_listening(groups.push(group), port, Duration::from_secs(5));

        assert_eq!(ready, Ok(()));
        let ids = groups.ids();
        groups.stop();
        assert_all_stopped(&ids);
    }

    /// Runs `flutter` as the drive's Flutter, with no chromedriver, then stops
    /// it as a drive does. Returns the outcome and the output.
    fn flutter_run(name: &str, flutter: Program, time_limit: Duration) -> (DriveOutcome, String) {
        let dir = RunDir::new(name);
        let drive = Drive {
            flutter,
            time_limit,
            ..Drive::default()
        };
        let mut groups = Groups::new(Duration::from_secs(2));
        let output = Arc::new(Mutex::new(String::new()));
        let mut readers = Vec::new();

        let outcome = run_flutter(
            &target(&dir.0),
            &drive,
            1,
            &mut groups,
            &output,
            &mut readers,
        );

        let ids = groups.ids();
        groups.stop();
        for reader in readers {
            reader.join().expect("a reader");
        }
        assert_all_stopped(&ids);
        let output = output.lock().expect("the output").clone();
        (outcome, output)
    }

    #[test]
    fn flutter_exiting_zero_passes() {
        let (outcome, _) = flutter_run(
            "flutter-passes",
            Program::new("true"),
            Duration::from_secs(20),
        );
        assert!(matches!(outcome, DriveOutcome::Passed), "{outcome:?}");
    }

    #[test]
    fn flutter_exiting_non_zero_fails_and_its_output_is_kept() {
        let (outcome, output) = flutter_run(
            "flutter-fails",
            sh("echo \"to stdout $1 $5\"; echo to stderr >&2; exit 3"),
            Duration::from_secs(20),
        );
        assert!(
            matches!(outcome, DriveOutcome::Failed(status) if status.code() == Some(3)),
            "{outcome:?}"
        );
        assert!(
            output.contains(
                "to stdout --driver=test_driver/integration_test.dart --web-hostname=localhost"
            ),
            "{output}"
        );
        assert!(output.contains("to stderr\n"), "{output}");
    }

    #[test]
    fn flutter_past_the_time_limit_is_timed_out_and_stopped() {
        let (outcome, _) = flutter_run("flutter-slow", sh("sleep 30"), Duration::from_millis(200));
        assert!(
            matches!(outcome, DriveOutcome::TimedOut(limit) if limit == Duration::from_millis(200)),
            "{outcome:?}"
        );
    }

    #[test]
    fn a_flutter_that_cannot_start_is_not_started() {
        let (outcome, _) = flutter_run(
            "flutter-missing",
            Program::new("/no-such-dir/flutter"),
            Duration::from_secs(20),
        );
        assert!(
            matches!(&outcome, DriveOutcome::NotStarted(why)
                if why.starts_with("flutter drive: could not start")),
            "{outcome:?}"
        );
    }

    fn result(outcome: DriveOutcome) -> DriveResult {
        DriveResult {
            outcome,
            output: "the output\n".to_owned(),
            driver_log: "the log\n".to_owned(),
            process_groups: Vec::new(),
        }
    }

    #[test]
    fn each_outcome_is_described_with_the_output_and_the_log() {
        let cases = [
            (DriveOutcome::Passed, "flutter drive passed"),
            (
                DriveOutcome::Failed(ExitStatus::from_raw(3 << 8)),
                "flutter drive failed (exit status: 3)",
            ),
            (
                DriveOutcome::TimedOut(Duration::from_secs(600)),
                "flutter drive did not finish within 600s and was stopped",
            ),
            (
                DriveOutcome::NotStarted("chromedriver: why".to_owned()),
                "chromedriver: why",
            ),
        ];
        for (outcome, first) in cases {
            let passed = matches!(outcome, DriveOutcome::Passed);
            let result = result(outcome);
            assert_eq!(result.passed(), passed);
            assert_eq!(
                result.to_string(),
                format!(
                    "{first}\n--- flutter drive output ---\nthe output\n\
                     \n--- end of chromedriver log ---\nthe log\n"
                )
            );
        }
    }

    #[test]
    fn the_log_tail_is_the_last_hundred_lines() {
        let dir = RunDir::new("log-tail");
        let log = dir.0.join("chromedriver.log");
        let lines: Vec<String> = (1..=150).map(|n| format!("line {n}")).collect();
        std::fs::write(&log, lines.join("\n")).expect("writing the log");

        let tail = log_tail(&log);

        assert!(tail.starts_with("line 51\n"), "{tail}");
        assert!(tail.ends_with("line 150\n"), "{tail}");
        assert_eq!(tail.lines().count(), 100);
    }
}
