//! The stack's base URLs: each service answers `/healthz` at its own URL, and
//! a call through the Fly API URL reaches the Fly mock through the recorder.
//!
//! The live test is ignored by default, because it needs the built services;
//! the `e2e` and `coverage` CI jobs run it with `--include-ignored`.

use std::time::Duration;

use e2e::{Options, Stack, live_processes_in_group};
use reqwest::{Client, StatusCode};

async fn healthz(client: &Client, base_url: &str) -> Result<(), String> {
    let url = format!("{base_url}/healthz");
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|err| format!("GET {url}: {err}"))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if status == StatusCode::OK && body == "ok" {
        Ok(())
    } else {
        Err(format!("GET {url}: got HTTP {status}: {body}"))
    }
}

async fn check_urls(stack: &Stack) -> Result<(), String> {
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|err| format!("building the HTTP client: {err}"))?;
    let urls = [
        stack.fly_mock_url(),
        stack.registry_url(),
        stack.family_app_url(),
        stack.fly_api_url(),
    ];
    for (i, url) in urls.iter().enumerate() {
        if urls[..i].contains(url) {
            return Err(format!("{url} is given for two services"));
        }
        healthz(&client, url).await?;
    }
    // The call through the Fly API URL is the recorder's only call. The
    // recorder records it just after the last byte, so give it a moment.
    let mut calls = stack.fly_api_calls();
    for _ in 0..100 {
        if !calls.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        calls = stack.fly_api_calls();
    }
    let seen: Vec<(&str, &str, u16)> = calls
        .iter()
        .map(|call| (call.method.as_str(), call.path.as_str(), call.status))
        .collect();
    if seen != [("GET", "/healthz", 200)] {
        return Err(format!("the recorder saw {seen:?}"));
    }
    Ok(())
}

#[tokio::test]
#[ignore = "needs the built services; see e2e/README.md"]
async fn each_service_answers_at_its_own_url() {
    let stack = Stack::start(&Options::default()).unwrap_or_else(|err| panic!("{err}"));
    let result = check_urls(&stack).await;
    let groups = stack.process_groups();
    drop(stack);

    if let Err(err) = result {
        panic!("{err}");
    }
    for group in groups {
        let left = live_processes_in_group(group);
        assert!(left.is_empty(), "group {group} still has {left:?} running");
    }
}
