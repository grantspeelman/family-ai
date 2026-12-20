#!/usr/bin/env bash
# Shared cloud setup for Claude Code on the web and Grok Build.
# Installs the same pinned tools as the Claude SessionStart hook:
# - a pinned, checksum-checked mise into ~/.local/bin;
# - the tools pinned in mise.toml, from the URLs and checksums in mise.lock,
#   except bats;
# - bats from a git checkout of its pinned commit; a failure there only warns;
# - the Rust toolchain that rust-toolchain.toml names, through rustup.
# Claude mode writes PATH and mise env into CLAUDE_ENV_FILE, then installs
# lefthook, fetches crates, builds the workspace and fetches Flutter packages.
# Grok toolchain mode also installs chromedriver matching the image Chrome and
# links tool bins into the default PATH directory. Grok project mode fetches
# crates, builds, fetches Flutter packages and installs lefthook.
# Does not install Claude plugins. Safe to run more than once.
# Does not require CLAUDE_CODE_REMOTE.
set -euo pipefail

log_prefix="${CLOUD_SETUP_LOG_PREFIX:-cloud-setup}"
platform="${CLOUD_SETUP_PLATFORM:-}"
phase="${CLOUD_SETUP_PHASE:-all}"

case "$platform" in
  claude | grok) ;;
  *)
    echo "$log_prefix: CLOUD_SETUP_PLATFORM must be claude or grok" >&2
    exit 1
    ;;
esac
case "$phase" in
  all | toolchain | project) ;;
  *)
    echo "$log_prefix: CLOUD_SETUP_PHASE must be all, toolchain or project" >&2
    exit 1
    ;;
esac

repo_root="${CLOUD_SETUP_ROOT:-}"
if [ -z "$repo_root" ]; then
  repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
fi
cd "$repo_root"

# mise itself. The checksums are those in the release's SHASUMS256.txt.
MISE_VERSION=2026.12.7
MISE_SHA256_X64=76af7c63ab8c198f9a3e071839b6b3d1b68697d39e99b9af7d3b3c103abefc1d
MISE_SHA256_ARM64=c62afb6a98df20fb9c874c69df6deea0e22390a47e3f5360c1a8977741307740

# bats-core, installed from git (see below). Keep BATS_VERSION in step with
# http:bats in mise.toml. BATS_COMMIT is the commit the v${BATS_VERSION} tag points
# to (the tag is annotated, so this is the peeled commit, not the tag object).
BATS_VERSION=1.14.0
BATS_COMMIT=eb7f42f8d608ac693d7a4b67474f6714ea68cfc5

# chromedriver matching the Grok Build image Chrome. Chrome for Testing publishes
# no checksums, so this is the SHA-256 of the download, cross-checked against the
# MD5 the storage bucket reports. Keep in step with the image Chrome version.
CHROMEDRIVER_VERSION=157.0.8103.50
CHROMEDRIVER_SHA256=59185c80d24d93dbd3d3fcf4f91038f9f7c434db31a03afa747e032252889aed

bin_dir="$HOME/.local/bin"
mise_bin="$bin_dir/mise"
export PATH="$bin_dir:$PATH"
path_bin_dir="${CLOUD_SETUP_BIN_DIR:-/usr/local/bin}"

install_mise() {
  if "$mise_bin" --version 2>/dev/null | grep -q "^${MISE_VERSION} "; then
    return 0
  fi
  case "$(uname -m)" in
    x86_64 | amd64) mise_arch=x64; mise_sha256="$MISE_SHA256_X64" ;;
    aarch64 | arm64) mise_arch=arm64; mise_sha256="$MISE_SHA256_ARM64" ;;
    *) echo "$log_prefix: unsupported architecture $(uname -m)" >&2; exit 1 ;;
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
}

install_mise_tools() {
  # Install only what mise.lock pins: no version lookups, and every download is
  # checked against the lockfile's checksum.
  export MISE_LOCKED=1
  mise trust --quiet "$PWD/mise.toml"
  # bats is pinned in mise.toml as http:bats, an archive of its tag, which cloud
  # sessions cannot download. Leave it out of mise here and in later commands,
  # and install it from a git checkout of its commit instead.
  export MISE_DISABLE_TOOLS=http:bats
  mise install --quiet
}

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
    echo "$log_prefix: bats checkout is at $head, expected $BATS_COMMIT" >&2
    return 1
  fi
  rm -rf "$bats_prefix" || return 1
  "$src/install.sh" "$bats_prefix" >/dev/null || return 1
  ln -sfn "$bats_prefix/bin/bats" "$bin_dir/bats" || return 1
  "$bin_dir/bats" --version || return 1
)

setup_path() {
  # Put each tool's own bin directory on PATH, as the dev container's /usr/local/bin
  # does. mise's shims would only work inside this repo, and the .lefthook/*.bats
  # tests run lefthook and its tools in temporary repos elsewhere.
  mise_paths="$(mise bin-paths | paste -sd: -)"
  export PATH="$mise_paths:$PATH"
}

load_mise_env() {
  # mise.toml's [env] variables, such as FLUTTER_SUPPRESS_ANALYTICS, for this
  # script and later commands. Shims would have set them; bin directories do not.
  command -v jq >/dev/null || { echo "$log_prefix: jq is required" >&2; exit 1; }
  mise_env="$(mise env --json)"
  jq -e 'type == "object"' <<<"$mise_env" >/dev/null
  mise_env_lines=()
  while IFS= read -r -d '' name && IFS= read -r -d '' value; do
    if [[ ! "$name" =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]]; then
      echo "$log_prefix: unexpected variable name from mise env: $name" >&2
      exit 1
    fi
    export "$name=$value"
    mise_env_lines+=("$(printf 'export %s=%q' "$name" "$value")")
  done < <(jq -j 'to_entries[] | select(.key != "PATH") | .key, "\u0000", (.value | tostring), "\u0000"' <<<"$mise_env")
}

write_grok_env() {
  # Later Grok login shells read /etc/profile.d. Persist the same mise
  # variables Claude writes into CLAUDE_ENV_FILE. Do not rely on ~/.bashrc.
  local dest_dir dest tmp
  dest_dir="${CLOUD_SETUP_PROFILE_DIR:-/etc/profile.d}"
  dest="$dest_dir/family-ai-cloud-env.sh"
  tmp="$(mktemp)"
  trap 'rm -f "${tmp:-}"' EXIT
  {
    echo "# family-ai cloud setup"
    echo "export MISE_LOCKED=1"
    echo "export MISE_DISABLE_TOOLS=http:bats"
    if [ "${#mise_env_lines[@]}" -gt 0 ]; then
      printf '%s\n' "${mise_env_lines[@]}"
    fi
  } >"$tmp"
  if [ -d "$dest_dir" ] && [ -w "$dest_dir" ]; then
    cat "$tmp" >"$dest"
  elif [ ! -e "$dest_dir" ] && [ -w "$(dirname "$dest_dir")" ]; then
    mkdir -p "$dest_dir"
    cat "$tmp" >"$dest"
  else
    as_root mkdir -p "$dest_dir"
    as_root cp "$tmp" "$dest"
    as_root chmod 644 "$dest"
  fi
  rm -f "$tmp"
  trap - EXIT
}

install_repo_hooks() {
  # Install the repo hook when we can. If core.hooksPath is already set, leave
  # it in place and put the repo hook in the default hooks directory. Do not
  # fail solely because core.hooksPath is set.
  local hooks_path="" default_hooks tmp hook name
  if [ -e "$repo_root/.git" ] && git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    hooks_path="$(git config --get core.hooksPath 2>/dev/null || true)"
  fi
  if [ -z "$hooks_path" ]; then
    lefthook install
    return
  fi
  default_hooks="$(git rev-parse --path-format=absolute --git-common-dir)/hooks"
  mkdir -p "$default_hooks"
  tmp="$(mktemp -d)"
  trap 'rm -rf "${tmp:-}"' EXIT
  git -C "$tmp" init -q
  cp "$repo_root/lefthook.yml" "$tmp/lefthook.yml"
  (cd "$tmp" && lefthook install)
  for hook in "$tmp/.git/hooks/"*; do
    [ -e "$hook" ] || continue
    name="${hook##*/}"
    case "$name" in
      *.sample) continue ;;
    esac
    [ -f "$hook" ] || continue
    cp "$hook" "$default_hooks/$name"
    chmod +x "$default_hooks/$name"
  done
  rm -rf "$tmp"
  trap - EXIT
}

write_claude_env() {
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
    echo "$log_prefix: CLAUDE_ENV_FILE is not set; mise tools are not added to PATH for later commands" >&2
  fi
}

as_root() {
  if [ "$(id -u)" -eq 0 ]; then
    "$@"
  else
    sudo "$@"
  fi
}

link_into_path_dir() {
  local src=$1 name=$2 dest
  dest="$path_bin_dir/$name"
  [ -e "$src" ] || return 0
  case "$name" in
    google-chrome | google-chrome-stable | chrome) return 0 ;;
  esac
  mkdir -p "$path_bin_dir"
  if [ -w "$path_bin_dir" ]; then
    ln -sfn "$src" "$dest"
  else
    as_root ln -sfn "$src" "$dest"
  fi
}

link_grok_bins() {
  local dir file name
  link_into_path_dir "$mise_bin" mise
  if [ -e "$bin_dir/bats" ]; then
    link_into_path_dir "$bin_dir/bats" bats
  fi
  if [ -n "${mise_paths:-}" ]; then
    IFS=: read -r -a path_dirs <<<"$mise_paths"
    for dir in "${path_dirs[@]}"; do
      [ -d "$dir" ] || continue
      for file in "$dir"/*; do
        [ -e "$file" ] || continue
        [ -x "$file" ] || continue
        name="$(basename "$file")"
        link_into_path_dir "$file" "$name"
      done
    done
  fi
  for name in cargo rustc rustfmt clippy-driver rustup; do
    if command -v "$name" >/dev/null 2>&1; then
      link_into_path_dir "$(command -v "$name")" "$name"
    fi
  done
  if [ -e "$bin_dir/chromedriver" ]; then
    link_into_path_dir "$bin_dir/chromedriver" chromedriver
  elif command -v chromedriver >/dev/null 2>&1; then
    link_into_path_dir "$(command -v chromedriver)" chromedriver
  fi
}

chrome_version_on_path() {
  local bin ver
  for bin in google-chrome google-chrome-stable chrome; do
    if command -v "$bin" >/dev/null 2>&1; then
      ver="$("$bin" --version 2>/dev/null | grep -oE '[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+' | head -n 1)"
      if [ -n "$ver" ]; then
        echo "$ver"
        return 0
      fi
    fi
  done
  return 1
}

chromedriver_version_on_path() {
  if command -v chromedriver >/dev/null 2>&1; then
    chromedriver --version 2>/dev/null | grep -oE '[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+' | head -n 1
  fi
}

install_chromedriver() {
  local chrome_ver driver_ver zip dest
  case "$(uname -m)" in
    x86_64 | amd64) ;;
    *)
      echo "$log_prefix: chromedriver skipped on $(uname -m)" >&2
      return 0
      ;;
  esac
  if ! chrome_ver="$(chrome_version_on_path)"; then
    echo "$log_prefix: chromedriver needs Chrome on PATH" >&2
    exit 1
  fi
  if [ "$chrome_ver" != "$CHROMEDRIVER_VERSION" ]; then
    echo "$log_prefix: chromedriver pin $CHROMEDRIVER_VERSION does not match Chrome $chrome_ver" >&2
    exit 1
  fi
  driver_ver="$(chromedriver_version_on_path || true)"
  if [ "$driver_ver" = "$CHROMEDRIVER_VERSION" ]; then
    return 0
  fi
  dest="$bin_dir/chromedriver"
  mkdir -p "$bin_dir"
  zip="$(mktemp)"
  src=""
  # Expand now so EXIT still knows the temp path after locals go out of scope.
  # shellcheck disable=SC2064
  trap "rm -f -- $(printf '%q' "$zip")" EXIT
  curl -fsSL --retry 5 --retry-delay 2 --retry-all-errors \
    "https://storage.googleapis.com/chrome-for-testing-public/${CHROMEDRIVER_VERSION}/linux64/chromedriver-linux64.zip" \
    -o "$zip"
  echo "${CHROMEDRIVER_SHA256}  $zip" | sha256sum -c --quiet -
  src="$(mktemp -d)"
  # Expand now so EXIT still knows the temp paths after locals go out of scope.
  # shellcheck disable=SC2064
  trap "rm -rf -- $(printf '%q' "$src") $(printf '%q' "$zip")" EXIT
  unzip -q "$zip" -d "$src"
  install -m755 "$src/chromedriver-linux64/chromedriver" "$dest"
  rm -rf "$src" "$zip"
  trap - EXIT
  "$dest" --version >/dev/null
}

run_toolchain() {
  install_mise
  install_mise_tools
  install_bats || echo "$log_prefix: bats not installed; the .lefthook/*.bats tests need it" >&2
  setup_path
  load_mise_env
}

run_project() {
  cargo fetch --locked
  cargo build --workspace --all-targets --locked
  # Flutter publishes no Linux arm64 SDK, so mise installs it on x64 only.
  if command -v flutter >/dev/null 2>&1; then
    (cd app && flutter pub get --enforce-lockfile)
  fi
}

if [ "$platform" = claude ]; then
  run_toolchain
  write_claude_env
  install_repo_hooks
  rustup toolchain install
  run_project
  exit 0
fi

# Grok
if [ "$phase" = toolchain ] || [ "$phase" = all ]; then
  run_toolchain
  write_grok_env
  rustup toolchain install
  install_chromedriver
  link_grok_bins
fi
if [ "$phase" = project ] || [ "$phase" = all ]; then
  if [ "$phase" = project ]; then
    # Tool bins from the toolchain phase, plus ~/.local/bin, for this process.
    export PATH="$bin_dir:$path_bin_dir:$PATH"
    if command -v mise >/dev/null 2>&1; then
      setup_path
      load_mise_env
      write_grok_env
    fi
  fi
  run_project
  install_repo_hooks
fi
