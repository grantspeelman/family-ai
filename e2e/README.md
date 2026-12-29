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

## Boot timing

`tests/boot_timing.rs` times a family's cold boot against its own `Stack`, with no Flutter or Chrome. It sends `createAccount`, polls `accountStatus` every 25 milliseconds until `READY`, logs every metric, and then checks the ceiling. Like the round trip, it is `#[ignore]`d and checks after the stack is dropped that no process from its run is left.

| Metric | What it covers |
| --- | --- |
| `cold_boot.total` | From sending `createAccount` to seeing `READY`: app create, volume attach, Machine start and app ready, plus the registry's own work. Its resolution is the 25-millisecond poll interval. |
| `cold_boot.fly.create_app` | The registry's create app call to the Fly mock. |
| `cold_boot.fly.create_volume` | The create volume call. |
| `cold_boot.fly.create_machine` | The create Machine call. The Fly mock answers only once the family app it started is healthy, so this covers Machine start through app ready. |
| `startup.fly-mock`, `startup.registry`, `startup.family-app` | Each service the harness starts, from spawn to its first `200` on `/healthz`, polled every 25 milliseconds. The standalone family app starts on a fresh data directory, so its time includes opening the database and running migrations. |

Each metric is one line on the test's stderr, in this format:

```text
e2e-timing: <metric> <whole milliseconds> ms
```

For example `e2e-timing: cold_boot.total 245 ms`. The lines are written straight to stderr rather than through the print macros, which libtest hides for passing tests, so they show up in a plain `cargo test` run and in the `e2e` CI job's log. Search the log for `e2e-timing:`.

The Fly API calls are timed by a recorder in the harness that sits between the registry and the Fly mock: the registry's `FLY_API_HOSTNAME` points at it, and it passes every request and response through unchanged. Each call is timed from its whole request arriving to the last byte of its response. The services are not changed.

### The ceiling

The test fails if `cold_boot.total` or `startup.family-app` is above `BOOT_CEILING` in `src/timing.rs`, 5 seconds. The message names the metric, its value and the ceiling, and every timing is printed first. The ceiling is deliberately generous: local runs take well under a second, and CI machines are slower and noisy, so it catches a real regression without failing on noise. Tighten it, or add per-step ceilings, once there are real numbers from CI. To change it, edit that one constant.

`Timings`, `Timing`, `BOOT_CEILING`, the `Recorder` and the `Stack`'s `fly_api_calls()` and `startup_timings()` are public, so other tests can time their own steps the same way.

## The volume restart

`tests/volume_restart.rs` checks that a row a family app writes is on its volume on disk, not only in the running process. It starts its own `Stack`, with no Flutter or Chrome, and runs three steps in order:

1. **Create account.** `createAccount` with a unique `example.com` email and a family name, then `accountStatus(id)` every 25 milliseconds until `READY`, for up to 90 seconds.
2. **Write note.** `POST <address>/notes` with a unique body. It keeps the `id`, `body` and `created_at`.
3. **Same volume.** It finds the volume directory the Fly mock made for the account, which must be the only directory under the mock's data root, starts a fresh family app process on it with `Stack::start_family_app`, and reads the note back from that process. It expects `200` with the same `id`, `body` and `created_at`.

The Machine's own family app keeps running during step 3, so the fresh process shares the database file with it.

It logs the same `e2e-timing:` lines as "Boot timing": `cold_boot.total`, each `cold_boot.fly.*` call and each `startup.*` service, plus `restart.family-app`, the fresh family app's start on the existing volume, from spawn to its first `200` on `/healthz`. They are recorded only, with no ceiling, and logged even when a step fails.

A failure starts with the step, such as `step 3/3 (same volume)`, and gives only the HTTP status, the last account status, GraphQL error codes or the names of the fields that differ. It never includes the email, the family name or a response body. HTTP client errors are reported without their URL, but a family app that fails to start names its local address and data directory. After the `Stack` is dropped, the test checks that no process from its run is left.

Run it alone, after building the three services:

```sh
cargo test --locked -p e2e --test volume_restart -- --include-ignored
```

### Idle persistence is a manual staging check

Whether a family's data survives an idle period depends on Fly: the Machine auto-stopping, its volume detaching and reattaching, and a cold start on the same volume. The Fly mock does none of that: it never stops a Machine, and a volume is a local directory. So there is no automated idle re-check. Once the registry talks to real Fly, it is a manual check on a Fly staging environment: write a note, leave the Machine idle until it stops, then read the note back.

## Run it

From the repo root, in the dev container, which has Flutter, Chrome and chromedriver:

```sh
cargo build --locked -p family-app -p fly-mock -p registry
cargo test --locked -p e2e -- --include-ignored
```

Build the three services first: `cargo test -p e2e` does not build them. The harness takes them from the same Cargo target directory as the test, such as `target/debug`. The first run of the Chrome test builds the app with Flutter, which takes a minute or two.

To run one of the API-level tests alone, without Chrome, see its section above.

Without `--include-ignored`, only the tests that need no running services run. The Chrome tests, the round trip, the boot timing, the volume restart and the stack's URLs are marked `#[ignore]`, so the plain `cargo test` in the `tests` CI job skips them. The `e2e` CI job runs them, and so does the `coverage` job, under coverage, so this crate counts toward the workspace's 100% with nothing excluded.

## The harness

`src/` is a library the tests in `tests/` share.

- `Stack::start(&Options::default())` starts the Fly mock, then the registry, then a standalone family app, each from its built binary on a free port on `127.0.0.1`, and waits up to 20 seconds for each `/healthz`. It first picks a free port for the web app, so the origin `http://localhost:<port>` is known before the services start.
- Between the registry and the Fly mock it starts a recorder, which passes every Fly API call through unchanged and times it; see "Boot timing".
- The `Stack` gives back the base URLs (`fly_mock_url`, `fly_api_url` for the recorder, `registry_url`, `family_app_url`), each service's startup time, the `machine_port` every family app the mock starts listens on, the `web_port` and the `web_origin`.
- `drive(&stack, &Drive::default())` starts chromedriver on a free port and runs `flutter drive` with `app/integration_test/account_round_trip_test.dart`. `Drive` names both programs, `chromedriver` and `flutter` on `PATH` by default, so tests can stand others in. The app is served on the web port with the registry's URL passed as `REGISTRY_URL`. The run has a 10-minute limit, build included, and the result holds the output of `flutter drive` and the end of chromedriver's log.
- `fly_mock_data_dir()` is the Fly mock's data root, which holds one directory per volume; `only_volume_dir` returns the one directory in it, and fails if there are none or several. `start_family_app(dir)` starts another family app on an existing data directory, on a free port, as one of the stack's process groups, and returns its URL and startup time.
- A failure says which service or tool failed and why: a missing binary, one that can't start, exits early, or does not answer `/healthz` within the limit.

Each child is the leader of its own process group. Dropping a `Stack`, also when a test panics, sends each group SIGTERM through the `kill` command, waits up to 5 seconds, sends SIGKILL to any group with a process still running, and then removes the run's directory under the system temp directory. The Fly mock's group holds the family apps it started, and chromedriver's holds Chrome, so they stop too. `drive` stops chromedriver and `flutter drive` the same way before it returns.

The variables each service gets:

| Service | Variables |
| --- | --- |
| Fly mock | `FLY_MOCK_ADDR`, `FLY_MOCK_FAMILY_APP_BIN`, `FLY_MOCK_DATA_DIR`, `FLY_MOCK_MACHINE_PORT`, `FAMILY_APP_ALLOWED_ORIGINS` |
| Registry | `REGISTRY_ADDR`, `REGISTRY_DB_PATH`, `FLY_API_HOSTNAME` (the recorder in front of the mock), `REGISTRY_FAMILY_APP_PORT` (the machine port), `REGISTRY_ALLOWED_ORIGINS`; `FLY_API_TOKEN` is removed |
| Standalone family app | `FAMILY_APP_ADDR`, `FAMILY_APP_DATA_DIR`, `FAMILY_APP_ALLOWED_ORIGINS` |

Both allowed-origins variables are the web origin. The Fly mock passes `FAMILY_APP_ALLOWED_ORIGINS` to the family apps it starts, which are the ones the browser calls. `Options` can set either to another origin, which the refusal tests in `tests/chrome.rs` do.

## Tests

| File | What |
| --- | --- |
| `tests/chrome.rs` | The Chrome tests, ignored by default. One passes the whole path. Two show the browser is really refused across origins: with `REGISTRY_ALLOWED_ORIGINS` set to another origin the form shows its registry error, and with `FAMILY_APP_ALLOWED_ORIGINS` on the Fly mock set to another origin the note step shows its family app error. Each checks that no process from its run is left, and they run one at a time. |
| `tests/round_trip.rs` | The account round trip at the API level, ignored by default; see above. Its other tests check the step checks with no running services: polling stops at once on `FAILED` or a null `accountStatus`, times out with the last status seen, and a write to a closed port names the write step. They run in every `cargo test`. |
| `tests/stack.rs` | The stack's base URLs, ignored by default: each service answers `/healthz` at its own URL, and a call through `fly_api_url` reaches the Fly mock through the recorder, which records it. |
| `tests/boot_timing.rs` | The cold boot timing, ignored by default; see "Boot timing". |
| `tests/volume_restart.rs` | The volume restart, ignored by default; see "The volume restart". Its other tests need no running services and run in every `cargo test`: the note field comparison, a read from a closed port naming its step without the URL, and finding the one volume directory. |
| `tests/timing.rs` | The timing API's line format and ceiling check, and the recorder against a scripted server: bodies by length, chunked and to the close, an interim response, a call on one connection after another, and a server that is gone. The recorder also relays a chunked request body, and records nothing when the server closes without a response or inside a head, cuts a body short, never ends a chunked body or sends a bad chunk size. These need no running services and run in every `cargo test`. |
| `src/drive.rs` (unit tests) | The drive's failure paths, with system programs (`true`, `sh`, `sleep`) standing in for chromedriver and Flutter: a chromedriver that can't start, exits early or never listens, and a `flutter drive` that passes, fails, times out or can't start. Also how each outcome is described, and the chromedriver log's tail. |
| `tests/harness.rs` | The harness's failure paths: a service that never becomes healthy, one that exits early, a missing or unrunnable binary, and SIGTERM then SIGKILL on stop. System programs (`sleep`, `sh`, `true`) stand in for the services, so these need no build and run in every `cargo test`. |
| `../app/integration_test/account_round_trip_test.dart` | What the browser does. It pumps in short steps rather than waiting to settle, because polling never settles. It fails at once if the app shows an error, or after 30 seconds without the waiting state or 120 seconds without the note. |

The harness is Linux only: it uses process groups, the `kill` command and `/proc`, and the Fly mock gives each family app its own `127.x.y.z` address.
