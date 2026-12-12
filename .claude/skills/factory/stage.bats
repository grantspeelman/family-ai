#!/usr/bin/env bats
# The factory's stage change, run against a fake gh first on PATH that keeps
# one issue's labels in a file and logs each edit. Needs no network.

setup() {
    SCRIPT="$BATS_TEST_DIRNAME/stage.sh"
    SHIMS="$BATS_TEST_TMPDIR/shims"
    LABELS="$BATS_TEST_TMPDIR/labels"
    CALLS="$BATS_TEST_TMPDIR/calls"
    mkdir -p "$SHIMS"
    : >"$LABELS"
    : >"$CALLS"
    export LABELS CALLS
    unset GH_VIEW_STATUS GH_EDIT_STATUS GH_EDIT_NOOP
    # view prints one label name per line, as --jq '.labels[].name' would.
    # edit applies --remove-label and --add-label to the labels file, unless
    # GH_EDIT_NOOP is set.
    cat >"$SHIMS/gh" <<'SHIM'
#!/bin/bash
case "$1 $2" in
"issue view")
    [ "${GH_VIEW_STATUS:-0}" -eq 0 ] || exit "$GH_VIEW_STATUS"
    cat "$LABELS"
    ;;
"issue edit")
    echo "$*" >>"$CALLS"
    [ "${GH_EDIT_STATUS:-0}" -eq 0 ] || exit "$GH_EDIT_STATUS"
    [ -z "${GH_EDIT_NOOP:-}" ] || exit 0
    shift 3
    while [ "$#" -gt 0 ]; do
        case "$1" in
        --remove-label) grep -vxF -- "$2" "$LABELS" >"$LABELS.new"; mv "$LABELS.new" "$LABELS" ;;
        --add-label) printf '%s\n' "$2" >>"$LABELS" ;;
        esac
        shift 2
    done
    ;;
*) exit 99 ;;
esac
SHIM
    chmod +x "$SHIMS/gh"
    export PATH="$SHIMS:$PATH"
}

@test "an unlabelled issue gets the stage label" {
    run "$SCRIPT" 42 spec
    [ "$status" -eq 0 ]
    [ "$(cat "$CALLS")" = "issue edit 42 --add-label factory:spec" ]
    [ "$(cat "$LABELS")" = "factory:spec" ]
}

@test "moving a stage removes the old label and adds the new in one call" {
    printf 'bug\nfactory:build\n' >"$LABELS"
    run "$SCRIPT" 42 review
    [ "$status" -eq 0 ]
    [ "$(cat "$CALLS")" = "issue edit 42 --remove-label factory:build --add-label factory:review" ]
    [ "$(sort "$LABELS" | tr '\n' ' ')" = "bug factory:review " ]
}

@test "every other stage label is removed, other labels are kept" {
    printf 'factory:backlog\nfactory:spec\nneeds-human\nfactory:other\n' >"$LABELS"
    run "$SCRIPT" 7 build
    [ "$status" -eq 0 ]
    [ "$(sort "$LABELS" | tr '\n' ' ')" = "factory:build factory:other " ]
}

@test "needs-human replaces the factory stage label" {
    printf 'factory:approval\n' >"$LABELS"
    run "$SCRIPT" 42 needs-human
    [ "$status" -eq 0 ]
    [ "$(cat "$CALLS")" = "issue edit 42 --remove-label factory:approval --add-label needs-human" ]
}

@test "leaving needs-human removes it" {
    printf 'needs-human\n' >"$LABELS"
    run "$SCRIPT" 42 build
    [ "$status" -eq 0 ]
    [ "$(cat "$LABELS")" = "factory:build" ]
}

@test "none removes every stage label" {
    printf 'factory:approval\nbug\n' >"$LABELS"
    run "$SCRIPT" 42 none
    [ "$status" -eq 0 ]
    [ "$(cat "$LABELS")" = "bug" ]
}

@test "already at the stage: no edit" {
    printf 'factory:review\n' >"$LABELS"
    run "$SCRIPT" 42 review
    [ "$status" -eq 0 ]
    [ ! -s "$CALLS" ]
}

@test "none on an issue with no stage label: no edit" {
    run "$SCRIPT" 42 none
    [ "$status" -eq 0 ]
    [ ! -s "$CALLS" ]
}

@test "a failed read fails" {
    GH_VIEW_STATUS=1 run "$SCRIPT" 42 spec
    [ "$status" -eq 2 ]
    [ ! -s "$CALLS" ]
}

@test "a failed edit fails" {
    GH_EDIT_STATUS=1 run "$SCRIPT" 42 spec
    [ "$status" -eq 2 ]
}

@test "an edit that exits 0 but doesn't land fails" {
    GH_EDIT_NOOP=1 run "$SCRIPT" 42 spec
    [ "$status" -eq 2 ]
}

@test "bad arguments fail without calling gh" {
    for a in "" "42" "42 merged" "x spec" "-1 spec" "42 spec extra"; do
        # shellcheck disable=SC2086
        run "$SCRIPT" $a
        [ "$status" -eq 2 ]
    done
    [ ! -s "$CALLS" ]
}
