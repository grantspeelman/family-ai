#!/usr/bin/env bats
# Tests cloud-setup.sh with fake commands that log their working directory,
# arguments and the mise settings they see. PATH holds only the fakes and the
# system directories, HOME and TMPDIR are temp dirs, and a fake mise is already
# at the pinned version, so setup downloads nothing unless a test asks it to.
# Needs no Docker, no network and no Rust toolchain, and writes only under
# BATS_TEST_TMPDIR.

# The fakes' code is written in single quotes on purpose: it expands when they run.
# shellcheck disable=SC2016

bats_require_minimum_version 1.5.0

setup() {
    SCRIPT="$BATS_TEST_DIRNAME/cloud-setup.sh"
    REPO_ROOT="$(cd "$BATS_TEST_DIRNAME/.." && pwd)"
    MISE_VERSION="$(sed -nE 's/^MISE_VERSION=(.+)$/\1/p' "$SCRIPT")"
    BATS_VERSION_PIN="$(sed -nE 's/^BATS_VERSION=(.+)$/\1/p' "$SCRIPT")"
    BATS_COMMIT_PIN="$(sed -nE 's/^BATS_COMMIT=(.+)$/\1/p' "$SCRIPT")"
    CHROMEDRIVER_VERSION_PIN="$(sed -nE 's/^CHROMEDRIVER_VERSION=(.+)$/\1/p' "$SCRIPT")"
    CHROMEDRIVER_SHA256_PIN="$(sed -nE 's/^CHROMEDRIVER_SHA256=(.+)$/\1/p' "$SCRIPT")"
    FAKES="$BATS_TEST_TMPDIR/fakes"
    TOOLBIN="$BATS_TEST_TMPDIR/toolbin"
    CALLS="$BATS_TEST_TMPDIR/calls"
    PROJECT="$BATS_TEST_TMPDIR/project"
    BIN_DIR="$BATS_TEST_TMPDIR/usr-local-bin"
    export HOME="$BATS_TEST_TMPDIR/home"
    BATS_PREFIX="$HOME/.local/share/bats-core/$BATS_VERSION_PIN"
    export TMPDIR="$BATS_TEST_TMPDIR/tmp"
    mkdir -p "$FAKES" "$TOOLBIN" "$PROJECT/app" "$HOME/.local/bin" "$TMPDIR" "$BIN_DIR"
    : > "$CALLS"
    export CALLS TOOLBIN MISE_VERSION BATS_VERSION_PIN CHROMEDRIVER_VERSION_PIN
    export CLOUD_SETUP_BIN_DIR="$BIN_DIR"
    PROFILE_DIR="$BATS_TEST_TMPDIR/profile.d"
    mkdir -p "$PROFILE_DIR"
    export CLOUD_SETUP_PROFILE_DIR="$PROFILE_DIR"
    export CLOUD_SETUP_ROOT="$PROJECT"

    fake() {
        local name="$1" status_var="$2"
        printf '#!/bin/bash\necho "$PWD %s $*" >> "$CALLS"\nexit "${%s:-0}"\n' \
            "$name" "$status_var" > "$FAKES/$name"
        chmod +x "$FAKES/$name"
    }
    fake cargo CARGO_STATUS
    fake rustup RUSTUP_STATUS
    fake lefthook LEFTHOOK_STATUS
    fake flutter FLUTTER_STATUS
    printf '#!/bin/bash\necho "$PWD curl $*" >> "$CALLS"\nexit 1\n' > "$FAKES/curl"
    chmod +x "$FAKES/curl"

    cat > "$FAKES/git" <<'EOF'
#!/bin/bash
echo "$PWD git $*" >> "$CALLS"
dir=.
orig=("$@")
if [ "$1" = -C ]; then dir="$2"; shift 2; fi
case "$1" in
  init)
    /usr/bin/git -C "$dir" init -q ;;
  fetch) ;;
  checkout)
    cat > "$dir/install.sh" <<INSTALL
#!/bin/bash
mkdir -p "\$1/bin"
printf '#!/bin/bash\necho "Bats $BATS_VERSION_PIN"\n' > "\$1/bin/bats"
chmod +x "\$1/bin/bats"
INSTALL
    chmod +x "$dir/install.sh" ;;
  rev-parse)
    if [ "${2:-}" = HEAD ] || [ "${1:-} ${2:-}" = "rev-parse HEAD" ]; then
      [ -n "${FAKE_GIT_HEAD:-}" ] || exit 1
      echo "$FAKE_GIT_HEAD"
    else
      /usr/bin/git "${orig[@]}"
    fi ;;
  config | status)
    /usr/bin/git "${orig[@]}" ;;
  *)
    /usr/bin/git "${orig[@]}" ;;
esac
EOF
    chmod +x "$FAKES/git"

    cat > "$HOME/.local/bin/mise" <<'EOF'
#!/bin/bash
case "$1" in
  --version) echo "${FAKE_MISE_VERSION:-$MISE_VERSION} linux-x64 (2026-01-01)" ;;
  trust) echo "$PWD mise $*" >> "$CALLS" ;;
  install)
    echo "$PWD mise $* MISE_LOCKED=${MISE_LOCKED:-} MISE_DISABLE_TOOLS=${MISE_DISABLE_TOOLS:-}" >> "$CALLS"
    exit "${MISE_INSTALL_STATUS:-0}" ;;
  bin-paths) echo "$TOOLBIN" ;;
  env)
    if [ -n "${FAKE_MISE_ENV:-}" ]; then
      printf '%s\n' "$FAKE_MISE_ENV"
    else
      echo '{"FLUTTER_SUPPRESS_ANALYTICS":"true","PATH":"/should/not/appear"}'
    fi ;;
  *) echo "fake mise: unexpected $*" >&2; exit 2 ;;
esac
EOF
    chmod +x "$HOME/.local/bin/mise"
    cp "$HOME/.local/bin/mise" "$BATS_TEST_TMPDIR/mise.orig"

    # Chrome already on PATH, matching the pinned chromedriver by default.
    cat > "$FAKES/google-chrome" <<'EOF'
#!/bin/bash
echo "$PWD google-chrome $*" >> "$CALLS"
if [ "${1:-}" = --version ]; then
  echo "Google Chrome ${FAKE_CHROME_VERSION:-$CHROMEDRIVER_VERSION_PIN}"
  exit 0
fi
exit 0
EOF
    chmod +x "$FAKES/google-chrome"

    cat > "$FAKES/chromedriver" <<'EOF'
#!/bin/bash
echo "$PWD chromedriver $*" >> "$CALLS"
if [ "${1:-}" = --version ]; then
  echo "ChromeDriver ${FAKE_CHROMEDRIVER_VERSION:-$CHROMEDRIVER_VERSION_PIN} (abcdef)"
  exit 0
fi
exit 0
EOF
    chmod +x "$FAKES/chromedriver"

    cat > "$FAKES/unzip" <<'EOF'
#!/bin/bash
echo "$PWD unzip $*" >> "$CALLS"
dest=.
args=("$@")
for ((i = 0; i < ${#args[@]}; i++)); do
  if [ "${args[$i]}" = -d ]; then dest="${args[$((i + 1))]}"; fi
done
mkdir -p "$dest/chromedriver-linux64"
printf '#!/bin/bash\necho "ChromeDriver %s (fake)"\n' "$CHROMEDRIVER_VERSION_PIN" \
  > "$dest/chromedriver-linux64/chromedriver"
chmod +x "$dest/chromedriver-linux64/chromedriver"
EOF
    chmod +x "$FAKES/unzip"

    printf '#!/bin/bash\necho "$PWD sudo $*" >> "$CALLS"\nexec "$@"\n' > "$FAKES/sudo"
    chmod +x "$FAKES/sudo"

    export PATH="$FAKES:$HOME/.local/bin:/usr/bin:/bin"
    unset CLAUDE_CODE_REMOTE CLAUDE_PROJECT_DIR CLAUDE_ENV_FILE XDG_DATA_HOME \
        MISE_LOCKED MISE_DISABLE_TOOLS CARGO_STATUS RUSTUP_STATUS LEFTHOOK_STATUS \
        FLUTTER_STATUS MISE_INSTALL_STATUS FAKE_MISE_VERSION FAKE_MISE_ENV FAKE_GIT_HEAD \
        FAKE_CHROME_VERSION FAKE_CHROMEDRIVER_VERSION CLOUD_SETUP_PLATFORM CLOUD_SETUP_PHASE \
        CLOUD_SETUP_LOG_PREFIX CLOUD_SETUP_STAMP
}

calls_of() {
    awk -v name="$1" '$2 == name { $1 = ""; sub(/^ /, ""); print }' "$CALLS"
}

install_fake_bats() {
    mkdir -p "$BATS_PREFIX/bin"
    printf '#!/bin/bash\necho "Bats %s"\n' "$BATS_VERSION_PIN" > "$BATS_PREFIX/bin/bats"
    chmod +x "$BATS_PREFIX/bin/bats"
    ln -s "$BATS_PREFIX/bin/bats" "$HOME/.local/bin/bats"
}

run_setup() {
    CLOUD_SETUP_PLATFORM="${CLOUD_SETUP_PLATFORM:-claude}" \
        CLOUD_SETUP_PHASE="${CLOUD_SETUP_PHASE:-all}" \
        run "$SCRIPT"
}

@test "the shared script exists and is executable" {
    [ -f "$SCRIPT" ]
    [ -x "$SCRIPT" ]
}

@test "pins match the Claude hook's mise and bats versions" {
    [ "$MISE_VERSION" = "2026.12.7" ]
    [ "$BATS_VERSION_PIN" = "1.14.0" ]
    [ "$BATS_COMMIT_PIN" = "eb7f42f8d608ac693d7a4b67474f6714ea68cfc5" ]
    grep -qx 'MISE_SHA256_X64=76af7c63ab8c198f9a3e071839b6b3d1b68697d39e99b9af7d3b3c103abefc1d' "$SCRIPT"
    grep -qx 'MISE_SHA256_ARM64=c62afb6a98df20fb9c874c69df6deea0e22390a47e3f5360c1a8977741307740' "$SCRIPT"
}

@test "chromedriver pin includes a SHA-256" {
    [ -n "$CHROMEDRIVER_VERSION_PIN" ]
    [[ "$CHROMEDRIVER_SHA256_PIN" =~ ^[0-9a-f]{64}$ ]]
}

@test "does not require CLAUDE_CODE_REMOTE" {
    unset CLAUDE_CODE_REMOTE
    CLOUD_SETUP_PLATFORM=claude CLOUD_SETUP_PHASE=all run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ -n "$(calls_of cargo)" ]
}

@test "claude platform: fetches then builds in CLOUD_SETUP_ROOT" {
    CLOUD_SETUP_PLATFORM=claude CLOUD_SETUP_PHASE=all run "$SCRIPT"
    [ "$status" -eq 0 ]
    mapfile -t calls < <(grep " cargo " "$CALLS")
    [ "${#calls[@]}" -eq 2 ]
    [ "${calls[0]}" = "$PROJECT cargo fetch --locked" ]
    [ "${calls[1]}" = "$PROJECT cargo build --workspace --all-targets --locked" ]
}

@test "the pinned mise is already present: nothing is downloaded" {
    CLOUD_SETUP_PLATFORM=claude run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ -z "$(calls_of curl)" ]
    cmp "$HOME/.local/bin/mise" "$BATS_TEST_TMPDIR/mise.orig"
}

@test "a different mise version: downloads the pinned one (fake curl fails)" {
    FAKE_MISE_VERSION=0.0.1 CLOUD_SETUP_PLATFORM=claude run "$SCRIPT"
    [ "$status" -ne 0 ]
    [[ "$(calls_of curl)" == *"/jdx/mise/releases/download/"* ]]
    [ -z "$(calls_of cargo)" ]
    shopt -s nullglob
    leftovers=("$HOME"/.local/bin/.mise.*)
    [ "${#leftovers[@]}" -eq 0 ]
    cmp "$HOME/.local/bin/mise" "$BATS_TEST_TMPDIR/mise.orig"
}

@test "mise install runs locked, with bats left out" {
    CLOUD_SETUP_PLATFORM=claude run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ "$(calls_of mise | head -n 1)" = "mise trust --quiet $PROJECT/mise.toml" ]
    [ "$(calls_of mise | grep '^mise install')" = \
        "mise install --quiet MISE_LOCKED=1 MISE_DISABLE_TOOLS=http:bats" ]
}

@test "a failing mise install fails setup before rustup and cargo" {
    MISE_INSTALL_STATUS=1 CLOUD_SETUP_PLATFORM=claude run "$SCRIPT"
    [ "$status" -ne 0 ]
    [ -z "$(calls_of rustup)" ]
    [ -z "$(calls_of cargo)" ]
}

@test "a bats install failure only warns, and setup continues" {
    CLOUD_SETUP_PLATFORM=claude CLOUD_SETUP_LOG_PREFIX=session-start run "$SCRIPT"
    [ "$status" -eq 0 ]
    [[ "$output" == *"session-start: bats not installed"* ]]
    [ "$(calls_of cargo | tail -n 1)" = "cargo build --workspace --all-targets --locked" ]
}

@test "bats checkout at the pinned commit: installs and links bats" {
    FAKE_GIT_HEAD="$BATS_COMMIT_PIN" CLOUD_SETUP_PLATFORM=claude run "$SCRIPT"
    [ "$status" -eq 0 ]
    calls_of git | grep -qxE \
        "git -C [^ ]+ fetch -q --depth 1 https://github.com/bats-core/bats-core.git $BATS_COMMIT_PIN"
    [ "$(readlink "$HOME/.local/bin/bats")" = "$BATS_PREFIX/bin/bats" ]
}

@test "bats already installed at the pinned version: git is not called" {
    install_fake_bats
    CLOUD_SETUP_PLATFORM=claude run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ -z "$(calls_of git)" ]
}

@test "claude platform: setup steps run in order: lefthook, rustup, cargo, flutter" {
    CLOUD_SETUP_PLATFORM=claude CLOUD_SETUP_PHASE=all run "$SCRIPT"
    [ "$status" -eq 0 ]
    mapfile -t calls < <(grep -E " (lefthook|rustup|cargo|flutter) " "$CALLS")
    [ "${#calls[@]}" -eq 5 ]
    [ "${calls[0]}" = "$PROJECT lefthook install" ]
    [ "${calls[1]}" = "$PROJECT rustup toolchain install" ]
    [ "${calls[2]}" = "$PROJECT cargo fetch --locked" ]
    [ "${calls[3]}" = "$PROJECT cargo build --workspace --all-targets --locked" ]
    [ "${calls[4]}" = "$PROJECT/app flutter pub get --enforce-lockfile" ]
}

@test "claude platform: does not install chromedriver" {
    rm "$FAKES/chromedriver"
    CLOUD_SETUP_PLATFORM=claude run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ -z "$(calls_of curl)" ]
    [ ! -e "$BIN_DIR/chromedriver" ]
}

@test "claude platform: writes CLAUDE_ENV_FILE and does not link CLOUD_SETUP_BIN_DIR" {
    env_file="$BATS_TEST_TMPDIR/env"
    CLAUDE_ENV_FILE="$env_file" CLOUD_SETUP_PLATFORM=claude CLOUD_SETUP_LOG_PREFIX=session-start \
        run "$SCRIPT"
    [ "$status" -eq 0 ]
    grep -qx '# >>> session-start.sh' "$env_file"
    grep -qx 'export MISE_LOCKED=1' "$env_file"
    grep -qx 'export FLUTTER_SUPPRESS_ANALYTICS=true' "$env_file"
    [ ! -e "$BIN_DIR/mise" ]
}

@test "claude platform: CLAUDE_ENV_FILE unset warns that PATH is not set" {
    CLOUD_SETUP_PLATFORM=claude CLOUD_SETUP_LOG_PREFIX=session-start run "$SCRIPT"
    [ "$status" -eq 0 ]
    [[ "$output" == *"CLAUDE_ENV_FILE is not set"* ]]
}

@test "flutter is skipped when flutter is not on PATH" {
    rm "$FAKES/flutter"
    CLOUD_SETUP_PLATFORM=claude run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ -z "$(calls_of flutter)" ]
    [ "$(calls_of cargo | tail -n 1)" = "cargo build --workspace --all-targets --locked" ]
}

@test "grok toolchain: installs rust, skips cargo, lefthook and flutter pub get" {
    CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=toolchain run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ "$(calls_of rustup)" = "rustup toolchain install" ]
    [ -z "$(calls_of cargo)" ]
    [ -z "$(calls_of lefthook)" ]
    [ -z "$(calls_of flutter)" ]
}

@test "grok toolchain: links mise and tool bins into CLOUD_SETUP_BIN_DIR" {
    install_fake_bats
    printf '#!/bin/bash\necho lefthook\n' > "$TOOLBIN/lefthook"
    chmod +x "$TOOLBIN/lefthook"
    CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=toolchain run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ -e "$BIN_DIR/mise" ]
    [ -e "$BIN_DIR/bats" ]
    [ -e "$BIN_DIR/lefthook" ]
}

@test "grok toolchain: matching chromedriver already present skips the download" {
    CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=toolchain run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ -z "$(calls_of curl)" ]
}

@test "grok toolchain: missing chromedriver downloads the Chrome for Testing zip" {
    rm "$FAKES/chromedriver"
    CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=toolchain run "$SCRIPT"
    [ "$status" -ne 0 ]
    [[ "$(calls_of curl)" == *"chrome-for-testing-public/${CHROMEDRIVER_VERSION_PIN}/"* ]]
    [[ "$(calls_of curl)" == *"chromedriver-linux64.zip"* ]]
}

# curl writes the -o file; sha256sum -c succeeds; unzip is the setup fake.
enable_chromedriver_download() {
    cat > "$FAKES/curl" <<'EOF'
#!/bin/bash
echo "$PWD curl $*" >> "$CALLS"
out=""
args=("$@")
for ((i = 0; i < ${#args[@]}; i++)); do
  if [ "${args[$i]}" = -o ]; then out="${args[$((i + 1))]}"; fi
done
[ -n "$out" ] || exit 1
printf 'fake-chromedriver-zip\n' > "$out"
EOF
    chmod +x "$FAKES/curl"
    cat > "$FAKES/sha256sum" <<'EOF'
#!/bin/bash
echo "$PWD sha256sum $*" >> "$CALLS"
if [ "${1:-}" = -c ]; then
  exit 0
fi
exec /usr/bin/sha256sum "$@"
EOF
    chmod +x "$FAKES/sha256sum"
}

@test "grok toolchain: successful chromedriver download installs and links the binary" {
    rm "$FAKES/chromedriver"
    enable_chromedriver_download
    CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=toolchain run "$SCRIPT"
    [ "$status" -eq 0 ]
    [[ "$(calls_of curl)" == *"chromedriver-linux64.zip"* ]]
    [ -x "$HOME/.local/bin/chromedriver" ]
    [ "$("$HOME/.local/bin/chromedriver" --version)" = "ChromeDriver $CHROMEDRIVER_VERSION_PIN (fake)" ]
    [ -e "$BIN_DIR/chromedriver" ]
}

@test "grok toolchain: unzip failure removes the chromedriver temp src directory" {
    rm "$FAKES/chromedriver"
    enable_chromedriver_download
    printf '#!/bin/bash\necho "$PWD unzip $*" >> "$CALLS"\nexit 1\n' > "$FAKES/unzip"
    chmod +x "$FAKES/unzip"
    CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=toolchain run "$SCRIPT"
    [ "$status" -ne 0 ]
    shopt -s nullglob
    leftovers=("$TMPDIR"/*)
    [ "${#leftovers[@]}" -eq 0 ]
}

@test "grok toolchain: Chrome version that does not match the pin fails closed" {
    FAKE_CHROME_VERSION=100.0.0.0 CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=toolchain \
        run --separate-stderr "$SCRIPT"
    [ "$status" -ne 0 ]
    [[ "$stderr" == *"chromedriver"* ]]
}

@test "grok project: cargo, flutter and lefthook, no toolchain downloads" {
    CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=project run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ -z "$(calls_of curl)" ]
    [ -z "$(calls_of rustup)" ]
    mapfile -t calls < <(grep -E " (lefthook|cargo|flutter) " "$CALLS")
    [ "${#calls[@]}" -eq 4 ]
    [ "${calls[0]}" = "$PROJECT cargo fetch --locked" ]
    [ "${calls[1]}" = "$PROJECT cargo build --workspace --all-targets --locked" ]
    [ "${calls[2]}" = "$PROJECT/app flutter pub get --enforce-lockfile" ]
    [ "${calls[3]}" = "$PROJECT lefthook install" ]
}

@test "grok project: picks up toolchain bins that are not already on PATH" {
    mv "$FAKES/cargo" "$BIN_DIR/cargo"
    mv "$FAKES/flutter" "$BIN_DIR/flutter"
    mv "$FAKES/lefthook" "$BIN_DIR/lefthook"
    export PATH="$HOME/.local/bin:/usr/bin:/bin"
    CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=project run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ "$(calls_of cargo | head -n 1)" = "cargo fetch --locked" ]
    [ "$(calls_of flutter)" = "flutter pub get --enforce-lockfile" ]
    [ "$(calls_of lefthook)" = "lefthook install" ]
}

@test "grok platform: does not write CLAUDE_ENV_FILE" {
    env_file="$BATS_TEST_TMPDIR/env"
    echo "keep" > "$env_file"
    CLAUDE_ENV_FILE="$env_file" CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=toolchain run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ "$(cat "$env_file")" = "keep" ]
}

@test "grok toolchain: persists mise env for later login shells" {
    CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=toolchain run "$SCRIPT"
    [ "$status" -eq 0 ]
    profile="$PROFILE_DIR/family-ai-cloud-env.sh"
    [ -f "$profile" ]
    grep -qx 'export MISE_LOCKED=1' "$profile"
    grep -qx 'export MISE_DISABLE_TOOLS=http:bats' "$profile"
    grep -qx 'export FLUTTER_SUPPRESS_ANALYTICS=true' "$profile"
    got="$(env -i HOME="$HOME" PATH="/usr/bin:/bin" /bin/bash -c '. "$1"; printf "%s %s %s" "$FLUTTER_SUPPRESS_ANALYTICS" "$MISE_LOCKED" "$MISE_DISABLE_TOOLS"' _ "$profile")"
    [ "$got" = "true 1 http:bats" ]
}

init_hooks_repo() {
    HOOKS_REPO="$BATS_TEST_TMPDIR/hooks-repo"
    mkdir -p "$HOOKS_REPO/app" "$HOOKS_REPO/.git/hooks"
    cp "$REPO_ROOT/lefthook.yml" "$HOOKS_REPO/lefthook.yml"
    git -C "$HOOKS_REPO" init -q
    git -C "$HOOKS_REPO" config user.email cloud-setup@example.invalid
    git -C "$HOOKS_REPO" config user.name cloud-setup
    git -C "$HOOKS_REPO" config commit.gpgsign false
}

@test "lefthook install succeeds when core.hooksPath is unset" {
    init_hooks_repo
    rm "$FAKES/lefthook"
    export PATH="$FAKES:$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin"
    CLOUD_SETUP_ROOT="$HOOKS_REPO" CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=project \
        run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ -z "$(git -C "$HOOKS_REPO" config --get core.hooksPath || true)" ]
    [ -x "$HOOKS_REPO/.git/hooks/pre-commit" ]
    grep -q 'lefthook' "$HOOKS_REPO/.git/hooks/pre-commit"
}

@test "core.hooksPath set: setup succeeds, leaves hooksPath, installs hook in .git/hooks" {
    init_hooks_repo
    platform_hooks="$BATS_TEST_TMPDIR/platform-hooks"
    mkdir -p "$platform_hooks"
    printf '#!/bin/sh\nexit 0\n' > "$platform_hooks/pre-commit"
    chmod +x "$platform_hooks/pre-commit"
    git -C "$HOOKS_REPO" config core.hooksPath "$platform_hooks"
    rm "$FAKES/lefthook"
    export PATH="$FAKES:$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin"
    CLOUD_SETUP_ROOT="$HOOKS_REPO" CLOUD_SETUP_PLATFORM=grok CLOUD_SETUP_PHASE=project \
        run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ "$(git -C "$HOOKS_REPO" config --get core.hooksPath)" = "$platform_hooks" ]
    [ -x "$HOOKS_REPO/.git/hooks/pre-commit" ]
    grep -q 'lefthook' "$HOOKS_REPO/.git/hooks/pre-commit"
    grep -qx 'exit 0' "$platform_hooks/pre-commit"
}

@test "claude platform: core.hooksPath set does not fail setup" {
    init_hooks_repo
    platform_hooks="$BATS_TEST_TMPDIR/platform-hooks"
    mkdir -p "$platform_hooks"
    git -C "$HOOKS_REPO" config core.hooksPath "$platform_hooks"
    rm "$FAKES/lefthook"
    export PATH="$FAKES:$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin"
    CLOUD_SETUP_ROOT="$HOOKS_REPO" CLOUD_SETUP_PLATFORM=claude CLOUD_SETUP_PHASE=all \
        run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ "$(git -C "$HOOKS_REPO" config --get core.hooksPath)" = "$platform_hooks" ]
    [ -x "$HOOKS_REPO/.git/hooks/pre-commit" ]
}

@test "an unknown platform fails" {
    CLOUD_SETUP_PLATFORM=other run --separate-stderr "$SCRIPT"
    [ "$status" -ne 0 ]
}
