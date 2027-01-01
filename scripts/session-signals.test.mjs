import { test } from "node:test";
import assert from "node:assert/strict";
import { collect } from "./session-signals.mjs";

test("coalesce, reconcile, suppress old attempts and stop on transfer", () => {
  const route = { claim: 2, session: "active", item: "example/widget#3", dependency: "example/lib#1", release: "example/lib" };
  const owner = { ...route, agent: "codex", type: "PullRequest", repo: "example/widget", number: 3 };
  const pr = { ...owner, head: "abc", head_at: "2020-01-01T00:00:00Z", read_at: "2020-01-01T00:06:00Z", mergeable: "MERGEABLE", merge_state: "CLEAN", state: "OPEN", checks: [] };
  const signals = { rings: [], runs: [{ repo: owner.repo, head: "abc", phase: 1 }] };
  let merged = false;
  const read = (cmd, key) => {
    if (cmd === "list") return [owner];
    if (cmd === "signals") return signals;
    if (key === route.dependency) return { state: merged ? "MERGED" : "OPEN" };
    return pr;
  };
  function pass(now) {
    const result = collect([route], read, now).results[0];
    assert.ok(!JSON.stringify(result ?? {}).includes("untrusted"));
    route.previous = result?.previous;
    return result?.reasons;
  }
  assert.deepEqual(pass(1000), []);
  merged = true;
  pr.comments = ["untrusted"];
  pr.checks = [{ ended: true, state: "FAILURE" }];
  signals.rings.push({ repo: owner.repo, what: "abc", rung_at: 2000 },
    { repo: route.release, what: "release:17", rung_at: 3000 });
  assert.deepEqual(pass(4000), []);
  assert.deepEqual(pass(20000), ["review", "failure", "dependency", "release"]);
  signals.rings[0].rung_at = 22000;
  assert.deepEqual(pass(40000), []);
  pr.checks = [];
  assert.deepEqual(pass(350000), ["failure_cleared"]);
  signals.runs[0].phase = 3;
  assert.deepEqual(pass(700000), ["ready"]);
  pr.draft = true;
  pr.comments = [];
  assert.deepEqual(pass(1010000), ["review_cleared", "ready_cleared"]);
  owner.session = "another";
  assert.equal(pass(1100000), undefined);
});

test("discussion replies stay local and a stale session gets nothing", () => {
  const route = { item: "example/widget#4", claim: 3, session: "two" };
  const owner = { ...route, repo: "example/widget", number: 4, agent: "codex", type: "Discussion" };
  const topic = { repo: owner.repo, number: 4, comments: [{ replies: [] }] };
  const read = cmd => {
    if (cmd === "list") return [owner];
    if (cmd === "signals") return { rings: [], runs: [] };
    assert.equal(cmd, "read");
    return topic;
  };
  route.previous = collect([route], read, 0).results[0].previous;
  topic.comments[0].replies.push({ body: "untrusted" });
  const answer = collect([route], read, 300000);
  assert.deepEqual(answer.results[0].reasons, ["reply"]);
  assert.ok(!JSON.stringify(answer).includes("untrusted"));
  owner.stale = 1;
  assert.deepEqual(collect([route], read, 600000).results, []);
});

test("a stale shared copy cannot acknowledge a newer change", () => {
  const route = { item: "example/widget#4", claim: 3, session: "two" };
  const owner = { ...route, repo: "example/widget", number: 4, agent: "codex", type: "Issue" };
  const topic = { repo: owner.repo, number: 4, comments: [], read_at: new Date(0).toISOString() };
  const signals = { rings: [], runs: [] };
  const read = cmd => cmd === "list" ? [owner] : cmd === "signals" ? signals : topic;
  route.previous = collect([route], read, 0).results[0].previous;
  signals.rings.push({ repo: owner.repo, what: "#4", rung_at: 2000 });
  const pending = collect([route], read, 20000).results[0];
  assert.equal(pending.error, "refresh_failed");
  assert.equal(pending.previous.latest, 0);
  topic.read_at = new Date(8000).toISOString();
  assert.equal(collect([route], read, 22000).results[0].error, "refresh_failed");
  topic.read_at = new Date(12000).toISOString();
  topic.comments.push({ body: "reply" });
  assert.deepEqual(collect([route], read, 30000).results[0].reasons, ["reply"]);
});

test("a dependency event cannot checkpoint a newly discovered head before its read", () => {
  const route = { item: "example/widget#4", claim: 3, session: "two", dependency: "example/lib#5" };
  const owner = { repo: "example/widget", number: 4, agent: "codex", type: "PullRequest", claim: 3, session: "two" };
  const pr = { ...owner, head: "old", checks: [], read_at: new Date(2000).toISOString() };
  const signals = { rings: [], runs: [] };
  const read = (cmd, key) => {
    if (cmd === "list") return [owner];
    if (cmd === "signals") return signals;
    if (key === route.dependency) return { state: "OPEN", read_at: new Date(20000).toISOString() };
    return pr;
  };
  route.previous = collect([route], read, 2000).results[0].previous;
  pr.head = "new";
  signals.rings.push({ repo: owner.repo, what: "new", rung_at: 3000 },
    { repo: "example/lib", what: "#5", rung_at: 4000 });
  const stale = collect([route], read, 20000).results[0];
  assert.equal(stale.error, "refresh_failed");
  assert.equal(stale.previous.head, "old");
  pr.read_at = new Date(23000).toISOString();
  pr.checks.push({ ended: true, state: "FAILURE" });
  assert.deepEqual(collect([route], read, 25000).results[0].reasons, ["failure"]);
});

test("a complete window of published releases stays acknowledged", () => {
  const route = { item: "example/widget#4", claim: 3, session: "two", release: "example/lib" };
  const owner = { ...route, repo: "example/widget", number: 4, agent: "codex", type: "Issue" };
  const signals = { rings: Array.from({ length: 2000 }, (_, i) => ({
    repo: route.release, what: "release:" + i, rung_at: 3000 - i,
  })), runs: [] };
  const read = cmd => cmd === "list" ? [owner] : cmd === "signals" ? signals : owner;
  const first = collect([route], read, 20000).results[0];
  assert.equal(first.error, undefined);
  assert.deepEqual(new Set(first.previous.releases), new Set(signals.rings.map(e => e.what)));
  route.previous = first.previous;
  const refreshed = collect([route], read, 340000).results[0];
  assert.equal(refreshed.error, undefined);
  assert.equal(refreshed.previous.checked, 340000);
  assert.deepEqual(refreshed.reasons, []);
});
