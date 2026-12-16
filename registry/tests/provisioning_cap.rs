//! The cap on concurrent provisioning: `createAccount` over the cap is
//! rejected at once with `PROVISIONING_BUSY` and stores nothing.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use axum::Router;
use registry::{
    accounts::AccountStore,
    provisioning::{MAX_CONCURRENT, Provisioner},
};
use serde_json::{Value, json};

mod common;

use common::Reply;

const CREATE: &str = "mutation($email: String!, $familyName: String!) { \
    createAccount(email: $email, familyName: $familyName) { id status } }";
const STATUS: &str = "query($id: ID!) { accountStatus(id: $id) { id status } }";
const FAMILY: &str = "Silva";
const PORT: u16 = 18094;
const VOLUME: &str =
    r#"{"id":"vol_abc","name":"family_data","region":"jnb","size_gb":1,"state":"created"}"#;
const MACHINE: &str = r#"{"id":"m_1","name":"n","state":"started","region":"jnb",
    "private_ip":"10.0.0.7","config":{"image":"i"}}"#;
/// Longer than any test here, so held accounts stay `PROVISIONING`.
const HOLD_LIMIT: Duration = Duration::from_secs(60);
/// How long a freed slot or a settled account may take to show.
const WAIT: Duration = Duration::from_secs(10);

fn email(n: usize) -> String {
    format!("user{n}@example.com")
}

struct Setup {
    store: AccountStore,
    provisioner: Provisioner,
}

impl Setup {
    /// A provisioner whose Fly API answers each request with `reply(path)`.
    async fn new(
        name: &str,
        time_limit: Duration,
        reply: impl Fn(&str) -> Reply + Send + Sync + 'static,
    ) -> Self {
        let (url, _) = common::stub(reply).await;
        Self {
            store: common::fresh_store(&format!("provisioning-cap-{name}")).await,
            provisioner: common::provisioner_at(&url, PORT, time_limit),
        }
    }

    /// Every Fly call is held open until the time limit.
    async fn held(name: &str, time_limit: Duration) -> Self {
        Self::new(name, time_limit, |_| Reply::Never).await
    }

    fn app(&self) -> Router {
        registry::app(self.store.clone(), Some(self.provisioner.clone()))
    }

    async fn create_raw(&self, email: &str, family: &str) -> Value {
        let variables = json!({ "email": email, "familyName": family });
        common::graphql(self.app(), CREATE, variables).await
    }

    /// Creates an account that must be accepted; returns its id.
    async fn create(&self, email: &str) -> String {
        let json = self.create_raw(email, FAMILY).await;
        assert!(json.get("errors").is_none(), "unexpected errors: {json}");
        assert_eq!(json["data"]["createAccount"]["status"], "PROVISIONING");
        json["data"]["createAccount"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Fills every slot with a held account; returns their ids.
    async fn fill(&self) -> Vec<String> {
        let mut ids = Vec::new();
        for n in 1..=MAX_CONCURRENT {
            ids.push(self.create(&email(n)).await);
        }
        ids
    }

    /// Polls `accountStatus` until it is no longer `PROVISIONING`.
    async fn settled(&self, id: &str) -> Value {
        let deadline = Instant::now() + WAIT;
        loop {
            let json = common::graphql(self.app(), STATUS, json!({ "id": id })).await;
            let status = json["data"]["accountStatus"].clone();
            if status["status"] != "PROVISIONING" {
                return status;
            }
            assert!(Instant::now() < deadline, "still provisioning: {status}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Creates an account, retrying while busy: the task frees its slot just
    /// after it records the outcome, so a settled status can come first.
    async fn create_once_free(&self, email: &str) -> String {
        let deadline = Instant::now() + WAIT;
        loop {
            let json = self.create_raw(email, FAMILY).await;
            if json.get("errors").is_none() {
                assert_eq!(json["data"]["createAccount"]["status"], "PROVISIONING");
                return json["data"]["createAccount"]["id"]
                    .as_str()
                    .unwrap()
                    .to_owned();
            }
            assert_eq!(json["errors"][0]["extensions"]["code"], "PROVISIONING_BUSY");
            assert!(Instant::now() < deadline, "no slot was freed: {json}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn row_count(&self) -> i64 {
        let mut id = 1;
        while self.store.get(id).await.unwrap().is_some() {
            id += 1;
        }
        id - 1
    }
}

fn assert_error(json: &Value, code: &str) {
    assert!(json["data"].is_null(), "{json}");
    let errors = json["errors"].as_array().expect("errors");
    assert_eq!(errors.len(), 1, "{json}");
    assert_eq!(errors[0]["extensions"]["code"], code, "{json}");
}

#[test]
fn the_cap_is_three() {
    assert_eq!(MAX_CONCURRENT, 3);
}

#[tokio::test]
async fn a_call_over_the_cap_is_busy_and_stores_nothing() {
    let setup = Setup::held("busy", HOLD_LIMIT).await;
    setup.fill().await;

    let over = email(MAX_CONCURRENT + 1);
    let started = Instant::now();
    let json = setup.create_raw(&over, FAMILY).await;

    assert!(
        started.elapsed() < Duration::from_secs(2),
        "not rejected at once"
    );
    assert_error(&json, "PROVISIONING_BUSY");
    let message = json["errors"][0]["message"].as_str().unwrap();
    assert!(message.contains("Try again later"), "{message}");
    assert!(!message.contains(&over) && !message.contains(FAMILY));
    assert_eq!(setup.row_count().await, 3);
}

#[tokio::test]
async fn invalid_input_is_reported_before_busy() {
    let setup = Setup::held("invalid", HOLD_LIMIT).await;
    setup.fill().await;

    let json = setup.create_raw("not-an-email", FAMILY).await;
    assert_error(&json, "INVALID_EMAIL");
    let json = setup.create_raw(&email(9), "   ").await;
    assert_error(&json, "INVALID_FAMILY_NAME");
    assert_eq!(setup.row_count().await, 3);
}

#[tokio::test]
async fn email_taken_does_not_keep_a_slot() {
    let setup = Setup::held("taken", HOLD_LIMIT).await;
    setup
        .store
        .create("taken@example.com", FAMILY)
        .await
        .unwrap();

    for email in [
        "taken@example.com",
        "TAKEN@example.com",
        "Taken@Example.com",
    ] {
        let json = setup.create_raw(email, FAMILY).await;
        assert_error(&json, "EMAIL_TAKEN");
    }

    setup.fill().await;
    assert_eq!(setup.row_count().await, 4);
}

#[tokio::test]
async fn a_slot_is_freed_when_provisioning_times_out() {
    let setup = Setup::held("timeout", Duration::from_millis(500)).await;
    let ids = setup.fill().await;
    assert_error(
        &setup.create_raw(&email(4), FAMILY).await,
        "PROVISIONING_BUSY",
    );

    assert_eq!(setup.settled(&ids[0]).await["status"], "FAILED");
    setup.create_once_free(&email(5)).await;
}

/// Holds the first account at create-volume until the gate opens, then
/// answers it with `status` and `body`. Every other account is held open.
async fn gated(name: &str, status: u16, body: &str) -> (Setup, Arc<AtomicBool>) {
    let gate = Arc::new(AtomicBool::new(false));
    let open = gate.clone();
    let body = body.to_owned();
    let setup = Setup::new(name, HOLD_LIMIT, move |path| {
        if path == "/v1/apps/family-1/volumes" {
            Reply::Gated(open.clone(), status, body.clone())
        } else if path == "/v1/apps" || path == "/v1/apps/family-1/machines" {
            Reply::With(
                200,
                if path.ends_with("machines") {
                    MACHINE
                } else {
                    "{}"
                }
                .to_owned(),
            )
        } else {
            Reply::Never
        }
    })
    .await;
    (setup, gate)
}

async fn assert_freed_after(name: &str, status: u16, body: &str, outcome: &str) {
    let (setup, gate) = gated(name, status, body).await;
    let ids = setup.fill().await;
    assert_eq!(ids[0], "1");
    assert_error(
        &setup.create_raw(&email(4), FAMILY).await,
        "PROVISIONING_BUSY",
    );

    gate.store(true, Ordering::SeqCst);

    assert_eq!(setup.settled(&ids[0]).await["status"], outcome);
    setup.create_once_free(&email(5)).await;
    assert_error(
        &setup.create_raw(&email(6), FAMILY).await,
        "PROVISIONING_BUSY",
    );
}

#[tokio::test]
async fn a_slot_is_freed_when_an_account_becomes_ready() {
    assert_freed_after("ready", 200, VOLUME, "READY").await;
}

#[tokio::test]
async fn a_slot_is_freed_when_provisioning_fails() {
    assert_freed_after("failed", 500, r#"{"error":"boom"}"#, "FAILED").await;
}
