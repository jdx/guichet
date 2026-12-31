// Runs the script with a stand-in for `gh`.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("replace-waiting.sh", import.meta.url));

/** `gh` is what the stand-in does with its arguments, in Bash. */
function run(t, gh) {
  const dir = mkdtempSync(join(tmpdir(), "replace-waiting-"));
  t.after(() => rmSync(dir, { recursive: true }));
  writeFileSync(join(dir, "gh"), `#!/usr/bin/env bash\necho "$*" >>"${dir}/calls"\n${gh}\n`, { mode: 0o755 });
  writeFileSync(join(dir, "output"), "");
  writeFileSync(join(dir, "calls"), "");
  const { status } = spawnSync(script, {
    env: {
      PATH: `${dir}:${process.env.PATH}`,
      GITHUB_OUTPUT: join(dir, "output"),
      GITHUB_REPOSITORY: "example/widget",
      GITHUB_RUN_NUMBER: "7",
      GITHUB_WORKFLOW_REF: "example/widget/.github/workflows/deploy.yml@refs/heads/main",
    },
  });
  const read = (name) => readFileSync(join(dir, name), "utf8").trim();
  return { status, output: read("output"), calls: read("calls").split("\n") };
}

const answers = (newest, waiting) => `case "$*" in
  *status=waiting*) printf '%s' '${waiting}' ;;
  *per_page=1*) echo '${newest}' ;;
esac`;

test("cancels older runs that wait", (t) => {
  const { status, output, calls } = run(t, answers(7, "11\n12\n"));
  assert.equal(status, 0);
  assert.equal(output, "newest=true");
  assert.match(calls[0], /^api repos\/example\/widget\/actions\/workflows\/deploy\.yml\/runs\?branch=main&per_page=1 /);
  assert.match(calls[1], /select\(\.run_number < 7\)/);
  assert.deepEqual(calls.slice(2), [11, 12].map((id) => `api -X POST repos/example/widget/actions/runs/${id}/cancel --silent`));
});

test("deploys nothing if a newer run exists, and leaves that one alone", (t) => {
  const { status, output, calls } = run(t, answers(8, "11"));
  assert.equal(status, 0);
  assert.equal(output, "newest=false");
  assert.equal(calls.length, 1);
});

test("goes on if a run ended before it could be cancelled", (t) => {
  const { status, output } = run(t, `case "$*" in *cancel*) exit 1 ;; esac\n${answers(7, "11")}`);
  assert.equal(status, 0);
  assert.equal(output, "newest=true");
});

test("fails if GitHub doesn't answer", (t) => {
  for (const gh of ["exit 1", answers("null", ""), `case "$*" in *waiting*) exit 1 ;; esac\necho 7`]) {
    const { status, output } = run(t, gh);
    assert.notEqual(status, 0);
    assert.equal(output, "");
  }
});
