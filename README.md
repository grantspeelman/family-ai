# family-ai

```text
                         (  no smoke yet  )
                            ~    ~
                           _|=|_
             _____________|_____|_____________________________
            /                                                 \
           /             F  A  M  I  L  Y  -  A  I             \
          /_____________________________________________________\
           |   _____       _____       _____       _____       |
           |  |  |  |     |  |  |     |  |  |     |  |  |      |
           |  |--+--|     |--+--|     |--+--|     |--+--|      |
           |  |__|__|     |__|__|     |__|__|     |__|__|      |
           |                                                   |
           |  [ lint ]  [ tests ]  [ secret scan ]  [ CodeQL ] |
           |                 _______________                   |
           |      ___       |   NO ROOMS    |                  |
           |     [___]      |   YET. ONLY   |                  |
           |     |o_o|      |   SMOKE       |                  |
           |    /|___|\     |   DETECTORS.  |                  |
           |     _| |_      |      [o]      |                  |
___________|________________|_______________|__________________|______
```

> **Foreman bot:** "Rooms built: 0. Smoke detectors installed: lots.
> Doorman: extremely strict. Coffee machine: still in planning."

## What is this?

Mostly guardrails. The one thing to run is the [registry app](registry/README.md), a GraphQL scaffold with a single query.

family-ai is being built the careful way round: guardrails first, house second. So far that means a dev container, CI, secret scanning, changed-files checks, workflow safety rules, Dependabot and CodeQL. Every one of them is guarding a nearly empty building. The application code arrives in later PRs.

## Where to look

| If you want... | Read |
| --- | --- |
| The plan for the whole build | [first-build-pr-sequence.md](first-build-pr-sequence.md) |
| The house rules (for humans and agents) | [AGENTS.md](AGENTS.md) and [docs/conventions.md](docs/conventions.md) |
| A dev environment | [.devcontainer/README.md](.devcontainer/README.md) |
| Claude Code or Grok Build cloud | [docs/cloud.md](docs/cloud.md) |

## Local setup with mise

The dev container is still the main local environment. Cloud agents on Claude Code or Grok Build use the cloud setup in [docs/cloud.md](docs/cloud.md) instead of the container. To get the same tools on a machine without the container, use [mise](https://mise.jdx.dev). `mise.toml` pins the tools and `mise.lock` pins their downloads and checksums.

1. Install mise and activate it in your shell, so its tools are on `PATH`: see [Getting started](https://mise.jdx.dev/getting-started.html).
2. From the repo root, run `mise trust` (first use only), then `mise install`.
3. Run `lefthook install` to set up the git hooks. The hooks call `lefthook` and the tools it runs, so they need mise's tools on `PATH` when you commit; an activated shell or mise's shims directory on `PATH` covers that.

Rust is not installed by mise. Install [rustup](https://rustup.rs), then run `rustup toolchain install` from the repo root. rustup reads the pinned toolchain from `rust-toolchain.toml`.

mise does not cover Chrome and chromedriver for the Flutter web tests, or system packages such as sqlite, build-essential and pkg-config. Install those with your OS package manager. Flutter has no Linux arm64 SDK, so mise skips it there.

## Licence

[AGPL-3.0](LICENSE).
