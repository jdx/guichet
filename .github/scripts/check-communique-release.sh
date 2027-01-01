#!/usr/bin/env bash
# Checks that communique's environment `release` signed this version, built from this commit.
# Its jobs there wait for the maintainer's confirmation, so a release that anything else made
# doesn't pass, even if it is immutable and has the right tag.
#
# Usage: check-communique-release.sh <version> <commit>
# Needs GH_TOKEN.
set -euo pipefail

version=$1
commit=$2
repo=jdx/communique
archive=communique-x86_64-unknown-linux-gnu.tar.gz

fail() {
  echo "::error::communique $version: $1" >&2
  exit 1
}

dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
gh release download "v$version" -R "$repo" -D "$dir" -p packslip.sigstore.json -p "$archive"

# The packslip is the signed list of the release's files. This checks its signature, who made
# it, and that it lists the archive.
gh attestation verify "$dir/$archive" --bundle "$dir/packslip.sigstore.json" --repo "$repo" \
  --predicate-type https://packslip.dev/release/v1 \
  --cert-identity "https://github.com/$repo/.github/workflows/release.yml@refs/heads/main" \
  --source-ref refs/heads/main --deny-self-hosted-runners --format json >"$dir/verified.json" ||
  fail "release.yml on main didn't sign it."

# The certificate names main's newest commit, where the workflow ran. The packslip names the
# one that was built.
jq -e --arg version "$version" --arg commit "$commit" --arg repo "$repo" '
  length == 1 and (.[0].verificationResult.statement.predicate |
    .project == "github.com/\($repo)" and .version == $version and .source.commit == $commit)
' "$dir/verified.json" >/dev/null || fail "its packslip isn't for commit $commit."

# `gh` doesn't show the certificate's environment, so read it from the certificate it checked.
# It is extension 1.3.6.1.4.1.57264.1.23, here the UTF-8 string "release" in DER.
# https://github.com/sigstore/fulcio/blob/main/docs/oid-info.md
jq -er '.[0].attestation.bundle.verificationMaterial |
  (.certificate // .x509CertificateChain.certificates[0]).rawBytes' "$dir/verified.json" |
  base64 -d >"$dir/certificate.der"
openssl asn1parse -inform DER -in "$dir/certificate.der" >"$dir/certificate.txt"
environment=$(awk '/:1\.3\.6\.1\.4\.1\.57264\.1\.23$/ { getline; sub(/.*\[HEX DUMP\]:/, ""); print }' "$dir/certificate.txt")
[[ "$environment" == 0C0772656C65617365 ]] || fail "it wasn't signed in the environment release."
