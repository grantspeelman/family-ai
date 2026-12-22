# registry

The registry app: a small GraphQL API over HTTP, written in Rust (axum and async-graphql). The schema has two queries, `apiVersion` and `accountStatus`, and one mutation, `createAccount`. Accounts live in a SQLite database. Creating an account provisions the family's app, volume and Machine through the Fly API.

## Run it

From the repo root:

```sh
REGISTRY_DB_PATH=target/registry.db cargo run -p registry
```

`REGISTRY_DB_PATH` is required, including for `cargo run`: it is the SQLite database file, created if it does not exist. Its parent directory must already exist: the registry creates the file but not the directory, so a path in a missing directory fails with `unable to open database file`. If it is unset or empty, or the database cannot be opened, the registry prints the cause to stderr and exits non-zero before it starts listening. Before listening it also applies pending migrations from `migrations/` with Diesel; `family-app/README.md` explains the migration layout and rules, which are the same here.

Without `FLY_API_HOSTNAME`, the registry starts but logs that provisioning is disabled, and `createAccount` returns `PROVISIONING_UNAVAILABLE`. See [Provisioning](#provisioning) for running it against the Fly mock.

It listens on `127.0.0.1:8080`. Set `REGISTRY_ADDR` to change that, for example `REGISTRY_ADDR=0.0.0.0:9000 cargo run -p registry`. Once listening it logs `registry: listening on <address>` with the address it actually bound, so with port `0` the line shows the port the system picked. If it cannot listen, for example because the address is in use, it names the address and exits with code 1. Ctrl-C or SIGTERM stops it cleanly, with exit code 0.

## Endpoints

| Endpoint | What it does |
| --- | --- |
| `POST /graphql` | The GraphQL API. There is no GraphiQL or playground. |
| `GET /healthz` | Returns `200` with the body `ok`. |

```sh
curl -s -H 'Content-Type: application/json' \
  -d '{"query":"{ apiVersion }"}' http://127.0.0.1:8080/graphql
# {"data":{"apiVersion":"0.1.0"}}
```

### Request limits

`POST /graphql` refuses requests over these limits before any resolver runs. They are code constants in `src/lib.rs`.

| Limit | Constant | Value | Over it |
| --- | --- | --- | --- |
| Body size | `MAX_BODY_BYTES` | 16 KiB | HTTP `413` with no GraphQL response. The body is read up to the limit before it is parsed, with or without a `Content-Length`. |
| Query depth | `MAX_QUERY_DEPTH` | 16 nested fields | HTTP `200`, `data` null and one error, `Query is nested too deep.` |
| Query complexity | `MAX_QUERY_COMPLEXITY` | 300, each selected field counting 1 | HTTP `200`, `data` null and one error, `Query is too complex.` |

The registry's own queries nest 2 deep and score under 10. The limits are set so the standard introspection query that schema tooling sends still works: with every option on it nests 15 deep and scores 227. Depth and complexity apply to each request in a batch on its own, and the body size limit bounds the batch as a whole.

A refused request does not count against the `createAccount` rate limit: that limit is counted inside `createAccount`, and a refused request never reaches it. Such a request does no work past reading and checking the body, and tells the caller nothing about accounts, so it needs no count of its own.

### createAccount

Creates an account from an email and a family name. Surrounding whitespace is trimmed from both, and the trimmed values are what is checked and stored. The email check is a sanity check only, with no confirmation mail.

```sh
curl -s -H 'Content-Type: application/json' \
  -d '{"query":"mutation { createAccount(email: \"ana@example.com\", familyName: \"Silva\") { id email familyName status address } }"}' \
  http://127.0.0.1:8080/graphql
# {"data":{"createAccount":{"id":"1","email":"ana@example.com","familyName":"Silva","status":"PROVISIONING","address":null}}}
```

The account is always returned as `PROVISIONING`. Poll `accountStatus` to learn when its family app is ready.

Errors come back as GraphQL errors with `data` null and a stable `extensions.code`. Messages never contain the submitted values. Sending the request above a second time gives:

```json
{"data":null,"errors":[{"message":"An account with this email already exists.","locations":[{"line":1,"column":12}],"path":["createAccount"],"extensions":{"code":"EMAIL_TAKEN"}}]}
```

`locations` points at `createAccount` in the query text, so it changes with the query's layout.

| Code | When |
| --- | --- |
| `RATE_LIMITED` | This client has made too many `createAccount` calls: 10 per 15 minutes by default, counting every call whatever its outcome. Nothing is stored and no provisioning starts. Try again later. |
| `INVALID_EMAIL` | Not exactly one `@`, nothing before it, no `.` inside the domain (not first or last), any whitespace, or over 254 characters. |
| `INVALID_FAMILY_NAME` | Empty after trimming, or over 200 characters. |
| `PROVISIONING_UNAVAILABLE` | `FLY_API_HOSTNAME` is not set, so the registry cannot provision. Nothing is stored. |
| `PROVISIONING_BUSY` | 3 accounts are already provisioning, the most allowed at once. The call is rejected, not queued, and nothing is stored. Try again later. |
| `ACCOUNT_LIMIT_REACHED` | The registry already holds 5 accounts, the most it allows. Nothing is stored and no provisioning starts. |
| `EMAIL_TAKEN` | Another account has this email, ignoring letter case. |
| `INTERNAL` | Any other failure. The message is generic. |

The checks run in the order of the table: the rate limit first, then input, then whether provisioning is configured, then a provisioning slot, and last the store's insert, which checks the account limit and then the email. So a rate-limited call answers `RATE_LIMITED` whatever its inputs, and a full registry answers `ACCOUNT_LIMIT_REACHED` even for a taken email.

**The rate limit.** Each client may call `createAccount` 10 times in a 15-minute window that starts with its first call (`DEFAULT_MAX_CALLS` and `DEFAULT_WINDOW` in `src/rate_limit.rs`). Without it, `EMAIL_TAKEN` would let anyone test many emails quickly. Every call counts, including ones that fail validation or find the email taken, and each `createAccount` in a request or a batch counts on its own. A client is its IP address: the `Fly-Client-IP` header when it holds one, which Fly's proxy sets, and otherwise the connection's peer address. The header is only trustworthy behind Fly's proxy, because a caller that reaches the registry directly can set it. The counts live in memory, per registry process, and a restart clears them. Ended windows are dropped, and at most 10,000 clients are tracked at once: while that many have open windows, a new client gets `RATE_LIMITED` until one ends. Tests build the app with `app_with_rate_limit` to set a small limit and their own clock.

**The account limit.** The registry holds at most 5 accounts (`MAX_ACCOUNTS` in `src/accounts.rs`), counting every account whatever its status: provisioning, ready or failed. The limit is fixed while the experiment runs, and nothing frees capacity yet. The store counts and inserts in one transaction that holds the database's write lock, so concurrent calls cannot pass the limit.

### accountStatus

The polling query for an account's provisioning. It returns only `id`, `status` and `address`, never the email or family name: there is no authentication yet and ids are guessable, so walking ids must reveal nothing personal. It returns `null` for an unknown or malformed id.

```sh
curl -s -H 'Content-Type: application/json' \
  -d '{"query":"{ accountStatus(id: \"1\") { id status address } }"}' \
  http://127.0.0.1:8080/graphql
# {"data":{"accountStatus":{"id":"1","status":"READY","address":"http://127.0.0.2:18080"}}}
```

## CORS

A browser app on another origin, such as the Flutter app in `app/`, can call `/graphql` only if its origin is listed in `REGISTRY_ALLOWED_ORIGINS`, a comma-separated list such as `http://localhost:5000,https://app.example.com`. Each entry must match the browser's `Origin` header exactly: scheme, host and port, with no trailing slash. Blank entries, entries with characters a header cannot hold, and `*` are skipped. Allowing any origin with `*` is not supported.

CORS comes from `tower-http`'s `CorsLayer`, on the `/graphql` route only.

| Request | Response |
| --- | --- |
| `OPTIONS /graphql` preflight from a listed origin | `200` with an empty body, `Access-Control-Allow-Origin` set to that origin, `Access-Control-Allow-Methods: POST`, `Access-Control-Allow-Headers: content-type` and `Access-Control-Max-Age: 600`. |
| `OPTIONS /graphql` from an unlisted origin, or with no `Origin` | `200` with an empty body and no `Access-Control-Allow-Origin`, so the browser does not send the real request. It may still carry `Access-Control-Allow-Methods`, `-Headers` and `Max-Age`, which are harmless without `Allow-Origin`. The request never reaches the GraphQL API. |
| Any other `/graphql` request from a listed origin | The normal response, plus `Access-Control-Allow-Origin` set to that origin. |
| Any other `/graphql` request from an unlisted origin, or with no `Origin` | The normal response with no `Access-Control-*` headers, so the browser withholds it. |
| Any other path | No CORS headers. |

While the variable is set, every `/graphql` response carries `Vary: origin, access-control-request-method, access-control-request-headers`. With it unset or blank, or when every entry is skipped (for example `*` alone), the registry sends no CORS headers at all, and `OPTIONS /graphql` gets `405`.

```sh
REGISTRY_DB_PATH=target/registry.db REGISTRY_ALLOWED_ORIGINS=http://localhost:5000 \
  cargo run -p registry
```

## Provisioning

`createAccount` stores the account as `PROVISIONING` and returns. A background task then calls the Fly API: create the app, create the volume, then create the Machine with that volume mounted at `/data`.

At most 3 accounts provision at the same time. `createAccount` takes one of the 3 slots after checking its input and before storing the account; with none free it returns `PROVISIONING_BUSY` at once. The task holds its slot until it ends, whether the account is ready, failed or timed out, or the task panics. A call that fails after taking a slot, such as with `ACCOUNT_LIMIT_REACHED` or `EMAIL_TAKEN`, frees it straight away.

| Status | Meaning |
| --- | --- |
| `PROVISIONING` | The task is still running. `address` is null. |
| `READY` | The family app runs at `address`. |
| `FAILED` | Any Fly error, a Machine that is not `started`, an unparsable `private_ip`, or the 60-second time limit. Also accounts left `PROVISIONING` by a restart, and accounts created before provisioning existed. `address` is null. |

**The address rule.** An account is `READY` only when create-Machine returns `state` `"started"` and a `private_ip` that parses as an IP address. The address is `http://<private_ip>:<REGISTRY_FAMILY_APP_PORT>`, with IPv6 in brackets, for example `http://[fdaa::3]:8080`.

On failure, the registry logs one stderr line with the account id and the error, never the email, family name or token. The Fly ids from the steps that succeeded stay stored, and created resources are not cleaned up. At startup, before listening, the registry marks every account still `PROVISIONING` as `FAILED`, because its task died with the previous process.

These are code constants in `src/provisioning.rs`:

| Constant | Value |
| --- | --- |
| Concurrent provisioning cap (`MAX_CONCURRENT`) | 3 |
| Time limit | 60 seconds |
| App name | `family-<account id>` |
| Org slug | `personal` |
| Region (volume and Machine) | `jnb` |
| Volume | `family_data`, 1 GB, mounted at `/data` |
| Image | `family-app:latest` (the Fly mock ignores it) |
| Machine `env` | `FAMILY_APP_DATA_DIR=/data`, `FAMILY_APP_ADDR=[::]:<machine port>` (the Fly mock ignores it) |

### Configuration

| Variable | What |
| --- | --- |
| `FLY_API_HOSTNAME` | The Fly API base URL, such as `http://127.0.0.1:4280` for the Fly mock. Unset or empty disables provisioning. Any other value that is not an `http` or `https` URL makes the registry exit non-zero. |
| `FLY_API_TOKEN` | Optional. Sent as a bearer token. Never logged. |
| `REGISTRY_FAMILY_APP_PORT` | The family app's port on its Machine, default `8080`. It must match the Fly mock's `FLY_MOCK_MACHINE_PORT`. A value that is not a port from 1 to 65535 makes the registry exit non-zero. |

### Against a local Fly mock

Build the family app first, because the mock starts it for each Machine. Then run the mock and the registry in two shells, from the repo root:

```sh
cargo build -p family-app
FLY_MOCK_ADDR=127.0.0.1:4280 FLY_MOCK_MACHINE_PORT=18080 cargo run -p fly-mock
```

```sh
REGISTRY_DB_PATH=target/registry.db FLY_API_HOSTNAME=http://127.0.0.1:4280 \
  REGISTRY_FAMILY_APP_PORT=18080 cargo run -p registry
```

`fly-mock/README.md` covers the mock's own settings.

## Tests

```sh
cargo test --locked
```

The API tests send requests straight into the router, each on its own database file under Cargo's target temp directory. The provisioning tests run the Fly mock as a process, with `cargo run`, and small stub servers on `127.0.0.1`. Run `cargo deny --locked check` from the repo root to check dependency licenses, advisories, bans and sources for every workspace crate.

## The schema file

`schema.graphql` is the committed copy of the schema. A test fails if it differs from what the code generates. After changing the schema, regenerate it and commit the result:

```sh
UPDATE_SCHEMA=1 cargo test -p registry --test api schema_file_matches_the_code
```

## The image

Build from the repo root, because the Cargo workspace files live there:

```sh
docker build -f registry/Dockerfile -t family-ai-registry .
docker run --rm -p 127.0.0.1:8080:8080 family-ai-registry
```

The image is for production only: the build stage compiles the registry with the Rust image named in the Dockerfile, and the final stage holds only the binary on `debian:trixie-slim`. A new workspace crate needs no change to the Dockerfile. Its `members` stage copies every directory that holds a `Cargo.toml`, so cargo can load the whole workspace, and the Dockerfile's header explains how.

The image listens on `0.0.0.0:8080` inside the container and runs as UID 10001. It sets `REGISTRY_DB_PATH=/data/registry.db`, and `/data` is owned by UID 10001. There is no volume, so the database is lost with the container unless you mount one at `/data`. To keep it, mount a named volume:

```sh
docker run --rm -p 127.0.0.1:8080:8080 -v registry-data:/data family-ai-registry
```

Docker creates `registry-data` on first use and copies the image's `/data` into it, ownership included, so UID 10001 can write the database. A host bind mount, such as `-v "$PWD/registry-data:/data"`, keeps the host directory's ownership instead: the directory must exist and UID 10001 must be able to write to it, for example after `sudo chown 10001 registry-data`. Otherwise the registry cannot open the database and exits.
