import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { generateKeyPairSync } from "node:crypto";
import { once } from "node:events";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { App } from "./src/app.js";
import { handle } from "./src/merge.js";

const origin = "https://desk.example";
const user = "user@example.org";
const member = (number) => ({
  id: "PR_" + number, number, state: "OPEN", mergeable: "MERGEABLE", mergeStateStatus: "CLEAN", isDraft: false, isCrossRepository: false,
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
  const state = { repo, nodes, writes: [], logins: 0, writeTokens: 0, installation: 9, outcome: "merged", mergedCalls: [], polls: [], now: 0 };
  const cached = (number) => ({ number, head: "commit" + number, base: "commit" + (number - 1) });
  state.pulls = { ready: stacked ? [{ ...cached(3), name: "example/widget#3", stack: { number: 29 },
    below: [cached(2), cached(1)] }] : [], ci: [], rest: [], stuck: [], parked: [] };
  const call = async (token, path, method, body, timeout = 15_000) => {
    assert.ok(token === "write" || (token === "read" && body?.query?.startsWith("query")));
    if (state.expired === token) return new Response(null, { status: 401 });
    if (body?.query?.startsWith("query")) {
      if (state.readLatency) state.now += state.readLatency;
      const repository = token === "write" ? state.writerRepo ?? repo : repo;
      return Response.json({ data: { repository } });
    }
    state.writes.push(method === "GET" ? { path, method, body, timeout } : { path, method, body });
    if (method === "GET") {
      if (state.pollLatency) {
        if (state.pollLatency > timeout) {
          state.now += timeout;
          throw new DOMException("The operation was aborted due to timeout", "TimeoutError");
        }
        state.now += state.pollLatency;
      }
      return Response.json(state.polls.shift() ?? { status: state.outcome });
    }
    if (method === "PUT") {
      if (state.putLatency) state.now += state.putLatency;
      return Response.json(state.putResponse ?? { status: state.outcome });
    }
    assert.match(body.query, /^mutation Auto/);
    const pullRequest = { id: body.variables.input.pullRequestId, state: state.autoState ?? "OPEN", covered: { mergeMethod: "SQUASH" } };
    return Response.json({ data: { enablePullRequestAutoMerge: { pullRequest } } });
  };
  state.ask = async (action, extra, headers, email = user) => {
    const body = JSON.stringify({ pull: repo.nameWithOwner + "#1", id: "PR_1", head: "commit1", base: "commit0", ...extra });
    const request = new Request(origin + "/merge/" + action, { method: "POST", body, headers: {
      origin, "sec-fetch-site": "same-origin", "content-type": "application/json", "content-length": String(body.length), ...headers,
    } });
    const ctx = { access: { getIdentity: async () => ({ email }) } };
    return handle(request, ctx, {
      async token() { state.logins++; return "read"; },
      forget(token) { assert.equal(token, "read"); state.expired = null; },
      async mergeInstallation(name) {
        assert.equal(name, repo.nameWithOwner.toLowerCase());
        return state.installation;
      },
      async mergeToken(installation, id) {
        assert.equal(installation, state.installation);
        assert.equal(id, repo.databaseId);
        state.logins++;
        state.writeTokens++;
        return "write";
      },
    }, call, {
      readPulls: async () => state.pulls,
      onMerged: (name, numbers) => state.mergedCalls.push([name, numbers]),
      sleep: async (ms) => { state.now += ms; },
      now: () => state.now,
    });
  };
  state.plan = async () => (await state.ask("plan")).json();
  return state;
}

test("only a human dashboard login and same-origin JSON can ask", async () => {
  const world = desk();
  assert.equal((await world.ask("now", {}, {}, null)).status, 401);
  for (const result of [
    await world.ask("auto", {}, { "sec-fetch-site": "cross-site" }),
    await world.ask("auto", {}, { origin: "https://other.example" }),
    await world.ask("auto", {}, { "content-type": "text/plain" }),
  ]) assert.equal(result.status, 403);
  assert.equal(world.logins, 0);
});

test("Ship follows the App across installations without a repository list", async () => {
  const world = desk();
  world.repo.nameWithOwner = "Another/Project";
  world.repo.databaseId = 71;
  world.installation = 15;
  const plan = await world.plan();
  assert.equal(plan.blocked, undefined);
  const result = await world.ask("now", { ...plan, databaseId: 4, installation: 9 }, {}, "signed-in@example.org");
  assert.equal(result.status, 200);
  assert.equal(world.writes[0].path, "repos/another/project/pulls/1/merge-async");
});

test("a missing installation blocks actions without losing stack links", async () => {
  const world = desk(true);
  const plan = await world.plan();
  world.installation = null;
  const blocked = await world.plan();
  assert.deepEqual(blocked.members, plan.members);
  assert.match(blocked.blocked, /write access/);
  for (const action of ["now", "auto"]) assert.equal((await world.ask(action, plan)).status, 403);
  assert.equal(world.writeTokens, 0);
  assert.deepEqual(world.writes, []);
});

test("only GitHub can identify the public repository, even across a rename or replacement", async () => {
  for (const change of [{ isPrivate: true }, { databaseId: null }, { databaseId: 0 }, { databaseId: 22 }]) {
    const world = desk();
    const plan = await world.plan();
    Object.assign(world.repo, change);
    assert.equal((await world.ask("now", plan)).status, change.databaseId === 22 ? 409 : 403);
    assert.equal(world.writeTokens, 0);
  }
  const world = desk();
  assert.equal((await world.ask("plan", { pull: "example/other#1" })).status, 403);
  const plan = await world.plan();
  world.writerRepo = { ...world.repo, databaseId: 22 };
  assert.equal((await world.ask("auto", plan)).status, 409);
  assert.deepEqual(world.writes, []);
});

test("only metadata reads retry a rejected token", async () => {
  const world = desk();
  world.expired = "read";
  const plan = await world.plan();
  assert.equal(plan.members.length, 1);
  assert.equal(world.logins, 2);
  assert.equal(world.writeTokens, 0);
  world.expired = "write";
  await assert.rejects(world.ask("now", plan));
  assert.equal(world.logins, 4);
  assert.equal(world.writeTokens, 1);
  assert.deepEqual(world.writes, []);
});

for (const stacked of [false, true]) {
  const target = stacked ? 3 : 1;
  test("merge readiness is rechecked for " + target + " PRs", async () => {
    const world = desk(stacked);
    const first = stacked ? world.nodes[0].pullRequest : world.repo.pullRequest;
    const plan = await world.plan();
    assert.equal(plan.canMerge, true);
    assert.equal((await world.ask("auto", plan)).status, 409);
    first.mergeStateStatus = "BLOCKED";
    assert.equal((await world.plan()).canMerge, false);
    assert.equal((await world.ask("now", plan)).status, 409);
    for (const state of ["UNKNOWN", "DIRTY", "BEHIND", undefined]) {
      first.mergeStateStatus = state;
      assert.ok((await world.plan()).blocked);
      assert.equal((await world.ask("auto", plan)).status, 409);
    }
    assert.deepEqual(world.writes, []);
  });

  test("non-blocking checks and hooks allow direct merge for " + target + " PRs", async () => {
    for (const state of ["UNSTABLE", "HAS_HOOKS"]) {
      const world = desk(stacked);
      const first = stacked ? world.nodes[0].pullRequest : world.repo.pullRequest;
      first.mergeStateStatus = state;
      first.reviewDecision = "REVIEW_REQUIRED";
      assert.equal((await world.plan()).canMerge, false);
      first.reviewDecision = "APPROVED";
      const plan = await world.plan();
      assert.equal(plan.canMerge, true);
      assert.equal((await world.ask("now", plan)).status, 200);
      assert.equal(world.writes[0].body.bypass_rules, false);
    }
  });

  test("one atomic squash request for " + target + " PRs", async () => {
    const world = desk(stacked);
    const plan = await world.plan();
    assert.equal(plan.members.length, target);
    assert.equal(world.writeTokens, 0);
    assert.deepEqual(world.writes, []);
    const result = await world.ask("now", { revision: plan.revision, bypass_rules: true, number: 19 });
    assert.equal((await result.json()).message, "Merged.");
    assert.equal(world.writeTokens, 1);
    assert.deepEqual(world.writes, [{
      path: "repos/example/widget/pulls/" + target + "/merge-async", method: "PUT",
      body: { sha: "commit" + target, merge_method: "squash", merge_action: "direct_merge", bypass_rules: false },
    }]);
  });

  test("native auto-merge for " + target + " PRs", async () => {
    const world = desk(stacked);
    (stacked ? world.nodes[0].pullRequest : world.repo.pullRequest).mergeStateStatus = "BLOCKED";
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
  world.nodes[0].pullRequest.mergeStateStatus = "BLOCKED";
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
  top.mergeStateStatus = "BLOCKED";
  top.canStack = false;
  assert.equal((await world.plan()).canEnable, true, "the preview uses the read token");
  assert.equal((await world.ask("auto", plan)).status, 409);
  top.canStack = true;
  top.covered = { mergeMethod: "SQUASH" };
  assert.equal((await world.plan()).automatic, true);
  assert.equal((await world.ask("auto", plan)).status, 409);
  assert.deepEqual(world.writes, []);
});

test("an outstanding review or a changed member removes both stack actions", async () => {
  for (const change of [
    (pulls) => pulls.rest.push(pulls.ready.pop()),
    (pulls) => pulls.ready[0].below.pop(),
    (pulls) => { pulls.ready[0].below[0].head = "new"; },
  ]) {
    const world = desk(true);
    const plan = await world.plan();
    change(world.pulls);
    assert.match((await world.plan()).blocked, /whole stack/);
    for (const action of ["now", "auto"]) assert.equal((await world.ask(action, plan)).status, 409);
    assert.deepEqual(world.writes, []);
  }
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
    assert.deepEqual(world.mergedCalls, []);
  }
});

test("pending async merge polls until merged and notifies all merged stack members", async () => {
  const uuid = "12345678-1234-1234-1234-123456789abc";
  const world = desk(true);
  world.putResponse = { status: "pending", details: { uuid } };
  world.polls = [{ status: "pending" }, { status: "pending" }, { status: "merged" }];
  const result = await world.ask("now", await world.plan());
  assert.equal(result.status, 200);
  assert.deepEqual(await result.json(), { message: "Merged.", status: "merged" });
  assert.equal(world.writes.filter((w) => w.method === "GET").length, 3);
  assert.deepEqual(world.mergedCalls, [["example/widget", [1, 2, 3]]]);

  // Immediate merge via auto-merge also notifies onMerged.
  const immediate = desk(true);
  immediate.nodes.at(-1).pullRequest.mergeStateStatus = "BLOCKED";
  immediate.autoState = "MERGED";
  const auto = await immediate.ask("auto", await immediate.plan());
  assert.equal(auto.status, 200);
  assert.deepEqual(await auto.json(), { message: "Merged.", status: "merged" });
  assert.deepEqual(immediate.mergedCalls, [["example/widget", [1, 2, 3]]]);

  // Slow GitHub polls cap each GET to the remaining request-wide budget and return 202 pending on time.
  const slow = desk();
  slow.putResponse = { status: "pending", details: { uuid } };
  slow.outcome = "pending";
  slow.pollLatency = 12_000;
  const slowPlan = await slow.plan();
  const slowStart = slow.now;
  const timed = await slow.ask("now", slowPlan);
  assert.equal(timed.status, 202);
  assert.equal((await timed.json()).status, "pending");
  assert.ok(slow.now - slowStart <= 25_000, `expected elapsed <= 25000ms, got ${slow.now - slowStart}ms`);
  const slowGets = slow.writes.filter((w) => w.method === "GET");
  assert.equal(slowGets.length, 2);
  assert.equal(slowGets[1].timeout, 10_500);
  assert.deepEqual(slow.mergedCalls, []);

  // Slow upstream reads + PUT count against the same request-wide budget.
  const slowUpstream = desk();
  const upstreamPlan = await slowUpstream.plan();
  slowUpstream.putResponse = { status: "pending", details: { uuid } };
  slowUpstream.outcome = "pending";
  slowUpstream.readLatency = 6_000;
  slowUpstream.putLatency = 6_000;
  slowUpstream.pollLatency = 10_000;
  const upstreamStart = slowUpstream.now;
  const upstreamTimed = await slowUpstream.ask("now", upstreamPlan);
  assert.equal(upstreamTimed.status, 202);
  assert.equal((await upstreamTimed.json()).status, "pending");
  assert.ok(slowUpstream.now - upstreamStart <= 25_000, `expected elapsed <= 25000ms, got ${slowUpstream.now - upstreamStart}ms`);
  const upstreamGets = slowUpstream.writes.filter((w) => w.method === "GET");
  assert.equal(upstreamGets.length, 1);
  assert.equal(upstreamGets[0].timeout, 6_000);
  assert.deepEqual(slowUpstream.mergedCalls, []);

  // Planning an already-merged PR says so specifically.
  const done = desk();
  done.repo.pullRequest.state = "MERGED";
  const planned = await done.ask("plan");
  assert.equal(planned.status, 409);
  assert.match((await planned.json()).error, /already merged/);
});

test("the same app uses an uncached write token scoped to one repository", async (t) => {
  Uint8Array.fromBase64 ??= (s) => new Uint8Array(Buffer.from(s, "base64"));
  const key = generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey.export({ type: "pkcs8", format: "pem" });
  const app = new App("test", key, "https://api.example");
  const tokens = [];
  const installed = { id: 9, permissions: { contents: "write", pull_requests: "write" } };
  t.mock.method(globalThis, "fetch", async (url, { method, body }) => {
    const path = new URL(url).pathname;
    if (path === "/app/installations") return Response.json([{ id: 5 }]);
    if (path === "/repos/example/widget/installation") return Response.json(installed);
    if (path === "/repos/example/other/installation") return new Response(null, { status: 404 });
    assert.equal(method, "POST");
    tokens.push([path, JSON.parse(body)]);
    return Response.json({ token: "fake-" + tokens.length, expires_at: new Date(Date.now() + 3600000).toISOString() });
  });
  assert.equal(await app.token(), "fake-1");
  assert.equal(await app.mergeInstallation("example/other"), null);
  installed.suspended_at = "2026-01-01";
  assert.equal(await app.mergeInstallation("example/widget"), null);
  installed.suspended_at = null;
  for (const permission of ["contents", "pull_requests"]) {
    installed.permissions[permission] = "read";
    assert.equal(await app.mergeInstallation("example/widget"), null);
    installed.permissions[permission] = "write";
  }
  const installation = await app.mergeInstallation("example/widget");
  assert.equal(installation, 9);
  assert.equal(await app.mergeToken(installation, 4), "fake-2");
  assert.equal(await app.mergeToken(installation, 4), "fake-3");
  assert.equal(await app.token(), "fake-1");
  const write = ["/app/installations/9/access_tokens", { repository_ids: [4], permissions: { contents: "write", pull_requests: "write" } }];
  assert.deepEqual(tokens, [["/app/installations/5/access_tokens", { permissions: { metadata: "read" } }], write, write]);
});

test("the default GitHub caller uses manual redirects and rejects 3xx responses", async (t) => {
  const seen = [];
  let redirect = null;
  const repo = {
    databaseId: 4, nameWithOwner: "example/widget", isPrivate: false, defaultBranchRef: { name: "main" },
    squashMergeAllowed: true, autoMergeAllowed: true, pullRequest: member(1),
  };
  t.mock.method(globalThis, "fetch", async (url, init) => {
    seen.push({ url, method: init.method, redirect: init.redirect, cache: init.cache, headers: init.headers });
    if (redirect && (!redirect.method || redirect.method === init.method)) {
      return new Response(null, { status: redirect.status, headers: { location: "https://other.example" } });
    }
    if (url.endsWith("/graphql")) return Response.json({ data: { repository: repo } });
    return Response.json({ status: "merged" });
  });
  const app = {
    async token() { return "read"; },
    forget() {},
    async mergeInstallation() { return 9; },
    async mergeToken() { return "write"; },
  };
  const ask = (action, extra) => {
    const body = JSON.stringify({ pull: "example/widget#1", id: "PR_1", head: "commit1", base: "commit0", ...extra });
    const request = new Request(origin + "/merge/" + action, {
      method: "POST", body, headers: {
        origin, "sec-fetch-site": "same-origin", "content-type": "application/json", "content-length": String(body.length),
      },
    });
    return handle(request, { access: { getIdentity: async () => ({ email: user }) } }, app, undefined, { readPulls: async () => ({ ready: [], ci: [], rest: [], stuck: [], parked: [] }) });
  };

  const plan = await (await ask("plan")).json();
  assert.equal(plan.members.length, 1);
  assert.equal(seen.length, 1);
  assert.equal(seen[0].url, "https://api.github.com/graphql");
  assert.equal(seen[0].redirect, "manual");
  assert.equal(seen[0].cache, "no-store");

  redirect = { status: 301 };
  await assert.rejects(ask("plan"));
  redirect = { status: 307, method: "PUT" };
  assert.equal((await ask("now", { revision: plan.revision })).status, 409);
  assert.equal(seen.at(-1).redirect, "manual");

  redirect = null;
  const merged = await ask("now", { revision: plan.revision });
  assert.equal(merged.status, 200);
  assert.equal(seen.at(-1).url, "https://api.github.com/repos/example/widget/pulls/1/merge-async");
  assert.equal(seen.at(-1).redirect, "manual");
});

test("the default GitHub caller runs under the Worker's Wrangler runtime", { timeout: 30000 }, async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "guichet-merge-"));
  let child;
  let stopped;
  t.after(async () => {
    try {
      if (child && child.exitCode === null && child.signalCode === null) {
        child.kill();
        await stopped;
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
  const configText = readFileSync(resolve(import.meta.dirname, "wrangler.jsonc"), "utf8");
  const date = /"compatibility_date"\s*:\s*"([^"]+)"/.exec(configText)?.[1];
  assert.ok(date, "worker/wrangler.jsonc must declare compatibility_date");
  const flags = /"compatibility_flags"\s*:\s*(\[[^\]]*\])/.exec(configText)?.[1];
  const config = { name: "guichet-merge-test", main: "entry.js", compatibility_date: date };
  if (flags) config.compatibility_flags = JSON.parse(flags);
  writeFileSync(join(dir, "wrangler.jsonc"), JSON.stringify(config));
  const mergeModule = JSON.stringify(resolve(import.meta.dirname, "src/merge.js"));
  writeFileSync(join(dir, "entry.js"), `
    import { handle } from ${mergeModule};
    const repo = {
      databaseId: 4, nameWithOwner: "example/widget", isPrivate: false, defaultBranchRef: { name: "main" },
      squashMergeAllowed: true, autoMergeAllowed: true,
      pullRequest: {
        id: "PR_1", number: 1, state: "OPEN", mergeable: "MERGEABLE", mergeStateStatus: "CLEAN", isDraft: false, isCrossRepository: false,
        headRefOid: "commit1", headRefName: "topic1", baseRefOid: "commit0", baseRefName: "main",
        labels: { pageInfo: { hasNextPage: false }, nodes: [] }, canEnable: true, canStack: true,
      },
    };
    const app = {
      async token() { return "read"; },
      forget() {},
      async mergeInstallation() { return 9; },
      async mergeToken() { return "write"; },
    };
    export default {
      async fetch(request) {
        const seen = [];
        const previous = globalThis.fetch;
        globalThis.fetch = async (input, init) => {
          // Validate RequestInit with workerd's native Request constructor.
          const built = new Request(input, init);
          seen.push({ url: built.url, method: built.method, redirect: built.redirect });
          if (built.url.endsWith("/graphql")) return Response.json({ data: { repository: repo } });
          return Response.json({ status: "merged" });
        };
        try {
          const url = new URL(request.url);
          const body = await request.text();
          const forwarded = new Request("https://desk.example" + url.pathname, {
            method: "POST", body, headers: {
              origin: "https://desk.example", "sec-fetch-site": "same-origin",
              "content-type": "application/json", "content-length": String(body.length),
            },
          });
          const result = await handle(forwarded, { access: { getIdentity: async () => ({ email: "user@example.org" }) } }, app, undefined, { readPulls: async () => ({ ready: [], ci: [], rest: [], stuck: [], parked: [] }) });
          return Response.json({ status: result.status, body: await result.json(), seen });
        } catch (error) {
          return Response.json({ error: String(error) }, { status: 500 });
        } finally {
          globalThis.fetch = previous;
        }
      },
    };
  `);
  child = spawn("wrangler", [
    "dev", join(dir, "entry.js"), "--config", join(dir, "wrangler.jsonc"),
    "--ip", "127.0.0.1", "--port", "0", "--inspector-port", "0",
  ], {
    env: { ...process.env, WRANGLER_REGISTRY_PATH: join(dir, "registry") },
    stdio: ["ignore", "pipe", "pipe"],
  });
  stopped = once(child, "exit");
  let log = "";
  for (const stream of [child.stdout, child.stderr]) stream.on("data", (chunk) => { log += chunk; });
  let base;
  for (let i = 0; i < 60; i++) {
    base = /Ready on (http:\/\/127\.0\.0\.1:\d+)/.exec(log)?.[1];
    if (base) break;
    if (child.exitCode !== null) break;
    await delay(250);
  }
  t.after(() => { if (!t.passed) console.log(log.slice(-1800)); });
  assert.ok(base, "wrangler dev failed to start:\n" + log);

  const post = async (path, payload) => (await fetch(base + path, { method: "POST", body: JSON.stringify(payload) })).json();
  const baseBody = { pull: "example/widget#1", id: "PR_1", head: "commit1", base: "commit0" };
  const planned = await post("/merge/plan", baseBody);
  assert.equal(planned.status, 200, planned.error);
  assert.equal(planned.body.members.length, 1);
  assert.equal(planned.seen[0].redirect, "manual");

  const merged = await post("/merge/now", { ...baseBody, revision: planned.body.revision });
  assert.equal(merged.status, 200, merged.error);
  assert.equal(merged.body.message, "Merged.");
  assert.equal(merged.seen.at(-1).redirect, "manual");
});
