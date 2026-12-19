#!/bin/bash
# The check of the required `ci` job in .github/workflows/devcontainer-ci.yml.
#
# Usage: NEEDS='<the needs context as JSON>' gate.sh
#
# Passes only when every job in NEEDS succeeded, with one exception: a job may be
# skipped when the `changes` job succeeded and its plan (changed-jobs.sh's JSON,
# its `jobs` output) maps that job to false, meaning its area is untouched. The
# `changes` and `secrets` jobs must be present and must succeed. Any other skip, a
# failure, a cancel, or NEEDS that is empty or not a JSON object fails. Writes a
# table of each job, its result and why to stdout and $GITHUB_STEP_SUMMARY.
set -euo pipefail

if [ -z "${NEEDS-}" ]; then
    echo "NEEDS is not set: it must hold the needs context as JSON." >&2
    exit 1
fi

# One tab-separated row per job: name, result, pass or fail, why.
# shellcheck disable=SC2016 # $names are jq variables, not shell ones.
if ! rows=$(jq -r '
    if type != "object" or length == 0 then error("needs is not a non-empty object") else . end
    | ["changes", "secrets"] as $always
    | (.changes.result == "success") as $detected
    | (if $detected then (.changes.outputs.jobs // "" | try fromjson catch null) else null end) as $plan
    | (($always - keys) | map([., "missing", "fail", "must be in ci'"'"'s needs"])[]),
      (to_entries[]
        | .key as $job | (.value.result // "none") as $result
        | [$job, $result] + (
            if $result == "success" then ["pass", ""]
            elif $result != "skipped" then ["fail", "did not succeed"]
            elif any($always[]; . == $job) then ["fail", "must run on every PR and push"]
            elif ($detected | not) then ["fail", "skipped, and the change detection did not succeed"]
            elif ($plan | type) != "object" then ["fail", "skipped, and the change detection gave no plan"]
            elif $plan[$job] == false then ["pass", "its area is untouched"]
            elif $plan[$job] == null then ["fail", "skipped, and the plan does not name it"]
            else ["fail", "skipped although its area changed"]
            end))
    | @tsv' <<<"$NEEDS"); then
    echo "NEEDS is not a non-empty JSON object." >&2
    exit 1
fi

failed=0
table=$'## CI gate\n\n| Job | Result | Why |\n| --- | --- | --- |'
while IFS=$'\t' read -r job result verdict why; do
    table+=$'\n'"| $job | $result | $why |"
    if [ "$verdict" != pass ]; then failed=1; fi
done <<<"$rows"
printf '%s\n' "$table" | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"

if [ "$failed" -ne 0 ]; then
    echo "A needed job did not succeed, and its area was not untouched." >&2
    exit 1
fi
