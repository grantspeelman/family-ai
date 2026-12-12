#!/usr/bin/env bash
# SessionStart hook for Claude Code on the web.
# Sets up a cloud session with the same tools as the dev container:
# - installs a pinned, checksum-checked mise into ~/.local/bin;
# - installs the tools pinned in mise.toml, from the URLs and checksums in mise.lock,
#   except bats;
# - installs bats from a git checkout of its release tag, checked against a pinned
#   commit, because cloud sessions cannot download GitHub's archive of the tag;
# - installs the Rust toolchain that rust-toolchain.toml names, through rustup;
# - puts the tools' bin directories and bats on PATH for later commands, and sets
#   mise.toml's [env] variables, through CLAUDE_ENV_FILE;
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
# bats is pinned in mise.toml as http:bats, an archive of its tag that GitHub
# serves cloud sessions a 403 for. Leave it out of mise here, in this hook and in
# later commands, and install it from a git checkout of the tag instead.
export MISE_DISABLE_TOOLS=http:bats
mise install --quiet

if ! bats --version 2>/dev/null | grep -qx "Bats ${BATS_VERSION}"; then
  bats_prefix="${XDG_DATA_HOME:-$HOME/.local/share}/bats-core/${BATS_VERSION}"
  bats_src="$(mktemp -d)"
  trap 'rm -rf "$bats_src"' EXIT
  git clone --quiet --depth 1 --branch "v${BATS_VERSION}" \
    https://github.com/bats-core/bats-core.git "$bats_src"
  # The integrity check: the checkout must be the pinned commit, so a moved tag
  # or a tampered clone fails the hook instead of installing.
  bats_head="$(git -C "$bats_src" rev-parse HEAD)"
  if [ "$bats_head" != "$BATS_COMMIT" ]; then
    echo "session-start: bats v${BATS_VERSION} is at $bats_head, expected $BATS_COMMIT" >&2
    exit 1
  fi
  rm -rf "$bats_prefix"
  "$bats_src/install.sh" "$bats_prefix" >/dev/null
  ln -sfn "$bats_prefix/bin/bats" "$bin_dir/bats"
  rm -rf "$bats_src"
  trap - EXIT
  bats --version
fi

# Put each tool's own bin directory on PATH, as the dev container's /usr/local/bin
# does. mise's shims would only work inside this repo, and the .lefthook/*.bats
# tests run lefthook and its tools in temporary repos elsewhere.
mise_paths="$(mise bin-paths | paste -sd: -)"
export PATH="$mise_paths:$PATH"
# mise.toml's [env] variables, such as FLUTTER_SUPPRESS_ANALYTICS, for this hook
# and later commands. Shims would have set them; bin directories do not.
mise_env_lines=()
while IFS= read -r line; do
  mise_env_lines+=("$line")
done < <(mise env -s bash | grep -v '^export PATH=')
for line in "${mise_env_lines[@]}"; do
  eval "$line"
done

# Later Bash commands in this session read CLAUDE_ENV_FILE. Add each line once:
# PATH, the locked and bats settings above, and mise.toml's [env] variables.
if [ -n "${CLAUDE_ENV_FILE:-}" ]; then
  touch "$CLAUDE_ENV_FILE"
  env_lines=(
    "export PATH=\"$mise_paths:$bin_dir:\$PATH\""
    "export MISE_LOCKED=1"
    "export MISE_DISABLE_TOOLS=http:bats"
  )
  env_lines+=("${mise_env_lines[@]}")
  for line in "${env_lines[@]}"; do
    grep -qxF "$line" "$CLAUDE_ENV_FILE" || printf '%s\n' "$line" >>"$CLAUDE_ENV_FILE"
  done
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
