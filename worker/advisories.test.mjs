// Which security advisories guichet lists, and what it says about those that it can't read.

import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { createServer } from "node:http";
import { test } from "node:test";
import { advisories, openReports, owners } from "./src/advisories.js";

// Cloudflare has it, but not every version of Node.js.
Uint8Array.fromBase64 ??= (text) => new Uint8Array(Buffer.from(text, "base64"));
const GITHUB_APP_KEY = generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey.export({ type: "pkcs8", format: "pem" });

const repository = (full_name, change) => ({ full_name, private: false, archived: false, fork: false, ...change });
const advisory = (n, state, change) => ({
  ghsa_id: `GHSA-0000-0000-000${n}`,
  html_url: `https://github.com/example/widget/security/advisories/GHSA-0000-0000-000${n}`,
  state,
  summary: `Made-up report ${n}`,
  created_at: `2026-01-0${n}T00:00:00Z`,
  ...change,
});

/** A GitHub with these answers, by path: a body, or `[status, body]`, or a function of the request. */
async function github(t, answers) {
  const requests = [];
  const server = createServer(async (request, response) => {
    const url = new URL(request.url, `http://${request.headers.host}`);
    let body = "";
    for await (const part of request) body += part;
    requests.push({ method: request.method, path: url.pathname, body, authorization: request.headers.authorization });
    let found = answers[url.pathname];
    if (typeof found === "function") found = found(url);
    const [status, sent, headers] = Number.isInteger(found?.[0]) ? found : [found ? 200 : 404, found ?? {}];
    response.writeHead(status, headers).end(JSON.stringify(sent));
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());
  const env = { GITHUB_APP_ID: "made-up-app", GITHUB_APP_KEY, GITHUB_API: `http://127.0.0.1:${server.address().port}` };
  return { env, requests };
}

const granted = (token, permission = "read") => [201, { token, permissions: { metadata: "read", repository_advisories: permission } }];

test("it lists what isn't published, of every account", async (t) => {
  const { env, requests } = await github(t, {
    "/users/example/installation": { id: 5, repository_selection: "all" },
    "/orgs/example-org/installation": { id: 6, repository_selection: "selected" },
    "/app/installations/5/access_tokens": granted("five"),
    "/app/installations/6/access_tokens": granted("six"),
    "/installation/repositories": { repositories: [repository("example/widget"), repository("example/secret", { private: true })] },
    "/users/example-org/repos": [repository("example/widget"), repository("example-org/new"), repository("example-org/old", { archived: true }), repository("example-org/copy", { fork: true })],
    "/repos/example/widget/security-advisories": (url) => {
      if (url.searchParams.get("after")) return [advisory(1, "triage"), advisory(4, "someday")];
      const link = `<${url.origin}${url.pathname}?per_page=100&after=x>; rel="next"`;
      const reported = { description: "Made up", credits: [{ login: "reporter" }], vulnerabilities: [{ package: { name: "widget" }, patched_versions: "2", vulnerable_functions: [] }] };
      return [200, [advisory(2, "draft", reported), advisory(3, "published"), advisory(5, "closed"), advisory(6, "withdrawn")], { link }];
    },
  });
  const one = await advisories(env, ["example"]);
  assert.deepEqual([one.complete, one.repositories_read, one.skipped, one.missing], [true, 1, 0, []]);
  assert.deepEqual(one.advisories.map(({ summary, state }) => [summary, state]), [["Made-up report 1", "triage"], ["Made-up report 2", "draft"], ["Made-up report 4", "someday"]]);
  assert.deepEqual(one.advisories[1].vulnerabilities, [{ package: { name: "widget" }, vulnerable_version_range: undefined, patched_versions: "2" }]);
  assert.doesNotMatch(JSON.stringify(one), /reporter/);
  // Its token can only do this, and nothing but the request for it is a POST.
  const posts = requests.filter(({ method }) => method !== "GET");
  assert.deepEqual(posts.map(({ path, body }) => [path, JSON.parse(body)]), [["/app/installations/5/access_tokens", { permissions: { metadata: "read", repository_advisories: "read" } }]]);

  const org = await advisories(env, ["example-org"]);
  assert.deepEqual([org.complete, org.skipped, org.missing], [false, 2, [{ name: "example-org/new", reason: "the app isn't installed on this repository" }]]);
  assert.equal(requests.at(-1).authorization, "Bearer six");
});

test("it never looks like nothing if something couldn't be read", async (t) => {
  const answers = {
    "/users/example/installation": { id: 5, repository_selection: "all" },
    "/app/installations/5/access_tokens": granted("five"),
    "/installation/repositories": { repositories: [repository("example/broken"), repository("example/widget")] },
    "/repos/example/broken/security-advisories": [403, {}],
    "/repos/example/widget/security-advisories": [advisory(1, "triage")],
  };
  const { env } = await github(t, answers);
  const ask = () => advisories(env, ["example", "nobody"]);
  const found = await ask();
  assert.equal(found.complete, false);
  assert.equal(found.advisories.length, 1);
  assert.deepEqual(found.missing, [
    { name: "example/broken", reason: "GitHub answered 403" },
    { name: "nobody", reason: "the app isn't installed on this account" },
  ]);

  const reason = async () => (await ask()).missing.find(({ name }) => name === "example").reason;
  // The account hasn't accepted the permission, or GitHub gives a token without it.
  for (const answer of [[422, {}], [201, { token: "five", permissions: { metadata: "read" } }]]) {
    answers["/app/installations/5/access_tokens"] = answer;
    assert.match(await reason(), /can't read security advisories here/);
  }
  answers["/app/installations/5/access_tokens"] = granted("five");
  answers["/installation/repositories"] = [200, { repositories: [] }, { link: '<https://elsewhere.example/>; rel="next"' }];
  assert.match(await reason(), /unexpected form/);
  answers["/users/example/installation"] = { id: 5, suspended_at: "2026-01-01T00:00:00Z" };
  assert.match(await reason(), /is suspended/);
  await assert.rejects(advisories({}, ["example"]), /needs guichet's GitHub App/);
});

const asked = (repo, repo_id, count = 1) => ({ repo, repo_id, count, url: `https://github.com/${repo}/security/advisories`, newest: "2026-01-09T00:00:00Z" });
const ghsa = (n) => `GHSA-aaaa-bbbb-000${n}`;

test("archived installations contribute no reports, read counts or warnings", async (t) => {
  const { env, requests } = await github(t, {
    "/users/example/installation": { id: 5, repository_selection: "all" },
    "/app/installations/5/access_tokens": granted("five"),
    "/installation/repositories": { repositories: [repository("example/old", { id: 1, archived: true })] },
  });
  const { open, unread, read } = await openReports(env, [asked("example/old", 1)]);
  assert.deepEqual({ open, unread, read }, { open: [], unread: [], read: 0 });
  assert.deepEqual(await advisories(env, ["example"]), {
    complete: true, repositories_read: 0, skipped: 1, missing: [], advisories: [],
  });
  assert.ok(!requests.some(({ path }) => path.includes("security-advisories")));
});

test("the page only learns which reports are open", async (t) => {
  const { env, requests } = await github(t, {
    "/users/example/installation": { id: 5, repository_selection: "selected" },
    "/orgs/example-org/installation": [404, {}],
    "/app/installations/5/access_tokens": granted("five"),
    "/installation/repositories": { repositories: [repository("example/renamed", { id: 1 }), repository("example/secret", { id: 3, private: true }), repository("example/broken", { id: 4 })] },
    "/repos/example/renamed/security-advisories": [
      advisory(1, "triage", { ghsa_id: ghsa(1), severity: null, credits: [{ login: "reporter" }] }),
      advisory(2, "draft", { ghsa_id: ghsa(2), severity: "high", description: "How to break it" }),
      advisory(3, "published"), advisory(4, "closed"), advisory(6, "withdrawn"),
      advisory(5, "someday", { ghsa_id: ghsa(5), severity: "low" }),
    ],
    "/repos/example/broken/security-advisories": [403, {}],
  });
  const repos = [asked("example/widget", 1, 9), asked("example/new", 2), asked("example/secret", 3), asked("example/broken", 4), asked("example-org/lathe", 6)];
  const { open, unread, read } = await openReports(env, repos);
  const link = (n) => `https://github.com/example/renamed/security/advisories/${ghsa(n)}`;
  assert.deepEqual(open, [
    { repo: "example/renamed", state: "triage", severity: null, since: "2026-01-01T00:00:00Z", url: link(1) },
    { repo: "example/renamed", state: "draft", severity: "high", since: "2026-01-02T00:00:00Z", url: link(2) },
    { repo: "example/renamed", state: "someday", severity: "low", since: "2026-01-05T00:00:00Z", url: link(5) },
  ]);
  assert.equal(read, 1);
  assert.deepEqual(Object.fromEntries(unread.map(({ repo, why }) => [repo, why])), {
    "example/new": "the app isn't installed on this repository",
    "example/secret": "GitHub only shows advisories of public repositories, and this one is private",
    "example/broken": "GitHub answered 403",
    "example-org/lathe": "the app isn't installed on this account",
  });
  assert.equal(unread.find(({ repo }) => repo === "example/new").count, 1);
  // Nothing is asked about a repository where GitHub would hide what isn't published.
  assert.ok(!requests.some(({ path }) => /new|secret/.test(path)));

  // The page asks every minute, and gets the same answer.
  const before = requests.length;
  await openReports(env, repos);
  assert.equal(requests.length, before);
  await openReports(env, repos.slice(0, 1));
  assert.ok(requests.length > before);
});

test("no open report is never the same as one that couldn't be read", async (t) => {
  const answers = {
    "/users/example/installation": { id: 5, repository_selection: "all" },
    "/app/installations/5/access_tokens": granted("five"),
    "/installation/repositories": { repositories: [repository("example/widget", { id: 1 })] },
    "/repos/example/widget/security-advisories": [advisory(1, "published")],
  };
  const ask = async (change, longest) => {
    const { env } = await github(t, { ...answers, ...change });
    const { open, unread } = await openReports(env, [asked("example/widget", 1)], longest);
    assert.deepEqual(open, []);
    return unread.map(({ why }) => why).join();
  };
  assert.equal(await ask({}), "");
  for (const [change, why] of [
    [{ "/app/installations/5/access_tokens": [422, {}] }, /permission "Repository security advisories" to read-only/],
    [{ "/app/installations/5/access_tokens": [201, { token: "five", permissions: { metadata: "read" } }] }, /permission "Repository security advisories"/],
    [{ "/users/example/installation": { id: 5, suspended_at: "2026-01-01T00:00:00Z" } }, /is suspended/],
    [{ "/repos/example/widget/security-advisories": [429, {}] }, /answered 429/],
    [{ "/repos/example/widget/security-advisories": [advisory(1, "triage", { ghsa_id: "../../x" })] }, /unexpected form/],
  ]) assert.match(await ask(change), why);
  assert.match(await ask({}, 0), /too slow/);
  const [{ why }] = (await openReports({}, [asked("example/widget", 1)])).unread;
  assert.match(why, /needs guichet's GitHub App/);
});

test("one slow repository doesn't hide the reports of the others", async (t) => {
  const { env } = await github(t, {
    "/users/example/installation": { id: 5, repository_selection: "all" },
    "/app/installations/5/access_tokens": granted("five"),
    "/installation/repositories": { repositories: [repository("example/slow", { id: 1 }), repository("example/widget", { id: 2 })] },
    "/repos/example/widget/security-advisories": [advisory(1, "triage", { ghsa_id: ghsa(1) })],
  });
  const send = globalThis.fetch;
  t.mock.method(globalThis, "fetch", (url, options) =>
    String(url).includes("/repos/example/slow/") ? new Promise(() => {}) : send(url, options));
  const { read, open, unread } = await openReports(env, [asked("example/slow", 1), asked("example/widget", 2)], 1000);
  assert.deepEqual([read, open.map(({ repo }) => repo)], [1, ["example/widget"]]);
  assert.deepEqual(unread.map(({ repo, why }) => [repo, why]), [["example/slow", "GitHub is too slow"]]);
});

test("one slow account doesn't hide the reports of another", async (t) => {
  const { env } = await github(t, {
    "/users/example/installation": { id: 5, repository_selection: "all" },
    "/app/installations/5/access_tokens": granted("five"),
    "/installation/repositories": { repositories: [repository("example/widget", { id: 2 })] },
    "/repos/example/widget/security-advisories": [advisory(1, "triage", { ghsa_id: ghsa(1) })],
  });
  const send = globalThis.fetch;
  t.mock.method(globalThis, "fetch", (url, options) =>
    String(url).includes("/users/slow-org/") ? new Promise(() => {}) : send(url, options));
  for (const order of [[0, 1], [1, 0]]) {
    const repos = [asked("slow-org/gadget", 1), asked("example/widget", 2)];
    const { open, unread } = await openReports(env, order.map((at) => repos[at]), 1000);
    assert.deepEqual([open.map(({ repo }) => repo), unread.map(({ repo }) => repo)], [["example/widget"], ["slow-org/gadget"]]);
  }
});

test("what two requests have read at the same time is put together", async (t) => {
  const lists = ["example/gadget", "example/widget"].map((name) => `/repos/${name}/security-advisories`);
  const { env } = await github(t, {
    "/users/example/installation": { id: 5, repository_selection: "all" },
    "/app/installations/5/access_tokens": granted("five"),
    "/installation/repositories": { repositories: [repository("example/gadget", { id: 1 }), repository("example/widget", { id: 2 })] },
    [lists[0]]: [advisory(1, "triage", { ghsa_id: ghsa(1) })],
    [lists[1]]: [advisory(2, "triage", { ghsa_id: ghsa(2) })],
  });
  const send = globalThis.fetch;
  const seen = [0, 0];
  // The first time, one of them never answers. The second time, it is the other one.
  t.mock.method(globalThis, "fetch", (url, options) => {
    const at = lists.findIndex((list) => String(url).includes(list));
    return at >= 0 && seen[at]++ === at ? new Promise(() => {}) : send(url, options);
  });
  const repos = [asked("example/gadget", 1), asked("example/widget", 2)];
  const first = openReports(env, repos, 800);
  while (!seen[0] || !seen[1]) await new Promise((done) => setTimeout(done, 5));
  const second = openReports(env, repos, 1000);
  assert.deepEqual((await first).unread.map(({ repo }) => repo), ["example/gadget"]);
  const { open, unread } = await second;
  assert.deepEqual([open.map(({ repo }) => repo), unread], [["example/gadget", "example/widget"], []]);
  assert.deepEqual((await openReports(env, repos)).unread, []);
});

test("a late advisory response cannot restore an archive", async (t) => {
  const repo = repository("example/widget", { id: 1 });
  const { env } = await github(t, {
    "/users/example/installation": { id: 5, repository_selection: "all" },
    "/app/installations/5/access_tokens": granted("five"),
    "/installation/repositories": { repositories: [repo] },
  });
  const send = globalThis.fetch;
  const pending = Promise.withResolvers();
  const started = Promise.withResolvers();
  t.mock.method(globalThis, "fetch", (url, options) => {
    if (!String(url).includes("/security-advisories")) return send(url, options);
    started.resolve();
    return pending.promise;
  });
  const repos = [asked("example/widget", 1)];
  const slow = openReports(env, repos);
  await started.promise;
  repo.archived = true;
  const archived = await openReports(env, [asked("example/widget", 1, 2)]);
  pending.resolve(Response.json([advisory(1, "triage")]));
  for (const result of [archived, await slow, await openReports(env, repos)]) {
    assert.deepEqual([result.read, result.open, result.unread], [0, [], []]);
  }
});

test("a newer listing can restore reports after unarchiving", async (t) => {
  const { env } = await github(t, {
    "/users/example/installation": { id: 5, repository_selection: "all" },
    "/app/installations/5/access_tokens": granted("five"),
    "/installation/repositories": { repositories: [repository("example/widget", { id: 1 })] },
    "/repos/example/widget/security-advisories": [advisory(1, "triage")],
  });
  const send = globalThis.fetch;
  const started = Promise.withResolvers();
  const pending = Promise.withResolvers();
  let first = true;
  t.mock.method(globalThis, "fetch", (url, options) => {
    if (!first || !String(url).includes("/installation/repositories")) return send(url, options);
    first = false;
    started.resolve();
    return pending.promise;
  });
  const repos = [asked("example/widget", 1)];
  const slow = openReports(env, repos);
  await started.promise;
  assert.equal((await openReports(env, repos)).open.length, 1);
  pending.resolve(Response.json({ repositories: [repository("example/widget", { id: 1, archived: true })] }));
  assert.equal((await slow).open.length, 1);
  assert.equal((await openReports(env, repos)).open.length, 1);
});

test("a slow failure doesn't replace what another request has read", async (t) => {
  const list = "/repos/example/widget/security-advisories";
  const { env, requests } = await github(t, {
    "/users/example/installation": { id: 5, repository_selection: "all" },
    "/app/installations/5/access_tokens": granted("five"),
    "/installation/repositories": { repositories: [repository("example/widget", { id: 1 })] },
    [list]: [advisory(1, "triage", { ghsa_id: ghsa(1) })],
  });
  const send = globalThis.fetch;
  let lists = 0;
  let fail;
  t.mock.method(globalThis, "fetch", (url, options) => {
    if (!String(url).includes(list) || lists++) return send(url, options);
    return new Promise((_, no) => (fail = no));
  });
  const repos = [asked("example/widget", 1)];
  const slow = openReports(env, repos);
  while (!fail) await new Promise((done) => setTimeout(done, 5));
  const good = await openReports(env, repos);
  assert.equal(good.open.length, 1);
  fail(new Error("reset"));
  const { open, unread } = await slow;
  assert.deepEqual([open, unread], [good.open, []]);
  const before = requests.length;
  assert.deepEqual((await openReports(env, repos)).open, good.open);
  assert.equal(requests.length, before);
});

test("accounts are names, separated by commas", () => {
  assert.deepEqual(owners("Example, example-org,example"), ["example", "example-org"]);
  for (const text of [null, "", "example,", "example/widget", "../user", "a?b", "-a", Array.from({ length: 11 }, (_, n) => `a${n}`).join()]) {
    assert.equal(owners(text), undefined, text);
  }
});
