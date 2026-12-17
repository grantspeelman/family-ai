# e2e

The end-to-end suite: the Flutter app in a real Chrome, against the real Fly mock, registry and family app. It is a test-only crate, with no binary, and is never published.

The Chrome test fills in the account form with a unique `example.com` email and a family name, sees the waiting state, waits for the account to become ready, and passes when the note the app wrote to its family app and read back (`id`, `body` and `created_at`) is on screen. The app is served from `http://localhost:<web port>`, and the registry and the family apps are on other origins, so the test passes only if the browser's cross-origin calls to both are allowed.

```mermaid
sequenceDiagram
    participant Test as e2e test
    participant Chrome as Chrome (app on localhost:web port)
    participant Registry
    participant Mock as Fly mock
    participant Family as Family app (started by the mock)
    Test->>Mock: start, FAMILY_APP_ALLOWED_ORIGINS = web origin
    Test->>Registry: start, FLY_API_HOSTNAME = mock, REGISTRY_ALLOWED_ORIGINS = web origin
    Test->>Chrome: flutter drive with chromedriver
    Chrome->>Registry: createAccount, then accountStatus
    Registry->>Mock: create app, volume and Machine
    Mock->>Family: start, inheriting FAMILY_APP_ALLOWED_ORIGINS
    Registry-->>Chrome: READY, address
    Chrome->>Family: POST /notes, GET /notes/{id}
```

## The account round trip

`tests/round_trip.rs` checks the same chain at the API level, with no Flutter or Chrome. It starts its own `Stack`, sends plain HTTP requests with no `Origin` header, and runs five steps in order:

1. **Create account.** `createAccount` on the registry's `/graphql` with a unique `example.com` email and a family name. It expects no `errors`, a non-empty `id`, `status` `PROVISIONING` and a null `address`.
2. **Wait for ready.** It polls `accountStatus(id)` every 300 milliseconds until `READY`, for up to 90 seconds, above the registry's 60-second provisioning limit. It stops at once on `FAILED`, any other status or a null result.
3. **Check address.** The `address` is `http://<ip>:<machine port>`, where the IP is a loopback address other than `127.0.0.1`, and it is neither the registry's nor the Fly mock's base URL.
4. **Write note.** `POST <address>/notes` with a unique body. It expects `201`, an integer `id` and the body sent.
5. **Read note.** `GET <address>/notes/{id}`. It expects `200` with the same `id`, `body` and `created_at`.

Steps 4 and 5 go straight to the family app the Fly mock started, never through the registry. A failure starts with the step, such as `step 4/5 (write note)`, and says what was expected and what came back: the HTTP status and body, or the last account status seen.

The round trip is `#[ignore]`d like the Chrome tests. It needs only the three built services, so after building them you can run it alone:

```sh
cargo test --locked -p e2e --test round_trip -- --include-ignored
```

## Run it

From the repo root, in the dev container, which has Flutter, Chrome and chromedriver:

```sh
cargo build --locked -p family-app -p fly-mock -p registry
cargo test --locked -p e2e -- --include-ignored
```

Build the three services first: `cargo test -p e2e` does not build them. The harness takes them from the same Cargo target directory as the test, such as `target/debug`. The first run of the Chrome test builds the app with Flutter, which takes a minute or two.

Without `--include-ignored`, only the tests that need no running services run. The Chrome tests and the round trip are marked `#[ignore]`, so the plain `cargo test` in the `tests` and `coverage` CI jobs skips them. The `e2e` CI job runs them.

## The harness

`src/` is a library the tests in `tests/` share.

- `Stack::start(&Options::default())` starts the Fly mock, then the registry, then a standalone family app, each from its built binary on a free port on `127.0.0.1`, and waits up to 20 seconds for each `/healthz`. It first picks a free port for the web app, so the origin `http://localhost:<port>` is known before the services start.
- The `Stack` gives back the base URLs (`fly_mock_url`, `registry_url`, `family_app_url`), the `machine_port` every family app the mock starts listens on, the `web_port` and the `web_origin`.
- `drive(&stack, &Drive::default())` starts chromedriver on a free port and runs `flutter drive` with `app/integration_test/account_round_trip_test.dart`. The app is served on the web port with the registry's URL passed as `REGISTRY_URL`. The run has a 10-minute limit, build included, and the result holds the output of `flutter drive` and the end of chromedriver's log.
- A failure says which service or tool failed and why: a missing binary, one that can't start, exits early, or does not answer `/healthz` within the limit.

Each child is the leader of its own process group. Dropping a `Stack`, also when a test panics, sends each group SIGTERM through the `kill` command, waits up to 5 seconds, sends SIGKILL to any group with a process still running, and then removes the run's directory under the system temp directory. The Fly mock's group holds the family apps it started, and chromedriver's holds Chrome, so they stop too. `drive` stops chromedriver and `flutter drive` the same way before it returns.

The variables each service gets:

| Service | Variables |
| --- | --- |
| Fly mock | `FLY_MOCK_ADDR`, `FLY_MOCK_FAMILY_APP_BIN`, `FLY_MOCK_DATA_DIR`, `FLY_MOCK_MACHINE_PORT`, `FAMILY_APP_ALLOWED_ORIGINS` |
| Registry | `REGISTRY_ADDR`, `REGISTRY_DB_PATH`, `FLY_API_HOSTNAME` (the mock), `REGISTRY_FAMILY_APP_PORT` (the machine port), `REGISTRY_ALLOWED_ORIGINS`; `FLY_API_TOKEN` is removed |
| Standalone family app | `FAMILY_APP_ADDR`, `FAMILY_APP_DATA_DIR`, `FAMILY_APP_ALLOWED_ORIGINS` |

Both allowed-origins variables are the web origin. The Fly mock passes `FAMILY_APP_ALLOWED_ORIGINS` to the family apps it starts, which are the ones the browser calls. `Options` can set either to another origin, which the refusal tests in `tests/chrome.rs` do.

## Tests

| File | What |
| --- | --- |
| `tests/chrome.rs` | The Chrome tests, ignored by default. One passes the whole path. Two show the browser is really refused across origins: with `REGISTRY_ALLOWED_ORIGINS` set to another origin the form shows its registry error, and with `FAMILY_APP_ALLOWED_ORIGINS` on the Fly mock set to another origin the note step shows its family app error. Each checks that no process from its run is left, and they run one at a time. |
| `tests/round_trip.rs` | The account round trip at the API level, ignored by default; see above. Its other tests check the step checks with no running services: polling stops at once on `FAILED` or a null `accountStatus`, times out with the last status seen, and a write to a closed port names the write step. They run in every `cargo test`. |
| `tests/harness.rs` | The harness's failure paths: a service that never becomes healthy, one that exits early, a missing or unrunnable binary, and SIGTERM then SIGKILL on stop. System programs (`sleep`, `sh`, `true`) stand in for the services, so these need no build and run in every `cargo test`. |
| `../app/integration_test/account_round_trip_test.dart` | What the browser does. It pumps in short steps rather than waiting to settle, because polling never settles. It fails at once if the app shows an error, or after 30 seconds without the waiting state or 120 seconds without the note. |

The harness is Linux only: it uses process groups, the `kill` command and `/proc`, and the Fly mock gives each family app its own `127.x.y.z` address.
