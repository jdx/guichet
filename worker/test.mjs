// Tests of the Worker itself. `mise run test-worker` runs them, and those next to this file.

import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { glob, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import { promisify } from "node:util";
import { findBrowser, open } from "./browser.mjs";
import { NOW, SETTINGS, STATES } from "./examples.mjs";
import { GitHub } from "./github.mjs";
import { FAVICON_SVG, faviconSvg } from "./src/brand.js";
import { render, view } from "./src/page.js";
import { connectWs } from "./ws-client.mjs";

const at = (seconds) => new Date(seconds * 1000).toISOString();

const url = process.env.GUICHET_TEST_URL;
const signedIn = process.env.GUICHET_TEST_SIGNED_IN_URL;
const token = process.env.GUICHET_TEST_TOKEN;
const authorization = `Bearer ${token}`;

test("the Worker checks GitHub by itself", { skip: !url }, async (t) => {
  const github = new GitHub(120);
  github.pages["/user"] = { login: "me", type: "User" };
  const lists = () => github.requests.filter((r) => r.path === "/notifications");
  const server = await github.listen(process.env.GUICHET_TEST_GITHUB);
  t.after(() => server.close());

  // Cloudflare starts it every minute, and it isn't always time for a check.
  const check = async () => {
    db.exec("UPDATE catcher SET next_at = 0");
    github.requests = [];
    return (await fetch(`${url}/__scheduled`)).status;
  };
  const status = async () => (await fetch(`${url}/status`, { headers: { authorization } })).json();

  assert.equal((await status()).sure, false);
  assert.equal((await status()).feeds, undefined);
  const db = await database();
  t.after(() => db.close());
  assert.equal(await check(), 200);
  for (const request of github.requests) {
    assert.equal(request.method, "GET");
    assert.equal(request.authorization, "Bearer made-up-github-token");
  }
  assert.ok(lists().length > 1);
  assert.ok(github.requests.length < 70, `it looks at some items at a time, not at ${github.requests.length}`);
  let now = await status();
  assert.deepEqual([now.sure, now.list.counted, now.list.saved], [true, 120, 120], now.doubts);
  const { payload } = db.prepare("SELECT payload FROM arrivals WHERE thread_key = '7'").get();
  assert.equal(payload, JSON.stringify(github.list[7]));

  // It remembers the list, so a quiet minute costs nothing.
  assert.equal(await check(), 200);
  assert.deepEqual(lists().map((r) => r.unchanged), [true]);

  github.pages["/repos/example/widget/issues/80"] = {
    user: { login: "someone", type: "User" },
    state: "open",
    comments: 1,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
    closed_at: null,
    body: "It <fails>\nsince today",
  };
  github.pages["/repos/example/widget/issues/80/comments"] = [
    { user: { login: "robot", type: "User" }, created_at: "2026-01-02T00:00:00Z" },
  ];
  // The user has a pull request that never sent a notification.
  const change = "2026-01-01T00:00:00Z";
  const user = { login: "me", type: "User" };
  github.pages["/search/issues"] = {
    total_count: 1,
    incomplete_results: false,
    items: [
      {
        repository_url: "https://api.github.com/repos/example/quiet",
        number: 9,
        title: "Quiet <fix>",
        updated_at: change,
      },
    ],
  };
  github.pages["/repos/example/quiet/pulls/9"] = {
    state: "open",
    draft: false,
    updated_at: change,
    user,
    author_association: "OWNER",
    mergeable: true,
    mergeable_state: "clean",
    head: { sha: "abc" },
    additions: 41,
    deletions: 9,
    labels: [],
    base: { ref: "main", sha: "0".repeat(40), repo: { id: 7, full_name: "example/quiet", default_branch: "main" } },
  };
  github.pages["/repos/example/quiet/commits/abc/check-runs"] = {
    total_count: 1,
    check_runs: [
      { name: "test", head_sha: "abc", started_at: change, conclusion: "success", app: { id: 1, slug: "ci" }, output: { title: null, summary: null } },
    ],
  };
  github.pages["/repos/example/quiet/commits/abc/status"] = { total_count: 0, statuses: [] };
  for (const path of ["pulls/9/comments", "pulls/9/reviews", "issues/9/comments"]) {
    github.pages[`/repos/example/quiet/${path}`] = [];
  }
  // The merge before it has started a deployment, which the user has to approve.
  const waits = { id: 501, name: "deploy", head_sha: "def", status: "waiting", updated_at: change, html_url: "https://github.com/example/quiet/actions/runs/501" };
  github.pages["/repos/example/quiet/actions/runs"] = { total_count: 1, workflow_runs: [waits] };
  github.pages["/repos/example/quiet/actions/runs/501/pending_deployments"] = [
    { environment: { name: "live" }, wait_timer: 0, reviewers: [{ type: "User", reviewer: { login: "me" } }] },
  ];
  github.pages["/repos/example/quiet/commits/def/pulls"] = [{ number: 8, title: "Quiet deploy", merge_commit_sha: "def" }];
  db.exec("UPDATE pull_search SET next_at = 0");
  // Only what is new is looked at next.
  db.exec("UPDATE states SET due_at = NULL");
  github.notify(500);
  github.notify(80);
  github.notify(501, { type: "SomethingNew" });
  assert.equal(await check(), 200);
  now = await status();
  assert.deepEqual([now.saved.threads, now.saved.arrivals, now.saved.unrecognized], [122, 123, 1]);
  const embedded = (html) => JSON.parse(/<script id="initial-data" type="application\/json">([\s\S]*?)<\/script>/.exec(html)[1]);
  const snap = async () => embedded(await (await fetch(`${signedIn}/`)).text());
  const html = await (await fetch(`${signedIn}/`)).text();
  const initial = embedded(html);
  assert.partialDeepStrictEqual(initial.waiting.rows[0], {
    name: "example/widget#80",
    why: "Never answered",
    text: "It <fails> since today",
  });
  assert.match(html, /It \\u003cfails\\u003e since today/);
  // No app here. Signed events can still check the owner and login age.
  const identity = db.prepare("SELECT me, me_at FROM app_login").get();
  assert.equal(identity.me, "me");
  assert.ok(identity.me_at > 0);
  // The external pull by itself does not schedule deployment checks.
  assert.equal(db.prepare("SELECT count(*) AS n FROM deploys").get().n, 0);
  assert.ok(!github.requests.some((r) => r.path === "/repos/example/quiet/actions/runs"));
  // Install the lookup app and let the next author search pick it up.
  db.exec("INSERT INTO feed_repositories(repo,github_id) VALUES ('example/quiet',7)");
  db.exec("UPDATE pull_search SET next_at = 0");
  assert.equal(await check(), 200);
  const deployment = async () => JSON.parse((await guichet("one", "inbox", "--json")).stdout);
  assert.equal(await check(), 200);
  const initialInbox = await deployment();
  assert.equal(initialInbox.inventory, null);
  assert.match(initialInbox.inventory_unavailable, /GitHub App/);
  let { deployments, doubt } = initialInbox;
  assert.deepEqual([doubt, deployments.count, deployments.rows[0].url, deployments.rows[0].pull.number], [null, 1, waits.html_url, 8]);
  assert.match((await guichet("one", "inbox")).stdout, /deploy wants to deploy to live\n.*#8 Quiet deploy.*\n.*\n {4}Approve: https:\/\/github\.com\/example\/quiet\/actions\/runs\/501\n/);
  // GitHub doesn't show it anymore, and then it is approved.
  const runs = github.pages["/repos/example/quiet/actions/runs"];
  delete github.pages["/repos/example/quiet/actions/runs"];
  db.exec("UPDATE deploys SET due_at = 0");
  assert.equal(await check(), 200);
  ({ deployments, doubt } = await deployment());
  assert.equal(deployments.count, 1);
  assert.match(doubt.reasons.join(), /wait for you in example\/quiet may be missing: .*404/);
  github.pages["/repos/example/quiet/actions/runs"] = { ...runs, total_count: 0, workflow_runs: [] };
  db.exec("UPDATE deploys SET due_at = 0");
  assert.equal(await check(), 200);
  ({ deployments, doubt } = await deployment());
  assert.deepEqual([doubt, deployments.count], [null, 0]);
  // It is old, so one look is enough.
  const isReady = (seen) =>
    seen.ready.count === 1 &&
    seen.ready.rows[0].name === "example/quiet#9" &&
    seen.ready.rows[0].title === "Quiet <fix>" &&
    seen.ready.rows[0].size?.additions === 41 &&
    seen.ready.rows[0].size?.deletions === 9 &&
    seen.ready.rows[0].check_counts?.total === 1 &&
    seen.ready.rows[0].check_counts?.failed === 0 &&
    seen.ready.rows[0].url === "https://github.com/example/quiet/pull/9";
  assert.ok(isReady(initial));
  // After a change, it takes a moment.
  const pull = github.pages["/repos/example/quiet/pulls/9"];
  pull.updated_at = new Date().toISOString();
  db.exec("UPDATE pulls SET due_at = 0");
  assert.equal(await check(), 200);
  const changedHtml = await (await fetch(`${signedIn}/`)).text();
  const changed = embedded(changedHtml);
  assert.equal(changed.rest.text, "1 other pull request of yours, not ready yet");
  assert.equal(changed.rest.rows[0].title, "Quiet <fix>");
  assert.match(changed.rest.rows[0].meta, /it has just changed/);
  assert.doesNotMatch(changedHtml, /approve\.example|passkey/);
  pull.updated_at = change;
  db.exec("UPDATE pulls SET due_at = 0, updated_at = 0, facts = NULL");
  assert.equal(await check(), 200);
  assert.ok(isReady(await snap()));
  const send = async (path, name, origin = signedIn) =>
    (await fetch(signedIn + path, { method: "POST", body: new URLSearchParams({ pull: name }), headers: { origin }, redirect: "manual" })).status;
  assert.equal(await send("/park", "example/quiet#9"), 303);
  const parkedReady = JSON.parse((await guichet("one", "inbox", "--json")).stdout);
  assert.equal(parkedReady.ready.count, 0);
  assert.equal(parkedReady.parked.rows[0].name, "example/quiet#9");
  assert.equal(await send("/unpark", "example/quiet#9"), 303);
  assert.ok(isReady(await snap()));
  // Search has listed the pull, but the first full look is still due.
  db.exec("UPDATE pulls SET facts = NULL, due_at = 0");
  github.pages["/repos/example/quiet/issues/9"] = { html_url: "https://github.com/example/quiet/pull/9" };
  github.pages["/repos/example/quiet"] = { id: 7, full_name: "example/quiet", private: false };
  assert.equal(await send("/park", "example/quiet#9"), 303);
  const isParkedSnap = (seen) =>
    seen.parked?.text === "1 pull request of yours parked" && seen.parked.rows[0].title === "Quiet <fix>";
  assert.ok(isParkedSnap(await snap()));
  assert.equal(await check(), 200);
  assert.ok(isParkedSnap(await snap()));
  assert.equal(await send("/unpark", "example/quiet#9"), 303);
  assert.ok(isReady(await snap()));
  // The search still lists the old name, but GitHub redirects it already.
  db.exec("UPDATE pulls SET repo = 'example/old', facts = NULL");
  github.pages["/repos/example/old/issues/9"] = "https://api.github.com/repos/example/quiet/issues/9";
  assert.equal(await send("/park", "example/old#9"), 303);
  assert.ok(isParkedSnap(await snap()));
  db.exec("UPDATE pulls SET repo = 'example/quiet'");
  assert.equal(await send("/unpark", "example/quiet#9"), 303);
  delete github.pages["/repos/example/old/issues/9"];
  delete github.pages["/repos/example/quiet/issues/9"];
  delete github.pages["/repos/example/quiet"];
  // It gets a conflict, which only its reviewers can do something about.
  Object.assign(pull, { mergeable: false, mergeable_state: "dirty" });
  db.exec("UPDATE pulls SET due_at = 0, updated_at = 0, facts = NULL");
  assert.equal(await check(), 200);
  const parking = async () => {
    const seen = JSON.parse((await guichet("one", "inbox", "--json")).stdout);
    return [seen.stuck.count, seen.parked?.rows.map(({ name }) => name)];
  };
  const [isStuck, isParked] = [[1, undefined], [0, ["example/quiet#9"]]];
  assert.deepEqual(await parking(), isStuck);
  assert.equal(await send("/park", "example/quiet#9", "https://example.com"), 403);
  for (const wrong of ["", "9", "example/quiet", "https://github.com/example/quiet/pull/9"]) assert.equal(await send("/park", wrong), 400);
  assert.deepEqual(await parking(), isStuck);
  assert.equal(await send("/park", "example/quiet#9"), 303);
  assert.deepEqual(await parking(), isParked);
  const parkedConflict = await snap();
  assert.ok(isParkedSnap(parkedConflict));
  assert.match(parkedConflict.parked.rows[0].meta, /it has a conflict · parked just now/);
  assert.match((await guichet("one", "inbox")).stdout, /\n1 pull request of yours parked\n/);
  assert.equal(await send("/unpark", "example/quiet#9"), 303);
  assert.deepEqual(await parking(), isStuck);
  assert.match((await guichet("one", "park", "https://github.com/example/quiet/pull/9")).stdout, /^Parked: example\/quiet#9 stays parked until another person writes there\./);
  assert.deepEqual(await parking(), isParked);
  assert.equal((await guichet("one", "park", "--undo", "example/quiet#9")).stdout, "example/quiet#9 isn't parked.\n");
  assert.deepEqual(await parking(), isStuck);
  // Older `guichet hide` CLI binaries and already-open tabs still work against the deployed Worker.
  const legacyHide = await fetch(`${url}/ignore`, { method: "POST", headers: { authorization }, body: JSON.stringify({ hide: "example/quiet#9", undo: false }) });
  assert.deepEqual(await legacyHide.json(), { result: "hidden", name: "example/quiet#9" });
  const transitional = JSON.parse((await guichet("one", "inbox", "--json")).stdout);
  assert.deepEqual(transitional.hidden, transitional.parked);
  assert.deepEqual(await parking(), isParked);
  const legacyUnhide = await fetch(`${url}/ignore`, { method: "POST", headers: { authorization }, body: JSON.stringify({ hide: "example/quiet#9", undo: true }) });
  assert.deepEqual(await legacyUnhide.json(), { result: "not_hidden", name: "example/quiet#9" });
  assert.deepEqual(await parking(), isStuck);
  assert.equal(await send("/hide", "example/quiet#9"), 303);
  assert.deepEqual(await parking(), isParked);
  assert.equal(await send("/unhide", "example/quiet#9"), 303);
  assert.deepEqual(await parking(), isStuck);
  // The page is from before the repository got a new name.
  github.pages["/repos/example/loud/issues/9"] = "https://api.github.com/repos/example/quiet/issues/9";
  github.pages["/repos/example/quiet/issues/9"] = { html_url: "https://github.com/example/quiet/pull/9" };
  github.pages["/repos/example/quiet"] = { id: 7, full_name: "example/quiet", private: false };
  assert.equal(await send("/park", "example/loud#9"), 303);
  assert.deepEqual(await parking(), isParked);
  assert.equal(await send("/park", "example/quiet#10"), 500);
  // It becomes a draft while the page still shows it.
  db.exec("DELETE FROM pulls");
  assert.equal(await send("/unpark", "example/quiet#9"), 303);
  assert.equal(db.prepare("SELECT count(*) AS n FROM hidden_pulls").get().n, 0);
  delete github.pages["/repos/example/loud/issues/9"];
  delete github.pages["/repos/example/quiet/issues/9"];
  delete github.pages["/repos/example/quiet"];
  db.exec("UPDATE pull_search SET next_at = 0");
  const unknown = await guichet("one", "park", "example/quiet#10");
  assert.equal(unknown.code, 1);
  assert.match(unknown.stderr, /doesn't know "example\/quiet#10" as an open pull request of yours/);
  Object.assign(pull, { mergeable: true, mergeable_state: "clean" });
  db.exec("UPDATE pulls SET due_at = 0, updated_at = 0, facts = NULL");
  assert.equal(await check(), 200);
  assert.ok(isReady(await snap()));
  // The status has no pull requests at all today. This is for when it gets some.
  const agents = await (await fetch(`${url}/status`, { headers: { authorization } })).text();
  assert.ok(!agents.includes("Quiet"), "agents don't get titles");

  // Nothing to do there, until someone writes again.
  const tap = async (path, fields, headers = { origin: signedIn }) => {
    const body = new URLSearchParams(fields);
    const answer = await fetch(signedIn + path, { method: "POST", body, headers, redirect: "manual" });
    return [answer.status, answer.headers.get("location")];
  };
  const waitingRow = initial.waiting.rows[0];
  const id = String(waitingRow.id);
  const until = String(Math.floor(Date.parse(waitingRow.since) / 1000));
  const fields = { item: id, until };
  const elsewhere = [{}, { origin: "null" }, { origin: "https://example.com" }, { origin: signedIn, "sec-fetch-site": "cross-site" }];
  for (const headers of elsewhere) assert.equal((await tap("/nothing-to-do", fields, headers))[0], 403);
  for (const wrong of [{}, { item: id }, { item: "x", until }, { item: "1.5", until }]) {
    assert.equal((await tap("/nothing-to-do", wrong))[0], 400);
  }
  assert.equal((await snap()).waiting.count, 1);
  github.requests = [];
  assert.deepEqual(await tap("/nothing-to-do", fields), [303, "/"]);
  const afterDone = await snap();
  assert.equal(afterDone.waiting.count, 0);
  assert.equal(afterDone.done?.text, "1 just taken off the list");
  assert.match(afterDone.done.rows[0].title, /^Example 80/);
  assert.deepEqual(await tap("/undo", { item: id }), [303, "/"]);
  assert.equal((await snap()).waiting.count, 1);
  // The same from an agent session.
  const done = async (...args) => {
    const { code, stdout } = await guichet("one", "done", "example/widget#80", ...args);
    return [code, stdout];
  };
  const [refused, still] = await done("--seen", new Date((Number(until) - 1) * 1000).toISOString());
  assert.equal(refused, 1);
  assert.match(still, /^Still on the list: someone wrote /);
  assert.equal((await snap()).waiting.count, 1);
  const [code, off] = await done("--seen", new Date(Number(until) * 1000).toISOString());
  assert.equal(code, 0);
  assert.match(off, /^Taken off the list\. The last word there: someone, /);
  assert.equal((await snap()).done?.text, "1 just taken off the list");
  assert.deepEqual(await done(), [0, "Nobody waits for you there.\n"]);
  assert.equal((await done("--undo"))[0], 0);
  assert.equal((await snap()).waiting.count, 1);
  assert.deepEqual(await done("--undo"), [0, "It wasn't marked as done.\n"]);
  // Whoever writes, what is ignored doesn't come back.
  const repo = String(waitingRow.repo_id);
  assert.equal((await tap("/ignore-repository", { item: id }))[0], 400);
  assert.deepEqual(await tap("/ignore-repository", { repo }), [303, "/"]);
  const ignoredRepoSnap = await snap();
  assert.equal(ignoredRepoSnap.waiting.count, 0);
  assert.deepEqual(ignoredRepoSnap.ignored_repositories, [{ repo_id: Number(repo), repo: "example/widget" }]);
  assert.deepEqual(await tap("/unignore-repository", { repo }), [303, "/"]);
  assert.equal((await snap()).waiting.count, 1);
  assert.deepEqual(await tap("/ignore", { item: id }), [303, "/"]);
  const ignoredSnap = await snap();
  assert.equal(ignoredSnap.waiting.count, 0);
  assert.equal(ignoredSnap.ignored?.text, "1 ignored");
  assert.match(ignoredSnap.ignored.rows[0].title, /^Example 80/);
  assert.deepEqual(await tap("/unignore", { item: id }), [303, "/"]);
  assert.equal((await snap()).waiting.count, 1);
  assert.deepEqual(await tap("/nothing-to-do", fields), [303, "/"]);
  assert.deepEqual(github.requests, [], "GitHub never hears about it");
  const comments = github.pages["/repos/example/widget/issues/80/comments"];
  comments.push({ user: { login: "someone", type: "User" }, created_at: "2026-01-03T00:00:00Z" });
  github.notify(80);
  assert.equal(await check(), 200);
  assert.equal((await snap()).waiting.count, 1);

  // It isn't time yet.
  github.requests = [];
  await fetch(`${url}/__scheduled`);
  assert.deepEqual(github.requests, []);

  github.down = true;
  assert.notEqual(await check(), 200);
  assert.match((await status()).error, /503/);
  github.down = false;
  assert.equal(await check(), 200);
  assert.ok(lists().length > 2, "a full check follows");
  now = await status();
  assert.deepEqual([now.sure, now.error, now.list.saved], [true, null, 122]);

  const { stdout } = await guichet("1", "status");
  assert.match(stdout, /Saved +122 of them/);
  assert.match(stdout, /Work items +122/);
  assert.match(stdout, /Sure: yes/);

  // The independent check finds what is saved, and what isn't.
  // The first check took a while, and someone called for the user meanwhile.
  db.exec("UPDATE checks SET started_at = started_at - 600 WHERE id = 1");
  const { first } = db.prepare("SELECT min(started_at) AS first FROM checks").get();
  const { last } = db.prepare("SELECT max(saved_at) AS last FROM arrivals").get();
  const record = {
    // It allows 20 minutes to save something, which are over now.
    at: last - 1200,
    list: github.list.map(({ id, updated_at }) => ({ id, updated_at })),
    called: [[1, "Issue", 80, at(first), "mention"]],
    unread: [],
  };
  const good = await compare(record);
  assert.equal(good.code, 0, good.stdout + good.stderr);
  // Moving the first check left a gap, which is another reason not to be sure.
  const doubted = () => now.doubts.some((doubt) => /independent check/.test(doubt));
  now = await status();
  const found = { at: at(last - 1200).replace(".000", ""), missing: 0, late: 0, unread: 0, names: [] };
  assert.deepEqual([doubted(), now.comparison], [false, found]);
  record.list.push({ id: "999", updated_at: at(first) });
  record.called.push([1, "Issue", 999, at(first), "mention"]);
  // Two records say that the same search had too many results.
  const unread = (n) => [`${n} of 1100 results for mentions:someone updated:>=2027-01-0${n}T00:00:00Z`];
  record.unread = unread(1);
  const bad = await compare(record, { ...record, unread: unread(2) });
  assert.equal(bad.code, 1);
  assert.match(bad.stdout, /^thread 999, .* is missing/m);
  assert.match(bad.stdout, /^mention at .* in Issue 999 .* isn't saved/m);
  now = await status();
  const { names } = now.comparison;
  assert.deepEqual([doubted(), now.comparison], [true, { ...found, missing: 2, unread: 1, names }]);
  const call = `the mention of ${at(first)} in example/widget#999`;
  assert.deepEqual(names.toSorted(), ["example/widget#999", call]);
  // GitHub sends nothing about a repository that the user ignores. The list still counts.
  for (const [ignored, missing] of [[true, 1], [false, 2]]) {
    const answers = { "repositories/1/subscription": { subscribed: false, ignored } };
    await compare({ ...record, answers });
    assert.equal((await status()).comparison.missing, missing, `ignored: ${ignored}`);
  }
  // Without an answer from GitHub, the names say less.
  assert.equal((await compare({ ...record, answers: {} })).code, 1);
  assert.ok((await status()).comparison.names.includes("notification 999"));
  // A release has no number that anyone knows.
  const release = {
    repository: { full_name: "example/widget" },
    subject: { type: "Release", url: "https://api.github.com/repos/example/widget/releases/123" },
  };
  await compare({ ...record, answers: { "notifications/threads/999": release } });
  assert.ok((await status()).comparison.names.includes("notification 999 (Release in example/widget)"));
  assert.equal((await compare(record, { ...record, unread: unread(2) })).code, 1);
  const early = await compare({ ...record, at: last + 86400 });
  assert.match(early.stderr, /answered 500: .*in the future/);
  const said = (await guichet("1", "status")).stdout;
  assert.match(said, /Compared +2 missing, 0 late, 1 not checked/);
  assert.ok(said.includes(`something that isn't saved: ${names.join("; ")}.`), said);

  // It doesn't run anymore.
  const dir = await configured();
  const stopped = await run("python3", ["scripts/independent-check", "stop", dir]);
  await rm(dir, { recursive: true });
  assert.equal(stopped.code, 0, stopped.stderr);
  now = await status();
  assert.deepEqual([doubted(), now.comparison], [false, null]);
  assert.doesNotMatch((await guichet("1", "status")).stdout, /Compared/);
});

/** The local D1, past the Worker, which has no way in for this. */
async function database() {
  for await (const file of glob(join(process.env.GUICHET_TEST_STATE, "**/*.sqlite"))) {
    const db = new DatabaseSync(file, { timeout: 5000 });
    if (db.prepare("SELECT 1 FROM sqlite_schema WHERE name = 'catcher'").get()) return db;
    db.close();
  }
  throw new Error("there is no local database");
}

/** Look up records of the independent check. */
async function compare(...records) {
  const dir = await configured();
  // It asks GitHub what is missing. This stands in for `gh`.
  const answers = {
    "repositories/1": { full_name: "example/widget" },
    "notifications/threads/999": {
      repository: { full_name: "example/widget" },
      subject: { type: "Issue", url: "https://api.github.com/repos/example/widget/issues/999" },
    },
  };
  const known = records[0].answers ?? answers;
  const gh = `#!/usr/bin/env python3
import json, sys
found = json.loads(${JSON.stringify(JSON.stringify(known))}).get(sys.argv[-1])
sys.exit(1) if found is None else print(json.dumps(found))
`;
  await writeFile(join(dir, "gh"), gh, { mode: 0o755 });
  const env = { ...process.env, PATH: `${dir}:${process.env.PATH}` };
  try {
    for (const [i, record] of records.entries()) {
      await writeFile(join(dir, `20270104T000000Z-${i}.json`), JSON.stringify(record));
    }
    return await run("scripts/independent-check", ["compare", dir, dir], env);
  } finally {
    await rm(dir, { recursive: true });
  }
}

/** A directory with guichet's settings. */
async function configured(address = url) {
  const dir = await mkdtemp(join(tmpdir(), "guichet-"));
  await writeFile(join(dir, "config.toml"), `url = "${address}"`);
  await writeFile(join(dir, "token"), token, { mode: 0o600 });
  return dir;
}

async function run(program, args, env = process.env) {
  try {
    return { code: 0, ...(await promisify(execFile)(program, args, { env })) };
  } catch (error) {
    return error;
  }
}

/** Run the command the way a session of Claude Code does. */
const guichet = (session, ...args) => guichetAt(url, session, ...args);

async function guichetAt(address, session, ...args) {
  const dir = await configured(address);
  const env = { ...process.env, GUICHET_CONFIG_DIR: dir, CLAUDE_CODE_SESSION_ID: session };
  delete env.CODEX_THREAD_ID;
  try {
    return await run(join(env.CARGO_TARGET_DIR || "target", "debug/guichet"), args, env);
  } finally {
    await rm(dir, { recursive: true });
  }
}

test("two sessions don't get the same work", { skip: !url }, async (t) => {
  const github = new GitHub(0);
  const server = await github.listen(process.env.GUICHET_TEST_GITHUB);
  t.after(() => server.close());

  // GitHub doesn't show it, but the test before this one saved a notification.
  const link = "https://github.com/example/widget/issues/7";
  let run = await guichet("one", "start", link);
  const [started, ...reminder] = run.stdout.split("\n");
  assert.equal(started, `Started example/widget#7. It is yours: ${link}`);
  assert.ok(reminder.includes(`    Fixes ${link}`), run.stdout);
  assert.match((await guichet("one", "start", "example/widget#7")).stdout, /already yours/);
  run = await guichet("two", "start", link);
  assert.doesNotMatch(run.stdout, /Fixes/);
  assert.equal(run.code, 1);
  assert.match(run.stdout, /is taken: claude \(session one\), started/);

  const owner = async () => JSON.parse((await guichet("one", "list", "--json")).stdout)
    .find(o => o.repo === "example/widget" && o.number === 7);
  const id = String((await owner()).claim);
  assert.equal((await guichet("two", "activity", id, "--to", "three")).code, 1);
  assert.equal((await guichet("one", "activity", id, "--to", "three", "--waiting", "review")).code, 0);
  const next = await owner();
  assert.equal(next.waiting, "review");
  assert.equal(next.session, "three");
  assert.equal((await guichet("one", "activity", id, "--to", "three", "--waiting", "review")).code, 0);
  assert.notEqual(next.claim, Number(id));
  assert.equal((await guichet("three", "activity", String(next.claim), "--to", "one")).code, 0);

  // GitHub knows this one, but never sent a notification.
  github.pages = {
    "/repos/example/other/issues/3": { html_url: "https://github.com/example/other/pull/3" },
    "/repos/example/other": { id: 2, full_name: "example/other", private: false },
    "/repos/example/before/issues/3": "https://api.github.com/repos/example/other/issues/3",
  };
  run = await guichet("two", "start", "example/other#3");
  assert.match(run.stdout, /yours: https:\/\/github.com\/example\/other\/pull\/3/);
  run = await guichet("one", "start", "https://github.com/example/before/issues/3");
  assert.match(run.stdout, /^example\/other#3 is taken: claude \(session two\)/);
  assert.ok(github.requests.every((r) => r.method === "GET"));
  run = await guichet("one", "stop", "example/other#3");
  assert.equal(run.code, 1);
  assert.match(run.stdout, /isn't yours: claude \(session two\)/);
  run = await guichet("two", "start", "not a link\nat all");
  assert.match(run.stderr, /^error: .*not a link\\nat all.*\n$/);
  run = await guichet("two", "start", "\nexample/other#4");
  assert.match(run.stderr, /^error: GitHub doesn't show "\\nexample\/other#4" .*\n$/);

  // Also what never sent a notification can be ignored.
  run = await guichet("one", "ignore", "example/before#3");
  assert.match(run.stdout, /^Ignored example\/other#3, /);
  const ignored = async () => JSON.parse((await guichet("one", "inbox", "--json")).stdout).ignored?.rows.map(({ name }) => name);
  assert.deepEqual(await ignored(), ["example/other#3"]);
  assert.match((await guichet("one", "ignore", "--undo", "example/other#3")).stdout, /isn't ignored/);
  assert.equal(await ignored(), undefined);
  assert.match((await guichet("one", "ignore", "example/other#4")).stderr, /can't be ignored/);

  const list = async () => (await guichet("one", "list")).stdout.trim().split("\n");
  assert.equal((await list()).length, 2);
  assert.match((await guichet("two", "start", "--take", link)).stdout, /Started/);
  assert.match((await guichet("two", "stop", link)).stdout, /Stopped: claude \(session two\)/);
  assert.match((await guichet("two", "stop", link)).stdout, /Nobody/);
  assert.match((await list()).join(), /^https:\/\/github.com\/example\/other\/pull\/3 {2}claude/);
  run = await guichet("one", "stop", "--force", "example/other#3");
  assert.match(run.stdout, /Stopped: claude \(session two\)/);

  // An issue is moved while someone works on it.
  await guichet("one", "start", link);
  github.pages["/repos/example/widget/issues/7"] =
    "https://api.github.com/repos/example/other/issues/3";
  run = await guichet("two", "start", link);
  assert.match(run.stdout, /^example\/other#3 is taken: claude \(session one\)/);
  assert.equal((await list()).length, 1);
  assert.match((await guichet("one", "stop", link)).stdout, /Stopped: claude \(session one\)/);
});

test("`guichet inbox` shows what the page shows", { skip: !url }, async (t) => {
  // From the same Worker. The tests before this one left something in the database.
  const seen = JSON.parse((await guichet("one", "inbox", "--json")).stdout);
  const page = await (await fetch(`${signedIn}/`)).text();
  const embedded = JSON.parse(/<script id="initial-data" type="application\/json">([\s\S]*?)<\/script>/.exec(page)[1]);
  assert.equal(seen.headline, /<title>(.*) · guichet</.exec(page)[1]);
  assert.ok(seen.waiting.rows.length > 0);
  assert.deepEqual(seen.waiting.rows.map(({ id }) => id), embedded.waiting.rows.map(({ id }) => id));

  // Every state of the page, as the command prints it.
  let state;
  const server = createServer((request, response) => {
    const isKnown = request.url === "/inbox" && request.headers.authorization === authorization;
    response.writeHead(isKnown ? 200 : 401, { "content-type": "application/json" });
    response.end(JSON.stringify(isKnown ? view(state, NOW, "America/Chicago", SETTINGS) : { error: "no" }));
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => server.close());
  const at = `http://127.0.0.1:${server.address().port}`;
  const unescape = (text) => text.replace(/&#(\d+);/g, (_, code) => String.fromCharCode(code));
  /** Title and address of each row in the SPA snapshot, in CLI print order. */
  const inSnapshot = (snap, all) => {
    const slice = (list) => (list ? (all ? list.rows : list.rows.slice(0, list.more ? list.more.from : list.rows.length)) : []);
    const primary = [
      ...slice(snap.deployments).map((r) => `${r.title} ${r.run}`),
      ...slice(snap.failures).map((r) => `${r.title} ${r.url}`),
      ...slice(snap.security).map((r) => `${r.title} ${r.url}`),
      ...slice(snap.waiting).map((r) => `${r.title} ${r.url}`),
      ...slice(snap.ready).map((r) => `${r.title} ${r.url}`),
      ...slice(snap.unreviewed).map((r) => `${r.title} ${r.url}`),
      ...slice(snap.ci).map((r) => `${r.title} ${r.url}`),
      ...slice(snap.stuck).map((r) => `${r.title} ${r.url}`),
    ];
    if (!all) {
      if (snap.work?.open) primary.push(...snap.work.rows.map((r) => `${r.title} ${r.url}`));
      return primary;
    }
    const extra = [
      ...(snap.done?.rows ?? []),
      ...(snap.unseen?.rows ?? []),
      ...(snap.rest?.rows ?? []),
      ...(snap.parked?.rows ?? []),
      ...(snap.work?.rows ?? []),
      ...(snap.ignored?.rows ?? []),
    ].map((r) => `${r.title} ${r.url}`);
    return [...primary, ...extra];
  };
  /** The same of what the command printed. */
  const printed = (stdout) =>
    [...stdout.matchAll(/^ {2}(\S.*)\n(?: {4}.*\n)*? {4}(https:\S+)$/gm)]
      .map(([, title, link]) => `${title.replace(/^(Never answered|Replied after you|Wrote on your pull request|Wrote after it was closed|(Severity \w+|No severity yet), [\w ]+): /, "")} ${link}`);
  for (const [name, row] of Object.entries(STATES)) {
    state = row;
    const html = render(row, NOW, "America/Chicago", "n", SETTINGS);
    const snap = JSON.parse(/<script id="initial-data" type="application\/json">([\s\S]*?)<\/script>/.exec(html)[1]);
    for (const [args, all] of [[["--all"], true], [[], false]]) {
      const { code, stdout } = await guichetAt(at, "one", "inbox", ...args);
      assert.equal(code, 0, name);
      assert.ok(stdout.includes(`\n${unescape(/<title>(.*) · guichet</.exec(html)[1])}\n`), name);
      assert.deepEqual(printed(stdout), inSnapshot(snap, all), `${name} ${args}`);
      for (const why of view(row, NOW, "America/Chicago", SETTINGS).doubt?.reasons ?? []) assert.ok(stdout.includes(why), name);
    }
  }
});

test("nobody gets in without a token or a login", { skip: !url }, async () => {
  const get = async (base, path, headers) => (await fetch(base + path, { headers })).status;
  for (const headers of [{}, { authorization }, { "cf-access-jwt-assertion": "x.y.z" }]) {
    assert.equal(await get(url, "/", headers), 401);
    assert.equal(await get(url, "/ship", headers), 401);
    assert.equal(await get(url, "/agents", headers), 401);
    assert.equal(await get(url, "/settings", headers), 401);
    assert.equal(await get(url, "/ui/inbox", headers), 401);
    assert.equal(await get(url, "/ui/ws", headers), 401);
    assert.equal(await get(url, "/app.js", headers), 401);
    assert.equal(await get(url, "/preview/report", headers), 401);
    assert.equal(await get(url, "/ship/example/widget/7", headers), 401);
    assert.equal(await get(url, "/ui/activity", headers), 401);
    assert.equal(await get(url, "/ui/sync", headers), 401);
    assert.equal(await get(url, "/ui/ship/example/widget/7", headers), 401);
    assert.equal(await get(url, "/syntax.js", headers), 401);
    assert.equal(await get(url, "/activity", headers), 401);
    assert.equal(await get(url, "/sync", headers), 401);
    assert.equal(await get(url, "/favicon.svg", headers), 401);
    assert.equal(await get(url, "/favicon.svg?badge=both", headers), 401);
    for (const path of ["/activity/preview", "/merge/plan", "/merge/auto", "/merge/now"]) {
      assert.equal((await fetch(url + path, { method: "POST", headers, body: "{}" })).status, 401);
    }
  }
  const preview = (origin, body) => fetch(signedIn + "/activity/preview", { method: "POST", headers: { origin }, body });
  assert.equal((await preview("https://example.org", "https://github.com/example/app/issues/1")).status, 403);
  assert.equal((await preview(signedIn, "https://example.org/example/app/issues/1")).status, 400);
  // WebSocket upgrades require Cloudflare Access, same-origin and an upgrade header.
  assert.equal((await connectWs(`${url}/ui/ws`, { origin: new URL(url).origin })).status, 401);
  assert.equal((await connectWs(`${signedIn}/ui/ws`, { origin: "https://example.org" })).status, 403);
  assert.equal(
    (await fetch(`${signedIn}/ui/ws`, { headers: { origin: new URL(signedIn).origin, "sec-fetch-site": "same-origin" } })).status,
    426,
  );
  assert.equal(await get(signedIn, "/syntax.js"), 200);
  const favicon = await fetch(`${signedIn}/favicon.svg`);
  assert.equal(favicon.status, 200);
  assert.match(favicon.headers.get("content-type"), /^image\/svg\+xml/);
  assert.equal(favicon.headers.get("x-content-type-options"), "nosniff");
  assert.equal(favicon.headers.get("content-security-policy"), "default-src 'none'; style-src 'unsafe-inline'");
  assert.equal(await favicon.text(), FAVICON_SVG);
  for (const [badge, expected] of [
    ["inbox", faviconSvg({ inbox: true })],
    ["ready", faviconSvg({ ready: true })],
    ["both", faviconSvg({ inbox: true, ready: true })],
    ["unknown", FAVICON_SVG],
  ]) {
    const res = await fetch(`${signedIn}/favicon.svg?badge=${badge}`);
    assert.equal(res.status, 200);
    assert.match(res.headers.get("content-type"), /^image\/svg\+xml/);
    assert.equal(await res.text(), expected);
  }
  for (const base of [url, signedIn]) {
    for (const headers of [{}, { authorization: "Bearer wrong" }, { authorization: "Bearer" }]) {
      for (const path of ["/status", "/list", "/inbox"]) assert.equal(await get(base, path, headers), 401);
      for (const path of ["/saved", "/compared", "/run", "/pr", "/report-revision", "/report", "/read", "/start", "/stop", "/done", ...(base === url ? ["/nothing-to-do", "/undo", "/failure-done", "/undo-failure", "/ignore", "/unignore", "/park", "/unpark", "/hide", "/unhide"] : [])]) {
        const answer = await fetch(base + path, { method: "POST", body: "[]", headers });
        assert.equal(answer.status, 401);
      }
    }
  }
  // The token doesn't open the database itself.
  const body = JSON.stringify([{ sql: "SELECT 1", params: [] }]);
  const batch = await fetch(`${url}/batch`, { method: "POST", headers: { authorization }, body });
  assert.equal(batch.status, 401);
  const page = await fetch(`${signedIn}/`);
  assert.equal(page.status, 200);
  for (const path of ["/ship", "/agents", "/settings"]) assert.equal(await get(signedIn, path), 200);
  const uiInbox = await fetch(`${signedIn}/ui/inbox`);
  assert.equal(uiInbox.status, 200);
  assert.match(uiInbox.headers.get("content-type"), /^application\/json/);
  assert.equal(await get(signedIn, "/ui/sync"), 200);
  assert.equal(await get(signedIn, "/ui/activity"), 503);
  for (const [base, status] of [[url, 401], [signedIn, 200]]) assert.equal(await get(base, "/app.js"), status);
  const app = await fetch(`${signedIn}/app.js`);
  assert.equal(await app.text(), await readFile("worker/build/app.txt", "utf8"));
  assert.match(app.headers.get("content-type"), /^text\/javascript/);
  assert.match(page.headers.get("content-security-policy"), /default-src 'none'/);
  // The first test left a report in the database.
  const embedded = (html) => JSON.parse(/<script id="initial-data" type="application\/json">([\s\S]*?)<\/script>/.exec(html)[1]);
  const initial = embedded(await page.text());
  assert.ok(initial.proof.facts.some((f) => /GitHub lists 122 threads, and all of them are saved/.test(f.text)));
  assert.equal(initial.work, null);
  await guichet("one", "start", "example/widget#8");
  const claimed = embedded(await (await fetch(`${signedIn}/`)).text());
  assert.equal(claimed.work?.text, "1 being worked on");
  assert.equal(claimed.work.rows[0].name, "example/widget#8");
  assert.match(claimed.work.rows[0].meta, /^claude/);
  await guichet("one", "stop", "example/widget#8");
});

test("WebSocket pushes live updates for CLI mutations and taps", { skip: !signedIn }, async (t) => {
  const ws = await connectWs(`${signedIn}/ui/ws`, { origin: new URL(signedIn).origin });
  assert.equal(ws.status, 101);
  t.after(() => ws.close());

  // Cloudflare WebSocket Hibernation auto-responds to ping frames.
  ws.send("ping");
  assert.equal(await ws.next(), "pong");

  // Mutating CLI command pushes inbox invalidation immediately.
  const start = await guichetAt(signedIn, "ws-one", "start", "https://github.com/example/widget/issues/7");
  assert.equal(start.code, 0, start.stderr);
  const fromStart = JSON.parse(await ws.next());
  assert.equal(fromStart.type, "changed");
  assert.deepEqual(fromStart.topics, ["inbox"]);

  const stop = await guichetAt(signedIn, "ws-one", "stop", "https://github.com/example/widget/issues/7");
  assert.equal(stop.code, 0, stop.stderr);
  const fromStop = JSON.parse(await ws.next());
  assert.deepEqual(fromStop.topics, ["inbox"]);

  // Browser tap includes x-guichet-tab so the initiating tab skips a redundant fetch.
  const tap = await fetch(`${signedIn}/undo`, {
    method: "POST",
    headers: {
      origin: new URL(signedIn).origin,
      "sec-fetch-site": "same-origin",
      "x-guichet-tab": "tab-self-1",
      "content-type": "application/x-www-form-urlencoded",
      accept: "application/json",
    },
    body: "item=999999",
  });
  assert.equal(tap.status, 200);
  const fromTap = JSON.parse(await ws.next());
  assert.deepEqual(fromTap.topics, ["inbox"]);
  assert.equal(fromTap.source, "tab-self-1");
});

const program = findBrowser();
const noBrowser = !program && !process.env.CI && "there is no Chrome or Chromium; set GUICHET_TEST_BROWSER";

test("the buttons work in a browser", { skip: !url || noBrowser }, async (t) => {
  const browser = await open(program);
  t.after(() => browser.close());
  // The first test left something that waits.
  const { run, until } = await browser.tab(signedIn);
  await run("window.same = true");
  const press = `document.querySelector(".row.wait button").click()`;
  await until(`document.querySelector(".row.wait button")?.textContent.trim() === "Done"`);
  await run(press);
  const undo = `document.querySelector(".toast-undo")`;
  await until(`!!${undo}`);
  await run(`${undo}.click()`);
  await until(`document.querySelector(".row.wait button")?.textContent.trim() === "Done"`);
  assert.equal(await run("window.same"), true, "the page wasn't loaded again");
});

test("the sample report fills its own page and simulates a new push", { skip: !url || noBrowser }, async (t) => {
  const browser = await open(program);
  t.after(() => browser.close());
  const { run, until } = await browser.tab(`${signedIn}/preview/report`, { width: 1440 });
  await until('document.querySelector("#push")?.hidden === false');
  assert.equal(await run('document.querySelector("main").offsetWidth'), await run("document.documentElement.clientWidth"));
  assert.equal(await run('document.querySelector("dialog, form")'), null);
  await run('document.querySelector("[data-merge]").click()');
  assert.equal(await run('document.querySelector("#confirm:disabled").checkVisibility()'), true);
  await run('document.getElementById("push").click()');
  assert.equal(await run('document.querySelectorAll("[data-merge]:disabled").length'), 1);
  assert.match(await run('document.getElementById("simulation").textContent'), /out of date/);
  await run('document.getElementById("push").click()');
  assert.equal(await run('document.querySelectorAll("[data-merge]:enabled").length'), 1);
});

test("a provider can withdraw only its own work and cannot read the inbox or history", { skip: !url }, async () => {
  const key = "Bearer made-up-fleet-key";
  const work = { id: "disk/482", resource: "oak", kind: "disk-pressure", seq: 1, state: "open", title: "Low disk space" };
  const send = (patch, provider = "fleet", auth = key) => fetch(`${url}/integrations/v1/work`, {
    method: "POST", headers: { authorization: auth, "x-guichet-provider": provider },
    body: JSON.stringify({ ...work, ...patch }),
  }).then(r => r.status);
  const history = `${url}/integrations/v1/history`;
  const get = path => fetch(path, { headers: { authorization } }).then(r => r.json());
  const active = async () => (await get(`${url}/inbox`)).incidents.rows;
  assert.equal(await send({}, "monitor"), 401);
  assert.equal(await send({}, "fleet", authorization), 401);
  for (const path of [history, `${url}/inbox`]) {
    assert.equal((await fetch(path, { headers: { authorization: key } })).status, 401);
  }
  assert.equal(await send({ provider: "other" }), 400);
  assert.equal(await send({ delay: 0 }), 400);
  assert.equal(await send({ seq: -1 }), 400);
  assert.equal(await send({ title: "one\ntwo" }), 400);
  assert.equal(await send({}), 200);
  assert.equal(await send({}), 200);
  assert.equal(await send({ title: "Different" }), 409);
  const [shown] = await active();
  assert.match((await guichet("one", "inbox")).stdout, /Open incidents\n  Low disk space/);
  assert.equal(shown.provider, "fleet");
  assert.equal(shown.title, work.title);
  const page = await fetch(`${signedIn}/ui/inbox`).then(r => r.json());
  assert.equal(page.hasIncidents, true);
  assert.equal(page.incidents.rows[0].item, shown.item);
  const monitor = patch => send(patch, "monitor", "Bearer made-up-monitor-key");
  assert.equal(await monitor({}), 200);
  assert.deepEqual((await active()).map(it => it.provider), ["fleet"]);
  assert.equal(await monitor({ seq: 2, state: "cancelled" }), 200);
  assert.deepEqual((await active()).map(it => it.provider), ["fleet"]);
  assert.equal(await send({ seq: 2, state: "cancelled", title: "Recovered" }), 200);
  assert.equal(await send({}), 409);
  assert.deepEqual(await active(), []);
  assert.equal((await fetch(`${url}/ui/incidents`)).status, 401);
  const events = await get(history);
  assert.deepEqual(await fetch(`${signedIn}/ui/incidents`).then(r => r.json()), events);
  assert.deepEqual(events.map(row => row.state), ["cancelled", "cancelled", "open", "open"]);
  assert.deepEqual(await get(`${history}?before=${events[0].event}`), events.slice(1));
});

test("agents discover, claim and escalate incidents without resolving them", { skip: !url }, async () => {
  const key = "Bearer made-up-fleet-key";
  const send = async (kind, state = "open") => {
    const res = await fetch(url + "/integrations/v1/work", {
      method: "POST", headers: { authorization: key, "x-guichet-provider": "fleet" },
      body: JSON.stringify({ id: kind, resource: "oak", kind, state, seq: state === "open" ? 1 : 2, title: "Untrusted title" }),
    });
    assert.equal(res.status, 200);
  };
  const available = async () => JSON.parse((await guichet("one", "inbox", "--agent", "--json")).stdout).rows;
  const inbox = async () => (await fetch(url + "/inbox", { headers: { authorization } }).then(r => r.json())).incidents.rows;
  const act = async (session, id, ...args) => (await guichet(session, "incident", String(id), ...args)).code;
  assert.equal((await fetch(url + "/agent-inbox", { headers: { authorization: key } })).status, 401);
  assert.equal((await fetch(url + "/incident", { method: "POST", headers: { authorization: key }, body: "{}" })).status, 401);
  await send("capacity");
  assert.deepEqual(await inbox(), []);
  const [work] = await available();
  assert.equal(work.title, undefined);
  assert.equal(work.kind, "capacity");
  assert.equal((await guichet("one", "inbox", "--agent")).stdout.trim(),
    `${work.item}  fleet  oak  capacity  until ${work.agent_until}`);
  const anonymous = await guichet("", "incident", String(work.item), "claim");
  assert.equal(anonymous.code, 1);
  assert.match(anonymous.stderr, /CODEX_THREAD_ID/);
  assert.doesNotMatch(anonymous.stderr, /--agent/);
  assert.deepEqual(await available(), [work]);
  assert.equal(await act("one", work.item, "claim"), 0);
  assert.equal(await act("two", work.item, "claim"), 1);
  assert.deepEqual(await available(), []);
  assert.equal(await act("one", work.item, "progress", "--note", "Checking"), 0);
  assert.equal(await act("one", work.item, "escalated", "--note", "Needs help"), 0);
  assert.match((await inbox())[0].meta, /escalated.*Needs help/);
  await send("capacity", "resolved");
  await send("shared");
  const [shared] = await available();
  assert.equal((await inbox())[0].item, shared.item);
  assert.equal(await act("one", shared.item, "claim"), 0);
  assert.equal(await act("one", shared.item, "check"), 0);
  await send("shared", "cancelled");
  assert.equal(await act("one", shared.item, "check"), 1);
  assert.deepEqual(await inbox(), []);
});

test("build writers can only publish their own snapshots", { skip: !url }, async () => {
  const key = "Bearer made-up-build-key";
  const path = "/integrations/v1/builds";
  const build = { id: "run-1", repo: "example/widget", seq: 1, state: "running", task: "test" };
  const send = (patch, auth = key, provider = "forge", route = path) => fetch(url + route, {
    method: "POST", headers: { authorization: auth, "x-guichet-provider": provider },
    body: JSON.stringify({ ...build, ...patch }),
  }).then(r => r.status);
  const read = (base, route, auth) => fetch(base + route, { headers: { authorization: auth } });
  assert.equal(await send({}, authorization), 401);
  assert.equal(await send({}, "Bearer made-up-fleet-key", "fleet"), 401);
  assert.equal(await send({}, key, "forge", "/integrations/v1/work"), 401);
  assert.equal((await read(url, path, key)).status, 401);
  assert.equal((await read(url, "/ui/builds", authorization)).status, 401);
  for (const patch of [{ provider: "other" }, { state: "unknown" }, { summary: "two\nlines" },
    { url: "http://example.org" }, { logs: "https://secret@example.org" },
    { artifacts: [{ name: "test", url: "javascript:void(0)" }] }]) assert.equal(await send(patch), 400);
  assert.equal(await send({}), 200);
  const end = { seq: 2, state: "succeeded", logs: "https://ci.example.org/log",
    artifacts: [{ name: "Results", url: "https://ci.example.org/results" }] };
  assert.equal(await send(end), 200);
  assert.equal(await send(end), 200);
  assert.equal(await send({}), 409);
  assert.equal(await send({ seq: 3 }), 409);
  const data = await (await read(url, path, authorization)).json();
  const { queues, ...shown } = await (await read(signedIn, "/ui/builds", key)).json();
  assert.deepEqual(data, shown);
  assert.equal(queues.configured, false);
  assert.equal(data.rows[0].provider, "forge");
  assert.deepEqual(data.rows[0].build, { ...build, ...end });
  assert.equal((await read(url, "/builds", key)).status, 401);
  assert.equal((await read(signedIn, "/builds", key)).status, 200);
  assert.deepEqual(JSON.parse((await guichet("one", "builds", "--json")).stdout), data);
  assert.match((await guichet("one", "builds")).stdout, /example\/widget  test  succeeded  forge\/run-1[\s\S]+Results/);
});

test("approval providers own immutable requests and cannot decide native ones", { skip: !url }, async () => {
  const path = url + "/integrations/v1/approvals";
  const headers = { authorization: "Bearer made-up-gate-key", "x-guichet-provider": "gate" };
  const send = (data, h = headers) => fetch(path, { method: "POST", headers: h, body: JSON.stringify(data) });
  const id = "release-1";
  const request = { id, title: "Publish", target: "sha256:1234", risk: "high", mode: "native",
    summary: "Release widget", expires: Math.floor(Date.now() / 1000) + 600 };
  assert.equal((await send(request, { authorization })).status, 401);
  assert.equal((await send(request, { authorization: "Bearer made-up-build-key", "x-guichet-provider": "forge" })).status, 401);
  for (const patch of [{ mode: "external" }, { url: "https://other.example.org" }, { expires: 1 },
    { title: "hidden\u202etext" }, { state: "approved" }]) assert.equal((await send({ ...request, ...patch })).status, 400);
  const created = await send(request);
  assert.equal(created.status, 200);
  const stored = (await created.json()).request;
  assert.equal((await send(request)).status, 200);
  assert.equal((await send({ ...request, target: "changed" })).status, 409);
  assert.equal((await send({ id, state: "approved" })).status, 400);
  assert.equal((await send({ id, state: "cancelled" })).status, 200);
  assert.equal((await (await fetch(path + "?id=" + id, { headers })).json()).state, "cancelled");
  assert.equal((await send({ id: "late", state: "superseded" })).status, 200);
  assert.equal((await send({ ...request, id: "late" })).status, 409);
  const past = { ...request, id: "retry", expires: 1 };
  const { providerApproval } = await import("./src/approvals.js");
  const delayed = new Request("https://desk.example.org", {
    method: "POST", headers: { "content-length": String(JSON.stringify(past).length) }, body: JSON.stringify(past),
  });
  const outcome = await providerApproval(delayed, { name: "gate" }, async op => {
    assert.equal(op.op, "get");
    return { request: JSON.stringify({ ...stored, id: past.id, expires: past.expires }), state: "expired" };
  }, (status, body) => [status, body.state]);
  assert.deepEqual(outcome, [200, "expired"]);
  const external = { ...request, id: "external", mode: "external", url: "https://gate.example.org/review" };
  assert.equal((await send(external)).status, 200);
  for (const approval_origin of [undefined, "https://replacement.example.org"]) {
    const body = JSON.stringify({ id: external.id, state: "approved" });
    const decision = new Request("https://desk.example.org", {
      method: "POST", headers: { "content-length": String(body.length) }, body,
    });
    const retry = state => providerApproval(decision.clone(), { name: "gate", approval_origin }, async op => {
      assert.equal(op.op, "get");
      return { request: JSON.stringify(external), state };
    }, status => status);
    assert.equal(await retry("pending"), 403);
    assert.equal(await retry("approved"), 200);
    assert.equal(await retry("denied"), 409);
  }
  assert.equal((await send({ id: external.id, state: "approved" })).status, 200);
  assert.equal((await send({ id: external.id, state: "cancelled" })).status, 409);
});

test("dashboard passkey binds a batch and signs only still pending requests", { skip: !signedIn }, async () => {
  const { credential } = await import("./software-passkey.mjs");
  const { jwtVerify, importJWK } = await import("jose");
  const origin = signedIn.replace("127.0.0.1", "localhost");
  const path = origin + "/ui/approvals";
  const post = (body, extra) => fetch(path, {
    method: "POST", body: JSON.stringify(body),
    headers: { "sec-fetch-site": "same-origin", origin, "content-type": "application/json", ...extra },
  });
  const start = async data => {
    const response = await post({ action: "start", ...data });
    assert.equal(response.status, 200);
    return response.json();
  };
  const enroll = { decision: "enroll", code: "made-up-dashboard-enrollment-secret" };
  assert.equal((await post({ action: "start", ...enroll }, { origin: url })).status, 403);
  assert.equal((await post({ action: "start", decision: "enroll" })).status, 422);
  const add = await start(enroll);
  const finish = ({ id, options }, register = false, flags = 5) =>
    ({ action: "finish", id, credential: credential(origin, options, register, flags) });
  assert.equal((await post(finish(add, true))).status, 200);
  assert.equal((await post({ action: "start", ...enroll })).status, 422);
  const headers = { authorization: "Bearer made-up-gate-key", "x-guichet-provider": "gate" };
  const api = url + "/integrations/v1/approvals";
  const send = body => fetch(api, { method: "POST", headers, body: JSON.stringify(body) });
  const read = id => fetch(api + "?id=" + id, { headers }).then(r => r.json());
  const items = [];
  for (const id of ["first", "second", "third"]) {
    const request = { id, mode: "native", title: "Publish", summary: "Release widget",
      target: "sha256:" + id, risk: "high", expires: Math.floor(Date.now() / 1000) + 600 };
    assert.equal((await send(request)).status, 200);
    items.push({ provider: "gate", request });
  }
  assert.match((await guichet("one", "approvals")).stdout, /gate\/first/);
  assert.equal((await fetch(signedIn + "/approvals")).status, 200);
  assert.equal((await fetch(url + "/approvals")).status, 401);
  const batch = { decision: "approved", items };
  assert.equal((await post({ action: "start", ...batch, items: [items[0], items[0]] })).status, 422);
  const invalid = finish(await start(batch), false, 1);
  assert.equal((await post(invalid)).status, 422);
  const prompt = await start(batch);
  assert.equal((await send({ id: "second", state: "superseded" })).status, 200);
  const confirm = finish(prompt);
  const outcome = await post(confirm);
  assert.equal(outcome.status, 200);
  assert.deepEqual((await outcome.json()).results.map(r => r.state), ["approved", "skipped", "approved"]);
  assert.equal((await post(confirm)).status, 422);
  assert.equal((await read("second")).receipt, null);
  const { verifyApproval } = await import("../examples/verify-approval.mjs");
  const publicJwk = JSON.parse(process.env.GUICHET_TEST_VERIFIER);
  const key = await importJWK(publicJwk, "ES256");
  for (const { request } of [items[0], items[2]]) {
    const { receipt } = await read(request.id);
    const { payload } = await jwtVerify(receipt, key, { algorithms: ["ES256"], issuer: origin,
      audience: "gate", subject: request.id, typ: "guichet-approval+jwt" });
    const expected = { publicJwk, issuer: origin, provider: "gate", request, receipt };
    assert.equal(verifyApproval(expected), "approved");
    assert.throws(() => verifyApproval({ ...expected, provider: "other" }));
    assert.throws(() => verifyApproval({ ...expected, request: { ...request, target: "changed" } }));
    assert.deepEqual(payload.request, request);
    assert.equal(payload.decision, "approved");
  }

  const denied = { ...items[0].request, id: "deny" };
  assert.equal((await send(denied)).status, 200);
  const deny = { decision: "denied", items: [{ provider: "gate", request: denied }] };
  const old = await start(deny);
  const latest = await start(deny);
  assert.equal((await post(finish(old))).status, 422);
  assert.equal((await post({ ...finish(latest), decision: "approved" })).status, 422);
  assert.equal((await post(finish(latest))).status, 200);
  const { receipt } = await read(denied.id);
  assert.equal((await jwtVerify(receipt, key)).payload.decision, "denied");
  const history = JSON.parse((await guichet("one", "approvals", "--history", "--json")).stdout);
  assert.ok(history.rows.some(row => row.id === denied.id && row.state === "denied"));
});
