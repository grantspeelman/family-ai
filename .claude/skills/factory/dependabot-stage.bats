#!/usr/bin/env bats
# The factory's stage change for Dependabot PRs, run against a fake gh first on
# PATH that keeps one PR's labels in a file and logs every call. Needs no
# network.

setup() {
    SCRIPT="$BATS_TEST_DIRNAME/dependabot-stage.sh"
    SHIMS="$BATS_TEST_TMPDIR/shims"
    LABELS="$BATS_TEST_TMPDIR/labels"
    CALLS="$BATS_TEST_TMPDIR/calls"
    ALL_CALLS="$BATS_TEST_TMPDIR/all-calls"
    READS="$BATS_TEST_TMPDIR/reads"
    mkdir -p "$SHIMS"
    : >"$LABELS"
    : >"$CALLS"
    : >"$ALL_CALLS"
    : >"$READS"
    export LABELS CALLS ALL_CALLS READS
    unset GH_READ_STATUS GH_READ2_STATUS GH_WRITE_STATUS GH_WRITE_NOOP
    # Every call is logged to ALL_CALLS; writes also to CALLS. Only REST calls
    # through `gh api` are allowed, as in a cloud session.
    # GET prints one label name per line, as --jq '.[].name' would. The first
    # GET exits GH_READ_STATUS, later ones (the read-back) GH_READ2_STATUS.
    # DELETE removes the label named at the end of the path; POST adds each
    # labels[]= field. Neither changes the labels if GH_WRITE_NOOP is set.
    cat >"$SHIMS/gh" <<'SHIM'
#!/bin/bash
echo "$*" >>"$ALL_CALLS"
[ "$1" = api ] || exit 99
shift
method=GET path= fields=()
while [ "$#" -gt 0 ]; do
    case "$1" in
    -X) method=$2; shift 2 ;;
    -f) fields+=("$2"); shift 2 ;;
    --jq) shift 2 ;;
    --silent) shift ;;
    -*) exit 98 ;;
    *) path=$1; shift ;;
    esac
done
base='repos/{owner}/{repo}/issues/42/labels'
case "$method $path" in
"GET $base?per_page=100")
    echo read >>"$READS"
    if [ "$(wc -l <"$READS")" -eq 1 ]; then
        status=${GH_READ_STATUS:-0}
    else
        status=${GH_READ2_STATUS:-0}
    fi
    [ "$status" -eq 0 ] || exit "$status"
    cat "$LABELS"
    ;;
"DELETE $base/"*)
    echo "DELETE ${path#"$base/"}" >>"$CALLS"
    [ "${GH_WRITE_STATUS:-0}" -eq 0 ] || exit "$GH_WRITE_STATUS"
    [ -z "${GH_WRITE_NOOP:-}" ] || exit 0
    grep -vxF -- "${path#"$base/"}" "$LABELS" >"$LABELS.new"
    mv "$LABELS.new" "$LABELS"
    ;;
"POST $base")
    echo "POST ${fields[*]}" >>"$CALLS"
    [ "${GH_WRITE_STATUS:-0}" -eq 0 ] || exit "$GH_WRITE_STATUS"
    [ -z "${GH_WRITE_NOOP:-}" ] || exit 0
    for f in "${fields[@]}"; do
        printf '%s\n' "${f#labels[]=}" >>"$LABELS"
    done
    ;;
*) exit 97 ;;
esac
SHIM
    chmod +x "$SHIMS/gh"
    export PATH="$SHIMS:$PATH"
}

@test "an unlabelled PR gets the stage label" {
    run "$SCRIPT" 42 review
    [ "$status" -eq 0 ]
    [ "$(cat "$CALLS")" = "POST labels[]=factory:review" ]
    [ "$(cat "$LABELS")" = "factory:review" ]
}

@test "moving a stage removes the old label and adds the new" {
    printf 'dependencies\nfactory:review\n' >"$LABELS"
    run "$SCRIPT" 42 approval
    [ "$status" -eq 0 ]
    [ "$(cat "$CALLS")" = "$(printf 'DELETE factory:review\nPOST labels[]=factory:approval')" ]
    [ "$(sort "$LABELS" | tr '\n' ' ')" = "dependencies factory:approval " ]
}

@test "every other stage label is removed, other labels are kept" {
    printf 'factory:backlog\nfactory:spec\nfactory:build\nfactory:approval\nfactory:other\nrust\n' >"$LABELS"
    run "$SCRIPT" 42 needs-human
    [ "$status" -eq 0 ]
    [ "$(sort "$LABELS" | tr '\n' ' ')" = "factory:other needs-human rust " ]
}

@test "leaving needs-human removes it" {
    printf 'needs-human\n' >"$LABELS"
    run "$SCRIPT" 42 review
    [ "$status" -eq 0 ]
    [ "$(cat "$LABELS")" = "factory:review" ]
}

@test "none removes every stage label" {
    printf 'factory:approval\ndependencies\n' >"$LABELS"
    run "$SCRIPT" 42 none
    [ "$status" -eq 0 ]
    [ "$(cat "$CALLS")" = "DELETE factory:approval" ]
    [ "$(cat "$LABELS")" = "dependencies" ]
}

@test "already at the stage: no write" {
    printf 'factory:review\n' >"$LABELS"
    run "$SCRIPT" 42 review
    [ "$status" -eq 0 ]
    [ ! -s "$CALLS" ]
}

@test "none on a PR with no stage label: no write" {
    run "$SCRIPT" 42 none
    [ "$status" -eq 0 ]
    [ ! -s "$CALLS" ]
}

@test "only gh api is called" {
    printf 'factory:review\n' >"$LABELS"
    run "$SCRIPT" 42 approval
    [ "$status" -eq 0 ]
    run grep -v '^api ' "$ALL_CALLS"
    [ "$status" -eq 1 ]
}

@test "a failed read fails" {
    GH_READ_STATUS=1 run "$SCRIPT" 42 review
    [ "$status" -eq 2 ]
    [ ! -s "$CALLS" ]
}

@test "a failed write fails" {
    printf 'factory:review\n' >"$LABELS"
    GH_WRITE_STATUS=1 run "$SCRIPT" 42 approval
    [ "$status" -eq 2 ]
}

@test "a failed read-back after a good write fails" {
    GH_READ2_STATUS=1 run "$SCRIPT" 42 review
    [ "$status" -eq 2 ]
    [ "$(cat "$CALLS")" = "POST labels[]=factory:review" ]
    [ "$(wc -l <"$READS")" -eq 2 ]
}

@test "a write that exits 0 but doesn't land fails" {
    printf 'factory:review\n' >"$LABELS"
    GH_WRITE_NOOP=1 run "$SCRIPT" 42 approval
    [ "$status" -eq 2 ]
}

@test "bad arguments fail without calling gh" {
    for a in "" "42" "42 spec" "42 build" "42 backlog" "42 merged" "x review" "-1 review" "42 review extra"; do
        # shellcheck disable=SC2086
        run "$SCRIPT" $a
        [ "$status" -eq 2 ]
    done
    [ ! -s "$ALL_CALLS" ]
}
