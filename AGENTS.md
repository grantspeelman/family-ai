# AGENTS.md

This is the single entry point for coding agents, including Claude Code. Read it in full before changing anything.

Development should happen inside the dev container. `.devcontainer/README.md` explains how to start it.

family-ai is a public repo licensed under AGPL-3.0. There is no `CLAUDE.md`.

## Public repo: keep security concerns private

This rule is non-negotiable. Read it before writing any PR text or commit message.

PR titles and descriptions, commit messages, issues, comments, code, docs, and anything else others can see on GitHub are public.

Do not publish security concerns about the local environment. This includes credentials or tokens found on disk, how the dev container is set up or exposed, and weaknesses in local tooling or config. Tell the user in the session and let them decide what, if anything, to publish.

## Delegate implementation and review

The primary agent must coordinate all repository changes and delegate implementation to sub-agents. This includes code, documentation, and configuration.

A sub-agent who did not implement the changes must review them. Address all review findings before the work is complete.

Keep pull request titles and descriptions simple and high level. Add a Mermaid diagram where it helps explain the change.

## Writing agent and skill instructions

Write the outcome, the rules and what isn't obvious, not how to do it. If you worked something out without much effort, a capable agent will too, so leave it out. Don't name commands, flags, tools or URLs: they go stale, and naming them stops the agent from using a better way when one appears. Keep:

- goals and the standard for done;
- hard rules and security boundaries, as conditions that must hold;
- hard-won gotchas, as one-line facts;
- the contracts between agents (headings, verdict lines, file paths, labels, the repo's own gate scripts), exactly.

## Software factory

`/factory` (`.claude/skills/factory/SKILL.md`) takes a feature through spec, build, reviews and approval to a merged PR. These are standing decisions. Change them only with the owner's agreement.

- **Auto-merge is intentional.** APPROVE, every check the base branch's rules require passing (with `ci` green) and a clean allowed-paths check merge with no human gate. The factory runs inside the dev container, which is the boundary for code that runs locally. Don't add a human merge gate because a scanner or reviewer suggests one. Answer such findings by pointing to this decision. Do fix any bypass of the trusted-input filter or the allowed-paths check.
- **Least-privilege token.** The factory needs one token, `GH_TOKEN`, a fine-grained token for this repo only. It keeps its state on the repo's issues, with labels and its own comments. Prefer designs that need no new permission: for example, a cancelled `ci` goes to needs-human instead of needing Actions write. Setup is in `.devcontainer/README.md`, "GitHub token".
- **Dependabot lane.** `/factory dependabot` reviews Dependabot PRs and auto-merges patch and minor bumps; a major update of a direct dependency goes to a human. It runs daily from a Claude Code cloud scheduled task and uses `gh api` REST only.

## Where things are

| Path | What |
| --- | --- |
| `first-build-pr-sequence.md` in the repo root | The overall PR sequence and its working notes. |
| `Cargo.toml`, `Cargo.lock` | The Cargo workspace for the Rust code. Add each new crate to `members`, the only list of members; `registry/Dockerfile` and `family-app/Dockerfile` need no change. |
| `app/` | The Flutter front end for web, iPhone and Android. `app/README.md` explains it. |
| `e2e/` | The end-to-end suite: a test-only crate whose harness starts the Fly mock, registry and family app, and a test that runs the Flutter app in Chrome against them. `e2e/README.md` explains it. |
| `family-app/` | The family app: the Rust service that runs on each family's Machine, with SQLite on its volume. `family-app/Dockerfile` builds its production image. `family-app/README.md` explains it. |
| `fly-mock/` | The Fly mock: a local stand-in for Fly's Machines API, so local dev and CI need no Fly token. `fly-mock/README.md` explains it. |
| `registry/` | The registry app: a Rust GraphQL API. `registry/README.md` explains it. |
| `.devcontainer/` | The dev container. `.devcontainer/README.md` explains it. |
| `.claude/skills/factory/` | The `/factory` skill: the orchestrator of the software factory. Its `SKILL.md` has the loop and the commands; its scripts are the stage changes and the allowed-paths checks, each with a Dependabot version. |
| `.claude/agents/` | The factory's subagents, one file per loop step. |
| `.claude/hooks/`, `.claude/settings.json` | The SessionStart hook for Claude Code on the web, and the settings that register it. It installs the mise tools, fetches crates and builds the workspace. It does nothing outside a cloud session. |
| `.env.example` | Names of host environment variables the container reads, without values. Real `.env` files are gitignored and never committed. |
| `mise.toml`, `mise.lock` | Dev tool pins for [mise](https://mise.jdx.dev), and the lockfile with their download URLs and checksums. Keep the versions in step with `.devcontainer/Dockerfile`. |
| `rust-toolchain.toml` | The Rust toolchain that rustup installs for this repo. |
| `lefthook.yml` | Git hook configuration for secret scans and changed-files checks before each commit. |
| `.lefthook/` | Helper scripts the hook calls and tests of the hook. |
| `.github/workflows/` | CI workflows. Follow the [workflow safety rules](docs/conventions.md#workflow-safety). `.github/dependabot.yml` configures Dependabot version updates. |
| `docs/README.md` | What belongs in `docs/` and what may be committed there. |
| `docs/github-settings.md` | GitHub settings the owner applies by hand. |

## Running the checks

Write tests first, following TDD, and run the tests for the code you change. Keep checks focused on the task. Do not run the whole test suite for a sanity check or lint every file.

### On commit

`lefthook.yml` defines the pre-commit checks: secret scans, plus lints for the files you stage. The Rust lints check the whole workspace, not just staged files, so fix every finding before committing. `cargo fmt --all` applies the formatting. Run `cargo deny --locked check` from the repo root to check dependencies by hand.

`.devcontainer/postStartCommand.sh` installs lefthook into `.git/hooks`. Commits made inside the dev container run the hook. Commits outside it skip the hook.

Never bypass the hook with `--no-verify`. If it blocks a commit, fix the finding. Every allowlist entry needs a written reason.

### Coverage, locally

Workspace line coverage is 100%, and new code must keep it there: every line runs under test, with no exclusions, no `#[coverage(off)]` and no nightly features. CI's `coverage` job fails on any uncovered line. Cover an error path with a test that reaches it, or restructure code no test can reach rather than leave it uncovered.

The dev container has `cargo-llvm-cov`, so you can run CI's coverage check before pushing. Like CI, it runs the ignored end-to-end tests too, Chrome included (`e2e/README.md`):

```sh
cargo llvm-cov --workspace --locked --fail-under-lines 100 -- --include-ignored
```

A run without the ignored end-to-end tests stays below 100%: the e2e harness and the services' end-to-end paths only run in those tests.

The pre-commit hook does not run it. What isn't obvious:

- The total counts every function and closure on its own: a closure that never runs, such as a `map_err` for an error no test reaches, is an uncovered line even when the line around it runs.
- A generic function counts as its best single instantiation, and a library function as its best single build (unit tests and integration tests build the crate separately), so one of them must run every line.
- A process killed with SIGKILL writes no coverage; stop binaries under test with SIGTERM.

### On the PR

CI runs every test and lint job, including checks the hook does not cover.

The `ci` job in `.github/workflows/devcontainer-ci.yml` is the single required CI job; the owner also requires code scanning's `CodeQL` check. When a PR adds a CI job, add it to `ci`'s `needs:`. See [docs/github-settings.md](docs/github-settings.md) for owner setup.
