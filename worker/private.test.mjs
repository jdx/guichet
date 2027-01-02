// What guichet can read in private repositories, and what it says if it can't.

import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { createServer } from "node:http";
import { test } from "node:test";
import { Host } from "./src/host.js";

// Cloudflare has it, but not every version of Node.js.
Uint8Array.fromBase64 ??= (text) => new Uint8Array(Buffer.from(text, "base64"));
const GITHUB_APP_KEY = generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey.export({ type: "pkcs8", format: "pem" });

const INSTALLATION = "/repositories/7/installation";
const TOKENS = "/app/installations/5/access_tokens";
const ISSUE = "/repos/example/secret/issues/1";
const ALL = { metadata: "read", issues: "write", pull_requests: "write", discussions: "read", contents: "write" };
const in_ = (minutes) => new Date(Date.now() + minutes * 60_000).toISOString();

/** A GitHub with these answers by path: `[status, body]`, or a function of the request that returns it. */
async function github(t, answers) {
  const requests = [];
  const server = createServer(async (request, response) => {
    let body = "";
    for await (const part of request) body += part;
    const { method, url: path, headers } = request;
    const asked = { method, path, body: body && JSON.parse(body), authorization: headers.authorization };
    requests.push(asked);
    const found = answers[path] ?? [404, {}];
    const [status, sent] = typeof found === "function" ? found(asked) : found;
    response.writeHead(status).end(JSON.stringify(sent));
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());
  // Each test is another app, because the tokens stay in memory.
  const env = { GITHUB_APP_ID: `app ${t.name}`, GITHUB_APP_KEY, GITHUB_API: `http://127.0.0.1:${server.address().port}` };
  // Each run has a new one.
  return { host: new Host(env), next: () => new Host(env), requests };
}

const granted = (change) => ({ body }) => [201, { token: "private", expires_at: in_(60), permissions: body.permissions, ...change }];

test("it reads one private repository with a token for nothing else", async (t) => {
  const { host, requests } = await github(t, {
    [INSTALLATION]: [200, { id: 5, permissions: ALL }],
    [TOKENS]: granted(),
    [ISSUE]: [200, { state: "open" }],
  });
  for (const kind of ["Issue", "PullRequest", "Discussion"]) assert.equal(await host.noAccess(7, kind), undefined);
  const { status, body } = JSON.parse(await host.getPrivate(7, ISSUE.slice(1), undefined));
  assert.deepEqual([status, body], [200, '{"state":"open"}']);
  assert.deepEqual(requests.map(({ method, path }) => `${method} ${path}`), [`GET ${INSTALLATION}`, `POST ${TOKENS}`, `GET ${ISSUE}`]);
  // It can only read, although the app may write.
  assert.deepEqual(requests[1].body, { repository_ids: [7], permissions: { metadata: "read", issues: "read", pull_requests: "read", discussions: "read" } });
  assert.equal(requests[2].authorization, "Bearer private");
});

test("it reads nothing but who wrote last", async (t) => {
  const { host, requests } = await github(t, { [INSTALLATION]: [200, { id: 5, permissions: ALL }], [TOKENS]: granted() });
  const page = "?per_page=100&page=1";
  for (const path of [`issues/1/comments${page}`, `pulls/1/reviews${page}`, "discussions/1", `discussions/1/comments${page}`]) {
    await host.getPrivate(7, `repos/example/secret/${path}`);
    await host.getPrivate(7, `repositories/7/${path}`);
  }
  const before = requests.length;
  for (const path of ["repos/example/secret", "repos/example/secret/contents/key", "repos/example/secret/pulls/1", "repos/example/secret/issues", "repos/example/secret/issues/1/../../contents/key", "user", "notifications", `repos/example/secret/issues/1/comments${page}/../x`]) {
    await assert.rejects(host.getPrivate(7, path), /doesn't read this/, path);
  }
  assert.equal(requests.length, before);
});

test("it says what to do if it has no access", async (t) => {
  for (const [name, installation, kind, why] of [
    ["not installed", [404, {}], "Issue", /isn't installed on this repository. Add it/],
    ["suspended", [200, { id: 5, suspended_at: in_(-60), permissions: ALL }], "Issue", /is suspended. Unsuspend it/],
    ["no permission", [200, { id: 5, permissions: { metadata: "read" } }], "Issue", /permission "Issues" to read-only/],
    ["another permission", [200, { id: 5, permissions: { metadata: "read", issues: "read" } }], "PullRequest", /permission "Pull requests" to read-only/],
    ["no permission for comments", [200, { id: 5, permissions: { metadata: "read", pull_requests: "read" } }], "PullRequest", /permission "Issues" to read-only/],
    ["neither permission", [200, { id: 5, permissions: { metadata: "read", discussions: "read" } }], "PullRequest", /permissions "Issues" and "Pull requests" to read-only/],
  ]) {
    await t.test(name, async (t) => {
      const { host } = await github(t, { [INSTALLATION]: installation, [TOKENS]: granted() });
      assert.match(await host.noAccess(7, kind), why);
      if (["not installed", "suspended", "no permission"].includes(name)) await assert.rejects(host.getPrivate(7, ISSUE.slice(1)));
    });
  }
  await t.test("not granted", async (t) => {
    const { host } = await github(t, { [INSTALLATION]: [200, { id: 5, permissions: ALL }], [TOKENS]: granted({ permissions: { metadata: "read" } }) });
    assert.match(await host.noAccess(7, "Discussion"), /permission "Discussions"/);
  });
  await t.test("GitHub has trouble", async (t) => {
    // That isn't a missing permission, so it has to be a failure.
    for (const status of [403, 429, 500]) {
      const { host } = await github(t, { [INSTALLATION]: [status, {}] });
      await assert.rejects(host.noAccess(7, "Issue"), new RegExp(`GitHub answered ${status}`));
    }
  });
});

test("access that was given later counts in the next run", async (t) => {
  const installation = { id: 5, permissions: { metadata: "read", issues: "read" } };
  const answers = { [TOKENS]: granted() };
  const { host, requests, next } = await github(t, answers);
  assert.match(await host.noAccess(7, "Issue"), /isn't installed/);
  answers[INSTALLATION] = [200, installation];
  // Not for each item of the same run.
  assert.match(await host.noAccess(7, "Issue"), /isn't installed/);
  assert.equal(requests.length, 1);
  const second = next();
  assert.match(await second.noAccess(7, "Discussion"), /permission "Discussions"/);
  installation.permissions.discussions = "read";
  assert.match(await second.noAccess(7, "Discussion"), /permission "Discussions"/);
  assert.equal(requests.length, 3);
  const third = next();
  assert.equal(await third.noAccess(7, "Issue"), undefined);
  assert.equal(await third.noAccess(7, "Discussion"), undefined);
  assert.equal(requests.length, 5);
  // And it can be taken away, although the token would still last.
  delete answers[INSTALLATION];
  assert.match(await next().noAccess(7, "Issue"), /isn't installed/);
});

test("a token that GitHub ended early is replaced once", async (t) => {
  let tokens = 0;
  const { host, requests } = await github(t, {
    [INSTALLATION]: [200, { id: 5, permissions: ALL }],
    [TOKENS]: (asked) => granted({ token: `private-${++tokens}` })(asked),
    [ISSUE]: ({ authorization }) => authorization === "Bearer private-1" ? [401, {}] : [200, {}],
  });
  assert.equal(JSON.parse(await host.getPrivate(7, ISSUE.slice(1))).status, 200);
  assert.equal(tokens, 2);
  assert.equal(requests.filter(({ path }) => path === ISSUE).length, 2);
});

test("owned private inventory uses only issue metadata and drops a repository on access loss", async (t) => {
  const installation = { id: 5, account: { login: "Example" }, repository_selection: "all", permissions: ALL };
  const repo = { id: 7, full_name: "Example/Hidden", archived: false, private: true, visibility: "private", description: "forbidden" };
  const archived = Array.from({ length: 100 }, (_, i) => ({ ...repo, id: i + 10, full_name: "Example/old" + i, archived: true }));
  const updatedAt = "2027-01-01T00:00:00.000Z";
  let mode;
  const { host, requests } = await github(t, {
    "/users/example/installation": [200, installation],
    [TOKENS]: (request) => granted({ token: request.body.repository_ids ? "reader" : "catalog" })(request),
    "/installation/repositories?per_page=100&page=1": [200, { total_count: 101, repositories: archived }],
    "/installation/repositories?per_page=100&page=2": [200, { total_count: 101, repositories: [repo] }],
    "/graphql": ({ body: { variables: { after } } }) => {
      if (after && mode === "lost") return [403, { message: "forbidden" }];
      const number = after && mode !== "duplicate" ? 2 : 1;
      const issues = { totalCount: 2, pageInfo: { hasNextPage: !after, endCursor: "next" },
        nodes: [{ number, updatedAt, title: "forbidden", body: "forbidden", comments: ["forbidden"] }] };
      return [200, { data: { repository: { databaseId: 7, nameWithOwner: repo.full_name, isArchived: false, visibility: "PRIVATE", issues } } }];
    },
  });
  const read = async () => JSON.parse(await host.privateIssues("example"));
  assert.deepEqual(await read(), { all: true, checked: 1, failed: 0, rows: [["example/hidden#1", updatedAt], ["example/hidden#2", updatedAt]] });
  assert.deepEqual(requests.filter((r) => r.path === TOKENS).map((r) => r.body), [
    { permissions: { metadata: "read" } },
    { repository_ids: [7], permissions: { metadata: "read", issues: "read" } },
  ]);
  for (const request of requests.filter((r) => r.path === "/graphql")) {
    assert.equal(request.authorization, "Bearer reader");
    assert.doesNotMatch(request.body.query, /title|body|comments|labels|author/);
  }
  for (mode of ["lost", "duplicate"]) {
    assert.deepEqual(await read(), { all: true, checked: 0, failed: 1, rows: [] });
  }
  installation.permissions = { metadata: "read" };
  installation.repository_selection = "selected";
  const before = requests.length;
  assert.deepEqual(await read(), { all: false, checked: 0, failed: 1, rows: [] });
  assert.ok(!requests.slice(before).some((r) => r.path === "/graphql"));
});

test("a short private scan rotates which repository gets the remaining budget", async () => {
  const { privateInventory } = await import("./src/private-inventory.js");
  const app = {
    ownerCatalog: async () => ({ id: 5, issues: true, all: true }),
    issueReader: async (id) => id,
  };
  async function* catalog() {
    for (const id of [2, 1]) yield { id, full_name: `example/r${id}`, private: true, visibility: "private", archived: false };
  }
  const send = async (_, id) => ({
    status: 200, headers: { "x-ratelimit-remaining": "499" },
    body: JSON.stringify({ data: { repository: {
      databaseId: id, nameWithOwner: `example/r${id}`, visibility: "PRIVATE", isArchived: false,
      issues: { totalCount: 1, pageInfo: { hasNextPage: false }, nodes: [{ number: 1, updatedAt: "2027-01-01T00:00:00Z" }] },
    } } }),
  });
  for (const turn of [0, 1, 2]) {
    const result = JSON.parse(await privateInventory("example", turn, app, send, catalog));
    assert.deepEqual([result.checked, result.failed], [1, 1]);
    assert.equal(result.rows[0][0], `example/r${turn % 2 + 1}#1`);
  }
});
