#!/usr/bin/env bash
# Moves a factory job to a stage. Usage: stage.sh <issue-number> <stage>
#
# <stage> is backlog, spec, build, review, approval, needs-human, or none (after
# a merge). A job has at most one stage label: factory:<stage>, or needs-human.
# This removes every other stage label the issue has, adds the new one in the
# same gh call, then reads the labels back to check.
#   exit 0: done
#   any other exit: the change failed or could not be checked
#
# This is a script because skill text must not hold literal positional shell
# variables: Claude Code substitutes them with the skill's arguments, which
# corrupts the command.
set -u

fail() {
    echo "stage change failed" >&2
    exit 2
}

usage() {
    echo "usage: stage.sh <issue-number> backlog|spec|build|review|approval|needs-human|none" >&2
    exit 2
}

[ "$#" -eq 2 ] || usage
issue=$1
case "$issue" in
'' | *[!0-9]*) usage ;;
esac
case "$2" in
backlog | spec | build | review | approval) want="factory:$2" ;;
needs-human) want=needs-human ;;
none) want= ;;
*) usage ;;
esac

is_stage_label() {
    case "$1" in
    factory:backlog | factory:spec | factory:build | factory:review | factory:approval | needs-human) return 0 ;;
    esac
    return 1
}

# Stage labels on the issue, one per line, sorted.
stage_labels() {
    local names name
    names=$(gh issue view "$issue" --json labels --jq '.labels[].name') || return 1
    while IFS= read -r name; do
        if [ -n "$name" ] && is_stage_label "$name"; then
            printf '%s\n' "$name"
        fi
    done <<<"$names" | sort
}

current=$(stage_labels) || fail

args=()
have=false
while IFS= read -r name; do
    [ -n "$name" ] || continue
    if [ "$name" = "$want" ]; then
        have=true
    else
        args+=(--remove-label "$name")
    fi
done <<<"$current"
if [ -n "$want" ] && [ "$have" = false ]; then
    args+=(--add-label "$want")
fi

if [ "${#args[@]}" -gt 0 ]; then
    gh issue edit "$issue" "${args[@]}" >/dev/null || fail
fi

after=$(stage_labels) || fail
[ "$after" = "$want" ] || fail
