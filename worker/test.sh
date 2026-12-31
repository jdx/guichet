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
# The same with a GitHub App, for `app.test.mjs`.
export GUICHET_TEST_APP_URL=http://127.0.0.1:$((port + 3))
export GUICHET_TEST_APP_GITHUB_PORT=$((port + 4))
export GUICHET_TEST_APP_STATE=$dir/app-state GUICHET_TEST_APP_KEY=$dir/app.pem
cat >"$dir/env" <<ENV
TOKEN_SHA256=$(printf %s "$GUICHET_TEST_TOKEN" | openssl dgst -sha256 -r | cut -d' ' -f1)
ENV
# Like the app's, this secret isn't in `secrets.required`, so wrangler doesn't take it from the file.
advisories=$(printf %s made-up-advisories-key | openssl dgst -sha256 -r | cut -d' ' -f1)
openssl genpkey -quiet -algorithm RSA -out "$GUICHET_TEST_APP_KEY"

workers=()
stop() {
  kill "${workers[@]}" 2>/dev/null || true
  wait "${workers[@]}" 2>/dev/null || true
  rm -rf "$dir"
}
trap stop EXIT

# start CONFIG PORT GITHUB_PORT STATE [OPTIONS]
start() {
  wrangler dev worker/src/index.js --config "$1" --port "$2" --persist-to "$4" \
    --env-file "$dir/env" --var "GITHUB_API:http://127.0.0.1:$3" \
    --var MACHINES:robot --var "APPROVALS:https://approve.example example/widget" \
    --var "ADVISORIES_TOKEN_SHA256:$advisories" \
    --test-scheduled "${@:5}" >"$dir/log-$2" 2>&1 </dev/null &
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
start worker/wrangler.jsonc "$port" "$GUICHET_TEST_GITHUB_PORT" "$GUICHET_TEST_STATE" --var GITHUB_TOKEN:made-up-github-token
# The same Worker, with someone signed in.
access='"access": { "dev": { "aud": "test", "identity": { "email": "someone@example.com" } } },'
sed "s|^{|{ $access|" worker/wrangler.jsonc >"$dir/wrangler.jsonc"
start "$dir/wrangler.jsonc" $((port + 1)) "$GUICHET_TEST_GITHUB_PORT" "$GUICHET_TEST_STATE" --var GITHUB_TOKEN:made-up-github-token
start "$dir/wrangler.jsonc" $((port + 3)) "$GUICHET_TEST_APP_GITHUB_PORT" "$GUICHET_TEST_APP_STATE" \
  --var GITHUB_TOKEN:made-up-github-token --var WEBHOOK_SECRET:made-up-webhook-secret --var GITHUB_APP_ID:made-up-app --var "GITHUB_APP_KEY:$(cat "$GUICHET_TEST_APP_KEY")"
export GUICHET_TEST_FEED_URL=http://127.0.0.1:$((port + 5)) GUICHET_TEST_FEED_PORT=$((port + 6))
# Only this local Worker has the optional queue configured in the dashboard.
{
  echo "{ $access"
  cat <<'JSON'
  "queues": {
    "producers": [{ "binding": "FEED_REFRESH", "queue": "guichet-feed-refresh" }],
    "consumers": [{
      "queue": "guichet-feed-refresh",
      "max_batch_size": 2,
      "max_batch_timeout": 1,
      "max_concurrency": 1,
      "max_retries": 3,
      "retry_delay": 60
    }]
  },
JSON
  tail -n +2 worker/wrangler.jsonc
} >"$dir/feed.jsonc"
start "$dir/feed.jsonc" $((port + 5)) "$GUICHET_TEST_FEED_PORT" "$dir/feed" \
  --var WEBHOOK_SECRET:made-up-webhook-secret --var GITHUB_APP_ID:made-up-app --var "GITHUB_APP_KEY:$(cat "$GUICHET_TEST_APP_KEY")"
node --test worker/merge.test.mjs worker/setup.test.mjs worker/feed.test.mjs worker/test.mjs worker/app.test.mjs worker/page.test.mjs worker/live.test.mjs worker/advisories.test.mjs || {
  cat "$dir/log-$port" "$dir/log-$((port + 3))" "$dir/log-$((port + 5))"
  exit 1
}
