// Tests of `live.js` in a real browser, where a minute takes a second.

import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { after, before, describe, test } from "node:test";
import { syncPage } from "./src/sync.js";
import { activity } from "./src/activity.js";
import { FAVICON_SVG } from "./src/brand.js";
import { findBrowser, open } from "./browser.mjs";
import { NOW, at, item, pull, pulls, row, waiting } from "./examples.mjs";
import { shipPage } from "./src/ship.js";
import { errorPage, page } from "./src/page.js";

const program = findBrowser();
// CI has one. A test that is skipped there would go unnoticed.
const skip = !program && !process.env.CI && "there is no Chrome or Chromium; set GUICHET_TEST_BROWSER";
const SPEED = 60;
const FASTER = `{
  const [wait, now, start] = [setTimeout, Date.now, Date.now()];
  window.setTimeout = (run, ms) => wait(run, ms / ${SPEED});
  Date.now = () => start + (now() - start) * ${SPEED};
}`;

test("a browser that ends is noticed", { skip }, async () => {
  const own = await open(program);
  const { run } = await own.tab("data:text/html,x");
  const never = run("new Promise(() => {})");
  await Promise.all([assert.rejects(never, /the browser/), own.stop()]);
  await assert.rejects(run("1"), /the browser/);
  // This waits for what has already happened.
  await own.close();
});

let browser;
before(async () => {
  if (!skip) browser = await open(program);
});
after(() => browser?.close());

/** The Worker's page with these items, for one tab. */
async function visit(t, items, size) {
  const world = { items, down: false, slow: 0, asked: 0, loads: 0, sent: [], origins: [], ready: [], stuck: [], hidden: [], rest: [], work: [], ignored: [] };
  const answer = async (request, body) => {
    if (request.url === "/ship/example/widget/7") {
      return shipPage("example/widget", 7, async () => ({
        saved: { head: "abcdef123", base: "base1", submitted: at(NOW), report: { overview: "Saved account", ...world.report, walkthrough: world.steps ?? [
          { file: "<img>", side: "new", line: 11, symbol: "render", why: "Escape HTML", test: "Browser" },
          { file: "<img>", side: "old", line: 1, symbol: "before", why: "Drop old path", test: "Unit" },
          { file: "<img>", side: "new", line: 10, symbol: "missing", why: "Context", test: "None" },
        ] } },
        pull: { node_id: "PR_7", title: "Example 7", head: { sha: "abcdef123" }, base: { sha: "base1" }, changed_files: 3, additions: 1, deletions: 1 },
      }));
    }
    if (request.url === "/syntax.js" || request.url === "/diagram.js") {
      return new Response(await readFile(new URL("build" + request.url.replace(".js", ".txt"), import.meta.url)), { headers: { "content-type": "text/javascript" } });
    }
    if (request.url === "/sync") {
      if (world.down) return new Response("offline", { status: 503 });
      return syncPage({ configured: true, progress: { backfilled: world.indexed, repositories: 9, failed: 0 }, hours: [], recent: 0 });
    }
    if (request.url === "/favicon.svg") {
      return new Response(FAVICON_SVG, { headers: { "content-type": "image/svg+xml; charset=utf-8" } });
    }
    if (["/sync-live.js", "/live.js", "/diff.js", "/saved-views.js", "/activity-live.js"].includes(request.url)) {
      return new Response(await readFile(new URL("src" + request.url, import.meta.url)), { headers: { "content-type": "text/javascript" } });
    }
    if (request.url === "/ship-status") {
      world.statusReads = (world.statusReads ?? 0) + 1;
      if (world.checks) return world.checks();
      return Response.json({ head: "abcdef123", total: 4, failed: 2, running: 0, open: 3, read: at(NOW) });
    }
    if (request.url === "/activity/preview") {
      if (!world.busySeen) {
        world.busySeen = true;
        // With FASTER these two requests span 75s, individually under 60s.
        await sleep(600);
        return Response.json({ busy: true }, { status: 202 });
      }
      await sleep(650);
      world.preview = body;
      return Response.json({ label: "Latest comment by alex", text: "<img src=x>" });
    }
    if (request.url.startsWith("/activity")) {
      world.activityRequests ??= [];
      world.activityRequests.push(request.url);
      if (world.down) return new Response("down", { status: 503 });
      return activity(new URL(request.url, "https://example.org").searchParams, "UTC",
        () => ({ coverage: { repositories: 1, included: 1, stale: 0 }, entries: world.activity ?? [] }));
    }
    if (request.url === "/diff") return world.diff(JSON.parse(body));
    if (request.url === "/merge/plan") return Response.json({
      stack: 10, branch: "main", revision: "reviewed", canEnable: true,
      members: [{ number: 7, head: "abcdef123" }, { number: 8, head: "b1234567" }],
    });
    if (request.url.startsWith("/merge/")) {
      world.sent.push([request.url, JSON.parse(body)]);
      return Response.json({ message: "Auto-merge enabled." });
    }
    world.asked++;
    if (world.down) {
      await new Promise((done) => setTimeout(done, world.slow));
      return errorPage("made up", "UTC", NOW);
    }
    if (request.method === "POST") {
      world.origins.push(request.headers.origin);
      const name = new URLSearchParams(body).get("pull");
      if (name) {
        const [from, to] = request.url === "/hide" ? ["stuck", "hidden"] : ["hidden", "stuck"];
        world[to] = [...world[to], ...world[from].filter((pull) => pull.name === name)];
        world[from] = world[from].filter((pull) => pull.name !== name);
        return new Response(null, { status: 303, headers: { location: "/" } });
      }
      const id = Number(new URLSearchParams(body).get("item"));
      world.sent.push([id, Number(new URLSearchParams(body).get("until"))]);
      const { loads } = world;
      await new Promise((done) => setTimeout(done, world.slow));
      world.meanwhile = world.loads - loads;
      if (request.url === "/ignore-repository") {
        world.repositories = [{ repo_id: Number(new URLSearchParams(body).get("repo")), repo: "example/widget" }];
        world.items = [];
      }
      if (request.url === "/ignore") {
        world.ignored = world.items.filter((item) => item.id === id);
        world.items = world.items.filter((item) => item.id !== id);
      }
      world.items = world.items.map((item) => (item.id === id ? { ...item, done: request.url === "/nothing-to-do" } : item));
      return new Response(null, { status: 303, headers: { location: "/" } });
    }
    world.loads++;
    return page(row({ failures: world.failures, waiting: waiting(world.items, { ignored: world.ignored, ignored_repositories: world.repositories }), work: world.work, pulls: pulls({ ready: world.ready, stuck: world.stuck, hidden: world.hidden, rest: world.rest }) }), "UTC", {}, NOW);
  };
  const server = createServer(async (request, response) => {
    let body = "";
    for await (const part of request) body += part;
    const { status, headers, body: content } = await answer(request, body);
    response.writeHead(status, Object.fromEntries(headers));
    response.end(content ? Buffer.from(await new Response(content).arrayBuffer()) : undefined);
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => (server.closeAllConnections(), server.close()));
  world.origin = `http://127.0.0.1:${server.address().port}`;
  world.tab = await browser.tab(world.origin, { script: FASTER, ...size });
  // It would be gone after a reload.
  await world.tab.run("window.same = true");
  return world;
}
const many = (n, first = 1) => Array.from({ length: n }, (_, i) => item(first + i));
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
/** Wait until this is true here, not in the browser. */
async function eventually(check, what) {
  for (const end = Date.now() + 10_000; !check(); await sleep(5)) assert.ok(Date.now() < end, `${what} in time`);
}
const visible = (id) => `document.getElementById("${id}").checkVisibility({ visibilityProperty: true })`;
const TOUCH = `window.touching = setInterval(() => dispatchEvent(new Event("pointerdown")), 5)`;
// The page intentionally makes no visible change while a pointer is down.
const TRACK_REFRESH = FASTER + `{
  const parse = DOMParser.prototype.parseFromString;
  DOMParser.prototype.parseFromString = function (...args) {
    const page = parse.apply(this, args);
    window.fetchedResult = page.querySelector("#activity-results .title")?.textContent;
    return page;
  };
}`;
const top = (id) => `document.getElementById("${id}").getBoundingClientRect().top`;

// Each has its own tab and server, so they can run at the same time.
describe("in a browser", { concurrency: true, skip }, () => {
  test("sync refresh shows progress, tolerates failures and can pause", async (t) => {
    const world = await visit(t, []);
    world.indexed = 1;
    const { run, until } = await browser.tab(world.origin + "/sync", { script: FASTER });
    world.indexed = 3;
    await until('document.querySelector("#sync-status").textContent.includes("2 more indexed")');
    world.down = true;
    await until('document.querySelector("#sync-status").textContent.includes("failed")');
    await run('document.querySelector("#sync-pause").click()');
    world.down = false;
    world.indexed = 4;
    await sleep(1200);
    assert.match(await run('document.querySelector(".coverage").textContent'), /3 of 9/);
    await run('document.querySelector("#sync-pause").click()');
    await until('document.querySelector("#sync-status").textContent.includes("3 more indexed")');
  });

  test("activity refresh keeps filters, can pause and survives an outage", async (t) => {
    const world = await visit(t, []);
    const path = "/activity?owner=example&kind=issue";
    const { run, until } = await browser.tab(world.origin + path, { script: FASTER });
    await run('document.querySelector("[name=search]").value = "draft"');
    world.activity = [{ repo: "example/widget", kind: "issue", number: 1, title: "Arrived", updated: at(NOW) }];
    await until('document.querySelector("#activity-results").textContent.includes("Arrived")');
    assert.equal(await run('document.querySelector("[name=search]").value'), "draft");
    assert.ok(world.activityRequests.every(url => url === path));
    const toggle = 'document.querySelector("#activity-toggle").click()';
    await run(toggle);
    const count = world.activityRequests.length;
    await sleep(1100);
    assert.equal(world.activityRequests.length, count);
    world.down = true;
    await run(toggle);
    await until('document.querySelector("#activity-status").textContent.includes("failed")');
    assert.ok(await run('document.querySelector("#activity-results").textContent.includes("Arrived")'));
    world.down = false;
    await run('document.querySelector("#activity-results a").focus({ preventScroll: true })');
    world.activity = [];
    await until('!document.querySelector("#activity-show").hidden');
    assert.equal(await run('document.activeElement.textContent'), "Arrived");
    await run('document.querySelector("#activity-show").focus()');
    world.down = true;
    await until('document.querySelector("#activity-status").textContent.includes("failed")');
    assert.ok(await run('!document.querySelector("#activity-show").hidden'));
    await run('document.querySelector("#activity-show").click()');
    await until('document.querySelector("#activity-results .empty") !== null');
    assert.ok(await run('document.querySelector("#activity-status").textContent.includes("failed")'));
    await run(toggle);
    const older = await browser.tab(world.origin + path + "&after=1.1.issue.example/widget");
    assert.ok(await older.run('!document.querySelector("#activity-toggle")'));
  });

  test("activity waits through touch activation and focus on the refresh controls", async (t) => {
    const world = await visit(t, []);
    const { run, until } = await browser.tab(world.origin + "/activity", { script: TRACK_REFRESH });
    await run('document.querySelector("#activity-results").dispatchEvent(new PointerEvent("pointerdown", {pointerId: 3, pointerType: "touch"}))');
    world.activity = [{ repo: "example/widget", kind: "issue", number: 1, title: "Arrived", updated: at(NOW) }];
    await until('window.fetchedResult === "Arrived"');
    await run('window.dispatchEvent(new Event("blur"))');
    await run(`for (const type of ["pointerdown", "pointerup", "pointermove"]) {
      document.dispatchEvent(new PointerEvent(type, {pointerId: 3, pointerType: "mouse"}));
    }`);
    await run("new Promise(resolve => setTimeout(resolve, 500))");
    assert.ok(await run('!!document.querySelector("#activity-results .empty")'));
    assert.ok(await run('document.querySelector("#activity-show").hidden'));
    await run('document.querySelector("#activity-toggle").focus(); document.dispatchEvent(new PointerEvent("pointerup", {pointerId: 3, pointerType: "touch"}))');
    await until('!document.querySelector("#activity-show").hidden');
    assert.ok(await run('!!document.querySelector("#activity-results .empty")'));
    await run('document.querySelector("#activity-show").click()');
    await until('document.querySelector("#activity-results").textContent.includes("Arrived")');
  });

  test("activity restores a deferred refresh and withdraws an update that reverted", async (t) => {
    const world = await visit(t, []);
    const { run, until } = await browser.tab(world.origin + "/activity", { script: TRACK_REFRESH });
    await run('document.dispatchEvent(new PointerEvent("pointerdown", {pointerId: 1}))');
    world.activity = [{ repo: "example/widget", kind: "issue", number: 1, title: "Temporary", updated: at(NOW) }];
    await until('window.fetchedResult === "Temporary"');
    assert.ok(await run(`{
      const visible = hidden => {
        Object.defineProperty(document, "hidden", { value: hidden, configurable: true });
        document.dispatchEvent(new Event("visibilitychange"));
      };
      visible(true);
      document.querySelector("#activity-toggle").focus();
      visible(false);
      !document.querySelector("#activity-show").hidden;
    }`));
    await run('document.querySelector("#activity-show").focus()');
    world.activity = [];
    await until('document.querySelector("#activity-status").textContent === "Up to date"');
    assert.ok(await run('document.querySelector("#activity-show").hidden'));
    assert.equal(await run('document.activeElement.id'), "activity-toggle");
  });

  test("activity keys use the focused title, ignore forms and preview plain text on older pages", async (t) => {
    const world = await visit(t, []);
    world.activity = [1, 2].map(number => ({
      repo: "example/widget", number, title: "Title " + number, kind: "issue", updated: at(NOW), receipt: { read: false },
    }));
    const { run, until } = await browser.tab(world.origin + "/activity?after=1.1.issue.example/widget", { script: FASTER });
    const key = k => run(`document.activeElement.dispatchEvent(new KeyboardEvent("keydown",{ key: "${k}", bubbles: true }))`);
    await run('document.querySelector("[name=search]").focus()');
    await key("j");
    assert.equal(await run("document.activeElement.name"), "search");
    await run("document.activeElement.blur()");
    await key("j");
    await key("j");
    assert.match(await run("document.activeElement.href"), /issues\/2$/);
    await key("k");
    assert.equal(world.preview, undefined);
    await key("p");
    await until('document.querySelector("dialog[open] p")?.textContent === "<img src=x>"');
    assert.equal(world.preview, "https://github.com/example/widget/issues/1");
    assert.ok(await run('!document.querySelector("dialog img")'));
    await run('document.querySelector("dialog").close()');
    await run('document.querySelector(".row .title").focus(); document.addEventListener("submit", e => { e.preventDefault(); window.marked = e.submitter.value; })');
    await key("m");
    assert.equal(await run("window.marked"), '[{"read":false}]');
    await run('document.addEventListener("click", e => { e.preventDefault(); window.opened = e.target.href; })');
    await key("o");
    assert.equal(await run("window.opened"), world.preview);
  });

  test("saved views reopen the latest page with just the filters", async (t) => {
    const { origin } = await visit(t, []);
    const tab = await browser.tab(origin + "/activity?owner=example&kind=discussion&label=%21help&bot=exclude&after=1.1.issue.example/widget");
    await tab.until('!document.querySelector("#save-view").hidden');
    await tab.run('document.querySelector("[name=owner]").value = " example "');
    assert.ok(await tab.run('document.querySelector(".filters").checkValidity()'));
    const save = `document.querySelector("#view-name").value = "<img> & friends";
      document.querySelector("#save-view button").click()`;
    await tab.run(save);
    await tab.run(save);
    assert.match(await tab.run('document.querySelector("#view-feedback").textContent'), /already saved/);
    const { run, until } = await browser.tab(origin + "/activity", { width: 375, height: 810 });
    await until('!!document.querySelector("#saved-views a")');
    assert.equal(await run('document.querySelector("#saved-views a").textContent'), "<img> & friends");
    assert.equal(await run('document.querySelector("#saved-views a").search'), "?owner=example&kind=discussion&label=%21help&bot=exclude");
    assert.ok(await run("document.documentElement.scrollWidth <= innerWidth"));
    await run('document.querySelector("#saved-views button").click()');
    await tab.until('!document.querySelector("#saved-views a")');
  });

  test("Ship renders Markdown, diagrams and notes against a single side of the reviewed hunk", async (t) => {
    const world = await visit(t, [], { script: "" });
    const { run, until } = world.tab;
    world.report = { markdown: true, overview: "**Change** <script>bad()</script> [x](javascript:alert(1)) ![a](https://example.org/a)\n\n```mermaid\nsequenceDiagram\nA->>B: Hello\n```\n\n```mermaid\nflowchart LR\nA --> B\n```" };
    const nested = (depth) => Array.from({ length: depth }, (_, i) => "  ".repeat(i) + "- item").join("\n") + "\n\nStill visible";
    world.report.risks = nested(6);
    world.report.tests = nested(55);
    const step = { file: "Cargo.lock", side: "new", line: 2, end: 4, symbol: "tag", why: "Keep text", test: "Browser" };
    world.steps = [
      { ...step, annotations: [{ start: 3, end: 4, body: "Read `both` lines" }] },
      { ...step, end: 6 },
    ];
    world.diff = () => Response.json({
      head: "abcdef123", base: "base1", total: 3, files: [
        { filename: "Cargo.lock", status: "modified", additions: 3, deletions: 1, patch: "@@ -2,2 +2,3 @@\n+first\n context\n-old\n\\ No newline at end of file\n+last\n@@ -5 +6 @@\n+later" },
      ],
    });
    await run('location.pathname = "/ship/example/widget/7"');
    await until('document.querySelectorAll(".overview img[src^=blob]").length === 2');
    assert.equal(await run('document.querySelector(".risks .prose p").textContent'), "Still visible");
    assert.equal(await run('document.querySelector(".tests > p").textContent'), world.report.tests);
    assert.equal(await run('document.querySelector(".overview strong").textContent'), "Change");
    assert.equal(await run('document.querySelector(".overview script, .overview a[href^=javascript], .overview img[src^=http]")'), null);
    assert.equal(await run('document.querySelector(".diff details").open'), false);
    assert.equal(await run('document.querySelector(".excerpt pre").textContent'), "+first\n context\n+last\n");
    assert.match(await run('document.querySelector(".tour li:last-child .excerpt").textContent'), /No matching/);
    assert.equal(await run('document.querySelector(".tour-note code").textContent'), "both");
    const background = () => run('getComputedStyle(document.querySelector(".excerpt .addition:last-child")).backgroundColor');
    const before = await background();
    await run('document.querySelector(".tour-note button").click()');
    assert.notEqual(await background(), before);
    assert.deepEqual(await run('[...document.querySelectorAll(".annotated")].map(row => row.dataset.number)'), ["3", "4"]);
  });

  test("Ship colors both sides of a hunk and tour excerpts without changing patch text", async (t) => {
    // Worker startup takes real time. FASTER would turn its 3s deadline into 50ms.
    const world = await visit(t, [], { script: "" });
    const { run, until } = world.tab;
    const patch = '@@ -1,3 +1,2 @@\n-/* before\n const count = 2;\n-*/\n+const tag = "<script>";\n@@ -30 +29 @@\n-old()\n+render()';
    world.steps = [{ file: "view.js", side: "new", line: 2, symbol: "tag", why: "Keep text", test: "Browser" }];
    world.diff = () => Response.json({
      head: "abcdef123", base: "base1", total: 3, files: [
        { filename: "Example.java", status: "added", additions: 1, deletions: 0, patch: "@@ -0,0 +1 @@\n+@Override" },
        { filename: "view.js", status: "modified", additions: 2, deletions: 3, patch },
        { filename: "lib.rs", status: "modified", additions: 1, deletions: 0, patch: "@@ -0,0 +1 @@\n+pub fn run() {}" },
      ],
    });
    await run('location.pathname = "/ship/example/widget/7"');
    await until('!!document.querySelector(".tour .focus-line .string")');
    assert.equal(await run('document.querySelector(".tour .focus-line .string").textContent'), '"<script>"');
    assert.equal(await run('document.querySelector(".diff details:nth-child(2) pre").textContent'), patch + "\n");
    assert.deepEqual(await run('[...document.querySelectorAll(".diff .deletion .comment")].map(t => t.textContent)'), ["/* before", "*/"]);
    assert.equal(await run('getComputedStyle(document.querySelector(".diff .token.annotation")).display'), "inline");
    assert.equal(await run('document.querySelector(".diff .keyword").textContent'), "const");
    assert.equal(await run('document.querySelector(".diff .function").textContent'), "old");
    assert.equal(await run('document.querySelector(".diff script, .tour script, .hunk .token, .diff details:last-child .token")'), null);
    await run('document.querySelector(".tour button").click(); document.querySelector(".diff details:last-child").open = true');
    await until('!!document.querySelector(".diff details:last-child .keyword")');
    assert.equal(await run('getComputedStyle(document.querySelector(".diff .token")).display'), "inline");
    assert.equal(await run('document.querySelector(".diff details:nth-child(2)").open'), true);
  });

  test("Ship colors embedded code without marking words in the surrounding text as keywords", async (t) => {
    const world = await visit(t, [], { script: "" });
    const { run, until } = world.tab;
    const files = ["jsx", "tsx"].map((ext) => ({
      filename: "view." + ext, status: "added", additions: 1, deletions: 0,
      patch: "@@ -0,0 +1 @@\n+const greeting = <p>this is for you</p>;",
    }));
    // A later hunk starts inside PHP. The opening tag is outside the patch.
    files.push({
      filename: "view.php", status: "modified", additions: 8, deletions: 1,
      patch: '@@ -0,0 +1 @@\n+<p class="intro">for if ?></p><?php echo $name; ?>' +
        '\n@@ -24 +25 @@\n-echo "old"; ?><p>for</p><?php echo $a;\n+return "new"; ?><p>if</p><?php echo $b;' +
        '\n@@ -40,0 +43 @@\n+<p>for if ?></p>' +
        '\n@@ -61,2 +64,3 @@\n  * literal ?>\n  */\n+return $value;' +
        '\n@@ -70,0 +75,2 @@\n+if ($n < 3): ?><p class="intro">for if</p>\n+<?php else: ?>' +
        '\n@@ -80,0 +87 @@\n+echo "<b>" ?><p>for if</p>' +
        '\n@@ -90,0 +98 @@\n+} ?><p>for if</p>',
    });
    world.diff = () => Response.json({ head: "abcdef123", base: "base1", total: files.length, files });
    await run('location.pathname = "/ship/example/widget/7"');
    await until('document.querySelectorAll(".diff details").length === 3');
    await run('document.querySelectorAll(".diff details").forEach(file => file.open = true)');
    await until('[...document.querySelectorAll(".diff details")].every(file => file.querySelector(".token"))');
    assert.deepEqual(await run('[...document.querySelectorAll(".diff .keyword")].map(t => t.textContent)'),
      ["const", "const", "echo", "echo", "echo", "return", "echo", "return", "if", "else", "echo"]);
    assert.deepEqual(await run('[...document.querySelectorAll(".diff .string")].map(t => t.textContent)'), ['"old"', '"new"', '"<b>"']);
    assert.deepEqual(await run('[...document.querySelectorAll(".diff pre")].map(p => p.textContent)'), files.map(f => f.patch + "\n"));
  });

  test("Ship updates check badges in place without altering the title", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    const withChecks = (running, failed) => pull(7, { check_counts: { total: 8, running, failed } });
    world.ready = [withChecks(3, 0)];
    await run('location.hash = "ship"');
    await until('document.querySelector("#ship .check-badge.pending")?.textContent.includes("5/8")');
    assert.equal(await run('document.querySelector("#ship .title").textContent'), "Example 7");
    world.ready = [withChecks(0, 1)];
    await until('document.querySelector("#ship .check-badge.failed")?.textContent.includes("8/8 · 1 failed")');
    assert.equal(await run('document.querySelector("#ship .title").textContent'), "Example 7");
    world.ready = [pull(7)];
    await until('!document.querySelector("#ship .check-badge")');
    assert.equal(await run('document.querySelector("#ship .title").textContent'), "Example 7");
  });

  test("Ship keeps the last counts while another reader refreshes them", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    world.diff = () => Response.json({ head: "abcdef123", base: "base1", total: 3, files: [] });
    await run('location.pathname = "/ship/example/widget/7"');
    await until('document.querySelector("#checks")?.textContent.includes("2 failed")');
    let release;
    let busy = true;
    world.checks = () => {
      if (!busy) return new Promise(resolve => release = resolve);
      busy = false;
      return Response.json({ busy: true });
    };
    await eventually(() => !!release, "Ship retries the shared read");
    assert.match(await run('document.querySelector("#checks").textContent'), /2 failed/);
    release(Response.json({ head: "abcdef123", total: 4, failed: 0, running: 0, open: 0, read: at(NOW) }));
    await until('document.querySelector("#checks").textContent.includes("0 failed")');
    world.checks = undefined;
  });

  test("Ship follows checks while visible and stops on a new head", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    world.diff = () => Response.json({ head: "abcdef123", base: "base1", total: 3, files: [] });
    await run('location.pathname = "/ship/example/widget/7"');
    await until('document.querySelector("#checks.doubt")?.textContent.includes("2 failed")');
    await run(`Object.defineProperty(document, "hidden", { configurable: true, value: true });
      document.dispatchEvent(new Event("visibilitychange"))`);
    assert.equal(await run('document.querySelector("#checks progress.failed").value'), 4);
    const before = world.statusReads;
    await sleep(1200);
    assert.equal(world.statusReads, before);
    world.checks = () => new Response("offline", { status: 503 });
    await run('delete document.hidden; document.dispatchEvent(new Event("visibilitychange"))');
    await until('document.querySelector("#checks").textContent.includes("unavailable")');
    assert.equal(await run('document.querySelector("#checks progress")'), null);
    const status = (head) => Response.json({ head, total: 4, failed: 0, running: 1, open: 0, read: at(NOW) });
    world.checks = () => status("abcdef123");
    await until('document.querySelector("#checks.note")?.textContent.includes("0 failed")');
    assert.equal(await run('document.querySelector("#checks progress.pending").position'), 0.75);
    await run('document.querySelector(".merge-actions button").click()');
    world.checks = () => status("another");
    await until('document.querySelector("#checks").textContent.includes("another revision")');
    assert.equal(await run('document.querySelector(".merge-actions button")'), null);
    assert.match(await run('document.querySelector("#report summary").textContent'), /Outdated/);
    assert.equal(await run('document.querySelector("#checks progress")'), null);
    const stopped = world.statusReads;
    await sleep(1200);
    assert.equal(world.statusReads, stopped);
    assert.deepEqual(world.sent, []);
  });

  test("Ship loads a text diff on demand and never joins different revisions", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    world.ready = [pull(7)];
    const requests = [];
    world.diff = (request) => {
      requests.push(request);
      return Response.json({
        head: "abcdef123", base: "base" + request.page, total: 3, more: true,
        files: [
          { filename: "<img>", status: "modified", additions: 1, deletions: 1, patch: "@@ -1 +0,0 @@\n-old\n@@ -9,1 +10,2 @@\n context\n+<script>" },
          { filename: "new", previous_filename: "old", status: "renamed", additions: 0, deletions: 0 },
        ],
      });
    };
    await run('location.hash = "ship"');
    await until('!!document.querySelector("#ship .github")');
    assert.equal(await run('document.querySelector("#ship .github").target'), "_blank");
    assert.equal(await run('document.querySelector("#ship .github").href'), "https://github.com/example/widget/pull/7");
    assert.deepEqual(requests, []);
    await run('document.querySelector("#ship .row").click()');
    await until('!!document.querySelector(".diff .addition")');
    await until('!!document.querySelector(".merge-actions button")');
    await run('document.querySelector(".merge-actions button").click()');
    assert.match(await run('document.querySelector(".merge-actions p").textContent'), /#7 at abcdef12, #8 at b1234567/);
    await until('document.getElementById("checks")?.textContent.includes("2 failed · 0 pending · 3 open review threads")');
    assert.deepEqual(requests, [{ pull: "example/widget#7", page: 1 }]);
    assert.equal(await run('document.querySelector(".diff .addition").textContent.trim()'), "+<script>");
    assert.equal(await run('document.querySelector(".diff img, .diff script, .tour img, .tour script")'), null);
    assert.deepEqual(await run('[...document.querySelectorAll(".tour .focus-line")].map(s => s.textContent.trim())'), ["+<script>", "-old"]);
    assert.match(await run('document.querySelector(".tour li:last-child .excerpt").textContent'), /No matching/);
    await run('document.querySelector(".diff details").open = false; document.querySelector(".tour button").click()');
    assert.equal(await run('document.querySelector(".diff details").open'), true);
    assert.match(await run('document.querySelector(".diff").textContent'), /old → new.*no text patch/);
    await run('document.querySelector(".diff > button").click()');
    await until('document.querySelector(".diff").textContent.includes("Reload")');
    assert.equal(await run('document.querySelector(".merge-actions button")'), null);
    assert.deepEqual(world.sent, []);
    assert.equal(await run('document.querySelectorAll(".diff details").length'), 2);
    assert.equal(await run('document.querySelector("#report details").open'), false);
    await run('document.querySelector("#report summary").click()');
    assert.equal(await run('document.querySelector("#report .overview p").innerText'), "Saved account");
    assert.equal(await run("location.pathname"), "/ship/example/widget/7");
    assert.equal(await run('document.querySelector("dialog")'), null);
    await run('document.querySelector(".top a").click()');
    await until('location.hash === "#ship" && !!document.querySelector("#ship .row")');
  });

  test("Ship confirms a whole stack from a lower diff without leaving the page", async (t) => {
    const world = await visit(t, [], { width: 390 });
    const { run, until } = world.tab;
    world.diff = () => Response.json({ head: "abcdef123", base: "base1", total: 3, files: [] });
    await run('location.pathname = "/ship/example/widget/7"');
    await until('!!document.querySelector(".merge-actions button")');
    assert.equal(await run('document.querySelector("#layers a:last-child").pathname'), "/ship/example/widget/8");
    assert.equal(await run("document.documentElement.scrollWidth <= innerWidth"), true);
    await run('document.querySelector(".merge-actions button").click()');
    await run('document.querySelector(".merge-actions button:last-child").click()');
    assert.deepEqual(world.sent, []);
    await run('document.querySelector(".merge-actions button:nth-child(2)").click()');
    await run('document.querySelector(".merge-actions .main").click()');
    await until('document.querySelector("#merge").textContent.includes("Auto-merge enabled.")');
    assert.deepEqual(world.sent, [["/merge/auto", { pull: "example/widget#7", id: "PR_7", head: "abcdef123", base: "base1", revision: "reviewed" }]]);
    assert.equal(await run("location.pathname"), "/ship/example/widget/7");
  });

  test("returning or opening Ship refreshes an older page before the next minute", async (t) => {
    const world = await visit(t, [], { script: "window.now = 100000; Date.now = () => window.now" });
    const { run, until } = world.tab;
    const initial = world.loads;
    world.ready = [pull(7)];
    await run('window.now += 12000; location.hash = "ship"');
    await until('!!document.getElementById("pr-example/widget#7")');
    assert.equal(world.loads, initial + 1);
    world.ready = [pull(8)];
    await run('window.now += 12000; document.dispatchEvent(new Event("visibilitychange")); dispatchEvent(new Event("focus"))');
    await until('!!document.getElementById("pr-example/widget#8")');
    assert.equal(world.loads, initial + 2);
    await run('dispatchEvent(new Event("focus")); location.hash = "inbox"');
    await sleep(100);
    assert.equal(world.loads, initial + 2);
    world.items = [item(9)];
    await run('window.now += 12000; dispatchEvent(new Event("focus"))');
    await until('!!document.getElementById("w9")');
    assert.equal(world.loads, initial + 3);
  });

  test("a slow refresh is shared across focus and navigation", async (t) => {
    const world = await visit(t, [], { script: `
      window.now = 100000;
      Date.now = () => window.now;
      const original = window.fetch;
      window.requests = 0;
      const paused = new Promise(resolve => window.release = resolve);
      window.fetch = async (...args) => {
        window.requests++;
        await paused;
        return original(...args);
      };
    ` });
    const { run, until } = world.tab;
    world.ready = [pull(7)];
    await run('window.now += 12000; dispatchEvent(new Event("focus"))');
    await until("window.requests === 1");
    await run('window.now += 12000; location.hash = "ship"');
    await until('document.querySelector("nav [aria-current]")?.hash === "#ship"');
    await run('window.release()');
    await until('!!document.getElementById("pr-example/widget#7")');
    assert.equal(await run("window.requests"), 1);
  });

  test("a return during a failed tap still refreshes Ship", async (t) => {
    const world = await visit(t, many(1), { script: `
      window.now = 100000;
      Date.now = () => window.now;
      const original = window.fetch;
      window.fetch = (path, options) => options?.method === "POST"
        ? new Promise(resolve => window.failTap = () => resolve(new Response("offline", { status: 503 })))
        : original(path, options);
    ` });
    const { run, until } = world.tab;
    world.ready = [pull(7)];
    await run('document.querySelector("#w1 button").click()');
    await until("!!window.failTap");
    await run('window.now += 12000; location.hash = "ship"');
    await until('document.querySelector("nav [aria-current]")?.hash === "#ship"');
    await run('window.failTap()');
    await until('!!document.getElementById("pr-example/widget#7")');
  });

  test("filtering, folding and selection follow the subject through a refresh", async (t) => {
    const world = await visit(t, many(12));
    const { run, until } = world.tab;
    const selectedTitle = 'document.querySelector(".selected a")?.textContent';
    assert.equal(await run('document.getElementById("more-waiting").open'), false);
    assert.equal(await run('document.querySelector(".selected")'), null);
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }))`);
    assert.equal(await run(selectedTitle), "Example 1");
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "J", bubbles: true }))`);
    assert.equal(await run(selectedTitle), "Example 2");
    world.items = [item(20), ...world.items.map((it) => it.id === 2 ? item(2, { title: "<new>" }) : it)];
    await until(`${selectedTitle} === "<new>"`);
    world.items = world.items.map((it) => it.id === 2 ? { ...it, id: 31 } : it);
    await until('document.querySelector("#w31.selected") !== null');
    await run(`{ const input = document.getElementById("filter"); input.value = "Example 12"; input.dispatchEvent(new Event("input", { bubbles: true })); }`);
    assert.equal(await run('document.getElementById("more-waiting").open'), true);
    assert.equal(await run('document.getElementById("w12").hidden'), false);
    await run(`{ const input = document.getElementById("filter"); input.value = ""; input.dispatchEvent(new Event("input", { bubbles: true })); }`);
    assert.equal(await run('document.getElementById("more-waiting").open'), false);
    assert.equal(await run('document.querySelector("#w31.selected") !== null'), true);
    world.ready = [pull(5)];
    world.work = [{ name: "example/widget#7", url: item(7).url, by: { agent: "helper", session: "abc" }, since: at(NOW) }];
    await until('!!document.querySelector("#work li")');
    await run(`document.querySelector('nav a[href="#ship"]').click()`);
    await until('!document.getElementById("ship").hidden && !!document.getElementById("pr-example/widget#5")');
    assert.equal(await run('document.getElementById("filter").value'), "");
    await run('location.hash = "agents"');
    await until('document.getElementById("work").open && !!document.querySelector("#work li")');
    assert.match(await run('document.getElementById("work").textContent'), /helper.*abc/);
    assert.equal(await run('document.getElementById("detail")'), null);
  });

  test("Enter follows the selected match and a filtered dismissal keeps Undo", async (t) => {
    const world = await visit(t, many(2));
    const { run, until } = world.tab;
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }));
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }));
      const search = document.getElementById("filter");
      search.focus();
      search.value = "Never answered";
      search.dispatchEvent(new Event("input", { bubbles: true }));
      search.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }))`);
    assert.equal(await run('document.activeElement.closest(".row").id'), "w2");
    await run(`document.querySelector("#w2 button").click();
      document.getElementById("filter").value = "answered";
      document.getElementById("filter").dispatchEvent(new Event("input", { bubbles: true }))`);
    await until('document.querySelector("#done button")?.checkVisibility()');
    assert.equal(await run('document.querySelector("#done button").textContent'), "Undo");
    world.down = true;
    await run('document.querySelector("#done button").click()');
    await until(`document.querySelector("#done button").textContent.includes("Try again")`);
    await run('document.getElementById("filter").dispatchEvent(new Event("input", { bubbles: true }))');
    assert.equal(await run('document.querySelector("#done button").checkVisibility()'), true);
  });

  test("a filter matching a removed title keeps the repository restore button visible", async (t) => {
    const { tab: { run, until } } = await visit(t, [item(1)]);
    await run(`{
      const input = document.getElementById("filter");
      input.value = "Example 1";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      document.querySelector('#w1 [action="/ignore-repository"] button').click();
    }`);
    await until('document.querySelector("#ignored-repositories button")?.checkVisibility()');
    assert.equal(await run("document.activeElement.textContent"), "1 ignored repository");
  });

  test("a bookmarked workflow selects that run in the inbox", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    world.failures = [1, 2].map((id) => ({ run: id, name: `Build ${id}`, repo: "example/widget", attempt: 1, updated: NOW }));
    await until('!!document.getElementById("failure-2")');
    await run('location.hash = "failure-2"');
    await until('document.querySelector(".selected")?.id === "failure-2"');
  });

  test("a bookmarked pull can arrive after the first load", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    await run('location.hash = "pr-example/widget%237"');
    await until('!document.getElementById("ship").hidden');
    world.ready = [pull(1), pull(7)];
    await until('document.querySelector(".selected")?.id === "pr-example/widget#7"');
  });

  test("old list links open the right view and keyboard focus follows an agent claim", async (t) => {
    const world = await visit(t, many(2));
    const { run, until } = world.tab;
    const claim = (n) => ({ name: item(n).name, url: item(n).url, by: { agent: "agent" }, since: at(NOW) });
    world.work = [claim(1), claim(2)];
    world.ready = Array.from({ length: 12 }, (_, i) => pull(i + 1));
    await run('location.hash = "more-ready"');
    await until('document.getElementById("more-ready")?.open && document.getElementById("more-ready").checkVisibility()');
    await run('location.hash = "s-ready"');
    await until('Math.abs(document.getElementById("s-ready").getBoundingClientRect().top) < 2');
    for (const hash of ["pr-example/widget#7", "pr-example/widget%238"]) {
      await run(`location.hash = "${hash}"`);
      await until(`document.querySelector(".selected")?.id === "${decodeURIComponent(hash)}"`);
    }
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }));
      const filterRows = value => {
        const field = document.getElementById("filter");
        field.value = value;
        field.dispatchEvent(new Event("input", { bubbles: true }));
      };
      filterRows("no results"); filterRows("")`);
    assert.equal(await run('document.querySelector(".selected")?.id'), "pr-example/widget#9");
    await run('location.hash = "work"');
    await until('document.querySelector("#work li")?.checkVisibility()');
    await run('document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true })); document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }))');
    world.work.unshift(claim(3));
    await until('document.querySelectorAll("#work li").length === 3');
    assert.equal(await run('document.activeElement.textContent'), item(2).name);
  });

  test("Ship keeps other pull requests collapsed and nav links to Activity and Sync work", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    world.indexed = 1;
    world.ready = [pull(1)];
    world.rest = [pull(2, { state: "settling", why: ["reviewer is still reviewing"] })];
    await run('location.hash = "ship"');
    await until('!!document.getElementById("pr-example/widget#1") && !!document.getElementById("rest")');
    assert.equal(await run('document.getElementById("rest").open'), false);
    assert.equal(await run('document.querySelector("#rest > summary").checkVisibility()'), true);
    await run(`{ const input = document.getElementById("filter"); input.value = "Example 2"; input.dispatchEvent(new Event("input", { bubbles: true })); }`);
    assert.equal(await run('document.getElementById("rest").open'), true);
    await run(`{ const input = document.getElementById("filter"); input.value = ""; input.dispatchEvent(new Event("input", { bubbles: true })); }`);
    assert.equal(await run('document.getElementById("rest").open'), false);
    await run(`document.querySelector('nav a[href="/activity"]').click()`);
    await until('location.pathname === "/activity"');
    await run(`document.querySelector('nav a[href="/sync"]').click()`);
    await until('location.pathname === "/sync"');
  });

  test("Ship Hide reveals on hover and keyboard selection on desktop", async (t) => {
    const world = await visit(t, [], { width: 1280, height: 800 });
    const { run, until, point } = world.tab;
    world.ready = [pull(1)];
    await run('location.hash = "ship"');
    await until('!!document.querySelector("#ship .ship-end form")');
    await until('getComputedStyle(document.querySelector("#ship .ship-end form")).opacity === "0"');
    const box = await run('document.querySelector("#ship .row").getBoundingClientRect().toJSON()');
    await point(box.left + 20, box.top + 10);
    await until('getComputedStyle(document.querySelector("#ship .ship-end form")).opacity === "1"');
    await point(0, 0);
    await until('getComputedStyle(document.querySelector("#ship .ship-end form")).opacity === "0"');
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }))`);
    await until('getComputedStyle(document.querySelector("#ship .ship-end form")).opacity === "1"');
  });

  test("id-less rows keep URL selection, closed folds stay closed and tap focus reaches buttonless rows", async (t) => {
    const world = await visit(t, many(12));
    const { run, until } = world.tab;
    // Selecting a filter-opened match and clearing the filter re-closes the fold instead of reopening it.
    await run(`{ const input = document.getElementById("filter"); input.value = "Example 12"; input.dispatchEvent(new Event("input", { bubbles: true })); }`);
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }))`);
    assert.equal(await run('document.querySelector(".selected")?.id'), "w12");
    await run(`{ const input = document.getElementById("filter"); input.value = ""; input.dispatchEvent(new Event("input", { bubbles: true })); }`);
    assert.equal(await run('document.getElementById("more-waiting").open'), false);
    assert.equal(await run('document.querySelector(".selected")'), null);

    // Manually collapsing a fold around a selected row stays closed across refreshes,
    // and keeps the remembered subject if list changes bring it back out of the fold.
    await run(`document.getElementById("more-waiting").open = true;
      for (let i = 0; i < 7; i++) document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }));`);
    assert.equal(await run('document.querySelector(".selected")?.id'), "w7");
    await run(`document.getElementById("more-waiting").open = false`);
    world.items = [item(200), ...world.items];
    await until('!!document.getElementById("w200")');
    assert.equal(await run('document.getElementById("more-waiting").open'), false);
    world.items = world.items.filter(({ id }) => id >= 7 && id <= 12);
    await until('!document.getElementById("w200") && !document.getElementById("more-waiting")');
    assert.equal(await run('document.querySelector(".selected")?.id'), "w7");

    // When a refresh pushes the focused & selected row into a closed fold, inFocus opens the fold
    // and selection stays aligned so the next j moves to the following row.
    world.items = many(12);
    await until('!!document.getElementById("more-waiting") && !!document.getElementById("w6")');
    await run(`for (let i = 0; i < 6; i++) document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }))`);
    assert.equal(await run('document.querySelector(".selected")?.id'), "w6");
    world.items = [item(201), ...world.items];
    await until('!!document.querySelector("#more-waiting #w6")');
    assert.equal(await run('document.getElementById("more-waiting").open'), true);
    assert.equal(await run('document.querySelector(".selected")?.id'), "w6");
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }))`);
    assert.equal(await run('document.querySelector(".selected")?.id'), "w7");

    // Id-less rows in #hidden follow their URL instead of jumping to the first id-less row.
    world.hidden = [pull(10, { why: ["conflict"], hidden: at(NOW) }), pull(11, { why: ["conflict"], hidden: at(NOW) })];
    await run('location.hash = "ship"');
    await until('document.querySelectorAll("#hidden li").length === 2');
    await run(`document.getElementById("hidden").open = true;
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }));
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }));`);
    assert.match(await run('document.querySelector(".selected a").href'), /\/ship\/example\/widget\/11$/);
    world.ready = [pull(99)];
    await until('!!document.getElementById("pr-example/widget#99")');
    assert.match(await run('document.querySelector(".selected a").href'), /\/ship\/example\/widget\/11$/);

    // Tapping the last waiting row moves focus to a remaining buttonless failure row.
    world.items = many(1);
    world.failures = [{ run: 55, name: "Build", repo: "example/widget", attempt: 1, updated: NOW }];
    await run('location.hash = "inbox"');
    await until('!!document.getElementById("failure-55") && document.querySelectorAll("#inbox .wait").length === 1');
    await run(`document.querySelector("#w1 button").focus(); document.querySelector("#w1 button").click()`);
    await until('!document.getElementById("w1")');
    assert.equal(await run('document.activeElement.closest(".row")?.id'), "failure-55");
  });

  test("an update keeps what is open and where the user is", async (t) => {
    const world = await visit(t, many(20));
    const { run, until } = world.tab;
    await run(`document.getElementById("more-waiting").open = true; document.getElementById("w12").scrollIntoView()`);
    await run(`document.querySelector("#w12 button").focus({ preventScroll: true })`);
    const before = await run(top("w12"));
    world.items = [item(100), ...world.items.filter(({ id }) => id !== 3 && id !== 11), item(101)];
    world.ready = [pull(7)];
    await until(`!!document.getElementById("w101")`);
    assert.ok(Math.abs((await run(top("w12"))) - before) < 1.5, "the row stays in its place");
    assert.equal(await run(`document.getElementById("more-waiting").open`), true);
    assert.equal(await run(`document.activeElement.closest(".row").id`), "w12");
    assert.equal(await run(`document.getElementById("w3")`), null);
    assert.equal(await run("window.same"), true);
    assert.equal(await run("document.title"), "20 waiting for you and 1 ready to merge · guichet");
    const order = await run(`[...document.querySelectorAll(".row")].map(({ id }) => id).join()`);
    const expected = [...world.items.map(({ id }) => `w${id}`), "pr-example/widget#7"];
    assert.equal(order, expected.join());
  });

  test("the row that the user reads stays, not the heading above it", async (t) => {
    const world = await visit(t, many(3));
    const { run, until } = world.tab;
    const ready = Array.from({ length: 30 }, (_, i) => pull(i + 1));
    world.ready = ready;
    const first = "pr-example/widget#1";
    await run(`location.hash = "ship"`);
    await until(`!!document.getElementById("${first}")`);
    await run(`document.getElementById("more-ready").open = true; document.getElementById("ready").scrollIntoView()`);
    const before = await run(top(first));
    world.ready = [pull(100), pull(101), ...ready];
    await until(`!!document.getElementById("pr-example/widget#100")`);
    assert.ok(Math.abs((await run(top(first))) - before) < 1.5, "the row stays in its place");
  });

  test("on Ship, the row under the pointer stays", async (t) => {
    const world = await visit(t, many(30), { width: 1200 });
    const { run, until, point } = world.tab;
    const ready = Array.from({ length: 30 }, (_, i) => pull(i + 1));
    world.ready = ready;
    const read = "pr-example/widget#9";
    await run(`location.hash = "ship"`);
    await until(`!!document.getElementById("${read}")`);
    await run(`for (const id of ["more-waiting", "more-ready"]) document.getElementById(id).open = true; document.getElementById("${read}").scrollIntoView({ block: "center" })`);
    const left = await run(`document.getElementById("${read}").getBoundingClientRect().left`);
    const before = await run(top(read));
    await point(left + 20, before + 10);
    await until(`document.getElementById("${read}").matches(":hover")`);
    world.items = [item(100), ...world.items];
    world.ready = [pull(100), pull(101), pull(102), ...ready];
    await until(`!!document.getElementById("pr-example/widget#100")`);
    assert.ok(Math.abs((await run(top(read))) - before) < 1.5, "the row stays in its place");
  });

  test("what the user closes stays closed", async (t) => {
    // Without anything to do, the page opens what is being worked on.
    const world = await visit(t, many(9));
    const { run, until } = world.tab;
    await run(`document.getElementById("proof").open = true`);
    world.items = [];
    await until(`document.querySelector("h1").textContent === "Nothing needs you"`);
    assert.equal(await run(`document.getElementById("proof").open`), true);
    await run(`document.getElementById("proof").open = false`);
    world.items = many(1);
    await until(`!!document.getElementById("w1")`);
    assert.equal(await run(`document.getElementById("proof").open`), false);
  });

  test("nothing changes while the user touches the page", async (t) => {
    const world = await visit(t, many(2));
    const { run, until } = world.tab;
    await run(TOUCH);
    world.items = many(3);
    // After two minutes, it is too old to say that nothing was missed.
    await until(`!(${visible("state")})`);
    await sleep(300);
    assert.equal(await run(`document.getElementById("w3")`), null);
    assert.equal(await run(visible("old")), false, "nothing moves under their finger");
    await run("clearInterval(touching)");
    await until(`!!document.getElementById("w3")`);
    assert.equal(await run(visible("state")), true);
  });

  test("nor when an update fails while they do", async (t) => {
    const world = await visit(t, many(2));
    const { run, until } = world.tab;
    Object.assign(world, { down: true, slow: 300 });
    const { asked } = world;
    await eventually(() => world.asked > asked, "it asks for an update");
    // The answer is on its way.
    await run(TOUCH);
    await until(`!(${visible("state")})`);
    await sleep(500);
    assert.equal(await run(visible("old")), false, "nothing moves under their finger");
    await run("clearInterval(touching)");
    await until(visible("old"));
  });

  test("nothing to do, and undo", async (t) => {
    const world = await visit(t, many(10));
    const { run, until } = world.tab;
    const press = (id) => run(`document.querySelector("#w${id} button").click()`);
    await Promise.all([press(2), press(3)]);
    await until(`document.querySelectorAll("#done li").length === 2`);
    assert.equal(await run(`document.getElementById("w2") ?? document.getElementById("w3")`), null);
    assert.equal(await run(`document.activeElement.closest(".row").id`), "w4", "the focus is on the nearest row");
    assert.equal(await run(`document.querySelector("h1").textContent`), "8 waiting for you");
    const undo = `document.querySelector("#done").open = true; document.querySelector("#done button").focus(); document.querySelector("#done button").click()`;
    await run(undo);
    await until(`document.querySelectorAll("#done li").length === 1 && !!document.getElementById("w2")`);
    const focused = `document.activeElement.closest("[id]").id + document.activeElement.textContent`;
    assert.match(await run(focused), /^done1 just/, "the focus isn't on another Undo");
    assert.equal(await run(`document.querySelector("h1").textContent`), "9 waiting for you");
    assert.equal(await run("window.same"), true);

    // The line is gone after the last one, so the focus goes to the next line.
    await run(undo);
    await until(`!document.getElementById("done") && !!document.getElementById("w3")`);
    assert.match(await run(focused), /^proof/);

    // The page still updates itself after several taps.
    world.items = [...world.items, item(50)];
    await until(`!!document.getElementById("w50")`);

    // The same without the script. The browser has to say where the form is from.
    await run(`HTMLFormElement.prototype.submit.call(document.querySelector("#w5 form"))`);
    await until(`!window.same && document.querySelectorAll("#done li").length === 1`);
    assert.deepEqual(world.origins, Array(5).fill(world.origin));
  });

  test("a tap is about what the user saw, also if others are still on their way", async (t) => {
    const world = await visit(t, many(4));
    const { run, until } = world.tab;
    world.slow = 200;
    await run(`for (const id of [1, 2, 3]) document.querySelector("#w" + id + " button").click()`);
    // Someone writes before the answers to the first ones arrive.
    world.items = world.items.map((it) => (it.id === 3 ? { ...it, since: at(NOW - 60) } : it));
    await until(`document.querySelectorAll("#done li").length === 3`);
    assert.deepEqual(world.sent, [1, 2, 3].map((id) => [id, NOW - 3600]));
  });

  test("the focus stays on a row that is folded away", async (t) => {
    const world = await visit(t, many(9));
    const { run, until } = world.tab;
    const focused = `(({ nodeName, id }) => [nodeName, id])(document.activeElement).concat(document.activeElement.closest(".row")?.id).join()`;
    await run(`document.querySelector("#w6 button").focus({ preventScroll: true })`);
    world.items = [item(100), ...world.items];
    await until(`!!document.querySelector("#more-waiting #w6")`);
    assert.equal(await run(focused), "BUTTON,,w6");
    assert.equal(await run(`document.getElementById("more-waiting").open`), true, "it can be seen");
    // The same for the other control of a row, and the fold is left alone from now on.
    await run(`document.querySelector("#w5 a.title").focus({ preventScroll: true })`);
    world.items = [item(101), ...world.items];
    await until(`!!document.querySelector("#more-waiting #w5")`);
    assert.equal(await run(focused), "A,,w5");
  });

  test("the answer to a tap waits while the user touches something else", async (t) => {
    const world = await visit(t, many(4));
    const { run, until } = world.tab;
    const gone = `document.querySelectorAll("#done li").length`;
    const { loads } = world;
    world.slow = 200;
    await run(`document.querySelector("#w1 button").focus(); document.querySelector("#w1 button").click(); ${TOUCH}`);
    await eventually(() => world.loads > loads, "the answer is there");
    await sleep(300);
    assert.equal(await run(gone), 0, "nothing moves under their finger");
    // The next tap doesn't wait for that, and shows both.
    await run(`clearInterval(touching); document.querySelector("#w2 button").click()`);
    await until(`${gone} === 2`);

    // The same if it fails.
    world.down = true;
    const failed = `document.querySelector("#w3 button").textContent.startsWith("Didn't work")`;
    await run(`document.querySelector("#w3 button").click(); ${TOUCH}`);
    await until(`!(${visible("state")})`);
    await sleep(300);
    assert.deepEqual([await run(failed), await run(visible("old"))], [false, false]);
    await run("clearInterval(touching)");
    await until(`${failed} && ${visible("old")}`);
  });

  test("a tap takes the focus along, unless the user moves it", async (t) => {
    const world = await visit(t, many(3));
    const { run, until } = world.tab;
    const focused = `document.activeElement.closest(".row")?.id`;
    const tap = (id) => `document.querySelector("#w${id} button").focus(); document.querySelector("#w${id} button").click()`;
    const { loads } = world;
    world.slow = 200;
    // Also if the answer has to wait.
    await run(`${tap(1)}; ${TOUCH}`);
    await eventually(() => world.loads > loads, "the answer is there");
    await sleep(100);
    await run("clearInterval(touching)");
    await until(`document.querySelectorAll("#done li").length === 1`);
    assert.equal(await run(focused), "w2");
    await run(`${tap(2)}; document.querySelector("#w3 a.title").focus()`);
    await until(`document.querySelectorAll("#done li").length === 2`);
    assert.equal(await run(focused), "w3");
    // The title of the row that they tapped goes away with it.
    await run(`document.querySelector("#w3 button").click(); document.querySelector("#w3 a.title").focus()`);
    await until(`document.querySelectorAll("#done li").length === 3`);
    assert.equal(await run(`document.activeElement.closest("[id]").id`), "done");
  });

  test("after a tap, focus stays visible when folded and follows when expanded", async (t) => {
    const world = await visit(t, many(10));
    const { run, until } = world.tab;
    world.slow = 200;
    await run(`document.querySelector("#w6 button").focus(); document.querySelector("#w6 button").click()`);
    world.items = [item(100), ...world.items];
    await until(`!!document.querySelector("#more-waiting #w7") && !!document.getElementById("w100")`);
    assert.equal(await run(`document.getElementById("more-waiting").open`), false);
    assert.equal(await run(`document.activeElement.closest("[id]").id`), "w5");
    await run(`document.getElementById("more-waiting").open = true; document.querySelector("#w7 button").focus(); document.querySelector("#w7 button").click()`);
    await until(`!document.getElementById("w7")`);
    assert.equal(await run(`document.activeElement.closest("[id]").id`), "w8");
  });

  test("after the last row, the focus is on the line where the tap can be taken back", async (t) => {
    const world = await visit(t, many(1));
    const { run, until } = world.tab;
    world.ready = [pull(1)];
    await until(`!!document.querySelector("#ship .row")`);
    await run(`document.querySelector("#w1 button").focus(); document.querySelector("#w1 button").click()`);
    await until(`!document.getElementById("w1")`);
    assert.equal(await run(`document.activeElement.textContent`), "1 just taken off the list");

    // Also with both lines there.
    const other = await visit(t, [...many(1), item(2, { done: true })]);
    await other.tab.run(`document.querySelector('#w1 [action="/ignore"] button').click()`);
    await other.tab.until(`!document.getElementById("w1")`);
    assert.equal(await other.tab.run(`!!document.getElementById("done")`), true);
    assert.equal(await other.tab.run(`document.activeElement.textContent`), "1 ignored");
  });

  test("a stuck pull request can be hidden and shown again", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    const since = { why: ["it has a conflict"], hidden: at(NOW) };
    world.stuck = [pull(1, since), pull(2, since)];
    await until(`document.querySelectorAll("#ship .row").length === 2`);
    await run(`location.hash = "ship"`);
    const hide = () => run(`{ const button = document.querySelector('#ship .row:nth-of-type(1) form button'); button.focus(); button.click(); }`);
    await hide();
    await until(`document.querySelectorAll("#hidden li").length === 1`);
    // It stays closed, and the focus goes to the next row.
    assert.equal(await run(`document.getElementById("hidden").open`), false);
    assert.equal(await run(visible("hidden")), true);
    assert.equal(await run(`document.activeElement.closest(".row").id`), "pr-example/widget#2");
    await hide();
    await until(`document.querySelectorAll("#hidden li").length === 2`);
    assert.equal(await run(`document.activeElement.textContent`), "2 pull requests of yours hidden");
    await run(`document.getElementById("hidden").open = true; document.querySelector("#hidden button").click()`);
    await until(`document.querySelectorAll("#ship .row").length === 1`);
    assert.equal(await run(`document.activeElement.textContent`), "1 pull request of yours hidden");
  });

  test("no update gets in the way of a slow tap", async (t) => {
    const world = await visit(t, many(2));
    const { run, until } = world.tab;
    // Longer than the time between two updates.
    world.slow = 1500;
    await run(`document.querySelector("#w1 button").click()`);
    await until(`document.querySelectorAll("#done li").length === 1`);
    assert.equal(world.meanwhile, 0, "it would show the list from before the tap");
    // Afterwards, it goes on.
    world.items = many(3);
    await until(`!!document.getElementById("w3")`);
  });

  test("a page that can't be updated says so, and recovers", async (t) => {
    const world = await visit(t, many(2));
    const { run, until } = world.tab;
    assert.deepEqual([await run(visible("old")), await run(visible("state"))], [false, true]);
    world.down = true;
    await until(visible("old"));
    assert.equal(await run(visible("state")), false, "it doesn't say that nothing was missed");
    assert.equal(await run(`document.querySelectorAll(".wait").length`), 2, "the lists stay");
    await run(`document.querySelector("#w1 button").click()`);
    await until(`document.querySelector("#w1 button").textContent.startsWith("Didn't work")`);
    assert.equal(await run(`document.querySelector("#w1 button").disabled`), false);
    world.down = false;
    await until(`!(${visible("old")})`);
    assert.equal(await run(visible("state")), true);
    assert.equal(await run(`document.querySelector("#w1 button").textContent`), "Done");
  });

  test("nothing jumps when the page recovers", async (t) => {
    const world = await visit(t, many(20), { height: 115 });
    const { run, until } = world.tab;
    const hidden = `document.getElementById("old").hidden`;
    world.down = true;
    await until(`!${hidden}`);
    // Only the end of the banner is on the screen, above the headline.
    await run(`scrollTo(0, document.getElementById("old").getBoundingClientRect().bottom + scrollY - 10)`);
    const before = await run(top("headline"));
    world.down = false;
    await until(hidden);
    assert.ok(Math.abs((await run(top("headline"))) - before) < 1.5, "the headline stays in its place");
  });

  test("the page after an error becomes the lists", async (t) => {
    const world = await visit(t, many(2));
    world.down = true;
    await world.tab.run("location.reload()").catch(() => {});
    await world.tab.until(`document.querySelector("h1").textContent === "guichet can't show your lists"`);
    world.down = false;
    await world.tab.until(`document.querySelectorAll(".wait").length === 2`);
  });
});
