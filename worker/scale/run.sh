#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
dir=$(mktemp -d)
port=${GUICHET_TEST_PORT:-19871}
echo '{"name":"local-feed-scale","compatibility_date":"2026-12-01","d1_databases":[{"binding":"DB"}]}' > "$dir/config.jsonc"
wrangler dev worker/scale/worker.js --local --ip 127.0.0.1 --config "$dir/config.jsonc" --port "$port" \
  --var "SCALE_ID:${dir##*/}" --persist-to "$dir/db" >"$dir/log" 2>&1 </dev/null &
pid=$!
cleanup() {
  kill "$pid" 2>/dev/null || true
  wait "$pid" || true
  rm -rf "$dir"
}
trap cleanup EXIT
url=http://127.0.0.1:$port
for _ in {1..60}; do
  kill -0 "$pid" 2>/dev/null || break
  if [[ $(curl -fs --max-time 2 "$url/ready") == "${dir##*/}" ]]; then
    node worker/scale/day.mjs "$url" "${dir##*/}" || { tail -40 "$dir/log"; exit 1; }
    exit 0
  fi
  sleep .5
done
cat "$dir/log"
exit 1
