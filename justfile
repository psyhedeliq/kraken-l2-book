# Every quality gate is defined once here; CI runs `just ready`.

# List the recipes.
default:
    @just --list

# The full gate to run before pushing.
ready: fmt-check lint test docs

# Format the code.
fmt:
    cargo fmt

# Check formatting without writing.
fmt-check:
    cargo fmt --check

# Clippy on every target, warnings are errors.
lint:
    cargo clippy --all-targets --locked -- -D warnings

# Unit, integration, property and doc tests.
test:
    cargo test --locked

# Build the API docs; a broken link is an error.
docs:
    RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --locked

# Watch a live book, for example `just run BTC/USD ETH/USD`.
run *symbols="BTC/USD":
    cargo run --release -- {{symbols}}
