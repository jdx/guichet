#!/usr/bin/env bash
# Compile `crates/guichet-worker` for the Worker, into `worker/build`.
set -euo pipefail
cd "$(dirname "$0")/.."

target=wasm32-unknown-unknown
if command -v rustup >/dev/null; then
  rustup target add "$target"
fi
cargo build --release --target "$target" --package guichet-worker
wasm-bindgen --target web --no-typescript --out-dir worker/build \
  "${CARGO_TARGET_DIR:-target}/$target/release/guichet_worker.wasm"
