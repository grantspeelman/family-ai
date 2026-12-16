//! The Flutter app in Chrome against the real Fly mock, registry and family
//! app: the form, the waiting state and the direct handoff to the family app.
//! Ignored by default, because it needs the built services, Flutter, Chrome
//! and chromedriver; the `e2e` CI job runs it with `--include-ignored`.

use e2e::{Drive, Options, Stack, drive, live_processes_in_group};

#[test]
#[ignore = "needs the built services, Flutter, Chrome and chromedriver; see e2e/README.md"]
fn a_person_goes_from_the_form_to_their_family_app_in_chrome() {
    let stack = Stack::start(&Options::default()).unwrap_or_else(|err| panic!("{err}"));

    // Every call the browser makes crosses origins.
    let origin = stack.web_origin().to_owned();
    assert_eq!(origin, format!("http://localhost:{}", stack.web_port()));
    assert_ne!(stack.registry_url(), origin);
    assert_ne!(stack.machine_port(), stack.web_port());

    let result = drive(&stack, &Drive::default());
    let mut groups = stack.process_groups();
    groups.extend(&result.process_groups);
    drop(stack);

    // The browser test also checks that the page is on `origin`.
    assert!(result.passed(), "{result}");
    for group in groups {
        let left = live_processes_in_group(group);
        assert!(left.is_empty(), "group {group} still has {left:?} running");
    }
}
