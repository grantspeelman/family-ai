# family-app

The family app: the Rust service that will run on each family's Machine, with SQLite on that Machine's volume. So far it has a health check, its SQLite database (Diesel with `diesel_migrations` and a `deadpool-diesel` connection pool, SQLite bundled), and two endpoints that write a note to that database and read it back.

## Run

```sh
mkdir -p /tmp/family-data
FAMILY_APP_DATA_DIR=/tmp/family-data cargo run -p family-app
```

`FAMILY_APP_DATA_DIR` is required and names the data directory, the mount point of the family's volume. It has no default, and the app does not create the directory, so family data is never written anywhere but the volume. If the variable is unset, the directory is missing, or the database cannot be opened or migrated, the app prints a one-line `family-app:` error to stderr and exits non-zero without serving.

It listens on `127.0.0.1:8080`. Set `FAMILY_APP_ADDR` to listen elsewhere, for example `FAMILY_APP_ADDR=127.0.0.1:9001`. It stops cleanly on Ctrl-C or SIGTERM.

Set `FAMILY_APP_ALLOWED_ORIGINS` to let a browser app on another origin call the note endpoints; see [CORS](#cors).

## Endpoints

- `GET /healthz` returns `200` with the body `ok`.
- `POST /notes` stores a note.
- `GET /notes/{id}` reads a note from the database.

### `POST /notes`

The request needs the header `Content-Type: application/json` and this body:

```json
{"body": "hello"}
```

`body` is any string, including an empty one. Other fields are ignored.

The response is the stored row, with `Content-Type: application/json`. SQLite assigns `id` and `created_at`, which is UTC in the form `YYYY-MM-DD HH:MM:SS`:

```json
{"id": 1, "body": "hello", "created_at": "2026-01-31 09:30:00"}
```

| Status | When |
| --- | --- |
| `201` | The note was stored. |
| `400` | The JSON is invalid. |
| `415` | The `Content-Type` header is missing or not JSON. |
| `422` | `body` is missing or not a string. |
| `500` | A database error. |

The `400`, `415` and `422` bodies are plain text describing the problem, not JSON. The `500` body is the plain text `internal server error`.

No row is written unless the status is `201`.

### `GET /notes/{id}`

The response has the same JSON and `Content-Type` as the write.

| Status | When |
| --- | --- |
| `200` | The note exists. |
| `400` | `id` is not a 64-bit integer. |
| `404` | No note has this `id`. |
| `500` | A database error. |

The `400` body is plain text describing the problem, not JSON. The `404` body is empty. The `500` body is the plain text `internal server error`.

### Example

With the app running on its default address:

```sh
curl -i -X POST http://127.0.0.1:8080/notes \
  -H 'Content-Type: application/json' \
  -d '{"body": "hello"}'
curl -i http://127.0.0.1:8080/notes/1
```

Use the `id` from the `POST` response in place of `/notes/1`.

## CORS

The Flutter app in `app/` calls the family app straight from the browser, from another origin, so the browser needs CORS. Only origins listed in `FAMILY_APP_ALLOWED_ORIGINS` are allowed. It is a comma-separated list such as `http://localhost:5000,https://app.example.com`. Each entry must match the browser's `Origin` header exactly: scheme, host and port, with no trailing slash. Blank entries, entries with characters a header cannot hold, and `*` are skipped. Allowing any origin with `*` is not supported.

CORS comes from `tower-http`'s `CorsLayer`, the same layer the registry uses, on `/notes` and `/notes/{id}` only. It allows `GET` and `POST` with a `Content-Type` header, and lets the browser cache a preflight for 10 minutes.

| Request | Response |
| --- | --- |
| `OPTIONS` preflight to a note route from an allowed origin | `200` with `Access-Control-Allow-Origin` set to that origin, and the allowed methods and headers. |
| `OPTIONS` preflight to a note route from any other origin | `200` with no `Access-Control-Allow-Origin`, so the browser does not send the real request. |
| `GET` or `POST` to a note route from an allowed origin | The normal response, with `Access-Control-Allow-Origin` set to that origin. |
| `GET` or `POST` to a note route from any other origin | The normal response with no CORS headers; the browser withholds it from the page. |
| `/healthz` or any other path | No CORS headers. |

While the variable allows at least one origin, every note route response carries `Vary: origin, access-control-request-method, access-control-request-headers`. With it unset or blank, or when every entry is skipped, the app sends no CORS headers at all, `OPTIONS` on a note route gets `405`, and it prints a `family-app: no CORS` line to stderr on start.

```sh
FAMILY_APP_DATA_DIR=/tmp/family-data FAMILY_APP_ALLOWED_ORIGINS=http://localhost:5000 \
  cargo run -p family-app
```

CORS is not access control: any client that is not a browser can still call the endpoints. There is no authentication yet.

## Database

On start, before it listens, the app opens or creates `family.db` in `FAMILY_APP_DATA_DIR` and applies pending migrations (`family_app::db::open`). Migrations run through `diesel_migrations`. Each one runs once, in its own transaction, and Diesel records its version in the `__diesel_schema_migrations` table. A restart reuses the same file and data. Every pooled connection turns on foreign keys and waits up to 5 seconds for a locked database (`busy_timeout`).

Nothing was deployed while the app used sqlx, so a database with sqlx's `_sqlx_migrations` table is not supported: delete the file and let the app create it again.

### Adding a migration

Add a directory to `migrations/` named with the next number and a short description, holding `up.sql` and `down.sql`, for example `migrations/0002_add_tags/up.sql`. The number is the version Diesel records, and migrations run in its order. `embed_migrations!` embeds the files at compile time, and `build.rs` makes Cargo rebuild when `migrations/` changes. Update `src/schema.rs` (`diesel::table!`) to match, so the typed queries see the new schema.

Never edit or rename a migration that has shipped. Diesel keeps no checksum, so an edited migration is silently skipped on databases that already ran it, and a renamed one runs again.

Migration 1 (`migrations/0001_create_notes/up.sql`) creates the one table:

```sql
notes(id INTEGER PRIMARY KEY, body TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP)
```

## The image

Build from the repo root, because the Cargo workspace files live there:

```sh
docker build -f family-app/Dockerfile -t family-ai-family-app .
docker run --rm -p 127.0.0.1:8080:8080 family-ai-family-app
```

The image is for production only: the build stage compiles the family app with the Rust image named in the Dockerfile, and the final stage holds only the binary on `debian:trixie-slim`. A new workspace crate needs no change to the Dockerfile; its `members` stage works as in `registry/Dockerfile`, whose header explains it.

The image listens on `0.0.0.0:8080` inside the container (`FAMILY_APP_ADDR`) and runs as UID 10001. It sets `FAMILY_APP_DATA_DIR=/data`, and `/data` is owned by UID 10001, so the container starts with no other flags. There is no volume, so the database is lost with the container unless you mount one at `/data`. A named volume takes the ownership of `/data` from the image; a host bind mount at `/data` must be writable by UID 10001. `docker stop` sends SIGTERM, and the app, which runs as PID 1, stops cleanly.

## Tests

```sh
cargo test --locked -p family-app
```

`tests/health.rs`, `tests/notes.rs` and `tests/cors.rs` send requests straight into the router, the latter two against a real database. `tests/storage.rs` opens databases in fresh temp directories. `tests/binary.rs` starts the built binary and checks its startup errors, `GET /healthz`, a note written and read back over the socket, and that `FAMILY_APP_ALLOWED_ORIGINS` turns CORS on. CI runs them as part of the workspace-wide `cargo test --locked` in the `tests` job, in the dev container image.
