#!/usr/bin/env bats
# Tests changed-jobs.sh, the path-to-area mapping behind the `changes` job of
# devcontainer-ci.yml. Needs jq; no Docker or network.
bats_require_minimum_version 1.5.0

setup() {
    REPO_ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
    SCRIPT="$BATS_TEST_DIRNAME/changed-jobs.sh"
    WORKFLOW="$REPO_ROOT/.github/workflows/devcontainer-ci.yml"
    ALL_JOBS="app cargo-deny coverage duplication e2e family-app image registry smoke tests workflows"
}

# Runs the script with the given paths, NUL-separated, on stdin.
plan_for() {
    run --separate-stderr bash -c 'printf "%s\0" "$@" | "$0"' "$SCRIPT" "$@"
}

# The jobs the plan in $output runs, sorted and space-separated.
jobs_run() {
    jq -r '[to_entries[] | select(.value == true) | .key] | sort | join(" ")' <<<"$output"
}

@test "a prose Markdown change runs no heavy job" {
    plan_for first-build-pr-sequence.md
    [ "$status" -eq 0 ]
    [ "$(jobs_run)" = "" ]
}

@test "root, docs and agent Markdown together run no heavy job" {
    plan_for README.md AGENTS.md docs/conventions.md docs/github-settings.md \
        ".claude/agents/builder.md" "docs/a name with spaces.md"
    [ "$status" -eq 0 ]
    [ "$(jobs_run)" = "" ]
}

@test "a file the mapping can't place runs every job" {
    for path in Makefile mise.toml mise.lock .gitignore .dockerignore .env.example LICENSE \
        .github/dependabot.yml docs/diagram.png new-dir/notes.txt; do
        plan_for "$path"
        [ "$status" -eq 0 ]
        [ "$(jobs_run)" = "$ALL_JOBS" ] || { echo "$path ran: $(jobs_run)"; false; }
    done
}

@test "an unplaced file among docs still runs every job" {
    plan_for README.md Makefile docs/conventions.md
    [ "$status" -eq 0 ]
    [ "$(jobs_run)" = "$ALL_JOBS" ]
}

@test "an empty change list runs every job" {
    run --separate-stderr "$SCRIPT" </dev/null
    [ "$status" -eq 0 ]
    [ "$(jobs_run)" = "$ALL_JOBS" ]
}

@test "--all runs every job without reading stdin" {
    run --separate-stderr "$SCRIPT" --all </dev/null
    [ "$status" -eq 0 ]
    [ "$(jobs_run)" = "$ALL_JOBS" ]
}

@test "the CI workflow file runs every job" {
    plan_for .github/workflows/devcontainer-ci.yml
    [ "$status" -eq 0 ]
    [ "$(jobs_run)" = "$ALL_JOBS" ]
}

@test "the change-detection logic runs every job" {
    for path in .github/ci/changed-jobs.sh .github/ci/changed-jobs.bats .github/ci/gate.sh \
        .github/ci/gate.bats .github/ci/anything-new; do
        plan_for README.md "$path"
        [ "$status" -eq 0 ]
        [ "$(jobs_run)" = "$ALL_JOBS" ] || { echo "$path ran: $(jobs_run)"; false; }
    done
}

@test "another workflow file runs only the workflows job" {
    plan_for .github/workflows/other.yml .github/workflows/other.yaml
    [ "$status" -eq 0 ]
    [ "$(jobs_run)" = "workflows" ]
}

@test "a dev container change runs every job that builds or uses its image" {
    for path in .devcontainer/Dockerfile .devcontainer/README.md .devcontainer/smoke-test.sh \
        .devcontainer/start.bats .devcontainer/docker-compose.yml; do
        plan_for "$path"
        [ "$status" -eq 0 ]
        [ "$(jobs_run)" = "app coverage e2e image smoke tests" ] || { echo "$path ran: $(jobs_run)"; false; }
    done
}

@test "a Rust change runs the Rust jobs" {
    for path in registry/src/main.rs family-app/src/notes.rs fly-mock/src/main.rs e2e/src/lib.rs \
        registry/Dockerfile family-app/Dockerfile registry/README.md registry/migrations/1.sql \
        Cargo.toml Cargo.lock new-crate/Cargo.toml new-crate/src/lib.rs clippy.toml deny.toml \
        rust-toolchain.toml; do
        plan_for "$path"
        [ "$status" -eq 0 ]
        [ "$(jobs_run)" = "cargo-deny coverage duplication e2e family-app image registry smoke tests" ] \
            || { echo "$path ran: $(jobs_run)"; false; }
    done
}

@test "a Flutter app change runs the app and end-to-end jobs" {
    plan_for app/lib/main.dart app/pubspec.lock app/README.md
    [ "$status" -eq 0 ]
    [ "$(jobs_run)" = "app e2e" ]
}

@test "a pre-commit hook change runs the image and smoke jobs" {
    plan_for lefthook.yml .lefthook/placeholder.sh
    [ "$status" -eq 0 ]
    [ "$(jobs_run)" = "image smoke" ]
}

@test "a script or its bats tests run the image job, which runs every bats file" {
    for path in .claude/skills/factory/stage.sh .claude/skills/factory/SKILL.md \
        .claude/settings.json .claude/hooks/session-start.bats tools/new.sh tools/new.bats; do
        plan_for "$path"
        [ "$status" -eq 0 ]
        [ "$(jobs_run)" = "image" ] || { echo "$path ran: $(jobs_run)"; false; }
    done
}

@test "a .cursor script or setting runs the image job, which runs every bats file" {
    for path in .cursor/environment.json .cursor/grok-base-install.sh \
        .cursor/grok-install.sh .cursor/grok-setup.bats scripts/cloud-setup.sh \
        scripts/cloud-setup.bats; do
        plan_for "$path"
        [ "$status" -eq 0 ]
        [ "$(jobs_run)" = "image" ] || { echo "$path ran: $(jobs_run)"; false; }
    done
}

@test "a .cursor Markdown file runs no heavy job" {
    plan_for .cursor/notes.md
    [ "$status" -eq 0 ]
    [ "$(jobs_run)" = "" ]
}

@test "areas add up: Rust plus app runs both sets" {
    plan_for registry/src/main.rs app/lib/main.dart
    [ "$status" -eq 0 ]
    [ "$(jobs_run)" = "app cargo-deny coverage duplication e2e family-app image registry smoke tests" ]
}

@test "the plan names each job exactly once, as a JSON boolean" {
    plan_for README.md
    [ "$status" -eq 0 ]
    jq -e 'type == "object" and ([.[] | type == "boolean"] | all)' <<<"$output"
    [ "$(jq -r 'keys | join(" ")' <<<"$output")" = "$ALL_JOBS" ]
}

@test "the plan is a single line, as a step output needs" {
    plan_for README.md registry/src/main.rs
    [ "$status" -eq 0 ]
    [ "${#lines[@]}" -eq 1 ]
}

@test "the plan's jobs are exactly ci's needs, less the always-run jobs" {
    needs=$(sed -nE 's/^    needs: \[(.*)\]$/\1/p' "$WORKFLOW" | tr -d ' ' | tr ',' '\n' \
        | grep -vxE 'changes|secrets' | sort | tr '\n' ' ' | sed 's/ $//')
    [ -n "$needs" ]
    [ "$needs" = "$ALL_JOBS" ]
}

@test "every gated job's if: reads its own entry in the plan" {
    for job in $ALL_JOBS; do
        # The job's own if: and needs:, read from its block up to the next job.
        block=$(awk -v job="  $job:" '$0 == job { on = 1; next } on && /^  [^ #]/ { exit } on' "$WORKFLOW")
        grep -qxF "    if: fromJSON(needs.changes.outputs.jobs)['$job']" <<<"$block" \
            || { echo "no if: for $job"; false; }
        grep -qxF "    needs: changes" <<<"$block" || { echo "$job does not need changes"; false; }
    done
}

@test "an unknown option fails" {
    run --separate-stderr "$SCRIPT" --bogus </dev/null
    [ "$status" -eq 2 ]
}

@test "the secret scan's gitleaks pin matches the dev container's" {
    dockerfile="$REPO_ROOT/.devcontainer/Dockerfile"
    version=$(sed -nE 's/^ARG GITLEAKS_VERSION=(.+)$/\1/p' "$dockerfile")
    sha=$(sed -nE 's/^ENV GITLEAKS_SHA256_AMD64=(.+)$/\1/p' "$dockerfile")
    [ -n "$version" ] && [ -n "$sha" ]
    grep -qxF "      GITLEAKS_VERSION: $version" "$WORKFLOW"
    grep -qxF "      GITLEAKS_SHA256: $sha" "$WORKFLOW"
}
