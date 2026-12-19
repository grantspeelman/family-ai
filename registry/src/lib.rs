//! The registry app: a GraphQL API served over HTTP.

pub mod accounts;
pub mod cors;
pub mod fly;
pub mod provisioning;
pub mod rate_limit;
mod schema;

use std::net::SocketAddr;

use accounts::{AccountStore, StoreError};
use async_graphql::http::{MultipartOptions, receive_batch_body};
use async_graphql::{
    Context, EmptySubscription, Enum, ErrorExtensions, ID, Object, Schema, SimpleObject,
};
use async_graphql_axum::{GraphQLResponse, rejection::GraphQLRejection};
use axum::{
    Router,
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, FromRequest, Request, State},
    http::header,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use cors::AllowedOrigins;
use provisioning::Provisioner;
use rate_limit::{Client, RateLimiter};

/// The root of every GraphQL query.
pub struct Query;

#[Object]
impl Query {
    /// The version of the registry app that is answering.
    async fn api_version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    /// The provisioning status and address of an account, for polling after
    /// `createAccount`. Carries no email or family name, because it needs no
    /// auth yet and ids are guessable. Null for an unknown or malformed id.
    async fn account_status(
        &self,
        ctx: &Context<'_>,
        id: ID,
    ) -> async_graphql::Result<Option<AccountProvisioning>> {
        let Ok(id) = id.parse::<i64>() else {
            return Ok(None);
        };
        let store = ctx.data::<AccountStore>().map_err(|_| internal_error())?;
        match store.get(id).await {
            Ok(account) => Ok(account.map(AccountProvisioning::from)),
            Err(_) => Err(internal_error()),
        }
    }
}

/// Where an account's family app is in being set up.
#[derive(Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountStatus {
    /// The family app's Fly resources are being created.
    Provisioning,
    /// The family app is running at the account's address.
    Ready,
    /// Provisioning failed, timed out or was interrupted by a restart.
    Failed,
}

impl From<accounts::Status> for AccountStatus {
    fn from(status: accounts::Status) -> Self {
        match status {
            accounts::Status::Provisioning => Self::Provisioning,
            accounts::Status::Ready => Self::Ready,
            accounts::Status::Failed => Self::Failed,
        }
    }
}

/// An account's provisioning status, without any personal data.
#[derive(SimpleObject)]
pub struct AccountProvisioning {
    /// The account's id.
    id: ID,
    /// Where the account's family app is in being set up.
    status: AccountStatus,
    /// The family app's base URL, such as `http://[fdaa::3]:8080`. Null
    /// unless the status is `READY`.
    address: Option<String>,
}

impl From<accounts::Account> for AccountProvisioning {
    fn from(account: accounts::Account) -> Self {
        Self {
            id: ID(account.id.to_string()),
            status: account.status.into(),
            address: account.address,
        }
    }
}

/// The longest email accepted, in characters.
const MAX_EMAIL_CHARS: usize = 254;
/// The longest family name accepted, in characters.
const MAX_FAMILY_NAME_CHARS: usize = 200;

/// A family's account.
#[derive(SimpleObject)]
pub struct Account {
    /// The id the registry assigned to the account.
    id: ID,
    /// The account's email, trimmed of surrounding whitespace.
    email: String,
    /// The family's name, trimmed of surrounding whitespace.
    family_name: String,
    /// Where the account's family app is in being set up.
    status: AccountStatus,
    /// The family app's base URL. Null unless the status is `READY`.
    address: Option<String>,
}

impl From<accounts::Account> for Account {
    fn from(account: accounts::Account) -> Self {
        Self {
            id: ID(account.id.to_string()),
            email: account.email,
            family_name: account.family_name,
            status: account.status.into(),
            address: account.address,
        }
    }
}

/// The root of every GraphQL mutation.
pub struct Mutation;

#[Object]
impl Mutation {
    /// Creates an account from an email and a family name. Surrounding
    /// whitespace is trimmed from both. The account comes back as
    /// `PROVISIONING` while its family app is set up in the background; poll
    /// `accountStatus` for the outcome. Errors carry `extensions.code`:
    /// `RATE_LIMITED` (this client has made too many calls, 10 per 15 minutes
    /// by default, whatever their outcome; nothing is stored, try again
    /// later), `INVALID_EMAIL`, `INVALID_FAMILY_NAME` (empty or over 200
    /// characters), `PROVISIONING_UNAVAILABLE` (the registry has no Fly API
    /// configured), `PROVISIONING_BUSY` (3 accounts are already provisioning;
    /// nothing is stored, try again later), `ACCOUNT_LIMIT_REACHED` (the
    /// registry already holds 5 accounts, whatever their status; nothing is
    /// stored), `EMAIL_TAKEN` (ignoring letter case) or `INTERNAL`. They are
    /// checked in that order, so a rate-limited call reports `RATE_LIMITED`
    /// whatever its inputs, and a full registry reports
    /// `ACCOUNT_LIMIT_REACHED` even for a taken email.
    async fn create_account(
        &self,
        ctx: &Context<'_>,
        email: String,
        family_name: String,
    ) -> async_graphql::Result<Account> {
        // First, so every call counts, including ones that fail validation
        // or find the email taken, and a refused call takes no provisioning
        // slot and touches no store.
        let limiter = ctx.data::<RateLimiter>().map_err(|_| internal_error())?;
        let client = ctx.data::<Client>().copied().unwrap_or(Client::Unknown);
        if !limiter.check(client) {
            return Err(coded_error(
                "Too many attempts. Try again later.",
                "RATE_LIMITED",
            ));
        }
        let email = email.trim();
        let family_name = family_name.trim();
        // Messages never include the inputs, which are personal data.
        if !is_valid_email(email) {
            return Err(coded_error(
                "The email address is not valid.",
                "INVALID_EMAIL",
            ));
        }
        if family_name.is_empty() || family_name.chars().count() > MAX_FAMILY_NAME_CHARS {
            return Err(coded_error(
                "The family name must be between 1 and 200 characters.",
                "INVALID_FAMILY_NAME",
            ));
        }
        let Some(provisioner) = ctx
            .data::<Option<Provisioner>>()
            .ok()
            .and_then(Option::as_ref)
        else {
            return Err(coded_error(
                "Accounts cannot be created right now.",
                "PROVISIONING_UNAVAILABLE",
            ));
        };
        // Taken before the account is stored, so a busy call stores nothing.
        // Any error below, including the account limit, drops the slot, which
        // frees it at once.
        let Some(slot) = provisioner.try_reserve() else {
            return Err(coded_error(
                "Too many accounts are being set up right now. Try again later.",
                "PROVISIONING_BUSY",
            ));
        };
        let store = ctx.data::<AccountStore>().map_err(|_| internal_error())?;
        match store.create(email, family_name).await {
            Ok(account) => {
                provisioner.spawn(store.clone(), account.id, slot);
                Ok(account.into())
            }
            Err(StoreError::AccountLimitReached) => Err(coded_error(
                "New accounts are not being accepted right now.",
                "ACCOUNT_LIMIT_REACHED",
            )),
            Err(StoreError::DuplicateEmail) => Err(coded_error(
                "An account with this email already exists.",
                "EMAIL_TAKEN",
            )),
            Err(_) => Err(coded_error(
                "Something went wrong. Try again later.",
                "INTERNAL",
            )),
        }
    }
}

fn internal_error() -> async_graphql::Error {
    coded_error("Something went wrong. Try again later.", "INTERNAL")
}

fn coded_error(message: &str, code: &'static str) -> async_graphql::Error {
    async_graphql::Error::new(message).extend_with(|_, extensions| extensions.set("code", code))
}

/// A sanity check, not a deliverability check: one `@` with something before
/// it, a domain with a `.` that is neither first nor last, no whitespace, and
/// at most 254 characters.
fn is_valid_email(email: &str) -> bool {
    if email.chars().count() > MAX_EMAIL_CHARS || email.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.contains('@')
        && domain
            .char_indices()
            .any(|(i, c)| c == '.' && i != 0 && i != domain.len() - 1)
}

pub type RegistrySchema = Schema<Query, Mutation, EmptySubscription>;

/// The deepest field nesting a GraphQL operation may have. The registry's own
/// queries nest 2 deep. The standard introspection query that schema tooling
/// sends nests 15 deep, through `fields`, `args`, `type` and a chain of 9
/// `ofType`. One level more lets that through with a little room, since the
/// schema has no recursive types of its own.
pub const MAX_QUERY_DEPTH: usize = 16;

/// The highest complexity a GraphQL operation may have, where each selected
/// field counts 1. The standard introspection query scores 227 with every
/// option on, and the registry's own queries under 10. 300 lets those through
/// and stops, for example, a query with hundreds of aliased `accountStatus`
/// fields, each of which reads the database.
pub const MAX_QUERY_COMPLEXITY: usize = 300;

/// The largest `POST /graphql` body accepted, in bytes. A `createAccount`
/// call with the longest allowed email and family name is under 1 KiB, and
/// the standard introspection query under 2 KiB. 16 KiB leaves room for
/// those and small batches, and bounds what is buffered before parsing.
pub const MAX_BODY_BYTES: usize = 16 * 1024;

/// Builds the GraphQL schema, with `store` and `provisioner` as shared data
/// for the resolvers and the default `createAccount` rate limit. Without a
/// provisioner, `createAccount` returns `PROVISIONING_UNAVAILABLE` and stores
/// nothing.
pub fn schema(store: AccountStore, provisioner: Option<Provisioner>) -> RegistrySchema {
    schema_with_rate_limit(store, provisioner, RateLimiter::default())
}

/// Builds the GraphQL schema as [`schema`] does, with `limiter` as the
/// `createAccount` rate limit. Requests run on the schema directly carry no
/// [`Client`], so they all share the [`Client::Unknown`] count.
pub fn schema_with_rate_limit(
    store: AccountStore,
    provisioner: Option<Provisioner>,
    limiter: RateLimiter,
) -> RegistrySchema {
    Schema::build(Query, Mutation, EmptySubscription)
        .data(store)
        .data(provisioner)
        .data(limiter)
        .limit_depth(MAX_QUERY_DEPTH)
        .limit_complexity(MAX_QUERY_COMPLEXITY)
        .finish()
}

/// Builds the HTTP app: `POST /graphql` and `GET /healthz`, with no CORS.
pub fn app(store: AccountStore, provisioner: Option<Provisioner>) -> Router {
    app_with_cors(store, provisioner, AllowedOrigins::default())
}

/// Builds the HTTP app with CORS on `/graphql` for the `allowed` origins.
/// With none allowed, it is the same as [`app`] and sends no CORS headers.
pub fn app_with_cors(
    store: AccountStore,
    provisioner: Option<Provisioner>,
    allowed: AllowedOrigins,
) -> Router {
    app_with_rate_limit(store, provisioner, allowed, RateLimiter::default())
}

/// Builds the HTTP app as [`app_with_cors`] does, with `limiter` as the
/// `createAccount` rate limit. Serve it with connect info, so callers without
/// a `Fly-Client-IP` header are counted by their peer address; without either,
/// all callers share one count.
pub fn app_with_rate_limit(
    store: AccountStore,
    provisioner: Option<Provisioner>,
    allowed: AllowedOrigins,
    limiter: RateLimiter,
) -> Router {
    let schema = schema_with_rate_limit(store, provisioner, limiter);
    let graphql = post(graphql_handler).layer(DefaultBodyLimit::max(MAX_BODY_BYTES));
    // On the route, not the router, so other paths get no CORS headers. A
    // method router's layer also wraps its 405 fallback, so it sees OPTIONS.
    let graphql = match allowed.layer() {
        Some(cors) => graphql.layer(cors),
        None => graphql,
    };
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/graphql", graphql)
        .with_state(schema)
}

/// Runs a GraphQL request, or a batch of them, with the caller's [`Client`]
/// as request data for the rate limit. The body is read in full first, up to
/// [`MAX_BODY_BYTES`]: a larger one gets `413` before any GraphQL parsing.
async fn graphql_handler(State(schema): State<RegistrySchema>, request: Request) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(peer)| *peer);
    let client = Client::from_request(request.headers(), peer);
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    // `Bytes` honours the route's `DefaultBodyLimit` and answers `413` past it.
    let body = match Bytes::from_request(request, &()).await {
        Ok(body) => body,
        Err(rejection) => return rejection.into_response(),
    };
    match receive_batch_body(content_type, body.as_ref(), MultipartOptions::default()).await {
        Ok(batch) => {
            GraphQLResponse::from(schema.execute_batch(batch.data(client)).await).into_response()
        }
        Err(error) => GraphQLRejection(error).into_response(),
    }
}
