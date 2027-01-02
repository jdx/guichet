#!/usr/bin/env bash
# Start the Worker with an empty local D1 database and a stand-in for GitHub,
# and test it.
set -euo pipefail
cd "$(dirname "$0")/.."

dir=$(mktemp -d)
export GUICHET_TEST_TOKEN=made-up-token
# Each test listens there as GitHub, and `forward.mjs` has the ports for it.
export GUICHET_TEST_GITHUB=$dir/github GUICHET_TEST_APP_GITHUB=$dir/app-github GUICHET_TEST_FEED_GITHUB=$dir/feed-github
export GUICHET_TEST_STATE=$dir/state
# The same with a GitHub App, for `app.test.mjs`.
export GUICHET_TEST_APP_STATE=$dir/app-state GUICHET_TEST_APP_KEY=$dir/app.pem
# Wrangler lists the Workers that run here. Other runs have Workers with the same names.
export WRANGLER_REGISTRY_PATH=$dir/registry
cat >"$dir/env" <<ENV
TOKEN_SHA256=$(printf %s "$GUICHET_TEST_TOKEN" | openssl dgst -sha256 -r | cut -d' ' -f1)
ENV
# Like the app's, this secret isn't in `secrets.required`, so wrangler doesn't take it from the file.
advisories=$(printf %s made-up-advisories-key | openssl dgst -sha256 -r | cut -d' ' -f1)
builder=$(printf %s made-up-build-key | openssl dgst -sha256 -r | cut -d' ' -f1)
gate=$(printf %s made-up-gate-key | openssl dgst -sha256 -r | cut -d' ' -f1)
integrations=$(printf '[{"name":"forge","sha256":"%s","capabilities":["builds"]},{"name":"gate","sha256":"%s","capabilities":["approvals"],"approval_origin":"https://gate.example.org"}]' "$builder" "$gate")
fleet=$(printf %s made-up-fleet-key | openssl dgst -sha256 -r | cut -d' ' -f1)
monitor=$(printf %s made-up-monitor-key | openssl dgst -sha256 -r | cut -d' ' -f1)
providers=$(printf '[{"name":"fleet","sha256":"%s","rules":[{"kind":"capacity","dispatch":"agent","escalate_seconds":1800},{"kind":"shared","dispatch":"both","escalate_seconds":1800}]},{"name":"monitor","sha256":"%s","delay_seconds":600}]' "$fleet" "$monitor")
openssl genpkey -quiet -algorithm RSA -out "$GUICHET_TEST_APP_KEY"

workers=()
stop() {
  kill "${workers[@]}" 2>/dev/null || true
  wait "${workers[@]}" 2>/dev/null || true
  rm -rf "$dir"
}
trap stop EXIT

# With GUICHET_TEST_PORT, the ports are that one and the six after it. Without
# it, each server takes a free one.
port() {
  echo $((${GUICHET_TEST_PORT:-0} ? GUICHET_TEST_PORT + $1 : 0))
}

# start NAME CONFIG PORT GITHUB_PORT STATE [OPTIONS], and set `url`
start() {
  local log=$dir/log-$1
  : >"$log"
  # `localhost` can be two addresses, and each would get its own free port.
  wrangler dev worker/src/index.js --config "$2" --ip 127.0.0.1 --port "$3" --inspector-port 0 --persist-to "$5" \
    --env-file "$dir/env" --var "GITHUB_API:http://127.0.0.1:$4" \
    --var MACHINES:robot --var "APPROVALS:https://approve.example example/widget" \
    --var "INTEGRATIONS:$integrations" --var "WORK_PROVIDERS:$providers" --var "ADVISORIES_TOKEN_SHA256:$advisories" \
    --test-scheduled "${@:6}" >"$log" 2>&1 </dev/null &
  local worker=$!
  workers+=("$worker")
  for _ in {1..60}; do
    url=$(sed -n 's|.*Ready on \(http://127.0.0.1:[0-9]*\).*|\1|p' "$log")
    [[ -n $url ]] && curl --silent --output /dev/null "$url" && return
    kill -0 "$worker" 2>/dev/null || break
    sleep 0.5
  done
  cat "$log"
  exit 1
}

worker/build.sh
cargo build --package guichet
node worker/forward.mjs "$(port 2)" "$GUICHET_TEST_GITHUB" "$(port 4)" "$GUICHET_TEST_APP_GITHUB" \
  "$(port 6)" "$GUICHET_TEST_FEED_GITHUB" >"$dir/ports" &
workers+=($!)
until [[ -s $dir/ports ]]; do
  kill -0 $! || exit 1
  sleep 0.1
done
read -r github app_github feed_github <"$dir/ports"

start plain worker/wrangler.jsonc "$(port 0)" "$github" "$GUICHET_TEST_STATE" --var GITHUB_TOKEN:made-up-github-token
export GUICHET_TEST_URL=$url
# The same Worker, with someone signed in.
access='"access": { "dev": { "aud": "test", "identity": { "email": "someone@example.com" } } },'
sed "s|^{|{ $access|" worker/wrangler.jsonc >"$dir/wrangler.jsonc"
# WebAuthn needs an exact origin before the Worker starts.
desk=$(port 1)
if [[ $desk == 0 ]]; then
  desk=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
fi
signing=$(node -p 'JSON.stringify(require("node:crypto").generateKeyPairSync("ec",{namedCurve:"P-256"}).privateKey.export({format:"jwk"}))')
export GUICHET_TEST_VERIFIER=$(node -p 'JSON.stringify(require("node:crypto").createPublicKey({key:JSON.parse(process.argv[1]),format:"jwk"}).export({format:"jwk"}))' "$signing")
enroll=$(printf %s made-up-dashboard-enrollment-secret | openssl dgst -sha256 -r | cut -d' ' -f1)
start signed-in "$dir/wrangler.jsonc" "$desk" "$github" "$GUICHET_TEST_STATE" --var GITHUB_TOKEN:made-up-github-token \
  --var APPROVAL_OWNER:someone@example.com --var "APPROVAL_ORIGIN:http://localhost:$desk" \
  --var "APPROVAL_SIGNING_KEY:$signing" --var "APPROVAL_ENROLL_SHA256:$enroll"
export GUICHET_TEST_SIGNED_IN_URL=$url
start app "$dir/wrangler.jsonc" "$(port 3)" "$app_github" "$GUICHET_TEST_APP_STATE" \
  --var GITHUB_TOKEN:made-up-github-token --var WEBHOOK_SECRET:made-up-webhook-secret --var GITHUB_APP_ID:made-up-app --var "GITHUB_APP_KEY:$(cat "$GUICHET_TEST_APP_KEY")"
export GUICHET_TEST_APP_URL=$url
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
start feed "$dir/feed.jsonc" "$(port 5)" "$feed_github" "$dir/feed" \
  --var WEBHOOK_SECRET:made-up-webhook-secret --var GITHUB_APP_ID:made-up-app --var "GITHUB_APP_KEY:$(cat "$GUICHET_TEST_APP_KEY")"
export GUICHET_TEST_FEED_URL=$url
node --test worker/live-hub.test.mjs worker/merge.test.mjs worker/setup.test.mjs worker/feed.test.mjs worker/test.mjs worker/app.test.mjs worker/page.test.mjs worker/live.test.mjs worker/advisories.test.mjs worker/private.test.mjs || {
  cat "$dir/log-plain" "$dir/log-app" "$dir/log-feed"
  exit 1
}
