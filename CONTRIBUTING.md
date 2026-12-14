# Contributing to tach

First off, thank you for considering contributing to `tach`!

## How Can I Contribute?

### Reporting Bugs

- **Check for existing issues:** Search the issue tracker first to see if the problem has already been reported.
- **Provide reproduction steps:** Clear steps help us reproduce and fix the bug faster.
- **Include environment details:** OS, terminal emulator, `tach` version (`tach --version`), and `tach --json` output if relevant.

### Suggesting Enhancements

- **Open a GitHub issue** describing your idea, why it is useful, and any edge cases.

### Submitting Pull Requests

1. **Fork the repository** and create your branch from `main` using `{feature,fix,chore,docs}/<branch-name>`.
2. **Follow project style:** We use `rustfmt` and `clippy`.
3. **Run the quality gate:** `just check` and `just test` must both pass with zero warnings.
4. **Write tests:** Keep unit tests and `TestBackend` render tests in `src/`.
5. **Update the man page:** If CLI flags or controls changed, update `man/tach.1.md`, run `just man`, and commit `man/tach.1`.
6. **Bump the version** in `Cargo.toml` (patch for fixes/docs/tests, minor for features) and update `NOTES.md`.
7. **Write clear commit messages:** Imperative mood, subject line under 50 characters.

## Development Setup

### Prerequisites

- [Rust](https://www.rust-lang.org/tools/install) (stable)
- [just](https://github.com/casey/just) (command runner)
- [mandown](https://crates.io/crates/mandown) (for generating `man/tach.1` — `cargo install --locked mandown`)

### Build and Check

```bash
git clone https://github.com/l1a/tach.git
cd tach
just install-hooks
just check
just test
cargo build --release
```

## Licensing

By contributing to `tach`, you agree that your contributions will be licensed under the project's **GPL-3.0-or-later** license.
