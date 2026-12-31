import assert from "node:assert/strict";
import { test } from "node:test";
import { GitHub } from "./github.mjs";

const url = process.env.GUICHET_TEST_FEED_URL;

test("a feed without a personal token uses the app and serves subsequent reads from D1", { skip: !url }, async (t) => {
  const github = new GitHub(0);
  github.app = async ({ path, authorization }, request) => {
    if (path === "/app/installations") return [200, [{ id: 5 }]];
    if (path === "/app/installations/5/access_tokens") {
      return [201, { token: "feed-app", expires_at: new Date(Date.now() + 3600000).toISOString() }];
    }
    assert.equal(path, "/graphql");
    assert.equal(authorization, "Bearer feed-app");
    const { query } = await new Response(request).json();
    const issue = query.includes("page:issues(");
    const nodes = [{ number: issue ? 1 : 2, title: "Example", closed: !issue, updatedAt: "2026-01-01T00:00:00Z" }];
    const page = { totalCount: 1, nodes, pageInfo: { hasNextPage: false } };
    return [200, { data: { repository: { enabled: true, isPrivate: false, nameWithOwner: "example/widget", page } } }];
  };
  const server = await github.listen(process.env.GUICHET_TEST_FEED_PORT);
  t.after(() => server.close());
  const check = await fetch(`${url}/__scheduled`);
  assert.equal(check.status, 200, await check.text());
  github.down = true;
  for (const open of [true, false]) {
    const response = await fetch(`${url}/feed`, {
      method: "POST",
      headers: { authorization: `Bearer ${process.env.GUICHET_TEST_TOKEN}` },
      body: JSON.stringify({ repo: "example/widget", open }),
    });
    const feed = await response.json();
    assert.equal(response.status, 200, JSON.stringify(feed));
    assert.equal(feed.scanning, false);
    assert.deepEqual(feed.entries.map((e) => e.number), open ? [1] : [2, 1]);
  }
  assert.equal(github.requests.length, 4);
});
