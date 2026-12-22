# Family AI — First Build: PR Sequence

*Last updated 14 December 2026.*

Breaks the account-to-VM skeleton spec into a numbered sequence of PRs for agentic development, with tooling and testing built in from the start rather than bolted on.

## PR 0 — Foundation

Single dev container (not separate per-service containers) holding the full toolchain: Rust plus whatever the registry app's stack needs, all able to run and talk to each other over localhost. No attempt to mimic production's separate Firecracker isolation here — this is purely for a fast agentic dev loop.

Also in PR 0:

- Claude agent harness basics (AGENTS.md or equivalent, repo conventions).
- Written conventions and baseline principles for Claude to follow through the rest of the build.
- A pre-commit hook that **blocks the commit outright on failure**, scoped to **changed files only** (lint, tests, duplication/complexity checks on what changed). CI runs the full suite separately as the real gate before merge — the hook is a fast local check, not a substitute for CI.

**Working principles captured here** (apply throughout the build, not just PR 0):

- Every PR starts from a short written spec or checklist Claude confirms it understands before touching code.
- Decide per PR whether it needs a close human read or a skim, and size the PR accordingly (see working notes below).
- Claude runs tests itself and shows they pass before marking a PR done — the pre-commit hook backs this up automatically rather than relying on memory.
- Keep PRs small enough that Rust's slow compile times don't turn the test-fix-retest loop painful for the agent.

**Public repo hygiene** (the repo is public from the first commit, so history is public too):

- Make the AGPL-3.0 `LICENSE` file part of the first commit.
- Secret scanning in the pre-commit hook (gitleaks or similar), plus GitHub secret scanning with push protection switched on.
- No real Fly token or API key in GitHub Actions. CI runs against the Fly mock, so it never needs one.
- Fork PRs: CI workflows must not run untrusted code with secrets available.
- Dependabot (`.github/dependabot.yml`) and CodeQL (GitHub default setup). The repo settings and the free-for-public-repos evidence are in `docs/github-settings.md`.
- Decide which project docs get committed. Architecture docs are fine if you are happy sharing them; keep pricing and positioning out of the repo (the rule is in [docs/conventions.md](docs/conventions.md#what-goes-in-the-repo)).

## PR sequence

| # | PR | Notes |
| --- | --- | --- |
| 1 | Scaffold the registry app | Done (merged). Empty GraphQL schema, deployable. No logic yet. |
| 2 | Workspace tooling | Done (merged). Linting, duplication detection, complexity detection, a 100% workspace line-coverage floor that every PR must keep (#142), a dependency license check against the AGPL-compatible allowlist, wired into CI. Split into #45–#49, one job per tool. |
| 3 | Account creation mutation | Done (merged). Minimal — email and family name, stored in the registry's own metadata store. No Fly integration yet. |
| 4 | Fly mock service | Done (merged). Imitates the create-app, create-volume, create-Machine endpoints. Actually boots the real family Rust app as its "Machine" and hands back its address. No Firecracker — API shape only. Split into #50, #54 and #59: the crate skeleton, the API endpoints, then wiring it to actually spawn the family app. |
| 5 | Fly integration on the registry | Done (merged). Account creation calls the mock's API to create the family's app, volume and Machine. Swapping the mock for real Fly later shouldn't change this code, only the base URL. |
| 6 | Scaffold the Rust family app | Done (merged). Boots, connects to SQLite on its volume, runs migrations, creates the table. |
| 7 | Family app tooling | Folded into PR 2. The tooling is workspace-wide, so the family app is covered when it joins the workspace. |
| 8 | Round-trip endpoint | Done (merged). Write a row, read it back — real proof of the database round trip, not a hello-world reply. |
| 9 | End-to-end test suite | Lands after PRs 10 and 11. The Flutter app, registry, mock and family app together, asserting the full chain end to end. Starts with the e2e setup (#53), then #62. |
| 10 | Front end: form and waiting state | Done (merged). Account creation form, waiting state while the Machine boots. Preceded by the Flutter skeleton PR (#83). Also adds registry CORS. Tested with widget tests using fake clients. Issue #84. |
| 11 | Front end: direct handoff | Done (merged). Once ready, talks directly to the family app's address (not proxied through the registry) and shows the real response. Also adds family app CORS. Tested with widget tests using fake clients. Issue #85. |
| 12 | Persistence re-check | After an idle period (an hour or more), re-run the registry flow and confirm the earlier row is still on the volume. Split into #143 (boot timing) and #144 (scheduled persistence re-check), both after #62. |

**Build order.** PR numbers stay stable, so they no longer give the build order. The front end comes before the end-to-end suite, and PR 9 lands after PRs 10 and 11. The Flutter skeleton (#83), PR 10 (#84) and PR 11 (#85) have landed. The rest of the first build runs as the e2e setup (#53), then #62, then #142, #143 and #144.

**PR 12 addition — boot timing.** Record cold boot time end to end (app create → volume attach → Machine start → app ready) and Rust family app startup time as metrics logged in the e2e harness (#143), rather than a tight blocking gate. The architecture notes (not in this repo) flag this as genuinely unmeasured — Firecracker itself boots in roughly 125 milliseconds, but the rest of the path (disk attach, mount, app start, migrations) has no real numbers yet. Assert only a generous sanity ceiling in CI for now (e.g. under 5 seconds, not 500 milliseconds) so a real regression still fails the build without chasing CI noise. Once real numbers exist, tighten the threshold with data instead of a guess.

Real Fly credentials swap in after this list, as a later step — not part of the twelve.

## Factory backlog for PRs 2–12

PRs 2–9 were queued for the factory as issues #45–#62, labelled `factory:backlog`. All are done except #53 and #62, which are still in `factory:backlog`. The Flutter skeleton and PRs 10 and 11 are issues #83–#85, all now done. PR 12 is #143 and #144, and the 100% coverage job is #142. Each spec opens with a Goal; if its details go stale, the Goal governs. `/factory next` takes the lowest-numbered unblocked issue, so several sessions can run in parallel.

**Decisions:**

- Tooling is workspace-wide and set up once. PR 7 is folded into PR 2.
- clippy + rustfmt and `cargo-deny` are strict gates and block feature work. Coverage is a strict gate too: workspace line coverage is 100%, and every PR must keep it (#142). Duplication and complexity fail only past generous thresholds and run alongside feature work. Tighten them later with real data.
- Plumbing is split from logic. Crate skeletons, dependency additions and CI wiring land in small PRs a human skims and merges. Each crate skeleton also widens the factory's allowed paths for that crate's `src/`, `tests/` and README, plus `migrations/*.sql` for apps with a database, so follow-up jobs stay inside them.
- API contracts and data handling stay in small PRs that get a close human read. The approver escalates them.
- One SQLite stack for the workspace: Diesel with `diesel_migrations` and a `deadpool-diesel` pool, on bundled SQLite, with each migration as `up.sql` and `down.sql` under each app's `migrations/`. It replaced `sqlx`, which pinned an old bundled SQLite and lagged on the fix for RUSTSEC-2026-0459. Diesel also checks queries against `schema.rs` at compile time.
- Accounts take an email and a family name. The email is unique, ignoring letter case. Keycloak is the planned identity provider and comes later; the account store is shaped so its subject id can take over the identity. Until auth exists, the polling query `accountStatus` returns only status and address, never personal data.
- The notes endpoints use a per-Machine shared bearer token as the interim auth until Keycloak. Keycloak tokens can come later on top. #127 does the family app side, and #148 the registry side.
- The registry does not keep the token. It generates it, hands it over and discards it. If it needs the token again, it rotates it.
- The token reaches the Machine as a Fly secret, not as plain Machine env, because Fly's API returns env in plain text.
- The front end comes before the end-to-end suite. #84 is blocked by #83, #60 and #61. #85 is blocked by #84.
- The e2e setup (#53) was blocked by #84, #85, #58, #59, #50 and #51. All of them are closed, so #53 is now unblocked. It lands after PR 11.
- #53 was re-specced. Its Chrome test always covers the form, the waiting state and the direct handoff. It owns the harness, the registry-to-Fly-mock wiring and teardown.
- #53 is human-merged, because it adds a CI job and widens the allowed paths.
- #62 follows #53 and uses its harness. #62 was trimmed to an API-level round trip, with exact contract checks and step-by-step failure messages.
- PR #82, the backend-only e2e skeleton, was closed unmerged.
- Once the e2e setup lands, the end-to-end suite will run on every PR as part of the required `ci` check.
- Until the e2e setup lands, nothing tests a real browser making the cross-origin calls.
- The front end is Flutter (Dart). One codebase serves the SPA web app and the iPhone and Android apps.
- #84 and #85 test with widget tests using fake clients. #83 keeps its own Chrome smoke test, which uses no real services.
- The Chrome `integration_test` against the real registry, Fly mock and family app comes with the e2e setup (#53). It runs with `flutter drive` and chromedriver. The same tests can later run on iOS and Android simulators.
- CI builds and tests the web target only for now, on Linux in the dev container image. Android (emulator) and iOS (macOS runner) builds come later.
- The Flutter app lives in a new top-level `app/` directory, outside the Cargo workspace. A skeleton PR comes first. It adds the Flutter SDK to the dev container, an `app` CI job in `ci`'s `needs:`, and widens the factory allowed paths to Dart files in `app/lib`, `app/test` and `app/integration_test`, plus `app/README.md`. It is human-merged, like the crate skeletons.
- The Flutter app's third-party packages get a license check in CI, against the same allowlist `cargo-deny` uses. That is #149.
- The skeleton is #83, the first front-end job. PR 10 builds on it, and PR 11 builds on PR 10.
- PR 12 is two jobs, both blocked by #62: boot timing (#143) and the persistence re-check (#144). #144 is a scheduled workflow outside the required `ci` check, and it is human-merged because it adds a workflow.
- The 100% coverage job moved from #70 to #142. #70 was closed as a duplicate, and its PR #119 was closed as stale. #142 is blocked by #62, so it runs against the final crate set. The e2e crate counts, with no exclusions. If the e2e crate's `#[ignore]` tests can't be counted toward coverage, the factory's build stage stops and reports to a human instead of adding exclusions.

| Issue | Job | From PR | Blocked by | Review | Status |
| --- | --- | --- | --- | --- | --- |
| #45 | clippy + rustfmt gate | PR 2 | — | skim | done |
| #46 | cargo-deny gate | PR 2 | — | skim | done |
| #47 | coverage gate | PR 2 | — | skim | done |
| #48 | duplication gate | PR 2 | — | skim | done |
| #49 | complexity gate | PR 2 | — | skim | done |
| #50 | Fly mock crate skeleton | PR 4 | #45, #46 | skim | done |
| #51 | family app crate skeleton | PR 6 | #45, #46 | skim | done |
| #52 | registry dependencies | PRs 3, 5 | #50 | skim | done |
| #53 | end-to-end setup: harness, wiring, teardown, Chrome test | PR 9 | #50, #51, #84, #85, #58, #59 | close read | open, unblocked |
| #54 | Fly mock: create app, volume, Machine | PR 4 | #50 | close read | done |
| #55 | family app: SQLite on its volume | PR 6 | #51 | close read | done |
| #56 | registry: account store | PR 3 | #52 | close read | done |
| #57 | registry: Fly API client | PR 5 | #52, #54 | skim | done |
| #58 | family app: round-trip endpoint | PR 8 | #55 | close read | done |
| #59 | Fly mock starts the family app | PR 4 | #54, #55 | close read | done |
| #60 | registry: createAccount mutation | PR 3 | #56 | close read | done |
| #61 | registry: account provisioning | PR 5 | #60, #57 | close read | done |
| #62 | end-to-end: API-level round trip | PR 9 | #53, #61, #59, #58 | skim | open, blocked by #53 |
| #83 | Flutter app skeleton | Before PR 10 | — | close read | done |
| #84 | front end: form and waiting state, registry CORS | PR 10 | #83, #60, #61 | close read | done |
| #85 | front end: direct handoff, family app CORS | PR 11 | #84 | close read | done |
| #142 | 100% workspace line coverage, gated | PR 2 | #62 | close read | open |
| #143 | boot timing in the e2e harness | PR 12 | #62 | skim | open |
| #144 | scheduled persistence re-check | PR 12 | #62 | close read | open |

The same dependencies as a graph. An arrow points from a job to the job it blocks. Done jobs are grey.

```mermaid
flowchart LR
    i45["#45 clippy + rustfmt"]
    i46["#46 cargo-deny"]
    i47["#47 coverage"]
    i48["#48 duplication"]
    i49["#49 complexity"]
    i50["#50 Fly mock skeleton"]
    i51["#51 family app skeleton"]
    i52["#52 registry deps"]
    i53["#53 end-to-end setup"]
    i54["#54 Fly mock endpoints"]
    i55["#55 family app SQLite"]
    i56["#56 account store"]
    i57["#57 Fly API client"]
    i58["#58 round-trip endpoint"]
    i59["#59 mock starts family app"]
    i60["#60 createAccount"]
    i61["#61 account provisioning"]
    i62["#62 API round trip"]
    i83["#83 Flutter skeleton"]
    i84["#84 form and waiting state"]
    i85["#85 direct handoff"]
    i142["#142 100% coverage"]
    i143["#143 boot timing"]
    i144["#144 persistence re-check"]

    i45 --> i50
    i46 --> i50
    i45 --> i51
    i46 --> i51
    i50 --> i52
    i50 --> i53
    i51 --> i53
    i50 --> i54
    i51 --> i55
    i52 --> i56
    i52 --> i57
    i54 --> i57
    i55 --> i58
    i54 --> i59
    i55 --> i59
    i56 --> i60
    i60 --> i61
    i57 --> i61
    i53 --> i62
    i61 --> i62
    i59 --> i62
    i58 --> i62
    i83 --> i84
    i60 --> i84
    i61 --> i84
    i84 --> i85
    i84 --> i53
    i85 --> i53
    i58 --> i53
    i59 --> i53
    i62 --> i142
    i62 --> i143
    i62 --> i144

    classDef done fill:#e6e6e6,stroke:#999,color:#555
    class i45,i46,i47,i48,i49,i50,i51,i52,i54,i55,i56,i57,i58,i59,i60,i61,i83,i84,i85 done
```

Real Fly needs a later job that waits for a Machine to start, since real Fly returns `created` from create-Machine.

## Hardening and follow-ups

These jobs came out of reviews and are not part of the twelve PRs. `/factory next` takes the lowest-numbered open, unblocked `factory:backlog` issue. #53 goes first. The follow-ups other than #148 are unblocked now, so they run alongside or after #53. Once #53 merges, #62 takes priority again, because it has the lower number. #142–#144 are blocked by #62, so they wait for it. Once #62 merges, they come after any open follow-up numbered below #142, and before #146, #148 and #149. #148 is blocked by #127, so it waits for #127 to merge.

| Issue | Job | Blocked by | Review | Status |
| --- | --- | --- | --- | --- |
| #108 | registry: check the Fly client's request paths and methods against the OpenAPI snapshot | — | skim | open |
| #109 | registry: share one stub server between the registry's test files (partly done: `tests/common` has a stub, `fly_client.rs` still has its own) | — | skim | open |
| #110 | registry: pin the panic reason in the contract test's misnamed-field negative test | — | skim | open |
| #113 | registry: cap concurrent account provisioning at 3, `PROVISIONING_BUSY` | — | close read | open |
| #114 | registry: at most 5 accounts in total, `ACCOUNT_LIMIT_REACHED` | — | close read | open |
| #115 | registry: rate-limit `createAccount` per client IP, `RATE_LIMITED` | — | close read | open |
| #116 | registry: limit GraphQL depth, complexity and request size | — | close read | open |
| #117 | registry: bound the startup tests' wait | — | skim | open |
| #118 | registry: README gaps for the account store | — | skim | open |
| #126 | tidy-ups from the family app image job | — | skim | open |
| #127 | family app: authenticate the notes endpoints | — | close read | open |
| #146 | CI: skip jobs a pull request does not touch | — | close read | open |
| #148 | registry: give each Machine its access token as a Fly secret, with Fly mock secrets support | #127 | close read | open |
| #149 | app: gate Flutter package licenses in CI | — | close read | open |

The owner settled #127's three decisions on 15 December 2026, so it is back in `factory:backlog`. They are listed under [Decisions](#factory-backlog-for-prs-212). #148 is the registry side of the same decisions.

#146 is human-merged, because it changes `.github/workflows/`. #149 is human-merged too, because it adds a CI job.

## Working notes: sizing and splitting PRs

Before starting a PR that bundles several pieces of work, pause and break it down live rather than pre-deciding the exact cut up front. PRs 2 and 4 were broken down this way into the factory jobs above.

Size each resulting PR by how much of Gman's attention it actually needs, not by a fixed line count:

- Boilerplate-heavy, low-judgement work (scaffolding, generated tooling config) can run bigger — it's skimmed, not read closely.
- Anything with real judgement calls — API contracts, data handling, security-adjacent code — stays small enough to read closely, line by line.

This rule applies as a standing step throughout the build, not just at the two bundles already broken down (PR 2 and PR 4).

## Open questions

| Question | Why it matters | Who can answer | Blocks |
| --- | --- | --- | --- |
| Should outside contributions need a CLA (or similar)? | Without one, the copyright holder cannot easily relicense or dual-license later, and App Store distribution of the native clients gets harder. | Owner | Accepting the first outside contribution |

## Licensing

**Leaning towards AGPL-3.0, not yet final.** It is genuinely open source, and its network clause means anyone modifying it and running it as a service must offer their users the source. It does not stop a competitor running an unmodified public clone. O'Saasy and FSL were considered and set aside for now: both are source-available rather than open source, and both are less established.

**Dependency license gate.** An agent will add whatever dependency makes the tests pass without considering its license, so the check is mechanical rather than remembered:

- Permissive licenses (MIT, Apache-2.0, BSD, ISC, public domain such as SQLite) are fine.
- Disallow GPL-2.0-only, proprietary libraries, and source-available licenses with usage restrictions (SSPL, BSL, Elastic, FSL, O'Saasy).
- `cargo-deny` with a license allowlist covers every crate in the workspace, in CI and in the pre-commit hook when dependencies change. Added in PR 2 (#46).
- #149 adds a CI check of the Flutter app's third-party packages against the same allowlist.
- Dev tooling (linters, coverage, CI) is not linked into shipped code, so it is out of scope for the gate.

**Also decided to track:**

- A `LICENSE` file goes into the repo in PR 0 once the license is confirmed.

**Open question:** a CLA, to be settled before the first outside contribution. It is in [Open questions](#open-questions).

## Change log

- 1 November 2026: last revision before this log.
- 14 December 2026: Marked PRs 2–6, 8, 10 and 11 done. Split PR 12 into #143 and #144. Moved the coverage job from #70 to #142, after #62. Added a Status column and greyed done jobs in the graph. Added the hardening and follow-ups table. Put #127 on hold pending owner decisions. Added open questions.
- 15 December 2026: Added #146 (CI path filtering) to the follow-ups. Settled #127's token decisions and moved it back to backlog. Added #148 and #149. Deferred the CLA until before the first outside contribution. Replaced the Flutter license open question with #149.
