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

/** `runs` and `jobs` are GitHub's answers, and jq applies the filter of the script to them. */
const answers = (runs, jobs = {}) => `case "$2" in
  -X) exit ;;
  */jobs*) id=\${2#*/runs/}; body=$(jq -c --arg id "\${id%%/*}" '{jobs: .[$id]}' <<<'${JSON.stringify(jobs)}') ;;
  *) body='${JSON.stringify({ workflow_runs: runs })}' ;;
esac
jq -r "$4" <<<"$body"`;
const older = (id, run_number, status) => ({ id, run_number, status });
const newest = older(70, 7, "in_progress");
const cancelled = (calls) => calls.filter((call) => call.includes("/cancel"));
const cancel = (id) => `api -X POST repos/example/widget/actions/runs/${id}/cancel --silent`;

test("cancels every older run that hasn't begun to deploy", (t) => {
  const { status, output, calls } = run(t, answers(
    [newest, older(60, 6, "waiting"), older(50, 5, "pending"), older(40, 4, "in_progress"),
      older(30, 3, "in_progress"), older(20, 2, "completed")],
    {
      60: [{ name: "replace", status: "completed" }, { name: "deploy", status: "waiting" }],
      50: [{ name: "replace", status: "completed" }, { name: "deploy", status: "pending" }],
      40: [{ name: "replace", status: "in_progress" }],
      30: [{ name: "replace", status: "completed" }, { name: "deploy", status: "in_progress" }],
    }));
  assert.equal(status, 0);
  assert.equal(output, "newest=true");
  assert.match(calls[0], /^api repos\/example\/widget\/actions\/workflows\/deploy\.yml\/runs\?branch=main&per_page=1 /);
  assert.deepEqual(cancelled(calls), [60, 50, 40].map(cancel));
});

test("deploys nothing if a newer run exists, and leaves that one alone", (t) => {
  const { status, output, calls } = run(t, answers([older(80, 8, "queued"), newest, older(60, 6, "waiting")]));
  assert.equal(status, 0);
  assert.equal(output, "newest=false");
  assert.equal(calls.length, 1);
});

test("goes on if a run ended before it could be cancelled", (t) => {
  const { status, output } = run(t, `case "$*" in *cancel*) exit 1 ;; esac\n${
    answers([newest, older(60, 6, "waiting")], { 60: [] })}`);
  assert.equal(status, 0);
  assert.equal(output, "newest=true");
});

test("fails if GitHub doesn't answer", (t) => {
  for (const gh of ["exit 1", answers([]), `case "$*" in *per_page=100*) exit 1 ;; esac\necho 7`]) {
    const { status, output } = run(t, gh);
    assert.notEqual(status, 0);
    assert.equal(output, "");
  }
});
