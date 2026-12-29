#!/usr/bin/env bash
# Start the Worker with an empty local D1 database and a stand-in for GitHub,
# and test it.
set -euo pipefail
cd "$(dirname "$0")/.."

dir=$(mktemp -d)
port=${GUICHET_TEST_PORT:-8799}
export GUICHET_TEST_URL=http://127.0.0.1:$port GUICHET_TEST_TOKEN=made-up-token
export GUICHET_TEST_SIGNED_IN_URL=http://127.0.0.1:$((port + 1))
export GUICHET_TEST_GITHUB_PORT=$((port + 2))
export GUICHET_TEST_STATE=$dir/state
cat >"$dir/env" <<ENV
TOKEN_SHA256=$(printf %s "$GUICHET_TEST_TOKEN" | openssl dgst -sha256 -r | cut -d' ' -f1)
GITHUB_TOKEN=made-up-github-token
ENV

workers=()
stop() {
  kill "${workers[@]}" 2>/dev/null || true
  wait "${workers[@]}" 2>/dev/null || true
  rm -rf "$dir"
}
trap stop EXIT

# start CONFIG PORT
start() {
  wrangler dev worker/src/index.js --config "$1" --port "$2" --persist-to "$dir/state" \
    --env-file "$dir/env" --var "GITHUB_API:http://127.0.0.1:$GUICHET_TEST_GITHUB_PORT" \
    --var MACHINES:robot --var "APPROVALS:https://approve.example example/widget" \
    --test-scheduled >"$dir/log-$2" 2>&1 </dev/null &
  local worker=$!
  workers+=("$worker")
  for _ in {1..60}; do
    curl --silent --output /dev/null "http://127.0.0.1:$2" && return
    kill -0 "$worker" 2>/dev/null || break
    sleep 0.5
  done
  cat "$dir/log-$2"
  exit 1
}

worker/build.sh
cargo build --package guichet
start worker/wrangler.jsonc "$port"
# The same Worker, with someone signed in.
access='"access": { "dev": { "aud": "test", "identity": { "email": "someone@example.com" } } },'
sed "s|^{|{ $access|" worker/wrangler.jsonc >"$dir/wrangler.jsonc"
start "$dir/wrangler.jsonc" $((port + 1))
node --test worker/test.mjs worker/page.test.mjs worker/live.test.mjs || {
  cat "$dir/log-$port"
  exit 1
}
