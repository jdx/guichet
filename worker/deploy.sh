#!/usr/bin/env bash
# Deploy the Worker, and create its database the first time. The token stays on
# this computer: Cloudflare only gets its SHA-256. Without the token file, as in
# CI, the Worker keeps the SHA-256 it has.
set -euo pipefail
cd "$(dirname "$0")"

token=${GUICHET_CONFIG_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/guichet}/token
args=()
if [ -e "$token" ]; then
  secrets=$(mktemp)
  trap 'rm -f "$secrets"' EXIT
  hash=$(tr -d '[:space:]' <"$token" | openssl dgst -sha256 -r | cut -d' ' -f1)
  echo "TOKEN_SHA256=$hash" >"$secrets"
  args=(--secrets-file "$secrets")
fi
if [ -n "${CI:-}" ]; then
  # Logs of a public repository are public, so they don't show the address.
  wrangler deploy ${args[@]+"${args[@]}"} 2>&1 | sed -E 's/[A-Za-z0-9.-]+\.workers\.dev/(address hidden)/g'
else
  wrangler deploy ${args[@]+"${args[@]}"}
fi
