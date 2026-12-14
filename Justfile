set shell := ["bash", "-euo", "pipefail", "-c"]

default: check

fmt:
    cargo fmt

fmt-check:
    cargo fmt -- --check

lint:
    cargo clippy --all-targets -- -D warnings

test:
    cargo test

build:
    cargo build --release

run *args:
    cargo run -- {{args}}

check: fmt-check lint test
