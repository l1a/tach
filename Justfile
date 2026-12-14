# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 l1a

# Justfile for tach
# Run with: just <recipe>

BINS      := "tach"
MAN_PAGES := "man/tach.1"

# List available recipes
default:
    @just --list

# Do NOT edit inside the markers below. Edit templates/justfile-common.just and the two
# vendored helpers, bump their versions, and propagate to the sibling repos in their own PRs.
# `just standard-check` runs the helpers' self-tests and `just check` depends on it, so a
# violation fails the build rather than being discovered years later.
# >>> COMMON (template v6)
# The interpreter is resolved ONCE per line, and a missing one is a hard error. The
# `python3 … 2>/dev/null || python …` idiom is deliberately NOT used: it retries on ANY
# failure, so a real error inside the script gets re-run and reported as if the
# interpreter were the problem.
PY := `command -v python3 || command -v python || echo PYTHON-NOT-FOUND`

# Install from this checkout: binary, man page(s) and completions.
#
# The dependencies are the point. `cargo install` alone replaces the binary and leaves the
# man page and completions at whatever version last ran their recipe — measured on a host
# whose page was ELEVEN releases stale with nothing reporting it.
install: install-man install-completions
    cargo install --path .

# Install a RELEASED tag: binary, man page(s) and completions, all three FROM THAT TAG.
#
# **It deliberately does NOT depend on `install-man`/`install-completions`**, because those
# work from the checkout. Reusing them would pair a tag's binary with the worktree's man
# page and completions — on a checkout one release ahead, a v0.2.22 binary with a v0.2.23
# page. Mismatched artefacts that each look fine is the failure class this standard exists
# to remove, so the three sources are made to agree: binary from the tag, completions from
# THE INSTALLED BINARY (`--from-path`), man page from the tag (`--from-tag`).
#
# Never `--path`: on a Syncthing-shared checkout that builds from a directory other
# machines write into. Takes a bare version and normalises a leading `v`.
install-tag VERSION:
    #!/usr/bin/env bash
    set -euo pipefail
    V="{{VERSION}}"; V="${V#v}"
    [ -n "$V" ] || { echo "error: install-tag needs a version, e.g. just install-tag 0.2.22" >&2; exit 1; }
    git rev-parse -q --verify "refs/tags/v${V}" >/dev/null || {
        echo "error: tag v${V} is not in this clone. Run: git fetch --tags" >&2; exit 1; }
    REPO=$(git config --get remote.origin.url)
    echo "Installing from tag v${V} of ${REPO}"
    cargo install --git "$REPO" --tag "v${V}" --locked --force
    # POST-CONDITION: cargo prints a replacement line, but only a version query proves which
    # binary is on PATH now.
    for b in {{BINS}}; do
        command -v "$b" >/dev/null 2>&1 || { echo "error: $b is not on PATH after install" >&2; exit 1; }
        echo "  $b -> $("$b" --version)"
    done
    "{{PY}}" scripts/install_man.py {{MAN_PAGES}} --from-tag "v${V}"
    "{{PY}}" scripts/install_completions.py {{BINS}} --from-path

# Install the man page(s) to the XDG man directory.
#
# Installs the COMMITTED page(s) and deliberately does NOT depend on `man` (v6). Every repo
# using this block commits its pages and its gate refuses a stale one, so rebuilding here
# only made `just install` require mandown -- a documentation build tool -- to install a
# finished page, and rewrote a tracked file in the user's checkout. Edited the page source?
# Run `just man` first; the gate would refuse the stale page at PR time anyway.
install-man:
    @"{{PY}}" scripts/install_man.py {{MAN_PAGES}}

# Generate and install shell completions for every binary.
#
# Python rather than a just recipe, which is retch's finding and the more portable
# mechanism: no `sh`, no `cygpath`, no coreutils, nothing from Git's `usr\bin` on Windows.
# A `bash` shebang recipe cannot run on Windows without `cygpath` at all, and even a plain
# `sh` recipe still needs an `sh` on PATH.
install-completions: build
    @"{{PY}}" scripts/install_completions.py {{BINS}}

# Prove the vendored helpers still behave the way the standard requires.
#
# **This runs the helpers' own self-tests rather than diffing text**, and that is the whole
# point: three separate repositories cannot diff each other's files, but each can prove its
# copy still behaves correctly — which is the property that was actually violated when two
# repos quietly shipped the pre-fix nushell path for months. A text diff would also have
# passed happily on a repo that had never adopted the standard at all.
standard-check:
    @"{{PY}}" scripts/install_completions.py --self-test
    @"{{PY}}" scripts/install_man.py --self-test
    @"{{PY}}" scripts/gate_conformance.py --self-test
    @"{{PY}}" scripts/gate_conformance.py "{{justfile()}}"
# <<< COMMON

# ===== PROJECT-SPECIFIC — everything below is this repo's own =====

set positional-arguments := true

# Build the project (debug mode)
build:
    cargo build

# Build the project (release mode)
build-release:
    cargo build --release

# Run tach with optional arguments
run *ARGS:
    cargo run -- "$@"

# Run all unit and TestBackend render tests
test:
    cargo test

# Clean build artifacts
clean:
    cargo clean

# Format code
fmt:
    cargo fmt

# Check code formatting without modifying files
fmt-check:
    cargo fmt -- --check

# Run clippy lints (all targets, warnings denied)
lint:
    cargo clippy --all-targets -- -D warnings

# Alias for `lint` (cross-repo standard name)
clippy: lint

# Build rustdoc documentation
doc:
    cargo doc --no-deps --all-features

# Verify rustdoc builds cleanly with no warnings or broken links
doc-check:
    RUSTDOCFLAGS="-D warnings -W rustdoc::broken-intra-doc-links -W rustdoc::private-intra-doc-links -W rustdoc::invalid-html-tags -W rustdoc::bare-urls" cargo doc --no-deps --all-features

# Verify scripts/render_packaging.py still renders and refuses invalid inputs (offline)
render-check:
    @"{{PY}}" scripts/render_packaging.py --self-test

# Verify scripts/build_deb.py offline unit tests
deb-check:
    @"{{PY}}" scripts/build_deb.py --self-test

# Verify packaging/copr/tach.spec and .github/workflows/copr.yml invariants
copr-check:
    @"{{PY}}" scripts/copr_check.py --self-test
    @"{{PY}}" scripts/copr_check.py

# Verify packaging/scoop/tach.json is still a template recording no release (offline)
scoop-check:
    @"{{PY}}" scripts/scoop_check.py --self-test
    @"{{PY}}" scripts/scoop_check.py

# Check that every copy of the project description agrees with packaging/metadata.toml
metadata-check:
    @"{{PY}}" scripts/metadata_check.py

# Umbrella recipe for all offline packaging guards
packaging-check: render-check deb-check copr-check scoop-check metadata-check

# Run the self-tests of every project script and verify metadata agreement
scripts-check:
    @"{{PY}}" scripts/render_packaging.py --self-test
    @"{{PY}}" scripts/build_deb.py --self-test
    @"{{PY}}" scripts/publish_packaging.py --self-test
    @"{{PY}}" scripts/copr_check.py --self-test
    @"{{PY}}" scripts/scoop_check.py --self-test
    @"{{PY}}" scripts/ci_gate.py --self-test
    @"{{PY}}" scripts/metadata_check.py --self-test
    @"{{PY}}" scripts/github_metadata.py --self-test
    @"{{PY}}" scripts/metadata_check.py

# Refuse control characters and CRLF line endings in tracked text files
text-check:
    @"{{PY}}" scripts/text_check.py --self-test
    @"{{PY}}" scripts/text_check.py

# Refuse CRLF in WIP.md and verify scripts/reset_wip.py
wip-check:
    @"{{PY}}" scripts/reset_wip.py --self-test
    @"{{PY}}" scripts/reset_wip.py --check-endings

# Generate man/tach.1 from man/tach.1.md using mandown
man:
    @"{{PY}}" scripts/man_pages.py --build

# Verify committed man/tach.1 matches man/tach.1.md and Cargo.toml (worktree + HEAD)
man-check:
    @"{{PY}}" scripts/man_pages.py --self-test
    @"{{PY}}" scripts/man_pages.py --check

# Preview the committed man page
man-preview:
    man man/tach.1

# Print packaging/copr/tach.spec rendered for Cargo.toml's version (offline)
copr-render:
    @"{{PY}}" scripts/render_packaging.py --target copr

# Run all offline quality gates as done in CI
check: fmt-check lint doc-check standard-check man-check packaging-check scripts-check text-check wip-check
    @echo "All checks passed."

# Run security audit (requires cargo-audit)
audit:
    @command -v cargo-audit >/dev/null || cargo install cargo-audit
    cargo audit

# Install tracked git hooks into .git/hooks (pre-push -> just check)
install-hooks:
    @"{{PY}}" scripts/install_hooks.py

# One-time repo setup: install git hooks
setup: install-hooks
    @echo "Repo setup complete."

# Full development setup
dev: setup fmt lint test build
    @echo "Development build complete."

# Set the GitHub About box and topics from packaging/metadata.toml (public: confirms first)
github-metadata:
    "{{PY}}" scripts/github_metadata.py --apply

# Pre-PR gate: run all automated checks and print manual checklist before opening a PR
pr:
    #!/usr/bin/env bash
    set -euo pipefail
    BOLD='\033[1m'; GREEN='\033[0;32m'; RED='\033[0;31m'; YELLOW='\033[1;33m'; NC='\033[0m'
    pass() { echo -e "${GREEN}[ok]${NC} $1"; }
    fail() { echo -e "${RED}[FAIL]${NC} $1"; exit 1; }
    info() { echo -e "${YELLOW}[..]${NC} $1"; }

    echo -e "\n${BOLD}=== Pre-PR Gate ===${NC}\n"

    # 1. Must be on a feature branch
    BRANCH=$(git rev-parse --abbrev-ref HEAD)
    [ "$BRANCH" = "main" ] && fail "On main — create a feature branch first"
    pass "Feature branch: $BRANCH"

    # 2. Everything committed so the gate checks what will be pushed
    if ! git diff --quiet || ! git diff --cached --quiet; then
        git status --short
        fail "Uncommitted changes: commit them first so the gate checks what gets pushed"
    fi
    pass "Working tree is clean"

    # 3. Version must be bumped past the last tag (when a tag exists)
    CARGO_VER=$("{{PY}}" scripts/render_packaging.py --print-version)
    LAST_TAG=$(git describe --tags --abbrev=0 2>/dev/null || echo "none")
    [ "$LAST_TAG" = "v$CARGO_VER" ] && fail "Version not bumped — Cargo.toml is still $CARGO_VER (matches last tag)"
    pass "Version check: $CARGO_VER (last tag: $LAST_TAG)"

    # 4. NOTES.md Current State header must match
    grep -qE "^## Current State \(v${CARGO_VER}\)" NOTES.md \
        || fail "NOTES.md 'Current State' header not updated to v$CARGO_VER"
    pass "NOTES.md Current State header: v$CARGO_VER"

    # 5. Regenerate man page and verify it is committed
    info "Building man page..."
    just man
    MAN_DIRTY=$(git diff --name-only man/tach.1)
    [ -n "$MAN_DIRTY" ] && fail "man/tach.1 was updated but not committed — stage and commit it first"
    pass "man/tach.1 is current and committed"

    # 6. cargo build --locked verifies Cargo.lock agrees
    info "Running cargo build --locked..."
    cargo build --locked -q
    LOCK_DIRTY=$(git diff --name-only Cargo.lock)
    [ -n "$LOCK_DIRTY" ] && fail "Cargo.lock was updated but not committed — stage and commit it first"
    pass "Cargo.lock is current and committed"

    # 7. Offline quality gate
    info "Running just check..."
    just check
    pass "just check passed"

    # 8. Unit and TestBackend render tests
    info "Running cargo test --locked..."
    cargo test --locked -q
    pass "All tests passed"

    # 9. Advisory security audit
    if command -v cargo-audit >/dev/null 2>&1; then
        info "Running cargo audit..."
        if cargo audit; then
            pass "cargo audit: no advisories"
        else
            info "cargo audit reported advisories (above) — advisory only, not blocking"
        fi
    else
        info "cargo-audit is not installed — skipping advisory audit (cargo install cargo-audit)"
    fi

    echo -e "\n${BOLD}Automated checks passed.${NC}\n"
    echo -e "${BOLD}Manual checklist — confirm each before proceeding:${NC}"
    echo "  [ ] tach --help reviewed and --completions generates cleanly for all shells"
    echo "  [ ] README.md and man/tach.1.md updated for any user-visible changes"
    echo "  [ ] NOTES.md reflects current architecture/state and test count"
    echo "  [ ] WIP.md reflects active work (LF-only)"
    echo "  [ ] PR description states what/why, test plan, and ends with Assisted-By: <model name>"
    echo ""
    if [ -n "${PR_CONFIRM:-}" ]; then
        CONFIRM="$PR_CONFIRM"
        echo "All manual items confirmed? [y/N] $CONFIRM   (answered by PR_CONFIRM)"
    elif [ -t 0 ]; then
        echo -n "All manual items confirmed? [y/N] "
        read -r CONFIRM
    else
        echo -n "All manual items confirmed? [y/N] "
        read -r -t 10 CONFIRM || CONFIRM=""
        echo "$CONFIRM"
        [ -n "$CONFIRM" ] || fail "No terminal to confirm the checklist on. Re-run with PR_CONFIRM=y once each item above is checked."
    fi
    [ "$CONFIRM" = "y" ] || [ "$CONFIRM" = "Y" ] \
        || fail "Aborted. Complete the checklist first."

    echo -e "\n${GREEN}Gate passed. You may now run: just open-pr${NC}\n"

# Run the pre-PR gate, push if no upstream exists, then open a PR against l1a/tach main
open-pr *ARGS:
    #!/usr/bin/env bash
    set -euo pipefail
    just pr

    if ! git rev-parse --abbrev-ref --symbolic-full-name '@{upstream}' >/dev/null 2>&1; then
        BRANCH="$(git rev-parse --abbrev-ref HEAD)"
        [ "$BRANCH" != HEAD ] || { echo "detached HEAD -- check out a branch first" >&2; exit 1; }
        echo "no upstream for $BRANCH -- pushing it so gh has a remote branch to open from"
        git push -u origin "$BRANCH"
    fi

    ARGS=()
    for a in "$@"; do [ -n "$a" ] && ARGS+=("$a"); done
    if [ ${#ARGS[@]} -eq 0 ] && [ ! -t 0 ]; then
        ARGS=(--fill)
    fi
    gh pr create --repo l1a/tach --base main "${ARGS[@]}"

# Delete local branches whose remote branch is gone, if they are merged
prune-branches:
    #!/usr/bin/env bash
    set -euo pipefail
    git fetch --prune -q origin
    current=$(git rev-parse --abbrev-ref HEAD)
    gone=$(git for-each-ref --format='%(refname:short) %(upstream:track)' refs/heads | awk '$2=="[gone]"{print $1}')
    if [ -z "$gone" ]; then echo "No local branches with a deleted remote branch."; exit 0; fi
    [ "$current" = "main" ] || echo "Note: you are on $current, not main; a branch is kept unless it is merged into this one."
    for b in $gone; do
        if [ "$b" = "$current" ]; then echo "kept     $b (checked out)"; continue; fi
        if git branch -d "$b" > /dev/null 2>&1; then echo "deleted  $b"; else echo "KEPT     $b (not merged: git branch -D $b to force)"; fi
    done

# Merge the active PR once CI and all review/scanner channels are clean
merge-pr:
    #!/usr/bin/env bash
    set -euo pipefail
    BRANCH=$(git rev-parse --abbrev-ref HEAD)
    if [ "$BRANCH" = "main" ]; then
        echo "Error: You are already on main."
        exit 1
    fi
    PR_NUM=$(gh pr view "$BRANCH" --repo l1a/tach --json number --jq .number) \
        || { echo "Error: no pull request found for branch $BRANCH in l1a/tach."; exit 1; }
    [ "$(gh pr view "$PR_NUM" --repo l1a/tach --json headRefOid --jq .headRefOid)" = "$(git rev-parse HEAD)" ] \
        || { echo "Error: the PR head is not your local HEAD. Push first, then wait for CI on that commit."; exit 1; }
    echo "Checking CI on this branch..."
    STATES=$(gh pr view "$PR_NUM" --repo l1a/tach --json statusCheckRollup --jq '[.statusCheckRollup[]? | select((.conclusion // .state // "") != "SKIPPED") | (.conclusion // .state // "")]' 2>/dev/null || echo '[]')

    if [ "$(printf '%s' "$STATES" | tr -d '[:space:]')" = "[]" ]; then
        echo "Error: no checks have reported for this commit at all."
        echo "       That is not the same as passing. Force one with: gh workflow run ci.yml --ref $BRANCH"
        exit 1
    fi

    if echo "$STATES" | grep -qE 'PENDING|QUEUED|IN_PROGRESS|WAITING|REQUESTED|""'; then
        echo "Error: checks are still running. Wait for them, or merge deliberately with gh."
        exit 1
    fi

    if echo "$STATES" | grep -qE 'FAILURE|TIMED_OUT|CANCELLED|ACTION_REQUIRED'; then
        echo "Error: CI is not green on this branch:"
        gh pr view "$PR_NUM" --repo l1a/tach --json statusCheckRollup --jq '.statusCheckRollup[]? | select((.conclusion // .state // "") != "SKIPPED" and (.conclusion // .state // "") != "SUCCESS") | "  \(.conclusion // .state // "UNKNOWN")  \(.name)"'
        echo "Fix it, or merge deliberately with gh if you have a reason."
        exit 1
    fi

    if ! printf '%s' "$STATES" | tr -d '[:space:]' | grep -qE '^\["(SUCCESS|NEUTRAL)"(,"(SUCCESS|NEUTRAL)")*\]$'; then
        echo "Error: Not all checks concluded SUCCESS or NEUTRAL on this branch:"
        gh pr view "$PR_NUM" --repo l1a/tach --json statusCheckRollup --jq '.statusCheckRollup[]? | select((.conclusion // .state // "") != "SKIPPED" and (.conclusion // .state // "") != "SUCCESS" and (.conclusion // .state // "") != "NEUTRAL") | "  \(.conclusion // .state // "UNKNOWN")  \(.name)"'
        echo "Fix it, or merge deliberately with gh if you have a reason."
        exit 1
    fi
    echo "CI is green."

    if ! UNRESOLVED=$(gh api graphql -F owner='l1a' -F name='tach' -F pr="$PR_NUM" \
        -f query='query($owner: String!, $name: String!, $pr: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $pr) { reviewThreads(first: 100) { pageInfo { hasNextPage } nodes { isResolved } } latestReviews(first: 100) { pageInfo { hasNextPage } nodes { state } } comments(first: 100) { pageInfo { hasNextPage } nodes { author { login } } } } } }' \
        --jq 'if .data.repository.pullRequest == null then error("missing pullRequest") else ([.data.repository.pullRequest.reviewThreads.nodes[] | select(.isResolved == false)] | length) + ([.data.repository.pullRequest.latestReviews.nodes[] | select(.state == "CHANGES_REQUESTED")] | length) + ([.data.repository.pullRequest.comments.nodes[] | select((.author.login // "") | test("^(claude|cursor|github-advanced-security|codeql)"; "i"))] | length) + (if .data.repository.pullRequest.reviewThreads.pageInfo.hasNextPage or .data.repository.pullRequest.latestReviews.pageInfo.hasNextPage or .data.repository.pullRequest.comments.pageInfo.hasNextPage then 1 else 0 end) end') \
        || ! [[ "$UNRESOLVED" =~ ^[0-9]+$ ]]; then
        echo "Error: Could not query review/scanner feedback for PR #${PR_NUM}." >&2
        exit 1
    fi
    if [ "${UNRESOLVED}" != "0" ] && [ "${MERGE_ALLOW_COMMENTS:-}" != "1" ]; then
        echo "Error: PR #${PR_NUM} has ${UNRESOLVED} unaddressed review/scanner finding(s):" >&2
        gh api graphql -F owner='l1a' -F name='tach' -F pr="$PR_NUM" \
            -f query='query($owner: String!, $name: String!, $pr: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $pr) { reviewThreads(first: 100) { nodes { isResolved path line comments(first: 1) { nodes { author { login } body } } } } latestReviews(first: 100) { nodes { state author { login } body } } comments(first: 100) { nodes { author { login } body } } } } }' \
            --jq '((.data.repository.pullRequest.reviewThreads.nodes[] | select(.isResolved == false) | "  - [thread:\(.comments.nodes[0].author.login // "?")] \(.path):\(.line // "?"): \((.comments.nodes[0].body // "") | split("\n")[0])"), (.data.repository.pullRequest.latestReviews.nodes[] | select(.state == "CHANGES_REQUESTED") | "  - [review:\(.author.login // "?")] CHANGES_REQUESTED: \((.body // "") | split("\n")[0])"), (.data.repository.pullRequest.comments.nodes[] | select((.author.login // "") | test("^(claude|cursor|github-advanced-security|codeql)"; "i")) | "  - [comment:\(.author.login // "?")] \((.body // "") | split("\n")[0])"))' >&2
        echo "Inspect and address all findings first, or re-run with MERGE_ALLOW_COMMENTS=1 once verified." >&2
        exit 1
    fi

    echo "Merging PR #${PR_NUM} for branch $BRANCH..."
    gh pr merge "$PR_NUM" --repo l1a/tach --squash --delete-branch
    echo "Switching to main and pulling..."
    git checkout main
    git pull
    echo "Deleting local branch $BRANCH..."
    git branch -D "$BRANCH" 2>/dev/null || true
    "{{PY}}" scripts/reset_wip.py

# Dry-run publish check for crates.io (no upload)
publish-check:
    cargo publish --dry-run --locked

# Publish a released tag across crates.io, AUR, Homebrew, and Scoop (refuses unless HEAD is v<VERSION>)
publish:
    #!/usr/bin/env bash
    set -euo pipefail
    VER=$("{{PY}}" scripts/render_packaging.py --print-version)
    TAG="v${VER}"

    if [ "${PUBLISH_ANY_REF:-0}" != "1" ]; then
        TAG_SHA=$(git rev-parse -q --verify "refs/tags/${TAG}^{commit}" || true)
        if [ -z "$TAG_SHA" ]; then
            echo "error: Cargo.toml is ${VER} but tag ${TAG} does not exist in this clone. Tag and push ${TAG} first." >&2
            exit 1
        fi
        HEAD_SHA=$(git rev-parse HEAD)
        if [ "$HEAD_SHA" != "$TAG_SHA" ]; then
            echo "error: HEAD (${HEAD_SHA}) is not ${TAG} (${TAG_SHA}). Check out ${TAG} or main at the tag first." >&2
            exit 1
        fi
        echo "==> HEAD is ${TAG} (${HEAD_SHA})"
    else
        echo "==> PUBLISH_ANY_REF=1: skipping the HEAD-is-the-tag check"
    fi

    if ! git diff --quiet || ! git diff --cached --quiet; then
        echo "error: working tree has uncommitted changes. Commit or discard them first." >&2
        exit 1
    fi

    set +e
    "{{PY}}" -c '
    import sys, urllib.error, urllib.request
    url = f"https://crates.io/api/v1/crates/tach/{sys.argv[1]}"
    req = urllib.request.Request(url, headers={"User-Agent": "tach-publish-check"})
    try:
        with urllib.request.urlopen(req, timeout=15) as r:
            sys.exit(0 if r.status == 200 else 1)
    except urllib.error.HTTPError as e:
        sys.exit(2 if e.code == 404 else 1)
    ' "$VER"
    CRATES_RC=$?
    set -e
    if [ "$CRATES_RC" -eq 0 ]; then
        echo "==> tach ${VER} is already on crates.io — skipping cargo publish"
    elif [ "$CRATES_RC" -eq 2 ]; then
        echo "==> Running cargo publish --dry-run --locked..."
        cargo publish --dry-run --locked
        if [ -n "${PUBLISH_CONFIRM:-}" ]; then
            CONFIRM="$PUBLISH_CONFIRM"
            echo "Publish tach ${VER} to crates.io? [y/N] $CONFIRM   (answered by PUBLISH_CONFIRM)"
        elif [ -t 0 ]; then
            echo -n "Publish tach ${VER} to crates.io? [y/N] "
            read -r CONFIRM
        else
            echo -n "Publish tach ${VER} to crates.io? [y/N] "
            read -r -t 10 CONFIRM || CONFIRM=""
            echo "$CONFIRM"
            [ -n "$CONFIRM" ] || { echo "error: no terminal to confirm on; set PUBLISH_CONFIRM=y" >&2; exit 1; }
        fi
        case "$CONFIRM" in
            y|Y|yes|YES|"$VER") ;;
            *) echo "aborted crates.io publish"; exit 1 ;;
        esac
        echo "==> Publishing tach ${VER} to crates.io..."
        cargo publish --locked
    else
        echo "error: failed to query crates.io for tach ${VER}" >&2
        exit 1
    fi

    echo "==> Publishing AUR package..."
    just aur-publish "${VER}"
    echo "==> Publishing Homebrew formula..."
    just brew-publish "${VER}"
    echo "==> Publishing Scoop manifest..."
    just scoop-publish "${VER}"
    echo "==> crates.io, AUR, Homebrew, and Scoop done. COPR rebuilds from ${TAG} via copr.yml."

# Publish a released version to the AUR (defaults to Cargo.toml version)
aur-publish version="":
    @"{{PY}}" scripts/publish_packaging.py aur "{{version}}"

# Alias for aur-publish
publish-aur version="": (aur-publish version)

# Publish a released version to the Homebrew tap (defaults to Cargo.toml version)
brew-publish version="":
    @"{{PY}}" scripts/publish_packaging.py brew "{{version}}"

# Alias for brew-publish
publish-brew version="": (brew-publish version)

# Publish a released version to the Scoop bucket (defaults to Cargo.toml version)
scoop-publish version="":
    @"{{PY}}" scripts/publish_packaging.py scoop "{{version}}"

# Alias for scoop-publish
publish-scoop version="": (scoop-publish version)
