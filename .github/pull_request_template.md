## Description

Please include a summary of the change and which issue is fixed. Please also include relevant motivation and context.

Fixes # (issue)

## Type of change

- [ ] Bug fix (non-breaking change which fixes an issue)
- [ ] New feature (non-breaking change which adds functionality)
- [ ] Breaking change (fix or feature that would cause existing functionality to not work as expected)
- [ ] Documentation / tests / CI / chore

## How Has This Been Tested?

Please describe the tests that you ran to verify your changes.

- [ ] `just check` passes (fmt, clippy, doc-check, standard-check, man-check, packaging-check, scripts-check, text-check, wip-check)
- [ ] `just test` passes
- [ ] Interactive TUI and/or headless `--json` smoke tested (if applicable)

## Checklist

- [ ] Version bumped in `Cargo.toml` (patch for fixes/docs/tests/CI, minor for features)
- [ ] `just man` run and `man/tach.1` committed (if version or `man/tach.1.md` changed)
- [ ] New public items have `///` doc comments
- [ ] New or changed CLI flags updated in `--help`, `man/tach.1.md`, and `README.md`
- [ ] `NOTES.md` updated to reflect architecture/state changes
