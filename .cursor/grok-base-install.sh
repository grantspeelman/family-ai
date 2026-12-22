#!/usr/bin/env bash
[ ! -d '/agent/repos/family-ai' ] || cd '/agent/repos/family-ai' || exit $?
# Grok Build baseInstall: pinned mise, locked mise tools, bats, Rust,
# chromedriver matching the image Chrome, and tool bins on the default PATH.
set -euo pipefail

find_repo() {
    local candidate script_dir=""
    if script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" 2>/dev/null && pwd)"; then
        if [ -f "$script_dir/../scripts/cloud-setup.sh" ]; then
            (cd "$script_dir/.." && pwd)
            return 0
        fi
    fi
    for candidate in "$PWD" "$PWD/workspace" /workspace /agent/repos/family-ai; do
        if [ -f "$candidate/scripts/cloud-setup.sh" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done
    echo "family-ai checkout not found" >&2
    return 1
}

repo_root="$(find_repo)"
cd "$repo_root"
export CLOUD_SETUP_PLATFORM=grok
export CLOUD_SETUP_PHASE=toolchain
export CLOUD_SETUP_ROOT="$repo_root"
exec bash "$repo_root/scripts/cloud-setup.sh"
