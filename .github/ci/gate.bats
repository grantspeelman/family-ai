#!/usr/bin/env bats
# Tests gate.sh, the check of the required `ci` job in devcontainer-ci.yml,
# against sample `needs` JSON. Needs jq; no Docker or network.
bats_require_minimum_version 1.5.0

setup() {
    SCRIPT="$BATS_TEST_DIRNAME/gate.sh"
    export GITHUB_STEP_SUMMARY="$BATS_TEST_TMPDIR/summary.md"
    ALL_RUN='{"image":true,"tests":true,"app":true}'
    DOCS_ONLY='{"image":false,"tests":false,"app":false}'
}

# Builds a needs object: the changes job with the given result and plan, the
# secret scan with the given result, then <job> <result> pairs.
needs() {
    local changes=$1 plan=$2 secrets=$3
    shift 3
    local json
    json=$(jq -cn --arg c "$changes" --arg p "$plan" --arg s "$secrets" \
        '{changes: {result: $c, outputs: {jobs: $p}}, secrets: {result: $s, outputs: {}}}')
    while [ "$#" -gt 0 ]; do
        json=$(jq -c --arg j "$1" --arg r "$2" '.[$j] = {result: $r, outputs: {}}' <<<"$json")
        shift 2
    done
    printf '%s' "$json"
}

gate() {
    NEEDS="$1" run "$SCRIPT"
}

@test "every job succeeded: passes" {
    gate "$(needs success "$ALL_RUN" success image success tests success app success)"
    [ "$status" -eq 0 ]
}

@test "a docs-only change, heavy jobs skipped as planned: passes and says why" {
    gate "$(needs success "$DOCS_ONLY" success image skipped tests skipped app skipped)"
    [ "$status" -eq 0 ]
    grep -qF '| image | skipped | its area is untouched |' "$GITHUB_STEP_SUMMARY"
    grep -qF '| changes | success |' "$GITHUB_STEP_SUMMARY"
}

@test "a failed job fails" {
    gate "$(needs success "$ALL_RUN" success image success tests failure app success)"
    [ "$status" -eq 1 ]
    grep -qF '| tests | failure |' "$GITHUB_STEP_SUMMARY"
}

@test "a cancelled job fails" {
    gate "$(needs success "$ALL_RUN" success image cancelled tests success app success)"
    [ "$status" -eq 1 ]
}

@test "a failed job fails even when its area is untouched" {
    gate "$(needs success "$DOCS_ONLY" success image failure tests skipped app skipped)"
    [ "$status" -eq 1 ]
}

@test "a job skipped although its area changed fails" {
    gate "$(needs success '{"image":true,"tests":false,"app":false}' success \
        image skipped tests skipped app skipped)"
    [ "$status" -eq 1 ]
    grep -qF '| image | skipped | skipped although its area changed |' "$GITHUB_STEP_SUMMARY"
}

@test "a skipped job the plan does not name fails" {
    gate "$(needs success '{"tests":false,"app":false}' success image skipped tests skipped app skipped)"
    [ "$status" -eq 1 ]
}

@test "a plan entry that is not the boolean false does not allow a skip" {
    for value in '"false"' null 0 '[]'; do
        gate "$(needs success "{\"image\":$value}" success image skipped)"
        [ "$status" -eq 1 ] || { echo "$value allowed a skip"; false; }
    done
}

@test "a failed change detection fails, and its skipped jobs with it" {
    gate "$(needs failure "" success image skipped tests skipped app skipped)"
    [ "$status" -eq 1 ]
    grep -qF '| changes | failure |' "$GITHUB_STEP_SUMMARY"
}

@test "a skipped or cancelled change detection fails, even with a plan" {
    for result in skipped cancelled; do
        gate "$(needs "$result" "$DOCS_ONLY" success image skipped tests skipped app skipped)"
        [ "$status" -eq 1 ] || { echo "$result passed"; false; }
    done
}

@test "a plan that is not a JSON object allows no skip" {
    for plan in "" "not json" '["image"]' '"x"'; do
        gate "$(needs success "$plan" success image skipped)"
        [ "$status" -eq 1 ] || { echo "plan $plan allowed a skip"; false; }
    done
}

@test "a plan that is not a JSON object still passes when nothing skipped" {
    gate "$(needs success "not json" success image success)"
    [ "$status" -eq 0 ]
}

@test "a skipped secret scan fails, even if the plan names it" {
    gate "$(needs success '{"secrets":false,"image":false}' skipped image skipped)"
    [ "$status" -eq 1 ]
}

@test "a skipped change detection fails, even if the plan names it" {
    gate "$(needs skipped '{"changes":false}' success)"
    [ "$status" -eq 1 ]
}

@test "needs without the change detection or the secret scan fails" {
    gate '{"secrets":{"result":"success","outputs":{}},"image":{"result":"success","outputs":{}}}'
    [ "$status" -eq 1 ]
    gate '{"changes":{"result":"success","outputs":{"jobs":"{}"}},"image":{"result":"success","outputs":{}}}'
    [ "$status" -eq 1 ]
}

@test "an empty needs object fails" {
    gate '{}'
    [ "$status" -eq 1 ]
}

@test "needs that is not a JSON object fails" {
    for value in '' 'not json' '[]' 'null'; do
        gate "$value"
        [ "$status" -eq 1 ] || { echo "$value passed"; false; }
    done
}

@test "a missing NEEDS fails" {
    run env -u NEEDS "$SCRIPT"
    [ "$status" -eq 1 ]
}
