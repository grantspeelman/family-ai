#!/usr/bin/env bash
# The factory's allowed-paths check for Dependabot PRs.
# Usage: dependabot-paths.sh <worktree> <head-sha>
#
# <worktree> must be checked out at <head-sha>, the full commit id of the PR
# head that was reviewed. Prints every file the PR changes that a Dependabot
# update may not change on its own:
#   - any file outside the manifests, lockfiles, workflows and Dockerfiles that
#     .github/dependabot.yml updates;
#   - any file added, deleted or renamed (Dependabot only edits existing files);
#   - any mode change, symlink or submodule.
#   exit 0: files listed (needs-human)
#   exit 1: clean
#   any other exit: the check failed
#
# A crate manifest is any Cargo.toml one directory down that already exists on
# main, so a new workspace crate needs no change here.
#
# This is a script because skill text must not hold literal positional shell
# variables: Claude Code substitutes them with the skill's arguments, which
# corrupts the command.
set -u

fail() {
    echo "check failed"
    exit 2
}

[ "$#" -eq 2 ] && [ -n "$1" ] || {
    echo "usage: dependabot-paths.sh <worktree> <head-sha>" >&2
    fail
}
worktree=$1
want=$2
case "$want" in
*[!0-9a-f]*) fail ;;
esac
[ "${#want}" -eq 40 ] || fail

# Refuse to run from inside the checkout being checked: the check must not come
# from the PR's own branch. Compares resolved paths of the whole checkout, with
# a trailing slash so /a/b does not match /a/bc.
self=$(realpath -e -- "$0") || fail
top=$(git -C "$worktree" rev-parse --show-toplevel) || fail
top=$(realpath -e -- "$top") || fail
case "${self%/*}/" in
"${top%/}/"*) fail ;;
esac

# Check the tree that was reviewed, not whatever the worktree holds now.
head=$(git -C "$worktree" rev-parse --verify -q 'HEAD^{commit}') || fail
[ "$head" = "$want" ] || fail

# Quoted paths never match the allowed list, so unusual names always get listed.
r=$(git -C "$worktree" fetch -q origin main &&
    git -C "$worktree" -c core.quotepath=true diff --raw --no-renames origin/main...HEAD) || fail

# Raw lines look like ":<old mode> <new mode> <old id> <new id> <status>\t<path>".
# Only an edit (M) of a regular, non-executable file (100644 before and after)
# in the allowed list is clean.
printf '%s\n' "$r" | awk -F'\t' '
    NF == 0 { next }
    {
        split($1, m, " ")
        ok = m[1] == ":100644" && m[2] == "100644" && m[5] == "M" &&
            $2 ~ /^(Cargo\.lock|Cargo\.toml|[^\/"]+\/Cargo\.toml|app\/pubspec\.(yaml|lock)|\.github\/workflows\/[^\/"]+\.ya?ml|\.devcontainer\/Dockerfile|registry\/Dockerfile|family-app\/Dockerfile)$/
        if (!ok) print $2
    }' | grep . || {
    # grep exits 1 when nothing is listed; anything above that, or awk failing,
    # is an error.
    s=("${PIPESTATUS[@]}")
    [ "${s[0]}" -eq 0 ] && [ "${s[1]}" -eq 0 ] && [ "${s[2]}" -eq 1 ] || fail
    exit 1
}
