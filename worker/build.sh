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

# One same-origin script for the browser worker. Load grammars after their
# prerequisites and disable Prism's default HTML-producing message handler.
cd worker
aube install --frozen-lockfile --ignore-scripts
{
  echo '/*'
  cat node_modules/prismjs/LICENSE
  echo '*/'
  echo 'self.Prism = { disableWorkerMessageHandler: true };'
  for component in core markup css clike javascript typescript jsx tsx rust go python \
    c cpp csharp java kotlin swift ruby markup-templating php bash powershell lua perl \
    sql json yaml toml ini docker makefile markdown graphql scss dart zig elixir scala hcl nix; do
    cat "node_modules/prismjs/components/prism-$component.min.js"
    echo ';'
  done
  cat src/syntax.js
} >build/syntax.txt

# The diagram renderer runs only in a browser worker on reports with Mermaid fences.
node_modules/.bin/esbuild src/diagram.js --bundle --minify --outfile=build/diagram.txt

# The dashboard SPA bundle.
node_modules/.bin/esbuild src/ui/app.jsx --bundle --minify --format=esm --jsx=automatic --jsx-import-source=preact --outfile=build/app.txt
