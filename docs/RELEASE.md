# Release, Packaging & CI Reference (`tach`)

Loaded on demand before tagging, publishing, updating `README.md`, or editing packaging templates and CI workflows.
*(See `~/.agents/docs/ops/rust-ci-packaging.md` for shared cross-repo CI, AUR, COPR, Homebrew, Scoop, and Claude Code Review invariants.)*

---

## 1. Pre-PR Documentation & Parity Checklists
- **Man page (`man/tach.1.md` -> committed `man/tach.1`):** Run `just man` (requires `mandown`) after every edit or version bump and commit the rendered page (`man-check` verifies both worktree and `HEAD` against `Cargo.toml` because tag tarballs carry only tracked files for COPR/Homebrew/AUR/release archives).
- **Config & `README.md`:** If `config.toml` keys or CLI flags change, update `man/tach.1.md`, `README.md`, and `NOTES.md`.
- **Offline checks (`just check`):** `fmt-check`, `lint`, `doc-check`, `standard-check`, `man-check`, `packaging-check`, `scripts-check`, `text-check`, `wip-check`.

---

## 2. Packaging Architecture (Six Channels)
- **Single source of truth:** `packaging/metadata.toml` governs crates.io (`tach`), AUR (`tach`), COPR (`kentobias/tach`), Homebrew (`l1a/homebrew-tach`), Scoop (`l1a/scoop-tach`), and GitHub About (`just github-metadata`). (`brew audit` `<= 80` chars, rpmlint `Summary:` `<= 79`.)
- **Templates:** `@VERSION@`/`@SHA...@` sentinels rendered by `scripts/render_packaging.py` — never paste concrete versions or checksums (even inside `#` comments!). `packaging/deb/control.in` and `packaging/deb/copyright` are the Debian counterparts, built into `.deb` packages by `scripts/build_deb.py` (`dpkg-shlibdeps` + `dpkg-deb --root-owner-group`).
- **Adding man pages or completions:** Update all four of COPR spec `%install`/`%files` (`tach.1*` glob because rpm compresses man pages; reused for GitHub Release `.rpm`s via `almalinux:9` with `--define 'dist %{nil}'`), `scripts/build_deb.py` (`ubuntu:22.04`, zsh uses `vendor-completions` not `site-functions`), Homebrew formula `install` (`std_cargo_args` already passes `--locked`), and `packaging/aur/PKGBUILD.in` `build()`/`package()`.
- **Release job artifact filter:** `pattern: release-*` collects platform archives (`.tar.gz`/`.zip` containing `bin/`, `man/tach.1`, `completions/*`, `LICENSE`, `README.md`), `.rpm` (`release-rpm-linux-*`), and `.deb` (`release-deb-linux-*`), accompanied by a generated `SHA256SUMS` file. Verification runs in `packaging.yml` (`render`, `copr`, `rpm`, `rpm-fedora-selinux`, `deb`, `aur`, `homebrew`, `scoop`).
- **Decoupled macOS workflows:** `release-macos.yml` (`workflow_run` on `Release` completion + 4× daily staggered cron `11 2,8,14,20 * * *` UTC + `workflow_dispatch` with optional `tag`/`force`/`dry_run`) runs an `ubuntu-latest` preflight that checks whether `tach-<tag>-macos-aarch64.tar.gz` is missing (once `SHA256SUMS` and `tach-<tag>-linux-x86_64.tar.gz` exist), builds/tests/smokes on `macos-latest`, uploads via `gh release upload --clobber`, and atomically merges `SHA256SUMS`. `ci-macos.yml` (4× daily staggered cron `37 2,8,14,20 * * *` UTC + `workflow_dispatch`) runs macOS CI off the daytime PR path and skips acquiring `macos-latest` when `main` `HEAD` already passed.

---

## 3. Releasing & Publishing Sequence
```bash
git checkout main && git pull --ff-only && git status --porcelain   # must be clean
git tag -a vX.Y.Z -F <msg-file> --cleanup=verbatim && git push origin vX.Y.Z
gh run list --workflow=release.yml --limit 1
just publish                                                        # crates.io -> AUR -> Homebrew -> Scoop
                                                                    # refuses unless HEAD == tag v<VERSION>
```
- **First-time channel bootstrap:** Before tagging the first release, create COPR project `kentobias/tach` (with "Enable internet access during builds" ON), add `COPR_LOGIN`, `COPR_USERNAME`, and `COPR_TOKEN` Actions secrets, create `l1a/homebrew-tach`, `l1a/scoop-tach`, and register AUR package `tach`.
- **Verify all 6 channels after publish:**
  - `gh release view vX.Y.Z`
  - `curl -sS -A tach-release-check https://crates.io/api/v1/crates/tach | grep -o '"max_version":"[^"]*"'`
  - AUR: verify with fresh `git clone ssh://aur@aur.archlinux.org/tach.git` (RPC `v5` and `cgit` `.SRCINFO` cache stale data for minutes)
  - `copr-cli get-package --name tach kentobias/tach`
  - `git ls-remote https://github.com/l1a/homebrew-tach HEAD` & `l1a/scoop-tach HEAD`
- **Never run `just install`/`just install-tag`** for local updates once installed from crates.io — update via `cargo install-update` / `cargo install --locked tach`.
- **Never run `git clean -fdx` without `--exclude=target --exclude=WIP.md --exclude=.claude`** (preview with `-ndx` first).

---

## 4. `Claude Code Review` Workflow Notes
Hardened `claude-code-review.yml` + `.claude/commands/ci-code-review.md` (ported from `etr`/`retch`). Uses PR-scoped `concurrency` (cancels superseded runs), skips draft PRs on `pull_request`, and sets `continue-on-error: true` so `scripts/claude_review_report.py` can downgrade confirmed quota/rate-limit exhaustion to a `::warning` while failing closed on every non-quota error; `just merge-pr` routes GraphQL feedback and Cursor check failures through `scripts/cursor_quota.py` (both self-tested in `just scripts-check` and `ci.yml`). Keep `CLAUDE_CODE_OAUTH_TOKEN` synced in **both** Actions secrets and Dependabot secrets; inspect `anthropics/claude-code-action` compare diffs before merging Dependabot bumps (`install-mcp-server.ts`, `parse-tools.ts`, `parse-sdk-options.ts`, `run-claude-sdk.ts`, `restore-config.ts`, `run.ts`). See `~/.agents/docs/ops/rust-ci-packaging.md` §1.
