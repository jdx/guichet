import assert from "node:assert/strict";
import { test } from "node:test";
import { handle } from "./index.js";

const origin = "https://desk.example";
const owner = "owner@example.org";
const member = (number) => ({
  id: "PR_" + number, number, state: "OPEN", isDraft: false, isCrossRepository: false,
  headRefOid: "commit" + number, headRefName: "topic" + number,
  baseRefOid: "commit" + (number - 1), baseRefName: number === 1 ? "main" : "topic" + (number - 1),
  labels: { pageInfo: { hasNextPage: false }, nodes: [] }, canEnable: true, canStack: true,
});

function desk(stacked = false) {
  const selected = member(1);
  const repo = {
    databaseId: 4, nameWithOwner: "example/widget", isPrivate: false, defaultBranchRef: { name: "main" },
    squashMergeAllowed: true, autoMergeAllowed: true, pullRequest: selected,
  };
  const nodes = [1, 2, 3].map((position) => ({ position, pullRequest: member(position) }));
  if (stacked) selected.stack = { number: 29, size: 3, baseRefName: "main", entries: { totalCount: 3, nodes } };
  const state = { repo, nodes, writes: [], logins: 0, outcome: "merged" };
  const call = async (token, path, method, body) => {
    assert.equal(token, "fake");
    if (body.query?.startsWith("query")) return Response.json({ data: { repository: repo } });
    state.writes.push({ path, method, body });
    if (method === "PUT") return Response.json({ status: state.outcome });
    assert.match(body.query, /^mutation Auto/);
    const pullRequest = { id: body.variables.input.pullRequestId, covered: { mergeMethod: "SQUASH" } };
    return Response.json({ data: { enablePullRequestAutoMerge: { pullRequest } } });
  };
  state.ask = async (action, extra, headers, email = owner) => {
    const body = JSON.stringify({ pull: "example/widget#1", id: "PR_1", head: "commit1", base: "commit0", ...extra });
    const request = new Request(origin + "/merge/" + action, { method: "POST", body, headers: {
      origin, "sec-fetch-site": "same-origin", "content-type": "application/json", "content-length": String(body.length), ...headers,
    } });
    const env = { ORIGIN: origin, OWNER: owner, REPOSITORIES: '{"example/widget":4}' };
    const ctx = { access: { getIdentity: async () => ({ email }) } };
    return handle(request, env, ctx, async (_, id) => {
      assert.equal(id, 4);
      state.logins++;
      return "fake";
    }, call);
  };
  state.plan = async () => (await state.ask("plan")).json();
  return state;
}

test("only the signed-in owner on this origin and a configured repo can ask", async () => {
  const world = desk();
  for (const result of [
    await world.ask("now", {}, {}, "other@example.org"),
    await world.ask("auto", {}, { "sec-fetch-site": "cross-site" }),
    await world.ask("auto", {}, { origin: "https://other.example" }),
    await world.ask("auto", {}, { "content-type": "text/plain" }),
    await world.ask("auto", { pull: "example/other#1" }),
  ]) assert.equal(result.status, 403);
  assert.equal(world.logins, 0);
  world.repo.databaseId++;
  assert.equal((await world.ask("plan")).status, 403);
  assert.deepEqual(world.writes, []);
});

for (const stacked of [false, true]) {
  const target = stacked ? 3 : 1;
  test("one atomic squash request for " + target + " PRs", async () => {
    const world = desk(stacked);
    const plan = await world.plan();
    assert.equal(plan.members.length, target);
    assert.deepEqual(world.writes, []);
    const result = await world.ask("now", { revision: plan.revision, bypass_rules: true, number: 19 });
    assert.equal((await result.json()).message, "Merged.");
    assert.deepEqual(world.writes, [{
      path: "repos/example/widget/pulls/" + target + "/merge-async", method: "PUT",
      body: { sha: "commit" + target, merge_method: "squash", merge_action: "direct_merge", bypass_rules: false },
    }]);
  });

  test("native auto-merge for " + target + " PRs", async () => {
    const world = desk(stacked);
    const result = await world.ask("auto", await world.plan());
    assert.equal((await result.json()).message, "Auto-merge enabled.");
    assert.equal(world.writes.length, 1);
    assert.deepEqual(world.writes[0].body.variables.input, {
      pullRequestId: "PR_" + target, expectedHeadOid: "commit" + target, includeStack: stacked, mergeMethod: "SQUASH",
    });
  });
}

test("the open part of a stack can merge after a lower PR landed", async () => {
  const world = desk(true);
  const stack = world.repo.pullRequest.stack;
  stack.entries.totalCount = stack.size = 4;
  world.nodes.unshift({ position: 0, pullRequest: { ...member(4), state: "MERGED" } });
  const plan = await world.plan();
  assert.deepEqual(plan.members.map((p) => p.number), [1, 2, 3]);
  assert.equal((await world.ask("auto", plan)).status, 200);
  assert.equal(world.writes[0].body.variables.input.pullRequestId, "PR_3");
});

test("the top PR's permission and existing auto-merge request are checked again", async () => {
  const world = desk(true);
  const plan = await world.plan();
  const top = world.nodes.at(-1).pullRequest;
  top.canStack = false;
  assert.equal((await world.plan()).canEnable, false);
  assert.equal((await world.ask("auto", plan)).status, 409);
  top.canStack = true;
  top.covered = { mergeMethod: "SQUASH" };
  assert.equal((await world.plan()).automatic, true);
  assert.equal((await world.ask("auto", plan)).status, 409);
  assert.deepEqual(world.writes, []);
});

test("stale confirmations, partial stacks and blocked members cannot merge", async () => {
  for (const change of [
    ({ nodes }) => { nodes[1].pullRequest.headRefOid = "different"; nodes[2].pullRequest.baseRefOid = "different"; },
    ({ nodes }) => nodes.pop(),
    ({ repo }) => { repo.pullRequest.stack.size++; },
    ({ nodes }) => { nodes[0].pullRequest.isDraft = true; },
    ({ nodes }) => { nodes[1].pullRequest.baseRefName = "elsewhere"; },
    ({ nodes }) => { nodes[2].pullRequest.labels.nodes.push({ name: "release" }); },
    ({ repo }) => { repo.pullRequest.headRefOid = "new"; },
    ({ repo }) => { repo.pullRequest.stack = null; },
    ({ repo }) => { repo.pullRequest.stack.number++; },
    ({ repo }) => { repo.squashMergeAllowed = false; },
  ]) {
    const world = desk(true);
    const plan = await world.plan();
    change(world);
    for (const action of ["now", "auto"]) assert.equal((await world.ask(action, plan)).status, 409);
    assert.deepEqual(world.writes, []);
  }
});

test("pending, queued and failed requests never report a merge", async () => {
  for (const outcome of ["pending", "enqueued", "failed"]) {
    const world = desk();
    world.outcome = outcome;
    const result = await world.ask("now", await world.plan());
    assert.equal(result.status, { pending: 202, enqueued: 200, failed: 409 }[outcome]);
    assert.notEqual((await result.json()).message, "Merged.");
  }
});
