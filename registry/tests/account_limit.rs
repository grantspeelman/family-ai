//! The limit on stored accounts: once [`MAX_ACCOUNTS`] exist, `createAccount`
//! is refused with `ACCOUNT_LIMIT_REACHED`, stores nothing and starts no
//! provisioning.

use std::{path::Path, time::Duration};

use axum::Router;
use diesel::{
    Connection, QueryableByName, RunQueryDsl, SqliteConnection, sql_query,
    sql_types::{BigInt, Text},
};
use registry::{
    accounts::{AccountStore, MAX_ACCOUNTS, StoreError},
    provisioning::{MAX_CONCURRENT, Provisioner},
};
use serde_json::{Value, json};

mod common;

use common::{Log, Reply};

const CREATE: &str = "mutation($email: String!, $familyName: String!) { \
    createAccount(email: $email, familyName: $familyName) { id status } }";
const FAMILY: &str = "Silva";
const NEW_EMAIL: &str = "new@example.com";
/// Longer than any test here, so held accounts stay `PROVISIONING`.
const HOLD_LIMIT: Duration = Duration::from_secs(60);

fn email(n: i64) -> String {
    format!("user{n}@example.com")
}

fn assert_error(json: &Value, code: &str) {
    assert!(json["data"].is_null(), "{json}");
    let errors = json["errors"].as_array().expect("errors");
    assert_eq!(errors.len(), 1, "{json}");
    assert_eq!(errors[0]["extensions"]["code"], code, "{json}");
}

/// Counts the rows in the database file, all of them or those with `email`.
fn count(path: &Path, email: Option<&str>) -> i64 {
    #[derive(QueryableByName)]
    struct Count {
        #[diesel(sql_type = BigInt)]
        count: i64,
    }
    let mut conn = SqliteConnection::establish(path.to_str().unwrap()).unwrap();
    let query = match email {
        None => sql_query("SELECT COUNT(*) AS count FROM accounts").into_boxed(),
        Some(email) => sql_query("SELECT COUNT(*) AS count FROM accounts WHERE email = ?")
            .into_boxed()
            .bind::<Text, _>(email.to_owned()),
    };
    query.get_result::<Count>(&mut conn).unwrap().count
}

struct Setup {
    path: std::path::PathBuf,
    store: AccountStore,
    provisioner: Provisioner,
    log: Log,
}

impl Setup {
    /// A store with `stored` accounts already in it, and a provisioner whose
    /// Fly API holds every request open.
    async fn new(name: &str, stored: i64) -> Self {
        let path = common::fresh_db(&format!("account-limit-{name}"));
        let store = AccountStore::open(&path).await.unwrap();
        for n in 1..=stored {
            store.create(&email(n), FAMILY).await.unwrap();
        }
        let (url, log) = common::stub(|_| Reply::Never).await;
        Self {
            path,
            store,
            provisioner: common::provisioner_at(&url, 18095, HOLD_LIMIT),
            log,
        }
    }

    fn app(&self) -> Router {
        registry::app(self.store.clone(), Some(self.provisioner.clone()))
    }

    async fn create(&self, email: &str, family: &str) -> Value {
        let variables = json!({ "email": email, "familyName": family });
        common::graphql(self.app(), CREATE, variables).await
    }

    fn rows(&self) -> i64 {
        count(&self.path, None)
    }

    fn rows_for(&self, email: &str) -> i64 {
        count(&self.path, Some(email))
    }
}

#[test]
fn the_limit_is_five() {
    assert_eq!(MAX_ACCOUNTS, 5);
}

#[tokio::test]
async fn the_store_refuses_an_account_over_the_limit_and_stores_nothing() {
    let setup = Setup::new("store-full", MAX_ACCOUNTS).await;

    let error = setup.store.create(NEW_EMAIL, FAMILY).await.unwrap_err();

    assert!(
        matches!(error, StoreError::AccountLimitReached),
        "{error:?}"
    );
    for text in [error.to_string(), format!("{error:?}")] {
        assert!(
            !text.contains(NEW_EMAIL) && !text.contains(FAMILY),
            "{text}"
        );
    }
    assert_eq!(setup.rows(), MAX_ACCOUNTS);
    assert_eq!(setup.rows_for(NEW_EMAIL), 0);
}

#[tokio::test]
async fn when_full_a_duplicate_email_reports_the_limit() {
    let setup = Setup::new("store-full-duplicate", MAX_ACCOUNTS).await;

    let error = setup.store.create(&email(1), FAMILY).await.unwrap_err();

    assert!(
        matches!(error, StoreError::AccountLimitReached),
        "{error:?}"
    );
}

#[tokio::test]
async fn concurrent_store_creates_never_pass_the_limit() {
    let setup = Setup::new("store-concurrent", MAX_ACCOUNTS - 1).await;

    let tasks: Vec<_> = (100..110)
        .map(|n| {
            let store = setup.store.clone();
            tokio::spawn(async move { store.create(&email(n), FAMILY).await })
        })
        .collect();

    let mut created = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(_) => created += 1,
            Err(StoreError::AccountLimitReached) => {}
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }
    assert_eq!(created, 1);
    assert_eq!(setup.rows(), MAX_ACCOUNTS);
}

#[tokio::test]
async fn a_sixth_account_is_refused_and_nothing_is_stored_or_provisioned() {
    let setup = Setup::new("full", MAX_ACCOUNTS).await;

    let json = setup.create(NEW_EMAIL, FAMILY).await;

    assert_error(&json, "ACCOUNT_LIMIT_REACHED");
    let message = json["errors"][0]["message"].as_str().unwrap();
    assert!(message.contains("not being accepted"), "{message}");
    assert!(!message.contains(NEW_EMAIL) && !message.contains(FAMILY));
    assert_eq!(setup.rows_for(NEW_EMAIL), 0);
    assert_eq!(setup.rows(), MAX_ACCOUNTS);
    // Give a wrongly spawned task time to reach the Fly API.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(setup.log.lock().unwrap().is_empty(), "provisioning started");
}

#[tokio::test]
async fn failed_accounts_count_towards_the_limit() {
    let setup = Setup::new("failed", MAX_ACCOUNTS).await;
    for id in 1..=3 {
        assert!(setup.store.mark_failed(id).await.unwrap());
    }
    assert!(
        setup
            .store
            .mark_ready(4, "http://10.0.0.7:8080")
            .await
            .unwrap()
    );

    let json = setup.create(NEW_EMAIL, FAMILY).await;

    assert_error(&json, "ACCOUNT_LIMIT_REACHED");
    assert_eq!(setup.rows_for(NEW_EMAIL), 0);
}

#[tokio::test]
async fn concurrent_calls_at_four_create_exactly_one_more() {
    let setup = Setup::new("concurrent", MAX_ACCOUNTS - 1).await;

    // No more calls than slots, so none is refused as busy.
    let calls: Vec<_> = (0..MAX_CONCURRENT as i64)
        .map(|n| {
            let app = setup.app();
            let variables = json!({ "email": email(100 + n), "familyName": FAMILY });
            tokio::spawn(async move { common::graphql(app, CREATE, variables).await })
        })
        .collect();

    let mut created = 0;
    for call in calls {
        let json = call.await.unwrap();
        if json.get("errors").is_none() {
            assert_eq!(json["data"]["createAccount"]["status"], "PROVISIONING");
            created += 1;
        } else {
            assert_error(&json, "ACCOUNT_LIMIT_REACHED");
        }
    }
    assert_eq!(created, 1);
    assert_eq!(setup.rows(), MAX_ACCOUNTS);
}

#[tokio::test]
async fn invalid_input_is_reported_before_the_limit() {
    let setup = Setup::new("invalid", MAX_ACCOUNTS).await;

    assert_error(&setup.create("not-an-email", FAMILY).await, "INVALID_EMAIL");
    assert_error(&setup.create(NEW_EMAIL, "   ").await, "INVALID_FAMILY_NAME");
    assert_eq!(setup.rows(), MAX_ACCOUNTS);
}

#[tokio::test]
async fn unavailable_is_reported_before_the_limit() {
    let setup = Setup::new("unavailable", MAX_ACCOUNTS).await;
    let app = registry::app(setup.store.clone(), None);
    let variables = json!({ "email": NEW_EMAIL, "familyName": FAMILY });

    let json = common::graphql(app, CREATE, variables).await;

    assert_error(&json, "PROVISIONING_UNAVAILABLE");
}

#[tokio::test]
async fn busy_is_reported_before_the_limit() {
    let setup = Setup::new("busy", MAX_ACCOUNTS).await;
    let _held: Vec<_> = (0..MAX_CONCURRENT)
        .map(|_| setup.provisioner.try_reserve().expect("a free slot"))
        .collect();

    assert_error(&setup.create(NEW_EMAIL, FAMILY).await, "PROVISIONING_BUSY");
}

#[tokio::test]
async fn a_call_refused_by_the_limit_frees_its_slot_at_once() {
    let setup = Setup::new("slot", MAX_ACCOUNTS).await;

    // More refusals than slots: a kept slot would turn a later one busy.
    for n in 0..=MAX_CONCURRENT as i64 {
        let json = setup.create(&email(100 + n), FAMILY).await;
        assert_error(&json, "ACCOUNT_LIMIT_REACHED");
    }

    let slots: Vec<_> = (0..MAX_CONCURRENT)
        .map(|_| setup.provisioner.try_reserve())
        .collect();
    assert!(slots.iter().all(Option::is_some), "a slot was kept");
}
