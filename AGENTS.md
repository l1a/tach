# tach — Agent Guidelines

## Part 1 — Core Workflow & Safety Rules

- **Branch workflow:** Always switch to `{feature,fix,chore,docs}/<name>` BEFORE modifying files.
- **Authorization gates:** Never run `git commit`, `git push`, `gh pr create`, or merge without explicit authorization.
- **Commit summaries:** Imperative mood, `<= 50` chars.
- **No machine hostnames:** Never include personal hostnames in public commits, PR titles/descriptions, comments, docs, or `README.md`.
- **AI attribution:** Bare `Assisted-By: <model name>` only (never `Co-Authored-By:`).
- **PR watch & merge gate:** Always open PRs via `just open-pr` and merge via `just merge-pr` (never bare `gh pr create`). Inspect `statusCheckRollup` until non-empty and all checks reach terminal states, and inspect all 4 review/scanner channels (`reviewThreads`, `latestReviews`, `comments`, CodeQL alerts).
- **Line endings & bytes:** LF everywhere (`.gitattributes` pins `* text=auto eol=lf`). Run `just text-check` and `just wip-check`. Never use `git clean -fdx` without excluding `target`, `WIP.md`, and `.claude`.
- **License:** GPL-3.0-or-later.

## Part 2 — `tach` Architecture, Gates & Packaging

- **Data source:** Uses `retch-sysinfo` (`default-features = false, features = ["live"]`) for all live system telemetry and PID-reuse-safe process signaling.
- **`LiveCollector: !Send` invariant:** Construct `LiveCollector` inside the dedicated `tach-collector` thread (`retch-sysinfo`'s internal `DlGuard` holds a raw NVML library handle and is `!Send`).
- **Tests:** Keep unit tests and `ratatui::backend::TestBackend` render tests in `src/` (compiled under the `lib` target; `[[bin]]` sets `test = false` so tests run once).
- **CLI completions:** `--completions <SHELL>` supports `bash`, `elvish`, `fish`, `power-shell` (alias `powershell`), `zsh`, and `nushell`, and runs before config loading.
- **Quality gate:** `just check` (`fmt-check`, `lint`, `doc-check`, `standard-check`, `man-check`, `packaging-check`, `scripts-check`, `text-check`, `wip-check`) and `just test` must pass with zero warnings.
- **Man page:** Source is `man/tach.1.md`; rendered output `man/tach.1` is committed via `just man` and checked against `Cargo.toml` in both worktree and `HEAD`.
- **Packaging zero-drift rules:** `packaging/metadata.toml` is the single source of truth across Cargo, AUR, COPR, Homebrew, Scoop, DEB, and GitHub About (`just github-metadata`). Templates under `packaging/` carry `@SENTINEL@` placeholders rendered by `scripts/render_packaging.py` — never commit concrete versions or checksums, and never place literal `@TOKEN@` tokens inside `#` comments.
- **Vendored helpers:** Do not edit inside `# >>> COMMON` .. `# <<< COMMON` in `Justfile` or alter the vendored scripts (`install_completions.py`, `install_man.py`, `gate_conformance.py`, `text_check.py`) independently of their sibling repos.
- **Release reference:** Read [docs/RELEASE.md](./docs/RELEASE.md) and `~/.agents/docs/ops/rust-ci-packaging.md` before tagging, publishing, or changing CI/packaging workflows.
- **State tracking:** Keep `NOTES.md` (`## Current State (vX.Y.Z)`) accurate on version bumps, and keep gitignored `WIP.md` LF-only.
