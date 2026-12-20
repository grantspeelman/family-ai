#!/usr/bin/env bats
# Tests the Grok Build cloud entry points: environment.json and the baseInstall
# and install wrappers. The wrappers are checked as text, and cloud-setup.sh is
# what they invoke. Needs jq; no Docker or network.
bats_require_minimum_version 1.5.0

setup() {
    REPO_ROOT="$(cd "$BATS_TEST_DIRNAME/.." && pwd)"
    ENV_JSON="$REPO_ROOT/.cursor/environment.json"
    BASE="$REPO_ROOT/.cursor/grok-base-install.sh"
    INSTALL="$REPO_ROOT/.cursor/grok-install.sh"
    CD_LINE="[ ! -d '/agent/repos/family-ai' ] || cd '/agent/repos/family-ai' || exit \$?"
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

# A checkout the entry commands can find, with cloud-setup stubbed so the test
# only checks that the shared setup is reached.
make_stub_checkout() {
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

@test "environment.json commands search /workspace after the required cd" {
    jq -er '.baseInstall' "$ENV_JSON" | grep -Fq '/workspace'
    jq -er '.install' "$ENV_JSON" | grep -Fq '/workspace'
}

@test "baseInstall command from the repo root reaches the shared setup" {
    checkout="$BATS_TEST_TMPDIR/checkout"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"
    cmd=$(jq -er '.baseInstall' "$ENV_JSON")
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$checkout"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$checkout" ]
}

@test "install command from the repo root reaches the shared setup" {
    checkout="$BATS_TEST_TMPDIR/checkout"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"
    cmd=$(jq -er '.install' "$ENV_JSON")
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$checkout"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=project root=$checkout" ]
}

@test "baseInstall command from a fake /agent directory finds the checkout" {
    agent="$BATS_TEST_TMPDIR/agent"
    checkout="$agent/workspace"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"
    cmd=$(jq -er '.baseInstall' "$ENV_JSON")
    CLOUD_SETUP_STAMP="$stamp" run bash -c "cd \"\$1\" && $cmd" _ "$agent"
    [ "$status" -eq 0 ]
    [ "$(cat "$stamp")" = "platform=grok phase=toolchain root=$checkout" ]
}

@test "install command from a fake /agent directory finds the checkout" {
    agent="$BATS_TEST_TMPDIR/agent"
    checkout="$agent/workspace"
    make_stub_checkout "$checkout"
    stamp="$BATS_TEST_TMPDIR/stamp"
    cmd=$(jq -er '.install' "$ENV_JSON")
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
