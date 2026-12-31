#!/usr/bin/env bats
# Tests session-start.sh with fake commands that log their working directory,
# arguments and the mise settings they see. PATH holds only the fakes and the
# system directories, HOME and TMPDIR are temp dirs, and a fake mise is already
# at the pinned version, so the hook downloads nothing. Needs no Docker, no
# network and no Rust toolchain, and writes only under BATS_TEST_TMPDIR.

# The fakes' code is written in single quotes on purpose: it expands when they run.
# shellcheck disable=SC2016

bats_require_minimum_version 1.5.0

setup() {
    SCRIPT="$BATS_TEST_DIRNAME/session-start.sh"
    REPO_ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
    SETUP="$REPO_ROOT/scripts/cloud-setup.sh"
    MISE_VERSION="$(sed -nE 's/^MISE_VERSION=(.+)$/\1/p' "$SETUP")"
    BATS_VERSION_PIN="$(sed -nE 's/^BATS_VERSION=(.+)$/\1/p' "$SETUP")"
    BATS_COMMIT_PIN="$(sed -nE 's/^BATS_COMMIT=(.+)$/\1/p' "$SETUP")"
    FAKES="$BATS_TEST_TMPDIR/fakes"
    TOOLBIN="$BATS_TEST_TMPDIR/toolbin"
    CALLS="$BATS_TEST_TMPDIR/calls"
    PROJECT="$BATS_TEST_TMPDIR/project"
    export HOME="$BATS_TEST_TMPDIR/home"
    BATS_PREFIX="$HOME/.local/share/bats-core/$BATS_VERSION_PIN"
    # The hook's mktemp calls write here, not to /tmp.
    export TMPDIR="$BATS_TEST_TMPDIR/tmp"
    mkdir -p "$FAKES" "$TOOLBIN" "$PROJECT/app" "$HOME/.local/bin" "$TMPDIR"
    : > "$CALLS"
    export CALLS TOOLBIN MISE_VERSION BATS_VERSION_PIN

    # A fake that logs "<dir> <name> <args>" and exits with <NAME>_STATUS (default 0).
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
    fake claude CLAUDE_STATUS
    # curl always fails, so nothing reaches the network.
    printf '#!/bin/bash\necho "$PWD curl $*" >> "$CALLS"\nexit 1\n' > "$FAKES/curl"
    chmod +x "$FAKES/curl"

    # git never touches the network. init, fetch and checkout succeed, and
    # checkout writes an install.sh that installs a fake bats. rev-parse HEAD
    # prints FAKE_GIT_HEAD and fails when it is unset, so by default the bats
    # install fails.
    cat > "$FAKES/git" <<'EOF'
#!/bin/bash
echo "$PWD git $*" >> "$CALLS"
dir=.
if [ "$1" = -C ]; then dir="$2"; shift 2; fi
case "$1" in
  init | fetch) ;;
  checkout)
    cat > "$dir/install.sh" <<INSTALL
#!/bin/bash
mkdir -p "\$1/bin"
printf '#!/bin/bash\necho "Bats $BATS_VERSION_PIN"\n' > "\$1/bin/bats"
chmod +x "\$1/bin/bats"
INSTALL
    chmod +x "$dir/install.sh" ;;
  rev-parse)
    [ -n "${FAKE_GIT_HEAD:-}" ] || exit 1
    echo "$FAKE_GIT_HEAD" ;;
  *) echo "fake git: unexpected $*" >&2; exit 2 ;;
esac
EOF
    chmod +x "$FAKES/git"

    # mise at the pinned version, so the hook skips the download.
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

    export PATH="$FAKES:/usr/bin:/bin"
    unset CLAUDE_CODE_REMOTE CLAUDE_PROJECT_DIR CLAUDE_ENV_FILE XDG_DATA_HOME MISE_DATA_DIR \
        MISE_LOCKED MISE_DISABLE_TOOLS CARGO_STATUS RUSTUP_STATUS LEFTHOOK_STATUS \
        FLUTTER_STATUS CLAUDE_STATUS MISE_INSTALL_STATUS FAKE_MISE_VERSION FAKE_MISE_ENV FAKE_GIT_HEAD
}

# The calls whose command (second field) is $1, without the directory.
calls_of() {
    awk -v name="$1" '$2 == name { $1 = ""; sub(/^ /, ""); print }' "$CALLS"
}

# Installs a fake bats the way the hook would, so the hook skips its install.
install_fake_bats() {
    mkdir -p "$BATS_PREFIX/bin"
    printf '#!/bin/bash\necho "Bats %s"\n' "$BATS_VERSION_PIN" > "$BATS_PREFIX/bin/bats"
    chmod +x "$BATS_PREFIX/bin/bats"
    ln -s "$BATS_PREFIX/bin/bats" "$HOME/.local/bin/bats"
}

@test "CLAUDE_CODE_REMOTE unset: exit 0 and nothing is called" {
    run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ -z "$output" ]
    [ ! -s "$CALLS" ]
}

@test "CLAUDE_CODE_REMOTE=false: exit 0 and nothing is called" {
    CLAUDE_CODE_REMOTE=false run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ -z "$output" ]
    [ ! -s "$CALLS" ]
}

@test "CLAUDE_CODE_REMOTE=true: fetches then builds in CLAUDE_PROJECT_DIR" {
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" run "$SCRIPT"
    [ "$status" -eq 0 ]
    mapfile -t calls < <(grep " cargo " "$CALLS")
    [ "${#calls[@]}" -eq 2 ]
    [ "${calls[0]}" = "$PROJECT cargo fetch --locked" ]
    [ "${calls[1]}" = "$PROJECT cargo build --workspace --all-targets --locked" ]
}

@test "CLAUDE_PROJECT_DIR unset: runs in the repo root found from the script" {
    cd "$BATS_TEST_TMPDIR"
    CLAUDE_CODE_REMOTE=true run "$SCRIPT"
    [ "$status" -eq 0 ]
    mapfile -t calls < <(grep " cargo " "$CALLS")
    [ "${#calls[@]}" -eq 2 ]
    [ "${calls[0]}" = "$REPO_ROOT cargo fetch --locked" ]
}

@test "the pinned mise is already present: nothing is downloaded" {
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ -z "$(calls_of curl)" ]
    cmp "$HOME/.local/bin/mise" "$BATS_TEST_TMPDIR/mise.orig"
}

@test "a different mise version: the hook downloads the pinned one (fake curl fails)" {
    FAKE_MISE_VERSION=0.0.1 CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" run "$SCRIPT"
    [ "$status" -ne 0 ]
    [[ "$(calls_of curl)" == *"/jdx/mise/releases/download/"* ]]
    [ -z "$(calls_of cargo)" ]
    # The failed download leaves no temp file, and the existing mise as it was.
    shopt -s nullglob
    leftovers=("$HOME"/.local/bin/.mise.*)
    [ "${#leftovers[@]}" -eq 0 ]
    cmp "$HOME/.local/bin/mise" "$BATS_TEST_TMPDIR/mise.orig"
}

@test "mise install runs locked, with bats left out" {
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ "$(calls_of mise | head -n 1)" = "mise trust --quiet $PROJECT/mise.toml" ]
    [ "$(calls_of mise | grep '^mise install')" = \
        "mise install --quiet MISE_LOCKED=1 MISE_DISABLE_TOOLS=http:bats" ]
}

@test "a failing mise install fails the hook before rustup and cargo" {
    MISE_INSTALL_STATUS=1 CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" run "$SCRIPT"
    [ "$status" -ne 0 ]
    [ -z "$(calls_of rustup)" ]
    [ -z "$(calls_of cargo)" ]
}

@test "a bats install failure only warns, and setup continues" {
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" run "$SCRIPT"
    [ "$status" -eq 0 ]
    [[ "$output" == *"session-start: bats not installed"* ]]
    first_git="$(calls_of git | head -n 1)"
    [[ "$first_git" == "git -C $TMPDIR/"*" init -q" ]]
    [ ! -e "$HOME/.local/bin/bats" ]
    [ ! -e "$HOME/.local/share/bats-core" ]
    [ "$(calls_of cargo | tail -n 1)" = "cargo build --workspace --all-targets --locked" ]
}

@test "bats checkout at the pinned commit: installs and links bats" {
    FAKE_GIT_HEAD="$BATS_COMMIT_PIN" CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" \
        run "$SCRIPT"
    [ "$status" -eq 0 ]
    [[ "$output" != *"bats not installed"* ]]
    calls_of git | grep -qxE \
        "git -C [^ ]+ fetch -q --depth 1 https://github.com/bats-core/bats-core.git $BATS_COMMIT_PIN"
    [ "$(readlink "$HOME/.local/bin/bats")" = "$BATS_PREFIX/bin/bats" ]
    [ "$("$HOME/.local/bin/bats" --version)" = "Bats $BATS_VERSION_PIN" ]
}

@test "bats checkout at another commit: warns, installs nothing, setup continues" {
    FAKE_GIT_HEAD=1111111111111111111111111111111111111111 CLAUDE_CODE_REMOTE=true \
        CLAUDE_PROJECT_DIR="$PROJECT" run --separate-stderr "$SCRIPT"
    [ "$status" -eq 0 ]
    [[ "$stderr" == *"session-start: bats not installed"* ]]
    [[ "$stderr" == *"expected $BATS_COMMIT_PIN"* ]]
    [ ! -e "$HOME/.local/bin/bats" ]
    [ ! -e "$BATS_PREFIX" ]
    [ "$(calls_of cargo | tail -n 1)" = "cargo build --workspace --all-targets --locked" ]
}

@test "bats already installed at the pinned version: git is not called" {
    install_fake_bats
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" run "$SCRIPT"
    [ "$status" -eq 0 ]
    [[ "$output" != *"bats not installed"* ]]
    [ -z "$(calls_of git)" ]
}

@test "installs the gps-skills plugin at user scope, before mise" {
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" run "$SCRIPT"
    [ "$status" -eq 0 ]
    [ "$(calls_of claude)" = \
        "claude plugin install gps-skills --marketplace grantspeelman/skills --scope user" ]
    [ "$(awk '{ print $2 }' "$CALLS" | grep -m 1 -xE 'claude|mise')" = claude ]
}

@test "a failing plugin install only warns, and setup continues" {
    CLAUDE_STATUS=1 CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" \
        run --separate-stderr "$SCRIPT"
    [ "$status" -eq 0 ]
    [[ "$stderr" == *"session-start: gps-skills plugin not installed"* ]]
    [ "$(calls_of cargo | tail -n 1)" = "cargo build --workspace --all-targets --locked" ]
}

@test "no claude CLI on PATH: warns, skips the plugin, and setup continues" {
    rm "$FAKES/claude"
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" run --separate-stderr "$SCRIPT"
    [ "$status" -eq 0 ]
    [[ "$stderr" == *"session-start: claude CLI not found"* ]]
    [ -z "$(calls_of claude)" ]
    [ "$(calls_of cargo | tail -n 1)" = "cargo build --workspace --all-targets --locked" ]
}

@test "setup steps run in order: lefthook, rustup, cargo, flutter" {
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" run "$SCRIPT"
    [ "$status" -eq 0 ]
    mapfile -t calls < <(grep -E " (lefthook|rustup|cargo|flutter) " "$CALLS")
    [ "${#calls[@]}" -eq 5 ]
    [ "${calls[0]}" = "$PROJECT lefthook install" ]
    [ "${calls[1]}" = "$PROJECT rustup toolchain install" ]
    [ "${calls[2]}" = "$PROJECT cargo fetch --locked" ]
    [ "${calls[3]}" = "$PROJECT cargo build --workspace --all-targets --locked" ]
    [ "${calls[4]}" = "$PROJECT/app flutter pub get --enforce-lockfile" ]
}

@test "a failing cargo fails the hook and stops before the build" {
    CARGO_STATUS=101 CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" run "$SCRIPT"
    [ "$status" -ne 0 ]
    mapfile -t calls < <(grep " cargo " "$CALLS")
    [ "${#calls[@]}" -eq 1 ]
    [ "${calls[0]}" = "$PROJECT cargo fetch --locked" ]
    [ -z "$(calls_of flutter)" ]
}

@test "the env block is written once and replaced on rerun, other lines kept" {
    env_file="$BATS_TEST_TMPDIR/env"
    echo "export BEFORE=1" > "$env_file"
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" CLAUDE_ENV_FILE="$env_file" run "$SCRIPT"
    [ "$status" -eq 0 ]
    echo "export AFTER=2" >> "$env_file"
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" CLAUDE_ENV_FILE="$env_file" run "$SCRIPT"
    [ "$status" -eq 0 ]
    mapfile -t lines < "$env_file"
    [ "${#lines[@]}" -eq 8 ]
    [ "${lines[0]}" = "export BEFORE=1" ]
    [ "${lines[1]}" = "export AFTER=2" ]
    [ "${lines[2]}" = "# >>> session-start.sh" ]
    [ "${lines[3]}" = "$(printf 'export PATH=%q:"$PATH"' "$TOOLBIN:$HOME/.local/bin")" ]
    [ "${lines[4]}" = "export MISE_LOCKED=1" ]
    [ "${lines[5]}" = "export MISE_DISABLE_TOOLS=http:bats" ]
    [ "${lines[6]}" = "export FLUTTER_SUPPRESS_ANALYTICS=true" ]
    [ "${lines[7]}" = "# <<< session-start.sh" ]
}

@test "mise [env] values are quoted so the env file reproduces them" {
    value="$(printf 'a b '\''c'\'' $HOME `x`\nd')"
    FAKE_MISE_ENV="$(jq -cn --arg v "$value" '{WEIRD: $v, PATH: "/no"}')"
    export FAKE_MISE_ENV
    env_file="$BATS_TEST_TMPDIR/env"
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" CLAUDE_ENV_FILE="$env_file" run "$SCRIPT"
    [ "$status" -eq 0 ]
    got="$(env -i /bin/bash -c '. "$1"; printf "%s" "$WEIRD"' _ "$env_file")"
    [ "$got" = "$value" ]
}

@test "an unterminated start marker and the lines after it are kept" {
    env_file="$BATS_TEST_TMPDIR/env"
    printf '# >>> session-start.sh\nexport KEEP=1\n' > "$env_file"
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" CLAUDE_ENV_FILE="$env_file" run "$SCRIPT"
    [ "$status" -eq 0 ]
    mapfile -t lines < "$env_file"
    [ "${lines[0]}" = "# >>> session-start.sh" ]
    [ "${lines[1]}" = "export KEEP=1" ]
    [ "${lines[2]}" = "# >>> session-start.sh" ]
    [ "${lines[-1]}" = "# <<< session-start.sh" ]
    # A rerun replaces only the hook's own block and still keeps the orphan lines.
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" CLAUDE_ENV_FILE="$env_file" run "$SCRIPT"
    [ "$status" -eq 0 ]
    mapfile -t lines < "$env_file"
    [ "${lines[0]}" = "# >>> session-start.sh" ]
    [ "${lines[1]}" = "export KEEP=1" ]
    [ "$(grep -cx '# >>> session-start.sh' "$env_file")" -eq 2 ]
    [ "$(grep -cx '# <<< session-start.sh' "$env_file")" -eq 1 ]
}

@test "CLAUDE_ENV_FILE unset: warns that PATH is not set for later commands" {
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$PROJECT" run "$SCRIPT"
    [ "$status" -eq 0 ]
    [[ "$output" == *"CLAUDE_ENV_FILE is not set"* ]]
}

@test "settings.json command works when the project path has a space" {
    project="$BATS_TEST_TMPDIR/my project"
    mkdir -p "$project/.claude/hooks" "$project/app" "$project/scripts"
    cp "$SCRIPT" "$project/.claude/hooks/session-start.sh"
    cp "$SETUP" "$project/scripts/cloud-setup.sh"
    command=$(jq -er '.hooks.SessionStart[0].hooks[0].command' "$REPO_ROOT/.claude/settings.json")
    CLAUDE_CODE_REMOTE=true CLAUDE_PROJECT_DIR="$project" run sh -c "$command"
    [ "$status" -eq 0 ]
    mapfile -t calls < <(grep " cargo " "$CALLS")
    [ "${#calls[@]}" -eq 2 ]
    [ "${calls[0]}" = "$project cargo fetch --locked" ]
    [ "${calls[1]}" = "$project cargo build --workspace --all-targets --locked" ]
}
