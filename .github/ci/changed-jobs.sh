#!/bin/bash
# Works out which CI jobs a change needs, for the `changes` job of
# .github/workflows/devcontainer-ci.yml.
#
# Usage: changed-jobs.sh < paths   (the changed paths, NUL-separated)
#        changed-jobs.sh --all     (every job, for a push to main)
#
# Prints one line of JSON: each gated job's name, true if it must run. Logs each
# path and its areas to stderr.
#
# Conservative by design. A path the rules below can't place, an empty list, the
# workflow file or this logic itself runs every job. A path counts as touching
# nothing heavy only if no job checks or reads it: prose Markdown outside the
# directories of an area. A new job or a new kind of file needs a rule here, and
# changed-jobs.bats covers the mapping.
set -euo pipefail

# Every job ci's `needs:` may let skip, in the order of the plan's keys.
JOBS=(app cargo-deny coverage duplication e2e family-app image registry smoke tests workflows)

# The jobs each area runs. The dev container image is the toolchain of every job
# that builds it, so its area runs them all. The smoke test runs the workspace's
# cargo fetch and coverage and the pre-commit hook, so Rust and hook changes run it.
# The coverage job runs the end-to-end suite, Flutter app included, so app
# changes run it too.
declare -A AREA_JOBS=(
    [docs]=""
    [rust]="image smoke tests registry family-app cargo-deny coverage duplication e2e"
    [app]="app coverage e2e"
    [devcontainer]="image smoke tests coverage app e2e"
    [hooks]="image smoke"
    [scripts]="image"
    [workflows]="workflows"
    [all]="${JOBS[*]}"
)

# The areas of one path, space-separated; "all" for the detection logic itself,
# nothing for a path no rule places.
areas_of() {
    local path=$1 areas=()
    case "$path" in
        .github/workflows/devcontainer-ci.yml | .github/ci/*) areas+=(all) ;;
        .github/workflows/*) areas+=(workflows) ;;
    esac
    case "$path" in
        registry/* | family-app/* | fly-mock/* | e2e/* | *.rs | Cargo.toml | Cargo.lock | \
            */Cargo.toml | */Cargo.lock | clippy.toml | deny.toml | rust-toolchain.toml)
            areas+=(rust) ;;
    esac
    case "$path" in
        app/*) areas+=(app) ;;
        .devcontainer/*) areas+=(devcontainer) ;;
        lefthook.yml | .lefthook/*) areas+=(hooks) ;;
        # The factory's agent prompts: read by people and agents, not by any job.
        .claude/agents/*.md) areas+=(docs) ;;
        # Scripts and settings that the image job's bats tests run or read.
        .claude/*) areas+=(scripts) ;;
    esac
    case "$path" in
        *.sh | *.bats) areas+=(scripts) ;;
    esac
    # Prose Markdown at the root or under docs/; no job reads it.
    if [[ "$path" == *.md && ( "$path" != */* || "$path" == docs/* ) ]]; then
        areas+=(docs)
    fi
    echo "${areas[*]}"
}

declare -A RUN=()
run_area() {
    local job
    for job in ${AREA_JOBS[$1]}; do RUN[$job]=1; done
}

case "${1-}" in
    --all) run_area all ;;
    "")
        seen=0
        while IFS= read -r -d '' path || [ -n "$path" ]; do
            seen=1
            path_areas=$(areas_of "$path")
            printf '%q: %s\n' "$path" "${path_areas:-unplaced, so every job}" >&2
            if [ -z "$path_areas" ]; then
                run_area all
            fi
            for area in $path_areas; do run_area "$area"; done
        done
        if [ "$seen" -eq 0 ]; then
            echo "no changed paths, so every job" >&2
            run_area all
        fi
        ;;
    *)
        echo "usage: $0 [--all] < NUL-separated paths" >&2
        exit 2
        ;;
esac

plan=""
for job in "${JOBS[@]}"; do
    if [ -n "${RUN[$job]-}" ]; then value=true; else value=false; fi
    plan+="${plan:+,}\"$job\":$value"
done
printf '{%s}\n' "$plan"
