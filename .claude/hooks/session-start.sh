#!/usr/bin/env bash
# SessionStart hook for Claude Code on the web.
# Sets up a cloud session with the same tools as the dev container:
# - installs the gps-skills Claude Code plugin that settings.json enables, since
#   cloud sessions do not install enabled plugins; a failure there only warns;
# - then runs the shared cloud setup, which installs pinned mise, the locked
#   mise tools, bats, the Rust toolchain and lefthook, writes PATH and mise env
#   into CLAUDE_ENV_FILE, fetches crates, builds the workspace and fetches the
#   Flutter app's packages.
# Does nothing outside a cloud session, where the dev container covers setup.
# Safe to run more than once: each step skips work that is already done.
set -euo pipefail

if [ "${CLAUDE_CODE_REMOTE:-}" != "true" ]; then
  exit 0
fi

cd "${CLAUDE_PROJECT_DIR:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)}"

# Cloud sessions don't install the plugins that settings.json enables, so install
# gps-skills here, first, so a later failure cannot skip it. User scope keeps the
# committed project settings unchanged, and --marketplace adds the marketplace
# first when it is missing. Rerunning it is a no-op once the plugin is installed.
# stdin is closed so the CLI cannot read the hook's input, and its progress goes
# to stderr because a SessionStart hook's stdout is added to the session context.
if command -v claude >/dev/null 2>&1; then
  claude plugin install gps-skills --marketplace grantspeelman/skills --scope user </dev/null >&2 \
    || echo "session-start: gps-skills plugin not installed" >&2
else
  echo "session-start: claude CLI not found; gps-skills plugin not installed" >&2
fi

hook_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_from_hook="$(cd "$hook_dir/../.." && pwd)"
setup="$repo_from_hook/scripts/cloud-setup.sh"
if [ ! -f "$setup" ]; then
  setup="$PWD/scripts/cloud-setup.sh"
fi

export CLOUD_SETUP_PLATFORM=claude
export CLOUD_SETUP_PHASE=all
export CLOUD_SETUP_LOG_PREFIX=session-start
export CLOUD_SETUP_ROOT="$PWD"
exec bash "$setup"
