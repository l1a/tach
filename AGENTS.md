# tach — Agent Guidelines

- **License:** GPL-3.0-or-later.
- **Data source:** Uses `retch-sysinfo` (`default-features = false, features = ["live"]`) for all live system telemetry and PID-reuse-safe process signaling.
- **Tests:** Keep unit tests and `ratatui::backend::TestBackend` render tests in `src/` (compiled under the `lib` target; `[[bin]]` sets `test = false` so tests run once).
- **Quality gate:** `just check` (`cargo fmt -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`) must pass with zero warnings.
- **No hostnames:** Never commit personal machine hostnames in docs, comments, or commit messages.
- **AI attribution:** Bare `Assisted-By: <model name>` only (never `Co-Authored-By:`).
