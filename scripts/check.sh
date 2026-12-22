#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
TC_REQUIRE_GPU=1 cargo test --workspace  # GPU tests must run here, not skip
