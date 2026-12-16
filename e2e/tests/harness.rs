//! The harness's failure paths, with system programs standing in for the
//! services, so these need no built services, Flutter or Chrome and run in
//! every `cargo test`. They write no executables, so they can run in parallel.
//! Linux only, like the harness.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use e2e::{Binaries, Options, Program, Stack};

const SH: &str = "/bin/sh";
const SLEEP: &str = "/bin/sleep";
const TRUE: &str = "/bin/true";

/// Options where every service is `program`, with short time limits.
fn options(fly_mock: Program) -> Options {
    Options {
        binaries: Binaries {
            fly_mock,
            registry: Program::new(TRUE),
            family_app: Program::new(TRUE),
        },
        health_timeout: Duration::from_secs(1),
        stop_grace: Duration::from_millis(500),
        ..Options::default()
    }
}

/// A `sleep` argument unique to this test, so its processes can be found.
fn unique_seconds() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "300.{}{:04}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// The pids of running processes whose command line holds `marker`.
fn running_with(marker: &str) -> Vec<u32> {
    fs::read_dir("/proc")
        .expect("reading /proc")
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            fs::read(format!("/proc/{pid}/cmdline"))
                .is_ok_and(|cmdline| String::from_utf8_lossy(&cmdline).contains(marker))
        })
        .collect()
}

fn start_err(options: &Options) -> (String, Duration) {
    let started = Instant::now();
    let Err(err) = Stack::start(options) else {
        panic!("the stack started");
    };
    (err, started.elapsed())
}

/// A file under the target temp dir that does not exist yet.
fn temp_file(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let path = dir.join(format!("e2e-harness-{name}-{}", unique_seconds()));
    let _ = fs::remove_file(&path);
    path
}

#[test]
fn a_service_that_never_becomes_healthy_fails_naming_it_and_is_stopped() {
    let seconds = unique_seconds();
    let (err, took) = start_err(&options(Program::new(SLEEP).arg(&seconds)));

    assert!(
        err.starts_with("fly-mock: did not answer GET http://127.0.0.1:"),
        "{err}"
    );
    assert!(err.ends_with("/healthz with 200 within 1.0s"), "{err}");
    assert!(took < Duration::from_secs(10), "took {took:?}");
    assert_eq!(running_with(&seconds), Vec::<u32>::new());
}

#[test]
fn a_service_that_exits_early_fails_naming_it() {
    let (err, took) = start_err(&options(Program::new(TRUE)));

    assert!(
        err.starts_with("fly-mock: exited before it was healthy"),
        "{err}"
    );
    assert!(took < Duration::from_secs(10), "took {took:?}");
}

#[test]
fn a_missing_binary_fails_naming_the_service_before_anything_starts() {
    let missing = Path::new(env!("CARGO_TARGET_TMPDIR")).join("no-such-service");
    for name in ["fly-mock", "registry", "family-app"] {
        let seconds = unique_seconds();
        let mut binaries = Binaries {
            fly_mock: Program::new(SLEEP).arg(&seconds),
            registry: Program::new(SLEEP).arg(&seconds),
            family_app: Program::new(SLEEP).arg(&seconds),
        };
        let slot = match name {
            "fly-mock" => &mut binaries.fly_mock,
            "registry" => &mut binaries.registry,
            _ => &mut binaries.family_app,
        };
        *slot = Program::new(&missing);
        let options = Options {
            binaries,
            ..options(Program::new(TRUE))
        };

        let (err, took) = start_err(&options);

        assert_eq!(
            err,
            format!(
                "{name}: no binary at {}; build it first, see e2e/README.md",
                missing.display()
            )
        );
        assert!(took < Duration::from_secs(1), "took {took:?}");
        assert_eq!(running_with(&seconds), Vec::<u32>::new(), "{name}");
    }
}

#[test]
fn a_service_that_cannot_be_executed_fails_naming_it() {
    // A file that is not executable cannot be started.
    let not_executable = temp_file("not-executable");
    fs::write(&not_executable, "").expect("writing the file");

    let (err, _) = start_err(&options(Program::new(&not_executable)));

    assert!(err.starts_with("fly-mock: could not start "), "{err}");
    let _ = fs::remove_file(&not_executable);
}

#[test]
fn stopping_sends_sigterm_to_the_service_and_its_children() {
    let seconds = unique_seconds();
    let marker = temp_file("sigterm");
    // The shell records SIGTERM; its child sleep is in the same group.
    let script = format!(
        "trap 'touch {}; exit 0' TERM; {SLEEP} {seconds} & wait",
        marker.display()
    );
    let program = Program::new(SH).arg("-c").arg(OsString::from(script));

    let (err, _) = start_err(&options(program));

    assert!(err.starts_with("fly-mock: did not answer"), "{err}");
    assert!(marker.exists(), "the service did not get SIGTERM");
    assert_eq!(running_with(&seconds), Vec::<u32>::new());
    let _ = fs::remove_file(&marker);
}

#[test]
fn a_service_that_ignores_sigterm_is_killed_after_the_grace_period() {
    let seconds = unique_seconds();
    // Ignored signals stay ignored in the child sleep too.
    let script = format!("trap '' TERM; {SLEEP} {seconds}; {SLEEP} {seconds}");
    let program = Program::new(SH).arg("-c").arg(OsString::from(script));

    let (err, took) = start_err(&options(program));

    assert!(err.starts_with("fly-mock: did not answer"), "{err}");
    assert!(took < Duration::from_secs(10), "took {took:?}");
    assert_eq!(running_with(&seconds), Vec::<u32>::new());
}
