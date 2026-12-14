#!/usr/bin/env bash
# SessionStart hook for Claude Code on the web.
# Sets up a cloud session with the same tools as the dev container:
# - installs the gps-skills Claude Code plugin that settings.json enables, since
#   cloud sessions do not install enabled plugins; a failure there only warns;
# - installs a pinned, checksum-checked mise into ~/.local/bin;
# - installs the tools pinned in mise.toml, from the URLs and checksums in mise.lock,
#   except bats;
# - installs bats from a git checkout of its pinned commit, because cloud sessions
#   cannot download GitHub's archive of its tag; a failure there only warns;
# - installs the Rust toolchain that rust-toolchain.toml names, through rustup;
# - puts the tools' bin directories and bats on PATH for later commands, and sets
#   mise.toml's [env] variables, in a marked block of CLAUDE_ENV_FILE;
# - installs the lefthook git hooks;
# - fetches crates and builds the workspace, tests included, so cargo test starts
#   from a warm cache;
# - fetches the Flutter app's packages.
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

# mise itself. The checksums are those in the release's SHASUMS256.txt.
MISE_VERSION=2026.12.7
MISE_SHA256_X64=76af7c63ab8c198f9a3e071839b6b3d1b68697d39e99b9af7d3b3c103abefc1d
MISE_SHA256_ARM64=c62afb6a98df20fb9c874c69df6deea0e22390a47e3f5360c1a8977741307740

# bats-core, installed from git (see below). Keep BATS_VERSION in step with
# http:bats in mise.toml. BATS_COMMIT is the commit the v${BATS_VERSION} tag points
# to (the tag is annotated, so this is the peeled commit, not the tag object).
BATS_VERSION=1.14.0
BATS_COMMIT=eb7f42f8d608ac693d7a4b67474f6714ea68cfc5

bin_dir="$HOME/.local/bin"
mise_bin="$bin_dir/mise"
export PATH="$bin_dir:$PATH"

if ! "$mise_bin" --version 2>/dev/null | grep -q "^${MISE_VERSION} "; then
  case "$(uname -m)" in
    x86_64 | amd64) mise_arch=x64; mise_sha256="$MISE_SHA256_X64" ;;
    aarch64 | arm64) mise_arch=arm64; mise_sha256="$MISE_SHA256_ARM64" ;;
    *) echo "session-start: unsupported architecture $(uname -m)" >&2; exit 1 ;;
  esac
  mkdir -p "$bin_dir"
  tmp="$(mktemp "$bin_dir/.mise.XXXXXX")"
  trap 'rm -f "$tmp"' EXIT
  curl -fsSL --retry 5 --retry-delay 2 --retry-all-errors \
    "https://github.com/jdx/mise/releases/download/v${MISE_VERSION}/mise-v${MISE_VERSION}-linux-${mise_arch}" \
    -o "$tmp"
  echo "${mise_sha256}  $tmp" | sha256sum -c --quiet -
  chmod 755 "$tmp"
  mv -f "$tmp" "$mise_bin"
  trap - EXIT
fi

# Install only what mise.lock pins: no version lookups, and every download is
# checked against the lockfile's checksum.
export MISE_LOCKED=1
mise trust --quiet "$PWD/mise.toml"
# bats is pinned in mise.toml as http:bats, an archive of its tag, which cloud
# sessions cannot download. Leave it out of mise here, in this hook and in later
# commands, and install it from a git checkout of its commit instead.
export MISE_DISABLE_TOOLS=http:bats
mise install --quiet

bats_prefix="${XDG_DATA_HOME:-$HOME/.local/share}/bats-core/${BATS_VERSION}"

# Installs bats into $bats_prefix and links it from $bin_dir. Fails closed: if the
# checkout is not BATS_COMMIT, nothing is installed. The caller only warns on
# failure, so the rest of setup still runs. errexit is off in a function called
# from `||`, so every step has its own `|| return 1`. The subshell body keeps the
# cleanup trap local.
install_bats() (
  if [ "$(readlink "$bin_dir/bats" 2>/dev/null)" = "$bats_prefix/bin/bats" ] \
    && [ "$("$bin_dir/bats" --version 2>/dev/null)" = "Bats ${BATS_VERSION}" ]; then
    return 0
  fi
  src="$(mktemp -d)" || return 1
  trap 'rm -rf "$src"' EXIT
  git -C "$src" init -q || return 1
  git -C "$src" fetch -q --depth 1 https://github.com/bats-core/bats-core.git \
    "$BATS_COMMIT" || return 1
  git -C "$src" checkout -q FETCH_HEAD || return 1
  # The integrity check: the checkout must be the pinned commit.
  head="$(git -C "$src" rev-parse HEAD)" || return 1
  if [ "$head" != "$BATS_COMMIT" ]; then
    echo "session-start: bats checkout is at $head, expected $BATS_COMMIT" >&2
    return 1
  fi
  rm -rf "$bats_prefix" || return 1
  "$src/install.sh" "$bats_prefix" >/dev/null || return 1
  ln -sfn "$bats_prefix/bin/bats" "$bin_dir/bats" || return 1
  "$bin_dir/bats" --version || return 1
)
install_bats || echo "session-start: bats not installed; the .lefthook/*.bats tests need it" >&2

# Put each tool's own bin directory on PATH, as the dev container's /usr/local/bin
# does. mise's shims would only work inside this repo, and the .lefthook/*.bats
# tests run lefthook and its tools in temporary repos elsewhere.
mise_paths="$(mise bin-paths | paste -sd: -)"
export PATH="$mise_paths:$PATH"

# mise.toml's [env] variables, such as FLUTTER_SUPPRESS_ANALYTICS, for this hook
# and later commands. Shims would have set them; bin directories do not.
command -v jq >/dev/null || { echo "session-start: jq is required" >&2; exit 1; }
mise_env="$(mise env --json)"
jq -e 'type == "object"' <<<"$mise_env" >/dev/null
mise_env_lines=()
while IFS= read -r -d '' name && IFS= read -r -d '' value; do
  if [[ ! "$name" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]]; then
    echo "session-start: unexpected variable name from mise env: $name" >&2
    exit 1
  fi
  export "$name=$value"
  mise_env_lines+=("$(printf 'export %s=%q' "$name" "$value")")
done < <(jq -j 'to_entries[] | select(.key != "PATH") | .key, "\u0000", (.value | tostring), "\u0000"' <<<"$mise_env")

# Later Bash commands in this session read CLAUDE_ENV_FILE. The hook owns the
# lines between its markers: each run removes its old block and appends a new one.
if [ -n "${CLAUDE_ENV_FILE:-}" ]; then
  touch "$CLAUDE_ENV_FILE"
  env_tmp="$(mktemp)"
  trap 'rm -f "$env_tmp"' EXIT
  # Drop a start-to-end block; keep an unterminated start marker and what follows.
  awk '
    $0 == "# >>> session-start.sh" { if (held) printf "%s", buf; held = 1; buf = $0 "\n"; next }
    held && $0 == "# <<< session-start.sh" { held = 0; buf = ""; next }
    held { buf = buf $0 "\n"; next }
    { print }
    END { if (held) printf "%s", buf }
  ' "$CLAUDE_ENV_FILE" >"$env_tmp"
  {
    echo "# >>> session-start.sh"
    # $PATH stays literal so it expands when the env file is sourced.
    # shellcheck disable=SC2016
    printf 'export PATH=%q:"$PATH"\n' "$mise_paths:$bin_dir"
    echo "export MISE_LOCKED=1"
    echo "export MISE_DISABLE_TOOLS=http:bats"
    if [ "${#mise_env_lines[@]}" -gt 0 ]; then
      printf '%s\n' "${mise_env_lines[@]}"
    fi
    echo "# <<< session-start.sh"
  } >>"$env_tmp"
  cat "$env_tmp" >"$CLAUDE_ENV_FILE"
  rm -f "$env_tmp"
  trap - EXIT
else
  echo "session-start: CLAUDE_ENV_FILE is not set; mise tools are not added to PATH for later commands" >&2
fi

lefthook install

# rustup reads rust-toolchain.toml and installs that toolchain and its components.
rustup toolchain install
cargo fetch --locked
cargo build --workspace --all-targets --locked

# Flutter publishes no Linux arm64 SDK, so mise installs it on x64 only.
if command -v flutter >/dev/null 2>&1; then
  (cd app && flutter pub get --enforce-lockfile)
fi
