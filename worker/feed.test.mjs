import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createHmac } from "node:crypto";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as pause } from "node:timers/promises";
import { test } from "node:test";
import { GitHub } from "./github.mjs";
import { repeated } from "./src/events.js";

const url = process.env.GUICHET_TEST_FEED_URL;

test("a delivery is repeated at most five times, and a new one in its batch starts over", () => {
  let body = "refresh";
  const counts = [];
  while ((body = repeated([{ body }]))) counts.push(body.repeats);
  assert.deepEqual(counts, [1, 2, 3, 4, 5]);
  assert.deepEqual(repeated([{ body: { repeats: 5 } }, { body: "refresh" }]), { repeats: 1 });
});

test("a feed without a personal token uses the app and serves subsequent reads from D1", { skip: !url }, async (t) => {
  const github = new GitHub(0);
  let title = "Example";
  // While set, GitHub has read the issues but its answer doesn't arrive.
  let held;
  github.app = async ({ path, authorization }, request) => {
    if (path === "/app/installations") return [200, [{ id: 5 }]];
    if (path === "/app/installations/5/access_tokens") {
      return [201, { token: "feed-app", expires_at: new Date(Date.now() + 3600000).toISOString() }];
    }
    if (path === "/installation/repositories") {
      const page = Number(new URL(request.url, "http://localhost").searchParams.get("page"));
      const repositories = Array.from({ length: 100 }, (_, n) => {
        const id = (page - 1) * 100 + n + 1;
        return { id, full_name: id === 1000 ? "example/widget" : `example/r${id}`,
          private: id === 1, visibility: id === 1 ? "private" : "public" };
      });
      return [200, { total_count: 1000, repositories }];
    }
    if (path === "/repos/example/widget/actions/runs/988") {
      assert.equal(authorization, "Bearer feed-app");
      return [200, { id: 988, workflow_id: 6, run_number: 1, run_attempt: 1,
        repository: { id: 1000, full_name: "example/widget", private: false }, head_repository: { id: 1000 },
        head_branch: "v1.2.3", event: "workflow_dispatch", status: "in_progress", updated_at: new Date() }];
    }
    if (path === "/repos/example/widget/actions/workflows/5/runs") {
      assert.equal(authorization, "Bearer feed-app");
      return [200, { workflow_runs: [{ id: 987, workflow_id: 5, run_number: 11, run_attempt: 4,
        repository: { id: 1000, full_name: "example/widget", private: false }, head_repository: { id: 1000 },
        head_branch: "main", event: "push", status: "in_progress", updated_at: new Date() }] }];
    }
    assert.equal(path, "/graphql");
    assert.equal(authorization, "Bearer feed-app");
    const { query, variables } = await new Response(request).json();
    const issue = query.includes("page:issues(");
    assert.match(query, /author\{login __typename\}/);
    assert.equal(query.includes("assignees("), issue);
    const nodes = [{ author: { login: issue ? "Alex" : "robot", __typename: issue ? "User" : "Bot" },
      labels: { totalCount: 1, nodes: [{ name: issue ? "Good First Issue" : "tips" }] },
      assignees: issue ? { totalCount: 1, nodes: [{ name: "Sam" }] } : undefined,
      number: issue ? 1 : 2, title, comments: { totalCount: 0 }, closed: !issue, updatedAt: "2026-01-01T00:00:00Z" }];
    if (held && issue && variables.name === "widget") {
      const { reading, released } = held;
      held = undefined;
      reading();
      await released;
    }
    const page = { totalCount: 1, nodes, pageInfo: { hasNextPage: false } };
    return [200, { data: { repository: { enabled: true, isPrivate: false, nameWithOwner: "example/widget", page } } },
      { "x-ratelimit-limit": "5000", "x-ratelimit-remaining": "4031", "x-ratelimit-reset": String(Math.floor(Date.now() / 1000) + 600) }];
  };
  const server = await github.listen(process.env.GUICHET_TEST_FEED_GITHUB);
  t.after(() => server.close());
  const status = async () => {
    const response = await fetch(`${url}/status`, { headers: { authorization: `Bearer ${process.env.GUICHET_TEST_TOKEN}` } });
    assert.equal(response.status, 200);
    return response.json();
  };
  // A failed login is still evidence that the scheduler ran.
  github.down = true;
  await fetch(`${url}/__scheduled`);
  const denied = await (await fetch(`${url}/sync`)).text();
  assert.match(denied, /GitHub App login has failed/);
  assert.doesNotMatch(denied, /No scheduled run recorded/);
  github.down = false;
  github.requests = [];
  const check = await fetch(`${url}/__scheduled`);
  assert.equal(check.status, 200, await check.text());
  const { feeds: initial } = await status();
  assert.equal(initial.webhook_refresh, null);
  assert.equal(initial.queue_bound, true);
  assert.equal(initial.catalog_overdue, false);
  assert.deepEqual([initial.repositories, initial.pending, initial.backfilled], [999, 999, 0]);
  // Ten pages of membership, no per-repository queries until a reader asks.
  assert.equal(github.requests.length, 13);
  const feedFor = (repo) => fetch(`${url}/feed`, {
    method: "POST", headers: { authorization: `Bearer ${process.env.GUICHET_TEST_TOKEN}` },
    body: JSON.stringify({ repo, open: false }),
  });
  assert.deepEqual((await (await feedFor()).json()).coverage, { repositories: 999, included: 0, stale: 0,
    freshness: { overdue: 0, failed: 0, expired: 0, unchecked: 999 } });
  assert.equal((await feedFor("example/r1")).ok, false);
  assert.equal((await feedFor("example/uninstalled")).ok, false);
  assert.equal((await (await feedFor("example/widget")).json()).checked, null);
  // No more scheduled runs. A queue delivery handles both the first read and a later event.
  const until = async (condition) => {
    let last;
    for (let attempt = 0; attempt < 100; attempt++) {
      await pause(250);
      // Poll the aggregate so the test never sends a second immediate
      // refresh that could run before the next webhook has settled.
      const response = await feedFor();
      const feed = await response.json();
      if (response.ok && condition(feed)) return;
      last = { status: response.status, feed };
    }
    const { panels } = await (await fetch(`${url}/ui/sync`)).json();
    const queue = panels.find((p) => p.id === "queue").facts;
    const requests = github.requests.slice(-5).map((r) => r.path);
    assert.fail("the queue did not refresh the feed: " + JSON.stringify({ last, progress: (await status()).feeds, queue, requests }));
  };
  await until((feed) => feed.entries.length === 2);
  assert.equal(github.requests.length, 15);
  title = "Edited";
  const edited = async () => {
    const body = JSON.stringify({ repository: { id: 1000, full_name: "example/widget", private: false }, issue: { number: 1 } });
    const signature = createHmac("sha256", "made-up-webhook-secret").update(body).digest("hex");
    const event = await fetch(`${url}/events`, {
      method: "POST", body, headers: { "x-github-event": "issues", "x-hub-signature-256": `sha256=${signature}` },
    });
    assert.equal(event.status, 204);
  };
  await edited();
  await until((feed) => feed.entries.some((entry) => entry.title === "Edited"));
  github.down = true;
  const { feeds: progress, events } = await status();
  const delivery = events.counts.find((event) => event.name === "issues").last_delivery;
  assert.ok(delivery);
  const { delivered, refreshed, latency_ms } = progress.webhook_refresh;
  assert.equal(delivered, delivery);
  assert.equal(latency_ms, Date.parse(refreshed) - Date.parse(delivered));
  assert.ok(latency_ms >= 10000);
  assert.deepEqual([progress.pending, progress.backfilled, progress.failed], [998, 1, 0]);
  assert.ok(progress.last_reconciled && progress.last_event_hour);
  const embedded = (html) => JSON.parse(/<script id="initial-data" type="application\/json">([\s\S]*?)<\/script>/.exec(html)[1]);
  const dashboard = await fetch(`${url}/sync`);
  assert.equal(dashboard.status, 200);
  assert.equal(dashboard.headers.get("cache-control"), "no-store");
  const sync = embedded(await dashboard.text());
  const syncFact = (id, label) => sync.panels.find((p) => p.id === id).facts.find(([k]) => k === label)[1];
  assert.deepEqual([sync.coverage.backfilled, sync.coverage.repositories], [1, 999]);
  assert.equal(syncFact("graphql", "Points remaining"), "4,031 of 5,000");
  assert.match(syncFact("d1", "Rows read"), /^[1-9]/);
  assert.match(syncFact("queue", "Last queue batch"), /^20/);
  assert.match(syncFact("queue", "Delivery to refresh"), /^\d+\.\d s$/);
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
  const response = await fetch(`${url}/feed`, {
    method: "POST",
    headers: { authorization: `Bearer ${process.env.GUICHET_TEST_TOKEN}` },
    body: JSON.stringify({ owner: "EXAMPLE", since: "2026-01-01T00:00:00Z", search: "EDIT", unanswered: true }),
  });
  const feed = await response.json();
  assert.deepEqual(feed.coverage, { repositories: 999, included: 1, stale: 0,
    freshness: { overdue: 0, failed: 0, expired: 0, unchecked: 998 } });
  assert.equal(feed.scanning, true);
  assert.deepEqual(feed.entries.map((e) => [e.repo, e.number, e.comments]), [["example/widget", 1, 0]]);
  const page = await fetch(`${url}/activity?owner=example&search=edit&state=unanswered`);
  assert.equal(page.status, 200);
  const act = embedded(await page.text());
  assert.deepEqual([act.coverage.included, act.coverage.repositories], [1, 999]);
  assert.equal(act.entries[0].url, "https://github.com/example/widget/issues/1");
  assert.ok(act.entries.every((e) => e.kind !== "discussion"));
  const complete = async (run_attempt, conclusion) => {
    const body = JSON.stringify({ action: "completed",
      repository: { id: 1000, full_name: "example/widget", private: false },
      workflow_run: { id: 987, head_branch: "main", head_repository: { id: 1000 }, name: "<Build>",
        event: "push", status: "completed", workflow_id: 5, run_number: 11, run_attempt, conclusion, updated_at: new Date() } });
    const signature = createHmac("sha256", "made-up-webhook-secret").update(body).digest("hex");
    const response = await fetch(`${url}/events`, {
      method: "POST", body, headers: { "x-github-event": "workflow_run", "x-hub-signature-256": `sha256=${signature}` },
    });
    assert.equal(response.status, 204);
  };
  const inbox = async () => (await fetch(`${url}/inbox`, {
    headers: { authorization: `Bearer ${process.env.GUICHET_TEST_TOKEN}` },
  })).json();
  await complete(1, "failure");
  const sent = Date.now();
  const pull = async (title, age, id = 1000, hidden = false, state = "open", name = "pull_request", review) => {
    const body = JSON.stringify({ action: review ? "submitted" : "opened", review,
      repository: { id, full_name: "example/widget", private: hidden },
      ...(name === "issue_comment" ? { issue: { number: 7, pull_request: {}, updated_at: new Date(sent - age) } } :
        { pull_request: { number: 7, state, updated_at: new Date(sent - age), title, user: { login: "robot", type: "Bot" }, labels: [{ name: "fix" }], assignees: [], comments: 0, review_comments: 0 } }) });
    const signature = createHmac("sha256", "made-up-webhook-secret").update(body).digest("hex");
    const response = await fetch(`${url}/events`, {
      method: "POST", body, headers: { "x-github-event": name, "x-hub-signature-256": `sha256=${signature}` },
    });
    assert.equal(response.status, 204);
  };
  const result = async (filters) => (await (await fetch(`${url}/feed`, {
    method: "POST", headers: { authorization: `Bearer ${process.env.GUICHET_TEST_TOKEN}` },
    body: JSON.stringify({ kind: "all", ...filters }),
  })).json());
  const timeline = async filters => (await result(filters)).entries;
  await pull("First comment", 90000, 1000, false, "open", "issue_comment");
  await pull("Delayed opening", 95000);
  assert.deepEqual(await timeline({ kind: "pull_request", unanswered: true }), []);
  await pull("Fix <build>", 60000);
  await pull("Obsolete", 120000);
  await pull("Wrong repository", 0, 1001);
  await pull("Private", 0, 1000, true);
  assert.deepEqual((await timeline()).map(e => e.kind), ["workflow", "pull_request", "discussion", "issue"]);
  assert.deepEqual((await timeline({ kind: "pull_request", open: true, search: "BUILD" })).map(e => e.title), ["Fix <build>"]);
  assert.deepEqual(await timeline({ owner: "elsewhere" }), []);
  assert.deepEqual((await timeline({ repository: "Example/Widget", author: "alex", label: "good first issue", assignee: "sam", bot: "exclude" })).map(e => e.kind), ["issue"]);
  assert.deepEqual(await timeline({ repository: "!example/widget" }), []);
  assert.deepEqual((await timeline({ bot: "only", label: "!fix" })).map(e => e.kind), ["discussion"]);
  assert.deepEqual((await timeline({ bot: "only", assignee: "!Sam" })).map(e => e.kind), ["pull_request"]);
  assert.deepEqual((await timeline({ author: "!robot" })).map(e => e.kind), ["issue"]);
  assert.equal((await result({ bot: "exclude" })).missing_metadata, 1);
  assert.equal((await result({ assignee: "!Sam" })).missing_metadata, 2);
  assert.match(await (await fetch(`${url}/activity?bot=exclude`)).text(), /Skipped 1 entries/);
  const activity = await (await fetch(`${url}/activity`)).text();
  assert.match(activity, /example\/widget\/pull\/7/);
  assert.match(activity, /example\/widget\/actions\/runs\/987/);
  assert.match(activity, /Fix \\u003cbuild\\u003e/);
  const failed = await inbox();
  assert.match(failed.headline, /1 failed workflow on main/);
  assert.equal(failed.failures.rows[0].url, "https://github.com/example/widget/actions/runs/987/attempts/1");
  const home = await (await fetch(url)).text();
  assert.match(home, /1 failed workflow on main/);
  assert.match(home, /\\u003cBuild\\u003e/);
  const unanswered = () => timeline({ kind: "pull_request", unanswered: true });
  await pull("Fix <build>", 60000);
  assert.equal((await unanswered()).length, 1);
  await pull("Fix <build>", 60000, 1000, false, "closed");
  await pull("Fix <build>", 60000);
  assert.deepEqual(await timeline({ kind: "pull_request" }), []);
  for (const [index, name] of ["issue_comment", "pull_request_review_comment", "pull_request_review"].entries()) {
    const age = 50000 - index * 1000;
    await pull("Updated", age);
    await pull("Delayed", age + 500, 1000, false, "open", name);
    assert.equal((await unanswered()).length, 1);
    await pull("Updated", age, 1000, false, "open", name);
    await pull("Updated", age);
    assert.deepEqual(await unanswered(), []);
    assert.equal((await timeline({ kind: "pull_request" }))[0].comments, null);
  }
  await pull("Earlier delivery", 40000, 1000, false, "open", "issue_comment");
  await pull("Delayed summary", 45000);
  assert.deepEqual(await unanswered(), []);
  await pull("Fresh summary", 30000);
  assert.equal((await unanswered()).length, 1);
  await pull("Written review", 35000, 1000, false, "open", "pull_request_review", { body: "Please fix this" });
  await pull("After review", 20000);
  assert.deepEqual(await unanswered(), []);
  assert.equal((await timeline({ kind: "pull_request" }))[0].comments, null);
  const mark = async (marks) => (await fetch(`${url}/feed-read`, {
    method: "POST", headers: { authorization: `Bearer ${process.env.GUICHET_TEST_TOKEN}` },
    body: JSON.stringify(marks),
  })).json();
  const receipts = (await timeline({ unread: true })).map(e => e.receipt);
  assert.equal(receipts.length, 4);
  assert.equal(await mark(receipts.map(r => ({ ...r, id: 99 }))), 0);
  assert.equal(await mark(receipts), 4);
  assert.equal(await mark(receipts), 0);
  assert.deepEqual(await timeline({ unread: true }), []);
  assert.ok((await timeline()).every(e => e.receipt.read));
  await pull("Newer revision", 10000);
  assert.equal(await mark(receipts), 0);
  const fresh = await timeline({ unread: true });
  assert.deepEqual(fresh.map(e => e.title), ["Newer revision"]);
  const submit = (origin) => fetch(`${url}/activity/read?unread=1`, {
    method: "POST", redirect: "manual", headers: { origin },
    body: new URLSearchParams({ marks: JSON.stringify([fresh[0].receipt]) }),
  });
  assert.equal((await submit("https://other.example")).status, 403);
  const accepted = await submit(url);
  assert.equal(accepted.status, 303);
  assert.equal(accepted.headers.get("location"), "/activity?unread=1");
  assert.deepEqual(await timeline({ unread: true }), []);
  await complete(2, "success");
  assert.deepEqual(await timeline({ kind: "workflow" }), []);
  assert.equal((await inbox()).failures.count, 0);
  assert.equal(github.requests.length, 16);
  github.down = false;
  await complete(3, "failure");
  assert.equal((await inbox()).failures.count, 1);
  const refresh = await fetch(`${url}/__scheduled`);
  assert.equal(refresh.status, 200, await refresh.text());
  assert.equal((await inbox()).failures.count, 0);
  assert.deepEqual(await timeline({ kind: "workflow" }), []);
  await complete(5, "failure");
  const headers = { authorization: `Bearer ${process.env.GUICHET_TEST_TOKEN}` };
  const offers = await fetch(url + "/agent-inbox", { headers }).then(r => r.json());
  assert.equal(offers.rows.length, 1);
  const { item, resource } = offers.rows[0];
  assert.equal(resource, "987/5");
  const investigate = (action, note) => fetch(url + "/incident", {
    method: "POST", headers, body: JSON.stringify({ item, action, note, by: { agent: "bot", session: "one" } }),
  }).then(r => r.json());
  assert.equal(await investigate("claim"), true);
  assert.equal((await inbox()).failures.count, 0);
  assert.equal(await investigate("recovery", "988/1@wrong"), false);
  assert.equal(await investigate("check"), true);
  assert.equal(await investigate("recovery", "988/1@v1.2.3"), true);
  const linked = await inbox();
  assert.equal(linked.failures.count, 0);
  assert.match(linked.handling.rows[0].meta, /Recovery running/);
  await complete(6, "failure");
  assert.equal((await inbox()).failures.rows[0].attempt, 6);

  // Done covers that attempt, for the page, the CLI and agents alike.
  const dir = await mkdtemp(join(tmpdir(), "guichet-"));
  t.after(() => rm(dir, { recursive: true }));
  await writeFile(join(dir, "config.toml"), `url = "${url}"\n`);
  await writeFile(join(dir, "token"), process.env.GUICHET_TEST_TOKEN, { mode: 0o600 });
  const command = (...args) => new Promise((resolve) => {
    execFile(join(process.env.CARGO_TARGET_DIR || "target", "debug/guichet"), ["done", ...args], {
      env: { ...process.env, GUICHET_CONFIG_DIR: dir },
    }, (error, stdout, stderr) => resolve([error?.code ?? 0, stdout + stderr]));
  });
  const offered = async () => (await fetch(url + "/agent-inbox", { headers }).then(r => r.json())).rows.length;
  const link = "https://github.com/example/widget/actions/runs/987";
  assert.equal(await offered(), 1);
  const [stays, why] = await command(`${link}/attempts/5`);
  assert.equal(stays, 1);
  assert.match(why, /^Still on the list: <Build>, attempt 6, failed /);
  const [code, off] = await command((await inbox()).failures.rows[0].url);
  assert.equal(code, 0, off);
  assert.match(off, /^Taken off the list: <Build>, attempt 6, failed /);
  const without = await inbox();
  assert.equal(without.failures.count, 0);
  assert.doesNotMatch(without.headline, /failed workflow/);
  assert.equal(without.done.rows[0].url, `${link}/attempts/6`);
  assert.equal(await offered(), 0);
  assert.match((await command(link))[1], /^That failure isn't on the list/);
  assert.match((await command("--undo", link))[1], /^Not done anymore/);
  assert.equal((await inbox()).failures.count, 1);
  assert.equal(await offered(), 1);
  const tap = (path, fields, from = url) => fetch(url + path, {
    method: "POST", redirect: "manual", headers: { origin: from }, body: new URLSearchParams(fields),
  }).then(r => r.status);
  const shown = (await inbox()).failures.rows[0].url;
  assert.equal(await tap("/failure-done", { link: shown }, "https://other.example"), 403);
  assert.equal(await tap("/failure-done", { link }), 400);
  assert.equal(await tap("/failure-done", { link: shown }), 303);
  assert.equal((await inbox()).failures.count, 0);
  assert.equal(await tap("/undo-failure", { link: shown }), 303);
  assert.equal((await inbox()).failures.count, 1);
  assert.equal(await tap("/failure-done", { link: shown }), 303);
  await complete(7, "failure");
  assert.equal((await inbox()).failures.rows[0].attempt, 7);

  // A scheduled run reads the issues just before the next edit, and is still
  // waiting for the answer when that edit's delivery comes. Another delivery
  // has to follow, without another scheduled run.
  title = "Before";
  await edited();
  const release = Promise.withResolvers();
  const reading = Promise.withResolvers();
  held = { reading: reading.resolve, released: release.promise };
  const slow = fetch(`${url}/__scheduled`);
  await Promise.race([reading.promise, slow.then(() => assert.fail("the scheduled run didn't read the issues"))]);
  title = "After";
  // The page shows whole seconds, so send it at the start of one.
  await pause(1005 - (Date.now() % 1000));
  const due = Math.floor(Date.now() / 1000) * 1000 + 11_000;
  await edited();
  const batch = async () => {
    const { panels } = await (await fetch(`${url}/ui/sync`)).json();
    const shown = panels.find((p) => p.id === "queue").facts.find(([k]) => k === "Last queue batch")[1];
    return Date.parse(shown.replace(" UTC", "Z").replace(" ", "T"));
  };
  for (let attempt = 0; (await batch()) < due; attempt++) {
    assert.ok(attempt < 100, "the delivery didn't come");
    await pause(250);
  }
  release.resolve();
  const ended = await slow;
  assert.equal(ended.status, 200, await ended.text());
  await until((feed) => feed.entries.some((entry) => entry.title === "After"));
});
