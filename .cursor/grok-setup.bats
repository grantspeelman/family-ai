#!/usr/bin/env bats
# Tests the Grok Build cloud entry points: environment.json and the baseInstall
# and install wrappers. The wrappers are checked as text, and cloud-setup.sh is
# what they invoke. Needs jq; no Docker or network.
bats_require_minimum_version 1.5.0

LIVE_CHECKOUT=/agent/repos/family-ai
LIVE_STUB_MARKER=.grok-setup-bats-owned-stub
LIVE_STUB_PREFIX=grok-setup-bats-owned:

# Reclaim a leftover stub from a killed earlier run of this file. A live path
# without the owned-stub marker prefix is a real or foreign checkout and stays.
reclaim_leftover_owned_live_stub() {
    local marker="$LIVE_CHECKOUT/$LIVE_STUB_MARKER"
    local content
    if [ -e "$LIVE_CHECKOUT" ] && [ -f "$marker" ]; then
        content=$(cat "$marker")
        case "$content" in
            "$LIVE_STUB_PREFIX"*)
                rm -rf "$LIVE_CHECKOUT"
                ;;
        esac
    fi
}

setup_file() {
    reclaim_leftover_owned_live_stub
}

setup() {
    REPO_ROOT="$(cd "$BATS_TEST_DIRNAME/.." && pwd)"
    ENV_JSON="$REPO_ROOT/.cursor/environment.json"
    BASE="$REPO_ROOT/.cursor/grok-base-install.sh"
    INSTALL="$REPO_ROOT/.cursor/grok-install.sh"
    CD_LINE="[ ! -d '/agent/repos/family-ai' ] || cd '/agent/repos/family-ai' || exit \$?"
    LIVE_STUB_TOKEN="${LIVE_STUB_PREFIX}${BASHPID:-$$}-${BATS_TEST_NUMBER:-0}-${RANDOM}${RANDOM}"
    reclaim_leftover_owned_live_stub
}

teardown() {
    remove_owned_live_stub
}

# First non-comment, non-shebang line of a script.
first_code_line() {
    awk 'NR == 1 && /^#!/ { next } /^[[:space:]]*#/ { next } /^[[:space:]]*$/ { next } { print; exit }' "$1"
}

@test "environment.json exists and names ubuntu, ubuntu, and empty start" {
    [ -f "$ENV_JSON" ]
    jq -e '.platform == "ubuntu" and .user == "ubuntu" and .start == ""' "$ENV_JSON"
}

@test "environment.json runs the committed wrappers rather than a huge inline script" {
    jq -e '.baseInstall | test("grok-base-install\\.sh")' "$ENV_JSON"
    jq -e '.install | test("grok-install\\.sh")' "$ENV_JSON"
}

@test "environment.json cd's into the repo before running a wrapper" {
    jq -er '.baseInstall' "$ENV_JSON" | grep -Fq "[ ! -d '/agent/repos/family-ai' ] || cd '/agent/repos/family-ai' || exit \$?"
    jq -er '.install' "$ENV_JSON" | grep -Fq "[ ! -d '/agent/repos/family-ai' ] || cd '/agent/repos/family-ai' || exit \$?"
}

@test "baseInstall wrapper starts with the repo cd line" {
    [ -f "$BASE" ]
    [ "$(first_code_line "$BASE")" = "$CD_LINE" ]
}

@test "install wrapper starts with the repo cd line" {
    [ -f "$INSTALL" ]
    [ "$(first_code_line "$INSTALL")" = "$CD_LINE" ]
}

@test "baseInstall wrapper runs the shared setup in grok toolchain mode" {
    grep -q 'CLOUD_SETUP_PLATFORM=grok' "$BASE"
    grep -q 'CLOUD_SETUP_PHASE=toolchain' "$BASE"
    grep -q 'scripts/cloud-setup.sh' "$BASE"
}

@test "install wrapper runs the shared setup in grok project mode" {
    grep -q 'CLOUD_SETUP_PLATFORM=grok' "$INSTALL"
    grep -q 'CLOUD_SETUP_PHASE=project' "$INSTALL"
    grep -q 'scripts/cloud-setup.sh' "$INSTALL"
}

@test "chromeExecutablePath is the image Chrome" {
    path=$(jq -er '.chromeExecutablePath' "$ENV_JSON")
    [ "$path" = "/usr/local/bin/google-chrome" ]
}

# Path that the rewritten stub-checkout cd line targets. It must not exist.
absent_live_cd_path() {
    printf '%s\n' "$BATS_TEST_TMPDIR/absent-live-checkout"
}

# Rewrite both quoted operands of the live-path cd line. Unquoted search
# candidates, including /agent/repos/family-ai, stay unchanged.
rewrite_live_cd_target() {
    local absent
    absent=$(absent_live_cd_path)
    sed "s|'${LIVE_CHECKOUT}'|'${absent}'|g"
}

hermetic_env_cmd() {
    jq -er "$1" "$ENV_JSON" | rewrite_live_cd_target
}

# A checkout the entry commands can find, with cloud-setup stubbed so the test
# only checks that the shared setup is reached. Wrappers keep the production
# cd line so a live-path test can run the real scripts.
make_production_stub_checkout() {
    local dest=$1
    mkdir -p "$dest/.cursor" "$dest/scripts"
    cp "$BASE" "$dest/.cursor/grok-base-install.sh"
    cp "$INSTALL" "$dest/.cursor/grok-install.sh"
    chmod +x "$dest/.cursor/grok-base-install.sh" "$dest/.cursor/grok-install.sh"
    cat > "$dest/scripts/cloud-setup.sh" <<'EOF'
#!/usr/bin/env bash
printf 'platform=%s phase=%s root=%s\n' \
    "${CLOUD_SETUP_PLATFORM:-}" "${CLOUD_SETUP_PHASE:-}" "${CLOUD_SETUP_ROOT:-}" \
    > "${CLOUD_SETUP_STAMP:?}"
EOF
    chmod +x "$dest/scripts/cloud-setup.sh"
}

# Stub checkout used by fallback execution tests. The copied wrappers rewrite
# the live-path cd so those tests stay inside the stub when the live path exists.
make_stub_checkout() {
    local dest=$1
    local wrapper
    make_production_stub_checkout "$dest"
    for wrapper in grok-base-install.sh grok-install.sh; do
        rewrite_live_cd_target < "$dest/.cursor/$wrapper" > "$dest/.cursor/$wrapper.rewritten"
        mv "$dest/.cursor/$wrapper.rewritten" "$dest/.cursor/$wrapper"
        chmod +x "$dest/.cursor/$wrapper"
    done
}

# True when the live checkout is absent and this user can create it.
# Walks up to the nearest existing ancestor so CI can skip when /agent is
# missing or unwritable, without requiring root or changing permissions.
live_checkout_can_be_created() {
    local dir parent
    if [ -e "$LIVE_CHECKOUT" ]; then
        return 1
    fi
    dir=$(dirname "$LIVE_CHECKOUT")
    while [ ! -e "$dir" ]; do
        parent=$(dirname "$dir")
        if [ "$parent" = "$dir" ]; then
            return 1
        fi
        dir=$parent
    done
    [ -d "$dir" ] && [ -w "$dir" ] && [ -x "$dir" ]
}

# Create a temporary live checkout only when the real path is absent.
# Refuse to write into or replace a live path that does not carry the owned
# marker. Leftover owned stubs are reclaimed at suite/test start, not here.
# Return 2 when the live parent cannot be created so callers can skip.
create_owned_live_stub() {
    if [ -e "$LIVE_CHECKOUT" ]; then
        echo "refusing to clobber existing $LIVE_CHECKOUT" >&2
        return 1
    fi
    if ! live_checkout_can_be_created; then
        return 2
    fi
    mkdir -p "$(dirname "$LIVE_CHECKOUT")" || return 2
    mkdir "$LIVE_CHECKOUT" || return 2
    printf '%s\n' "$LIVE_STUB_TOKEN" > "$LIVE_CHECKOUT/$LIVE_STUB_MARKER"
    make_production_stub_checkout "$LIVE_CHECKOUT"
}

remove_owned_live_stub() {
    local marker="$LIVE_CHECKOUT/$LIVE_STUB_MARKER"
    if [ -n "${LIVE_STUB_TOKEN:-}" ] && [ -f "$marker" ] &&
        [ "$(cat "$marker")" = "$LIVE_STUB_TOKEN" ]; then
        rm -rf "$LIVE_CHECKOUT"
    fi
}

cwd_after_cd_line() {
    local line=$1
    local start="$BATS_TEST_TMPDIR/cd-start"
    mkdir -p "$start"
    bash -c 'cd "$1" && eval "$2" && pwd' _ "$start" "$line"
}

# Tests that need a live checkout call this. If the path already exists, leave
# it alone. If it is absent and can be created, create an owned stub. If it is
# absent and /agent or /agent/repos cannot be created, skip only this case.
require_live_checkout_or_skip() {
    if [ -e "$LIVE_CHECKOUT" ]; then
        return 0
    fi
    if create_owned_live_stub; then
        return 0
    fi
    skip "cannot create owned live stub at $LIVE_CHECKOUT"
}

@test "environment.json commands search the checkout candidate list after the required cd" {
    local field cmd
    for field in baseInstall install; do
        cmd=$(jq -er --arg f "$field" '.[$f]' "$ENV_JSON")
        printf '%s\n' "$cmd" | grep -Fq 'for candidate in "$PWD" "$PWD/workspace" /workspace /agent/repos/family-ai; do'
    done
}

@test "stub-checkout execution stays in the stub when the live checkout exists" {
    local created=0
    local checkout agent stamp cmd
    if [ ! -e "$LIVE_CHECKOUT" ]; then
        require_live_checkout_or_skip
        created=1
    fi

    checkout="$BATS_TEST_TMPDIR/checkout"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"

    cmd=$(hermetic_env_cmd '.baseInstall')
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$checkout"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$checkout" ]

    rm -f "$stamp"
    cmd=$(hermetic_env_cmd '.install')
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$checkout"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=project root=$checkout" ]

    rm -f "$stamp"
    CLOUD_SETUP_STAMP="$stamp" run bash -c 'cd "$1" && bash .cursor/grok-base-install.sh' _ "$checkout"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$checkout" ]

    rm -f "$stamp"
    CLOUD_SETUP_STAMP="$stamp" run bash -c 'cd "$1" && bash .cursor/grok-install.sh' _ "$checkout"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=project root=$checkout" ]

    agent="$BATS_TEST_TMPDIR/agent"
    checkout="$agent/workspace"
    make_stub_checkout "$checkout"

    rm -f "$stamp"
    cmd=$(hermetic_env_cmd '.baseInstall')
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$agent"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$checkout" ]

    rm -f "$stamp"
    cmd=$(hermetic_env_cmd '.install')
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$agent"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=project root=$checkout" ]

    rm -f "$stamp"
    CLOUD_SETUP_STAMP="$stamp" run bash -c 'cd "$1" && bash "$2"' _ "$agent" \
        "$checkout/.cursor/grok-base-install.sh"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$checkout" ]

    rm -f "$stamp"
    CLOUD_SETUP_STAMP="$stamp" run bash -c 'cd "$1" && bash "$2"' _ "$agent" \
        "$checkout/.cursor/grok-install.sh"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=project root=$checkout" ]

    mkdir -p "$agent/.cursor"
    cp "$checkout/.cursor/grok-base-install.sh" "$agent/.cursor/grok-base-install.sh"
    cp "$checkout/.cursor/grok-install.sh" "$agent/.cursor/grok-install.sh"

    rm -f "$stamp"
    CLOUD_SETUP_STAMP="$stamp" run bash -c 'cd "$1" && bash .cursor/grok-base-install.sh' _ "$agent"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$checkout" ]

    rm -f "$stamp"
    CLOUD_SETUP_STAMP="$stamp" run bash -c 'cd "$1" && bash .cursor/grok-install.sh' _ "$agent"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=project root=$checkout" ]

    if [ "$created" -eq 1 ]; then
        remove_owned_live_stub
    fi
}

@test "production commands use the live checkout when it exists" {
    local created=0
    local start cmd stamp other
    if [ -e "$LIVE_CHECKOUT" ]; then
        # Intentional safety branch: when the live path already exists, prove
        # only the committed cd. Never run cloud-setup against a real Grok
        # tree or any live checkout this test does not own.
        [ -d "$LIVE_CHECKOUT" ]
        start=$(cwd_after_cd_line "$CD_LINE")
        [ "$start" = "$LIVE_CHECKOUT" ]
        start=$(cwd_after_cd_line "$(jq -er '.baseInstall' "$ENV_JSON" | head -n 1)")
        [ "$start" = "$LIVE_CHECKOUT" ]
        start=$(cwd_after_cd_line "$(jq -er '.install' "$ENV_JSON" | head -n 1)")
        [ "$start" = "$LIVE_CHECKOUT" ]
        start=$(cwd_after_cd_line "$(first_code_line "$BASE")")
        [ "$start" = "$LIVE_CHECKOUT" ]
        start=$(cwd_after_cd_line "$(first_code_line "$INSTALL")")
        [ "$start" = "$LIVE_CHECKOUT" ]
        return 0
    fi

    require_live_checkout_or_skip
    created=1
    other="$BATS_TEST_TMPDIR/other-checkout"
    make_stub_checkout "$other"
    stamp="$BATS_TEST_TMPDIR/stamp"

    cmd=$(jq -er '.baseInstall' "$ENV_JSON")
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$other"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$LIVE_CHECKOUT" ]

    rm -f "$stamp"
    cmd=$(jq -er '.install' "$ENV_JSON")
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$other"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=project root=$LIVE_CHECKOUT" ]

    if [ "$created" -eq 1 ]; then
        remove_owned_live_stub
    fi
}

@test "baseInstall command from the repo root reaches the shared setup" {
    checkout="$BATS_TEST_TMPDIR/checkout"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"
    cmd=$(hermetic_env_cmd '.baseInstall')
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$checkout"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$checkout" ]
}

@test "install command from the repo root reaches the shared setup" {
    checkout="$BATS_TEST_TMPDIR/checkout"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"
    cmd=$(hermetic_env_cmd '.install')
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$checkout"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=project root=$checkout" ]
}

@test "baseInstall command from a fake /agent directory finds the checkout" {
    agent="$BATS_TEST_TMPDIR/agent"
    checkout="$agent/workspace"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"
    cmd=$(hermetic_env_cmd '.baseInstall')
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$agent"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$checkout" ]
}

@test "install command from a fake /agent directory finds the checkout" {
    agent="$BATS_TEST_TMPDIR/agent"
    checkout="$agent/workspace"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"
    cmd=$(hermetic_env_cmd '.install')
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$agent"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=project root=$checkout" ]
}

@test "baseInstall wrapper from the repo root reaches the shared setup" {
    checkout="$BATS_TEST_TMPDIR/checkout"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"
    CLOUD_SETUP_STAMP="$stamp" run bash -c 'cd "$1" && bash .cursor/grok-base-install.sh' _ "$checkout"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$checkout" ]
}

@test "install wrapper from the repo root reaches the shared setup" {
    checkout="$BATS_TEST_TMPDIR/checkout"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"
    CLOUD_SETUP_STAMP="$stamp" run bash -c 'cd "$1" && bash .cursor/grok-install.sh' _ "$checkout"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=project root=$checkout" ]
}

@test "baseInstall wrapper invoked from a fake /agent directory finds the checkout" {
    agent="$BATS_TEST_TMPDIR/agent"
    checkout="$agent/workspace"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"
    CLOUD_SETUP_STAMP="$stamp" run bash -c 'cd "$1" && bash "$2"' _ "$agent" \
        "$checkout/.cursor/grok-base-install.sh"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$checkout" ]
}

@test "install wrapper invoked from a fake /agent directory finds the checkout" {
    agent="$BATS_TEST_TMPDIR/agent"
    checkout="$agent/workspace"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"
    CLOUD_SETUP_STAMP="$stamp" run bash -c 'cd "$1" && bash "$2"' _ "$agent" \
        "$checkout/.cursor/grok-install.sh"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=project root=$checkout" ]
}

@test "wrappers search for the checkout when started in a fake /agent directory" {
    agent="$BATS_TEST_TMPDIR/agent"
    checkout="$agent/workspace"
    make_stub_checkout "$checkout"
    mkdir -p "$agent/.cursor"
    cp "$checkout/.cursor/grok-base-install.sh" "$agent/.cursor/grok-base-install.sh"
    cp "$checkout/.cursor/grok-install.sh" "$agent/.cursor/grok-install.sh"
    stamp="$BATS_TEST_TMPDIR/stamp"
    CLOUD_SETUP_STAMP="$stamp" run bash -c 'cd "$1" && bash .cursor/grok-base-install.sh' _ "$agent"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$checkout" ]
    rm -f "$stamp"
    CLOUD_SETUP_STAMP="$stamp" run bash -c 'cd "$1" && bash .cursor/grok-install.sh' _ "$agent"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=project root=$checkout" ]
}
