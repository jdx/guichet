// Runs the script with a stand-in for `gh`, which takes every signature for valid, and with
// certificates made here.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("check-communique-release.sh", import.meta.url));
const commit = "a".repeat(40);

/** A certificate in base64. `environment` is what it records, if anything. */
function certificate(dir, environment) {
  const file = join(dir, "certificate.der");
  const args = ["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes"];
  args.push("-keyout", join(dir, "key.pem"), "-subj", "/CN=test", "-outform", "DER", "-out", file);
  // Another extension can hold the same word.
  args.push("-addext", "1.3.6.1.4.1.57264.1.4=ASN1:UTF8String:release");
  if (environment) args.push("-addext", `1.3.6.1.4.1.57264.1.23=ASN1:UTF8String:${environment}`);
  const { status, stderr } = spawnSync("openssl", args, { encoding: "utf8" });
  assert.equal(status, 0, stderr);
  return readFileSync(file).toString("base64");
}

function run(t, { environment, signed = true, predicate = {} } = {}) {
  const dir = mkdtempSync(join(tmpdir(), "check-communique-release-"));
  t.after(() => rmSync(dir, { recursive: true }));
  const verified = {
    attestation: {
      bundle: { verificationMaterial: { certificate: { rawBytes: certificate(dir, environment) } } },
    },
    verificationResult: {
      statement: {
        predicate: {
          project: "github.com/jdx/communique",
          version: "1.2.3",
          source: { commit },
          ...predicate,
        },
      },
    },
  };
  writeFileSync(join(dir, "verified.json"), JSON.stringify([verified]));
  writeFileSync(
    join(dir, "gh"),
    `#!/usr/bin/env bash
echo "$*" >>"${dir}/calls"
if [[ "$1" == attestation ]]; then ${signed ? `cat "${dir}/verified.json"` : "exit 1"}; fi
`,
    { mode: 0o755 },
  );
  const { status, stderr } = spawnSync(script, ["1.2.3", commit], {
    encoding: "utf8",
    env: { PATH: `${dir}:${process.env.PATH}` },
  });
  return { status, stderr, calls: readFileSync(join(dir, "calls"), "utf8") };
}

test("a release signed in the environment for the commit passes", (t) => {
  const { status, stderr, calls } = run(t, { environment: "release" });
  assert.equal(status, 0, stderr);
  assert.match(calls, /^release download v1\.2\.3 -R jdx\/communique /);
  assert.match(calls, /--cert-identity \S+\/release\.yml@refs\/heads\/main /);
});

test("a release signed outside the environment is refused", (t) => {
  for (const environment of [undefined, "github-pages", "release-test", "prerelease"]) {
    const { status, stderr } = run(t, { environment });
    assert.equal(status, 1);
    assert.match(stderr, /wasn't signed in the environment release/);
  }
});

test("a packslip of something else is refused", (t) => {
  for (const predicate of [
    { source: { commit: "b".repeat(40) } },
    { source: undefined },
    { version: "1.2.4" },
    { project: "github.com/jdx/other" },
  ]) {
    const { status, stderr } = run(t, { environment: "release", predicate });
    assert.equal(status, 1);
    assert.match(stderr, /isn't for commit/);
  }
});

test("a release without a valid signature is refused", (t) => {
  const { status, stderr } = run(t, { environment: "release", signed: false });
  assert.equal(status, 1);
  assert.match(stderr, /didn't sign it/);
});
