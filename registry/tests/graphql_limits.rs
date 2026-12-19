//! The limits on `POST /graphql`: body size, query depth and query
//! complexity. Requests over a limit are refused before any resolver runs,
//! and so never count against the `createAccount` rate limit.

use std::{path::PathBuf, time::Duration};

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use diesel::{Connection, QueryableByName, RunQueryDsl, SqliteConnection, sql_query, sql_types};
use http_body_util::BodyExt;
use registry::{
    MAX_BODY_BYTES, MAX_QUERY_COMPLEXITY, MAX_QUERY_DEPTH, accounts::AccountStore,
    cors::AllowedOrigins, rate_limit::RateLimiter,
};
use serde_json::{Value, json};
use tower::ServiceExt;

mod common;

/// The query graphql-js's `getIntrospectionQuery()` builds with every option
/// on, as schema tooling such as GraphiQL and codegen sends it. Its `TypeRef`
/// fragment has the deepest `ofType` chain graphql-js has used. It is the
/// largest standard introspection query, so the default one also passes.
const INTROSPECTION: &str = r"
query IntrospectionQuery {
  __schema {
    description
    queryType { name }
    mutationType { name }
    subscriptionType { name }
    types { ...FullType }
    directives {
      name
      description
      isRepeatable
      locations
      args(includeDeprecated: true) { ...InputValue }
    }
  }
}

fragment FullType on __Type {
  kind
  name
  description
  specifiedByURL
  isOneOf
  fields(includeDeprecated: true) {
    name
    description
    args(includeDeprecated: true) { ...InputValue }
    type { ...TypeRef }
    isDeprecated
    deprecationReason
  }
  inputFields(includeDeprecated: true) { ...InputValue }
  interfaces { ...TypeRef }
  enumValues(includeDeprecated: true) {
    name
    description
    isDeprecated
    deprecationReason
  }
  possibleTypes { ...TypeRef }
}

fragment InputValue on __InputValue {
  name
  description
  type { ...TypeRef }
  defaultValue
  isDeprecated
  deprecationReason
}

fragment TypeRef on __Type {
  kind
  name
  ofType {
    kind
    name
    ofType {
      kind
      name
      ofType {
        kind
        name
        ofType {
          kind
          name
          ofType {
            kind
            name
            ofType {
              kind
              name
              ofType {
                kind
                name
                ofType {
                  kind
                  name
                  ofType {
                    kind
                    name
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}
";

const CREATE: &str = "mutation($email: String!, $familyName: String!) { \
    createAccount(email: $email, familyName: $familyName) { id status } }";

struct Setup {
    path: PathBuf,
    app: Router,
}

impl Setup {
    /// An app whose rate limit allows one `createAccount` call, so a test can
    /// tell whether a refused request was counted.
    async fn new(name: &str) -> Self {
        let path = common::fresh_db(&format!("graphql-limits-{name}"));
        let store = AccountStore::open(&path).await.unwrap();
        let app = registry::app_with_rate_limit(
            store,
            common::provisioner(),
            AllowedOrigins::default(),
            RateLimiter::new(1, Duration::from_secs(60)),
        );
        Self { path, app }
    }

    async fn send_raw(&self, body: impl Into<Body>) -> (StatusCode, Vec<u8>) {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/graphql")
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.into())
            .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, body.to_vec())
    }

    async fn send(&self, body: Value) -> Value {
        let (status, body) = self.send_raw(body.to_string()).await;
        assert_eq!(status, StatusCode::OK);
        serde_json::from_slice(&body).unwrap()
    }

    async fn query(&self, query: &str) -> Value {
        self.send(json!({ "query": query })).await
    }

    /// Checks one `createAccount` call is still allowed, so no earlier
    /// request used the rate limit's single call.
    async fn create_is_allowed(&self) {
        let variables = json!({ "email": "ana@example.com", "familyName": "Silva" });
        let json = self
            .send(json!({ "query": CREATE, "variables": variables }))
            .await;
        assert!(json.get("errors").is_none(), "unexpected errors: {json}");
        assert_eq!(json["data"]["createAccount"]["status"], "PROVISIONING");
    }

    fn rows(&self) -> i64 {
        #[derive(QueryableByName)]
        struct Count {
            #[diesel(sql_type = sql_types::BigInt)]
            count: i64,
        }
        let mut connection = SqliteConnection::establish(self.path.to_str().unwrap()).unwrap();
        sql_query("PRAGMA busy_timeout = 5000")
            .execute(&mut connection)
            .unwrap();
        sql_query("SELECT COUNT(*) AS count FROM accounts")
            .get_result::<Count>(&mut connection)
            .unwrap()
            .count
    }
}

/// Checks the response is a single error with `message` and no data.
fn assert_refused(json: &Value, message: &str) {
    assert!(json["data"].is_null(), "data should be null: {json}");
    let errors = json["errors"].as_array().expect("errors");
    assert_eq!(errors.len(), 1, "{json}");
    assert_eq!(errors[0]["message"], message, "{json}");
}

/// A query `depth` fields deep, through the introspection `ofType` chain,
/// alongside an `accountStatus` field.
fn nested(depth: usize) -> String {
    assert!(depth >= 3);
    // `__schema { queryType { ... } }` is 2 deep, the innermost `name` is 1.
    let chain = depth - 3;
    format!(
        "{{ accountStatus(id: \"1\") {{ id }} __schema {{ queryType {{ {}name{} }} }} }}",
        "ofType { ".repeat(chain),
        " }".repeat(chain)
    )
}

#[tokio::test]
async fn a_query_at_the_depth_limit_runs() {
    let setup = Setup::new("depth-at-limit").await;
    let json = setup.query(&nested(MAX_QUERY_DEPTH)).await;
    assert!(json.get("errors").is_none(), "unexpected errors: {json}");
    assert!(json["data"]["accountStatus"].is_null(), "{json}");
}

#[tokio::test]
async fn a_query_deeper_than_the_limit_is_refused() {
    let setup = Setup::new("depth-over-limit").await;
    let json = setup.query(&nested(MAX_QUERY_DEPTH + 1)).await;
    // Null data means no field ran, `accountStatus` included.
    assert_refused(&json, "Query is nested too deep.");
}

/// A mutation with `count` aliased `createAccount` fields, each selecting
/// `id`, so each scores 2.
fn many_creates(count: usize) -> String {
    let fields: String = (0..count)
        .map(|n| {
            format!(
                "a{n}: createAccount(email: \"user{n}@example.com\", familyName: \"Silva\") {{ id }} "
            )
        })
        .collect();
    format!("mutation {{ {fields}}}")
}

#[tokio::test]
async fn a_mutation_over_the_complexity_limit_runs_no_resolver() {
    let setup = Setup::new("complexity-mutation").await;
    let json = setup
        .query(&many_creates(MAX_QUERY_COMPLEXITY / 2 + 1))
        .await;
    assert_refused(&json, "Query is too complex.");
    assert_eq!(setup.rows(), 0, "no account is stored");
    // The rate limit allows one call; it is still unused.
    setup.create_is_allowed().await;
    assert_eq!(setup.rows(), 1);
}

#[tokio::test]
async fn a_query_over_the_complexity_limit_is_refused() {
    let setup = Setup::new("complexity-query").await;
    // Each aliased field selecting `id` scores 2.
    let fields: String = (0..=MAX_QUERY_COMPLEXITY / 2)
        .map(|n| format!("a{n}: accountStatus(id: \"{n}\") {{ id }} "))
        .collect();
    let json = setup.query(&format!("{{ {fields}}}")).await;
    assert_refused(&json, "Query is too complex.");
}

#[tokio::test]
async fn a_query_at_the_complexity_limit_runs() {
    let setup = Setup::new("complexity-at-limit").await;
    let fields: String = (0..MAX_QUERY_COMPLEXITY / 2)
        .map(|n| format!("a{n}: accountStatus(id: \"{n}\") {{ id }} "))
        .collect();
    let json = setup.query(&format!("{{ {fields}}}")).await;
    assert!(json.get("errors").is_none(), "unexpected errors: {json}");
    assert!(json["data"]["a0"].is_null(), "{json}");
}

#[tokio::test]
async fn the_standard_introspection_query_succeeds() {
    let setup = Setup::new("introspection").await;
    let json = setup.query(INTROSPECTION).await;
    assert!(json.get("errors").is_none(), "unexpected errors: {json}");
    assert_eq!(json["data"]["__schema"]["queryType"]["name"], "Query");
    assert_eq!(json["data"]["__schema"]["mutationType"]["name"], "Mutation");
}

/// A JSON body of exactly `size` bytes holding a valid `apiVersion` query,
/// padded with spaces, which JSON ignores.
fn body_of(size: usize) -> String {
    let body = json!({ "query": "{ apiVersion }" }).to_string();
    assert!(body.len() <= size);
    format!("{body}{}", " ".repeat(size - body.len()))
}

#[tokio::test]
async fn a_body_at_the_size_limit_is_accepted() {
    let setup = Setup::new("body-at-limit").await;
    let (status, body) = setup.send_raw(body_of(MAX_BODY_BYTES)).await;
    assert_eq!(status, StatusCode::OK);
    let json: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["data"]["apiVersion"], env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn a_body_over_the_size_limit_is_refused_with_413() {
    let setup = Setup::new("body-over-limit").await;
    // Padding the JSON with spaces keeps it valid, so only the size refuses it.
    let (status, _) = setup.send_raw(body_of(MAX_BODY_BYTES + 1)).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn an_oversized_create_account_is_not_counted_or_stored() {
    let setup = Setup::new("body-create").await;
    let variables = json!({ "email": "ana@example.com", "familyName": "Silva" });
    let body = json!({ "query": CREATE, "variables": variables }).to_string();
    let padded = format!("{body}{}", " ".repeat(MAX_BODY_BYTES + 1 - body.len()));
    let (status, _) = setup.send_raw(padded).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(setup.rows(), 0);
    setup.create_is_allowed().await;
}

#[tokio::test]
async fn a_streamed_body_over_the_size_limit_is_refused_with_413() {
    // No `Content-Length`: the limit holds while the body streams in.
    let setup = Setup::new("body-streamed").await;
    let chunks = (0..=MAX_BODY_BYTES / 1024).map(|_| Ok::<_, std::io::Error>(vec![b' '; 1024]));
    let body = Body::from_stream(async_graphql::futures_util::stream::iter(chunks));
    let (status, _) = setup.send_raw(body).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}
