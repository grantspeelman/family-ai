#!/usr/bin/env bats
# The factory's allowed-paths check for Dependabot PRs, run against a
# disposable git repo whose origin is a local bare repo. Needs only git; no
# network.
bats_require_minimum_version 1.5.0

setup() {
    REPO_ROOT="$(cd "$BATS_TEST_DIRNAME/../../.." && pwd)"
    SCRIPT="$REPO_ROOT/.claude/skills/factory/dependabot-paths.sh"
    ORIGIN="$BATS_TEST_TMPDIR/origin.git"
    WORKTREE="$BATS_TEST_TMPDIR/worktree"

    git init -q --bare -b main "$ORIGIN"
    git init -q -b main "$WORKTREE"
    cd "$WORKTREE" || return 1
    git config user.name 'Dependabot paths test'
    git config user.email 'dependabot-paths-test@example.invalid'
    git config commit.gpgsign false
    git config core.hooksPath /dev/null
    git remote add origin "$ORIGIN"
    for path in Cargo.toml Cargo.lock registry/Cargo.toml family-app/Cargo.toml fly-mock/Cargo.toml \
        app/pubspec.yaml app/pubspec.lock .github/workflows/ci.yml \
        .devcontainer/Dockerfile registry/Dockerfile family-app/Dockerfile \
        README.md registry/src/main.rs Makefile; do
        mkdir -p "$(dirname "$path")"
        printf 'seed\n' > "$path"
    done
    git add .
    git commit -q -m seed
    git push -q origin main
    git checkout -q -b dependabot/cargo/serde-1.0.1
}

commit_all() {
    git add -A
    git commit -q -m change
}

head_sha() {
    git rev-parse HEAD
}

@test "a lockfile bump is clean" {
    printf 'bump\n' >> Cargo.lock
    commit_all
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 1 ]
    [ -z "$output" ]
}

@test "every allowed path is clean" {
    for path in Cargo.toml Cargo.lock registry/Cargo.toml family-app/Cargo.toml fly-mock/Cargo.toml \
        app/pubspec.yaml app/pubspec.lock .github/workflows/ci.yml \
        .devcontainer/Dockerfile registry/Dockerfile family-app/Dockerfile; do
        printf 'bump\n' >> "$path"
    done
    commit_all
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 1 ]
    [ -z "$output" ]
}

@test "a changed source file is listed, and only that file" {
    printf 'bump\n' >> Cargo.lock
    printf 'fn evil() {}\n' >> registry/src/main.rs
    commit_all
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 0 ]
    [ "$output" = "registry/src/main.rs" ]
}

@test "near misses of the allowed paths are listed" {
    for path in .github/workflows/sub/a.yml .github/actions/a.yml app/pubspec.yaml.orig \
        Dockerfile fly-mock/Dockerfile registry/src/Cargo.toml a/b/Cargo.toml xCargo.lock; do
        mkdir -p "$(dirname "$path")"
        printf 'seed\n' > "$path"
    done
    git add -A
    git commit -q -m near-misses
    git push -q origin HEAD:main
    for path in .github/workflows/sub/a.yml .github/actions/a.yml app/pubspec.yaml.orig \
        Dockerfile fly-mock/Dockerfile registry/src/Cargo.toml a/b/Cargo.toml xCargo.lock; do
        printf 'bump\n' >> "$path"
    done
    commit_all
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 0 ]
    [ "${#lines[@]}" -eq 8 ]
}

@test "a new crate manifest is listed" {
    mkdir -p newcrate
    printf 'seed\n' > newcrate/Cargo.toml
    commit_all
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 0 ]
    [ "$output" = "newcrate/Cargo.toml" ]
}

@test "a new workflow file is listed" {
    printf 'seed\n' > .github/workflows/new.yml
    commit_all
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 0 ]
    [ "$output" = ".github/workflows/new.yml" ]
}

@test "deleting an allowed file is listed" {
    git rm -q app/pubspec.lock
    git commit -q -m delete
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 0 ]
    [ "$output" = "app/pubspec.lock" ]
}

@test "making an allowed file executable is listed" {
    chmod +x Cargo.lock
    commit_all
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 0 ]
    [ "$output" = "Cargo.lock" ]
}

@test "an allowed file replaced by a symlink is listed" {
    rm Cargo.lock
    ln -s README.md Cargo.lock
    commit_all
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 0 ]
    [ "$output" = "Cargo.lock" ]
}

@test "an allowed file replaced by a submodule is listed" {
    head="$(git rev-parse HEAD)"
    git rm -q --cached Cargo.lock
    git update-index --add --cacheinfo "160000,$head,Cargo.lock"
    git commit -q -m submodule
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 0 ]
    [ "$output" = "Cargo.lock" ]
}

@test "a PR with no changes is clean" {
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 1 ]
    [ -z "$output" ]
}

@test "a non-ASCII filename is listed quoted" {
    # Set the other way here to show the script's own setting decides.
    git config core.quotepath false
    printf 'x\n' > "caf$(printf '\303\251').lock"
    commit_all
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 0 ]
    [ "$output" = '"caf\303\251.lock"' ]
}

@test "a filename with a newline is listed quoted on one line" {
    printf 'x\n' > "Cargo.lock"$'\n'"b"
    commit_all
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 0 ]
    [ "$output" = '"Cargo.lock\nb"' ]
}

@test "a worktree not at the given head fails the check" {
    reviewed="$(head_sha)"
    printf 'bump\n' >> Cargo.lock
    commit_all
    run "$SCRIPT" "$WORKTREE" "$reviewed"
    [ "$status" -eq 2 ]
    [[ "$output" == *"check failed"* ]]
}

@test "a head that is not a full commit id fails the check" {
    printf 'bump\n' >> Cargo.lock
    commit_all
    short="$(git rev-parse --short HEAD)"
    run "$SCRIPT" "$WORKTREE" "$short"
    [ "$status" -eq 2 ]
    run "$SCRIPT" "$WORKTREE" HEAD
    [ "$status" -eq 2 ]
}

@test "a copy of the script inside the worktree fails the check" {
    mkdir -p .claude/skills/factory
    cp "$SCRIPT" .claude/skills/factory/
    run .claude/skills/factory/dependabot-paths.sh "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 2 ]
    [[ "$output" == *"check failed"* ]]
}

@test "a copy inside the worktree fails when given a subdirectory of it" {
    cp "$SCRIPT" registry/
    run registry/dependabot-paths.sh "$WORKTREE/registry/src" "$(head_sha)"
    [ "$status" -eq 2 ]
    [[ "$output" == *"check failed"* ]]
}

@test "a symlink outside the worktree to a copy inside it fails the check" {
    cp "$SCRIPT" registry/
    ln -s "$WORKTREE/registry/dependabot-paths.sh" "$BATS_TEST_TMPDIR/check.sh"
    run "$BATS_TEST_TMPDIR/check.sh" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 2 ]
    [[ "$output" == *"check failed"* ]]
}

@test "a script in a directory that only shares the worktree's name prefix runs" {
    mkdir "${WORKTREE}c"
    cp "$SCRIPT" "${WORKTREE}c/"
    run "${WORKTREE}c/dependabot-paths.sh" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 1 ]
    [ -z "$output" ]
}

@test "a path that is not a repo fails the check" {
    mkdir "$BATS_TEST_TMPDIR/plain"
    run "$SCRIPT" "$BATS_TEST_TMPDIR/plain" "$(head_sha)"
    [ "$status" -eq 2 ]
    [[ "$output" == *"check failed"* ]]
}

@test "a path that does not exist fails the check" {
    run "$SCRIPT" "$BATS_TEST_TMPDIR/missing" "$(head_sha)"
    [ "$status" -eq 2 ]
}

@test "a repo with no origin fails the check" {
    git remote remove origin
    run "$SCRIPT" "$WORKTREE" "$(head_sha)"
    [ "$status" -eq 2 ]
}

@test "missing arguments fail the check" {
    run "$SCRIPT"
    [ "$status" -eq 2 ]
    run "$SCRIPT" "$WORKTREE"
    [ "$status" -eq 2 ]
}

@test "an extra argument fails the check" {
    run "$SCRIPT" "$WORKTREE" "$(head_sha)" extra
    [ "$status" -eq 2 ]
}

@test "an empty worktree argument fails the check rather than using the current directory" {
    run "$SCRIPT" "" "$(head_sha)"
    [ "$status" -eq 2 ]
}
