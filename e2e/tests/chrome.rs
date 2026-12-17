//! The Flutter app in Chrome against the real Fly mock, registry and family
//! app: the form, the waiting state and the direct handoff to the family app,
//! and the same path refused by CORS at each cross-origin step.
//! Ignored by default, because they need the built services, Flutter, Chrome
//! and chromedriver; the `e2e` CI job runs them with `--include-ignored`.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use e2e::{Drive, DriveOutcome, DriveResult, Options, Stack, drive, live_processes_in_group};

/// An origin the app is never served from.
const OTHER_ORIGIN: &str = "http://localhost:9";

/// The negative runs fail fast; this only bounds a run that hangs.
const REFUSED_LIMIT: Duration = Duration::from_secs(300);

/// `flutter drive` runs share the app's build directory, so one at a time.
fn one_drive_at_a_time() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Starts the stack with `options`, runs the browser test, stops
/// everything, and checks that no process from the run is left.
fn run(options: &Options, drive_options: &Drive) -> DriveResult {
    let _lock = one_drive_at_a_time();
    let stack = Stack::start(options).unwrap_or_else(|err| panic!("{err}"));

    // Every call the browser makes crosses origins.
    let origin = stack.web_origin().to_owned();
    assert_eq!(origin, format!("http://localhost:{}", stack.web_port()));
    assert_ne!(stack.registry_url(), origin);
    assert_ne!(stack.machine_port(), stack.web_port());

    let result = drive(&stack, drive_options);
    let mut groups = stack.process_groups();
    groups.extend(&result.process_groups);
    drop(stack);

    for group in groups {
        let left = live_processes_in_group(group);
        assert!(left.is_empty(), "group {group} still has {left:?} running");
    }
    result
}

/// Asserts the browser test failed, rather than timing out or not starting,
/// and that it failed with `reason`.
fn assert_refused(result: &DriveResult, reason: &str) {
    assert!(
        matches!(result.outcome, DriveOutcome::Failed(_)),
        "expected flutter drive to fail\n{result}"
    );
    // Flutter wraps long failure messages, so compare with every run of
    // whitespace as one space.
    assert!(
        one_line(&result.output).contains(&one_line(reason)),
        "expected the failure {reason:?}\n{result}"
    );
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
#[ignore = "needs the built services, Flutter, Chrome and chromedriver; see e2e/README.md"]
fn a_person_goes_from_the_form_to_their_family_app_in_chrome() {
    let result = run(&Options::default(), &Drive::default());

    // The browser test also checks that the page is on the web origin.
    assert!(result.passed(), "{result}");
}

#[test]
#[ignore = "needs the built services, Flutter, Chrome and chromedriver; see e2e/README.md"]
fn chrome_is_refused_by_a_registry_that_allows_another_origin() {
    let options = Options {
        registry_allowed_origins: Some(OTHER_ORIGIN.to_owned()),
        ..Options::default()
    };
    let result = run(
        &options,
        &Drive {
            time_limit: REFUSED_LIMIT,
            ..Drive::default()
        },
    );

    // createAccount is refused, so the form shows its registry error and
    // the waiting state never appears.
    assert_refused(
        &result,
        "waiting for the waiting state, the app showed: Could not reach the registry.",
    );
}

#[test]
#[ignore = "needs the built services, Flutter, Chrome and chromedriver; see e2e/README.md"]
fn chrome_is_refused_by_family_apps_that_allow_another_origin() {
    let options = Options {
        family_app_allowed_origins: Some(OTHER_ORIGIN.to_owned()),
        ..Options::default()
    };
    let result = run(
        &options,
        &Drive {
            time_limit: REFUSED_LIMIT,
            ..Drive::default()
        },
    );

    // The registry steps pass and the account becomes ready, then the note
    // calls to the family app are refused.
    assert_refused(
        &result,
        "waiting for the note read back from the family app, the app showed: \
         Could not reach your family's app.",
    );
}
