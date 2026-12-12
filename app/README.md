# family-ai app

The front end, in Flutter: one codebase for the web, iPhone and Android. So far it is built and tested for the web only.

A person enters an email and a family name to create an account through the registry. The app then polls the account's status every 2 seconds and shows a waiting state until the family's Machine is ready or has failed. After 90 seconds without an answer it offers to keep waiting or go back to the form. Going back keeps what the person typed.

| File | What |
| --- | --- |
| `lib/registry_client.dart` | The registry client: the `createAccount` mutation and the `accountStatus` query, which asks only for `status` and `address`. |
| `lib/account_form.dart` | The form, its checks and its error messages. |
| `lib/waiting_view.dart` | The waiting, ready and failed states, and the polling. |

## Point it at a registry

The registry URL is set at build time, and defaults to `http://127.0.0.1:8080`, where `cargo run -p registry` listens. The app posts to `<url>/graphql`.

```sh
flutter run -d web-server --web-port=5000 --dart-define=REGISTRY_URL=http://127.0.0.1:8080
```

The browser calls the registry from another origin, so the registry must allow the app's origin. Start it with `REGISTRY_ALLOWED_ORIGINS=http://localhost:5000`, the origin the browser shows for the app; `registry/README.md`, "CORS", explains the variable. To create accounts, the registry also needs a Fly API, such as the Fly mock; `registry/README.md`, "Against a local Fly mock", shows how.

The dev container has the pinned Flutter, Chrome and chromedriver, on amd64 only (see `.devcontainer/README.md`).

## Checks

Run these in `app/`. The `app` job in `.github/workflows/devcontainer-ci.yml` runs the same ones.

```sh
flutter analyze
flutter test
flutter build web
```

`flutter test` runs the unit and widget tests in `test/`. The widget tests drive the app with a fake registry client (`test/fake_registry_client.dart`) and a short poll interval, so they need no registry. `test/registry_client_test.dart` checks the GraphQL requests against a mock HTTP client. Run one file with, for example, `flutter test test/waiting_test.dart`.

The integration test runs in Chrome and needs chromedriver running:

```sh
chromedriver --port=4444 &
flutter drive --driver=test_driver/integration_test.dart \
  --target=integration_test/smoke_test.dart -d web-server \
  --browser-name=chrome --web-browser-flag=--no-sandbox
kill %1
```

`--no-sandbox` is there because Chrome's sandbox needs privileges a container lacks. Only use it for this app's own pages.
