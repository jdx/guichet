// Tests of the Worker. `mise run test-worker` runs them.

import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { glob, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import { promisify } from "node:util";
import { GitHub } from "./github.mjs";
import { approvalPage, doubts, render, stuckHours } from "./src/page.js";

const NOW = 1_800_000_000;
const at = (seconds) => new Date(seconds * 1000).toISOString();

function row(change = {}, status = {}) {
  return {
    report: JSON.stringify({
      status: {
        doubts: [],
        list: { at: at(NOW - 600), counted: 120, saved: 120 },
        saved: { arrivals: 130, threads: 121, subjects: 119, unrecognized: 2, unlisted: 1 },
        gaps: [],
        first_check: at(NOW - 86400),
        ...status,
      },
      longest_without_check: 300,
      longest_without_list: 2700,
      longest_without_comparison: 43200,
    }),
    current: 1,
    last_check: NOW - 30,
    error: null,
    ...change,
  };
}

test("a fresh report without doubts is sure", () => {
  assert.deepEqual(doubts(row(), NOW), []);
  const html = render(row(), NOW, "America/Chicago", "n");
  assert.match(html, /<title>Sure/);
  assert.match(html, /<dt>Missing<\/dt><dd>0</);
});

test("the page never claims more than it knows", () => {
  const why = (r, now = NOW) => doubts(r, now).join(" ");
  assert.match(why({}), /hasn't read the list/);
  assert.match(why(row({ last_check: NOW - 301 })), /last successful check was 5 minutes ago/);
  assert.match(why(row({ last_check: null })), /last successful check/);
  assert.match(why(row({ current: 0 })), /didn't get the result/);
  assert.match(why(row({ last_check: NOW + 2100 }), NOW + 2101), /complete read of the list was 45/);
  assert.match(why(row({}, { doubts: ["Nothing was checked."] })), /Nothing was checked/);
  assert.match(render({}, NOW, undefined, "n"), /<title>Not sure/);
});

test("the page shows what is being worked on", () => {
  assert.match(render(row({ work: [] }), NOW, undefined, "n"), /Nobody has claimed anything/);
  const work = [
    {
      name: "example/widget#7",
      url: "https://github.com/example/widget/issues/7",
      by: { agent: "claude", session: "one<two" },
      since: at(NOW - 7200),
    },
    { name: "x", url: '"><script>', by: { agent: "<script>", session: "" }, since: at(NOW) },
  ];
  const html = render(row({ work }), NOW, undefined, "n");
  assert.match(html, /<a href="https:[^"]+\/issues\/7">example\/widget#7<\/a><br>claude, started 2 hours/);
  assert.match(html, /one&#60;two/);
  assert.ok(!html.includes("<script"));
});

test("the page shows who is waiting, and what it doesn't know", () => {
  const html = (waiting) => render(row({ waiting }), NOW, undefined, "n");
  assert.match(html({ items: [], behind: 0, unknown: 0 }), /Waiting for you<\/h2>\s*<p>Nobody/);
  const item = {
    id: 3,
    done: false,
    name: "example/widget#7",
    url: "https://github.com/example/widget/issues/7",
    title: "<b>Help</b>",
    by: "someone",
    since: at(NOW - 7200),
    closed: false,
    answered: false,
  };
  const items = [item, { ...item, answered: true }, { ...item, title: null, closed: true }];
  const page = html({ items, behind: 1, unknown: 2 });
  assert.match(page, /Waiting for you \(3\)/);
  assert.match(page, /issues\/7">&#60;b&#62;Help/);
  assert.match(page, /#7 · someone wrote 2 hours ago · never answered/);
  assert.match(page, /· answered before/);
  assert.match(html({ items: [{ ...item, answered: null }] }), /wrote 2 hours ago<\/small>/);
  const fields = `<input type="hidden" name="item" value="3"><input type="hidden" name="until" value="${NOW - 7200}">`;
  assert.ok(page.includes(`action="/nothing-to-do">${fields}<button>Nothing to do<`));
  const done = html({ items: [item, { ...item, done: true }] });
  assert.match(done, /Waiting for you \(1\)/);
  assert.match(done, /Taken off the list: &#60;b&#62;Help/);
  assert.ok(done.includes(`action="/undo">${fields}<button>Undo<`));
  assert.match(page, /issues\/7">example\/widget#7<.*· it was closed/);
  assert.match(page, /may be incomplete. guichet still has to look at 1 item\. .* 2 items on GitHub/);
});

/** Every link, wherever it goes, so that an unexpected one is noticed. */
const links = (page) => [...page.matchAll(/href="([^"]*)"/g)].map(([, link]) => link);

test("the page links to where pull requests are approved", () => {
  const by = { agent: "claude" };
  const item = (repo, path) => ({ name: "x", url: `https://github.com/${repo}/${path}`, by, since: at(NOW) });
  const work = [item("example/widget", "pull/7"), item("example/widget", "issues/8"), item("example/other", "pull/9")];
  const person = { ...item("Example/Widget", "pull/5"), by: "someone" };
  const items = [person, { ...person, url: "https://github.com/example/widget/pull/6", closed: true }];
  const html = (setting) => render(row({ work, waiting: { items } }), NOW, undefined, "n", { APPROVALS: setting });
  const github = "https://github.com/";
  const confirm = "https://approve.example/confirm?pr=https%3A%2F%2Fgithub.com%2F";

  assert.deepEqual(links(html("https://approve.example/ example/widget, example/gadget")), [
    "https://approve.example/",
    `${github}Example/Widget/pull/5`,
    `${confirm}Example%2FWidget%2Fpull%2F5`,
    `${github}example/widget/pull/6`,
    `${github}example/widget/pull/7`,
    `${confirm}example%2Fwidget%2Fpull%2F7`,
    `${github}example/widget/issues/8`,
    `${github}example/other/pull/9`,
  ]);
  const without = [...items, ...work].map(({ url }) => url);
  assert.deepEqual(links(html(undefined)), without);
  // Without the setting, the page is as before.
  for (const none of [undefined, "", " "]) assert.doesNotMatch(html(none), /pprove|APPROVALS/);
  // A wrong one is said, and never becomes a link.
  for (const wrong of ["example/widget", "javascript:alert(1) example/widget", "http://approve.example example/widget"]) {
    assert.match(html(wrong), /APPROVALS doesn&#39;t start with an https address/);
    assert.deepEqual(links(html(wrong)), without);
    assert.ok(!html(wrong).includes("javascript:"));
  }
  assert.equal(approvalPage("https://approve.example").link("https://github.com/example/widget/pull/7"), undefined);
});

test("the page shows which pull requests are ready and stuck", () => {
  const html = (pulls, settings) => render(row({ pulls }), NOW, undefined, "n", settings);
  const pull = (number, state, why, change) => ({
    name: `example/widget#${number}`,
    url: `https://github.com/example/widget/pull/${number}`,
    title: "<b>Fix</b>",
    state,
    why,
    updated: at(NOW - 18000),
    approved: false,
    onto: null,
    ...change,
  });
  const some = {
    ready: [pull(1, "ready", []), pull(2, "ready", [], { approved: true, onto: "<i>" })],
    stuck: [pull(3, "settled", ["failed: <u>", "it has a conflict"])],
    rest: [pull(4, "settling", ["a bot is still reviewing"])],
    searched: at(NOW - 60),
    partial: false,
    behind: 0,
  };
  const page = html(some, { APPROVALS: "https://approve.example example/widget" });
  assert.match(page, /Ready to merge \(2\)/);
  assert.match(page, /pull\/1">&#60;b&#62;Fix.*confirm\?pr=[^"]*pull%2F1">Approve<.*#1 · changed 5 hours ago</);
  assert.match(page, /#2 · changed 5 hours ago · goes into &#60;i&#62; · approved</);
  // One that is approved, or isn't ready, has no link to approve it.
  const all = [1, 2, 3, 4].map((number) => `https://github.com/example/widget/pull/${number}`);
  const confirm = "https://approve.example/confirm?pr=https%3A%2F%2Fgithub.com%2Fexample%2Fwidget%2Fpull%2F1";
  assert.deepEqual(links(page), ["https://approve.example/", all[0], confirm, ...all.slice(1)]);
  assert.deepEqual(links(html(some, { APPROVALS: "https://approve.example example/other" })), [
    "https://approve.example/",
    ...all,
  ]);
  for (const none of [undefined, "", "http://approve.example example/widget", "javascript:alert(1) example/widget"]) {
    assert.deepEqual(links(html(some, { APPROVALS: none })), all);
  }
  assert.match(page, /Stuck \(1\)/);
  assert.match(page, /changed for 4 hours/);
  assert.match(page, /#3 · changed 5 hours ago · settled<\/small><br><small>failed: &#60;u&#62; · it has a conflict/);
  assert.match(page, /<summary>1 other pull request<\/summary>.*#4 .* · settling<.*a bot is still reviewing/);

  // It says what it can't see.
  assert.match(page, /can't see pull requests in private repositories\.</);
  assert.match(html({ ...some, partial: true, behind: 2 }), /Some may be missing: the last search was 1 minute ago\. It still has to look at 2 pull requests/);
  for (const none of [undefined, { ...some, ready: [], stuck: [], searched: null, partial: true }]) {
    assert.match(html(none), /It hasn't searched for yours yet\.<\/small><\/p>\s*<p>None\.</);
  }

  assert.match(html(some, { STUCK_HOURS: "1" }), /changed for 1 hour\./);
  assert.deepEqual([undefined, "", " 12 ", "0"].map((s) => stuckHours(s).hours), [4, 4, 12, 0]);
  for (const wrong of ["soon", "-1", "1e9", "0.5"]) {
    assert.match(html(some, { STUCK_HOURS: wrong }), /changed for 4 hours[^]*STUCK_HOURS isn&#39;t a whole number/);
  }
});

test("the page shows the independent check once it has run", () => {
  const html = (comparison) => render(row({}, { comparison }), NOW, undefined, "n");
  for (const none of [undefined, null]) assert.doesNotMatch(html(none), /ndependent check/);
  const found = { at: at(NOW - 7200), missing: 0, late: 0, unread: 0 };
  assert.match(html(found), /<dt>Independent check<\/dt><dd>nothing missing, 2 hours ago</);
  assert.match(html({ ...found, missing: 2, late: 1, unread: 3 }), /2 missing, 1 late, 3 not checked/);
  assert.doesNotMatch(html(found), /overdue/);
  assert.match(html({ ...found, at: at(NOW - 43201) }), /overdue. It last ran 12 hours ago/);
});

test("text from outside stays text", () => {
  const html = render(row({ error: "<script>alert('x')</script>" }), NOW, undefined, "n");
  assert.ok(!html.includes("<script"));
  assert.match(html, /&#60;script&#62;/);
});

const url = process.env.GUICHET_TEST_URL;
const signedIn = process.env.GUICHET_TEST_SIGNED_IN_URL;
const token = process.env.GUICHET_TEST_TOKEN;
const authorization = `Bearer ${token}`;

test("the Worker checks GitHub by itself", { skip: !url }, async (t) => {
  const github = new GitHub(120);
  github.pages["/user"] = { login: "me", type: "User" };
  const lists = () => github.requests.filter((r) => r.path === "/notifications");
  const server = await github.listen(process.env.GUICHET_TEST_GITHUB_PORT);
  t.after(() => server.close());

  // Cloudflare starts it every minute, and it isn't always time for a check.
  const check = async () => {
    db.exec("UPDATE catcher SET next_at = 0");
    github.requests = [];
    return (await fetch(`${url}/__scheduled`)).status;
  };
  const status = async () => (await fetch(`${url}/status`, { headers: { authorization } })).json();

  assert.equal((await status()).sure, false);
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
    base: { ref: "main", repo: { id: 7, full_name: "example/quiet", default_branch: "main" } },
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
  db.exec("UPDATE pull_search SET next_at = 0");
  // Only what is new is looked at next.
  db.exec("UPDATE states SET due_at = NULL");
  github.notify(500);
  github.notify(80);
  github.notify(501, { type: "SomethingNew" });
  assert.equal(await check(), 200);
  now = await status();
  assert.deepEqual([now.saved.threads, now.saved.arrivals, now.saved.unrecognized], [122, 123, 1]);
  const html = await (await fetch(`${signedIn}/`)).text();
  assert.match(html, /issues\/80">Example 80 [^<]+<\/a>.* someone wrote .* never answered/);
  assert.match(html, /<a href="https:\/\/approve\.example\/">Pull requests to approve/);
  // It is old, so one look is enough.
  const isReady = /Ready to merge \(1\)[^]*quiet\/pull\/9">Quiet/;
  assert.match(html, isReady);
  // After a change, it takes a moment.
  const pull = github.pages["/repos/example/quiet/pulls/9"];
  pull.updated_at = new Date().toISOString();
  db.exec("UPDATE pulls SET due_at = 0");
  assert.equal(await check(), 200);
  assert.match(await (await fetch(`${signedIn}/`)).text(), /1 other pull request.*Quiet &#60;fix&#62;.*it has just changed/);
  pull.updated_at = change;
  db.exec("UPDATE pulls SET due_at = 0, updated_at = 0, facts = NULL");
  assert.equal(await check(), 200);
  assert.match(await (await fetch(`${signedIn}/`)).text(), isReady);
  // The status has no pull requests at all today. This is for when it gets some.
  const agents = await (await fetch(`${url}/status`, { headers: { authorization } })).text();
  assert.ok(!agents.includes("Quiet"), "agents don't get titles");

  // Nothing to do there, until someone writes again.
  const tap = async (path, fields, headers = { origin: signedIn }) => {
    const body = new URLSearchParams(fields);
    const answer = await fetch(signedIn + path, { method: "POST", body, headers, redirect: "manual" });
    return [answer.status, answer.headers.get("location")];
  };
  const page = async () => (await fetch(`${signedIn}/`)).text();
  const [, id, until] = /name="item" value="(\d+)"><input type="hidden" name="until" value="(\d+)"/.exec(html);
  const fields = { item: id, until };
  const elsewhere = [{}, { origin: "null" }, { origin: "https://example.com" }, { origin: signedIn, "sec-fetch-site": "cross-site" }];
  for (const headers of elsewhere) assert.equal((await tap("/nothing-to-do", fields, headers))[0], 403);
  for (const wrong of [{}, { item: id }, { item: "x", until }, { item: "1.5", until }]) {
    assert.equal((await tap("/nothing-to-do", wrong))[0], 400);
  }
  assert.match(await page(), /Waiting for you \(1\)/);
  github.requests = [];
  assert.deepEqual(await tap("/nothing-to-do", fields), [303, "/"]);
  assert.match(await page(), /Waiting for you<\/h2>[^]*Taken off the list: Example 80/);
  assert.deepEqual(await tap("/undo", { item: id }), [303, "/"]);
  assert.match(await page(), /Waiting for you \(1\)/);
  assert.deepEqual(await tap("/nothing-to-do", fields), [303, "/"]);
  assert.deepEqual(github.requests, [], "GitHub never hears about it");
  const comments = github.pages["/repos/example/widget/issues/80/comments"];
  comments.push({ user: { login: "someone", type: "User" }, created_at: "2026-01-03T00:00:00Z" });
  github.notify(80);
  assert.equal(await check(), 200);
  assert.match(await page(), /Waiting for you \(1\)/);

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
async function configured() {
  const dir = await mkdtemp(join(tmpdir(), "guichet-"));
  await writeFile(join(dir, "config.toml"), `url = "${url}"`);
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
async function guichet(session, ...args) {
  const dir = await configured();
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
  const server = await github.listen(process.env.GUICHET_TEST_GITHUB_PORT);
  t.after(() => server.close());

  // GitHub doesn't show it, but the test before this one saved a notification.
  const link = "https://github.com/example/widget/issues/7";
  let run = await guichet("one", "start", link);
  assert.equal(run.stdout, `Started example/widget#7. It is yours: ${link}\n`);
  assert.match((await guichet("one", "start", "example/widget#7")).stdout, /already yours/);
  run = await guichet("two", "start", link);
  assert.equal(run.code, 1);
  assert.match(run.stdout, /is taken: claude \(session one\), started/);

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

test("nobody gets in without a token or a login", { skip: !url }, async () => {
  const get = async (base, path, headers) => (await fetch(base + path, { headers })).status;
  for (const headers of [{}, { authorization }, { "cf-access-jwt-assertion": "x.y.z" }]) {
    assert.equal(await get(url, "/", headers), 401);
  }
  for (const base of [url, signedIn]) {
    for (const headers of [{}, { authorization: "Bearer wrong" }, { authorization: "Bearer" }]) {
      for (const path of ["/status", "/list"]) assert.equal(await get(base, path, headers), 401);
      for (const path of ["/saved", "/compared", "/start", "/stop", ...(base === url ? ["/nothing-to-do", "/undo"] : [])]) {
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
  assert.match(page.headers.get("content-security-policy"), /default-src 'none'/);
  // The first test left a report in the database.
  const html = await page.text();
  assert.match(html, /<dt>GitHub lists<\/dt><dd>122</);
  assert.match(html, /Nobody has claimed anything/);
  await guichet("one", "start", "example/widget#8");
  assert.match(await (await fetch(`${signedIn}/`)).text(), /issues\/8">example\/widget#8<\/a><br>claude/);
  await guichet("one", "stop", "example/widget#8");
});
