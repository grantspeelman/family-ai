//! The API when the account store fails: callers get `INTERNAL`, with no detail.

use diesel::{Connection, SqliteConnection, connection::SimpleConnection};
use registry::accounts::AccountStore;
use serde_json::{Value, json};

mod common;

/// The app on a store whose `accounts` table is gone, so every query fails.
async fn app_with_a_broken_store(name: &str) -> axum::Router {
    let db = common::fresh_db(name);
    let store = AccountStore::open(&db).await.unwrap();
    SqliteConnection::establish(db.to_str().unwrap())
        .unwrap()
        .batch_execute("DROP TABLE accounts")
        .unwrap();
    registry::app(store, common::provisioner())
}

fn assert_internal(response: &Value) {
    let errors = response["errors"].as_array().expect("errors");
    assert_eq!(errors.len(), 1, "{response}");
    assert_eq!(errors[0]["extensions"]["code"], "INTERNAL", "{response}");
    assert_eq!(
        errors[0]["message"], "Something went wrong. Try again later.",
        "{response}"
    );
}

#[tokio::test]
async fn account_status_is_internal_when_the_store_fails() {
    let app = app_with_a_broken_store("store-failure-status").await;

    let response = common::graphql(
        app,
        "query($id: ID!) { accountStatus(id: $id) { status } }",
        json!({ "id": "1" }),
    )
    .await;

    assert_internal(&response);
}

#[tokio::test]
async fn create_account_is_internal_when_the_store_fails() {
    let app = app_with_a_broken_store("store-failure-create").await;

    let response = common::graphql(
        app,
        "mutation($e: String!, $f: String!) { createAccount(email: $e, familyName: $f) { id } }",
        json!({ "e": "ana@example.com", "f": "Silva" }),
    )
    .await;

    assert_internal(&response);
}
