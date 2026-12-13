#!/usr/bin/env bash
# Moves a Dependabot PR to a factory stage. Usage: dependabot-stage.sh <pr> <stage>
#
# <stage> is review, approval, needs-human, or none (after a merge). A PR has
# at most one stage label: factory:<stage>, or needs-human. This removes every
# other stage label the PR has, adds the new one, then reads the labels back to
# check. Other labels, such as Dependabot's own, are kept.
#   exit 0: done
#   any other exit: the change failed or could not be checked
#
# It uses only `gh api` REST calls (the issues labels API, which works on PRs),
# because the cloud session that runs /factory dependabot refuses GraphQL and
# gh's porcelain commands. It is a script because skill text must not hold
# literal positional shell variables: Claude Code substitutes them with the
# skill's arguments, which corrupts the command.
set -u

fail() {
    echo "stage change failed" >&2
    exit 2
}

usage() {
    echo "usage: dependabot-stage.sh <pr> review|approval|needs-human|none" >&2
    exit 2
}

[ "$#" -eq 2 ] || usage
pr=$1
case "$pr" in
'' | *[!0-9]*) usage ;;
esac
case "$2" in
review | approval) want="factory:$2" ;;
needs-human) want=needs-human ;;
none) want= ;;
*) usage ;;
esac

labels="repos/{owner}/{repo}/issues/$pr/labels"

is_stage_label() {
    case "$1" in
    factory:backlog | factory:spec | factory:build | factory:review | factory:approval | needs-human) return 0 ;;
    esac
    return 1
}

# Stage labels on the PR, one per line, sorted.
stage_labels() {
    local names name
    names=$(gh api -X GET "$labels?per_page=100" --jq '.[].name') || return 1
    while IFS= read -r name; do
        if [ -n "$name" ] && is_stage_label "$name"; then
            printf '%s\n' "$name"
        fi
    done <<<"$names" | sort
}

current=$(stage_labels) || fail

have=false
while IFS= read -r name; do
    [ -n "$name" ] || continue
    if [ "$name" = "$want" ]; then
        have=true
    else
        gh api -X DELETE "$labels/$name" --silent || fail
    fi
done <<<"$current"
if [ -n "$want" ] && [ "$have" = false ]; then
    gh api -X POST "$labels" -f "labels[]=$want" --silent || fail
fi

after=$(stage_labels) || fail
[ "$after" = "$want" ] || fail
