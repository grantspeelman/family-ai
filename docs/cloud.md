# Cloud setup

Cloud agents on Claude Code or Grok Build do not enter the dev container. They use the shared cloud setup so a session can run the same local checks the container provides: pinned mise tools, Rust, lefthook, cargo and Flutter.

Local work still happens inside the dev container. See [.devcontainer/README.md](../.devcontainer/README.md).

## What each platform runs

| Platform | Entry | What it does |
| --- | --- | --- |
| Claude Code on the web | `.claude/hooks/session-start.sh`, registered in `.claude/settings.json` | Runs only in a cloud session. Installs the gps-skills plugin, then the shared setup. Writes tool paths into the session environment file. |
| Grok Build | `.cursor/environment.json` | Grok uses `.cursor/environment.json` for the cloud environment. `baseInstall` runs the shared toolchain setup, including chromedriver matching the image Chrome, and puts tool bins on the default path. `install` fetches crates, builds the workspace, fetches Flutter packages when Flutter is present, and installs lefthook. `start` is empty. |

The shared script is `scripts/cloud-setup.sh`. It is safe to rerun. Flutter has no Linux arm64 SDK, so Flutter steps are skipped there. Grok later login shells pick up the mise environment from a system profile file.

`scripts/cloud-setup.bats`, `.claude/hooks/session-start.bats` and `.cursor/grok-setup.bats` test this with shimmed commands and no network.

## gps-skills

Claude cloud sessions do not install plugins that project settings enable, so the SessionStart hook installs gps-skills. Grok Build cannot install a Claude plugin from `.claude/settings.json`. That plugin is owner setup on Grok: install it in the Grok environment if a session needs it. Do not vendor gps-skills into this repo.

## Factory on Grok

Grok reads `.claude/skills` and `.claude/agents`. Factory agent files keep the `opus` and `sonnet` model aliases so Claude Code keeps its split. When those aliases are unavailable, Grok uses the session model.

`/factory setup` accepts `GH_TOKEN` or the session's existing GitHub login. Grok cloud does not require `GH_TOKEN`.

The Dependabot lane still uses the GitHub REST API only. It can run from a Claude Code cloud scheduled task or a Grok Build Automation.
