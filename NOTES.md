# NOTES

## Current State (v0.1.0)

- Initial implementation of `tach` ([`l1a/tach`](https://github.com/l1a/tach)), a pure-Rust terminal system monitor built on `retch-sysinfo = "0.3.1"` (`default-features = false, features = ["live"]`), `ratatui 0.30`, and `crossterm 0.29`.
- Visual widgets: 2×4 filled braille wave panels with sub-sample continuous horizontal scrolling and vertical HSL glow ramps, mirrored dual-horizon Net/Disk waves, 1/8th-block animated glow bars, borderless section chrome, width-adaptive 2-row tab strip (fitting all 6 tabs at 80 cols), segmented memory bar with ZRAM badge, and P/E-aware core grid.
- Architecture note: `LiveCollector` is constructed inside the dedicated `tach-collector` thread because `retch-sysinfo`'s internal `DlGuard` holds a raw NVML library handle and is `!Send`.
- CLI & docs: `--completions <SHELL>` (`bash`, `elvish`, `fish`, `power-shell`/`powershell`, `zsh`, `nushell`) runs before config loading; `man/tach.1` is generated from `man/tach.1.md` via `just man`.
- CI, review, & packaging: GitHub Actions workflows (`ci.yml`, `security.yml`, `claude-code-review.yml`, `claude.yml`, `packaging.yml`, `release.yml`, `copr.yml`), Dependabot, vendored `Justfile` `COMMON` template v6 + PR/merge gates, offline scripts, and zero-drift templates under `packaging/` + `.copr/Makefile`.
- Test count: 19 unit & `TestBackend` tests in `src/`.
