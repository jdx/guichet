// Browser tests for the dashboard SPA, Activity, Sync and Ship pages, where a minute takes a second.

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";
import { after, before, describe, test } from "node:test";
import { syncData, syncPage } from "./src/sync.js";
import { activity, activityData } from "./src/activity.js";
import { faviconSvg } from "./src/brand.js";
import { findBrowser, open } from "./browser.mjs";
import { NOW, at, deployment, deploys, item, pull, pulls, row, waiting } from "./examples.mjs";
import { shipData, shipPage } from "./src/ship.js";
import { errorPage, inbox, page } from "./src/page.js";

const program = findBrowser();
// CI has one. A test that is skipped there would go unnoticed.
const skip = !program && !process.env.CI && "there is no Chrome or Chromium; set GUICHET_TEST_BROWSER";
const SPEED = 60;
const FASTER = `{
  const [wait, now, start] = [setTimeout, Date.now, Date.now()];
  // Leave the 12-second Undo window at real speed so the browser can
  // render it and receive a click even under heavy CI load.
  window.setTimeout = (run, ms) => wait(run, ms === 12000 ? ms : ms / ${SPEED});
  Date.now = () => start + (now() - start) * ${SPEED};
}`;

test("a browser that ends is noticed", { skip }, async (t) => {
  const own = await open(program);
  t.after(() => own.close());
  const { run } = await own.tab("data:text/html,x");
  // Stop only once Chromium is awaiting the promise. Otherwise the session
  // can disappear before it even receives the evaluation.
  const never = run("window.pending = new Promise(() => {})");
  await Promise.all([
    assert.rejects(never, /the browser has ended/),
    run("window.pending instanceof Promise").then((started) => {
      assert.equal(started, true);
      return own.stop();
    }),
  ]);
  await assert.rejects(run("1"), /the browser has ended/);
});

let browser;
before(async () => {
  if (!skip) browser = await open(program);
});
after(() => browser?.close());

/** The Worker's page with these items, for one tab. */
async function visit(t, items, size) {
  const world = { items, down: false, slow: 0, asked: 0, loads: 0, sent: [], origins: [], ready: [], stuck: [], parked: [], rest: [], work: [], ignored: [], unseen: [], repositories: [] };
  const currentRow = () =>
    row({
      failures: world.failures,
      deploys: world.deploys ?? deploys([]),
      incidents: world.incidents,
      has_incidents: Boolean(world.history),
      inventory: world.inventory,
      waiting: waiting(world.items, { ignored: world.ignored, unseen: world.unseen, ignored_repositories: world.repositories }),
      work: world.work,
      pulls: pulls({ ready: world.ready, stuck: world.stuck, parked: world.parked, rest: world.rest }),
    });
  const shipRead = (number) => async () => ({
    saved: number === 8 ? null : { head: "abcdef123", base: "base1", submitted: at(NOW), report: { overview: "Saved account", ...world.report, walkthrough: world.steps ?? [
      { file: "<img>", side: "new", line: 11, symbol: "render", why: "Escape HTML", test: "Browser" },
      { file: "<img>", side: "old", line: 1, symbol: "before", why: "Drop old path", test: "Unit" },
      { file: "<img>", side: "new", line: 10, symbol: "missing", why: "Context", test: "None" },
    ] } },
    pull: { node_id: "PR_" + number, title: "Example " + number, state: world.pullState ?? "open", merged: world.pullMerged ?? false, head: { sha: "abcdef123" }, base: { sha: "base1" }, changed_files: 3, additions: 1, deletions: 1 },
  });
  const answer = async (request, body) => {
    if (request.url === "/ui/incidents") return Response.json(world.history);
    const detail = request.url.match(/^\/(ui\/)?ship\/example\/widget\/([78])$/);
    if (detail) {
      const number = Number(detail[2]);
      if (!detail[1]) return shipPage("example/widget", number, shipRead(number));
      const { status, data } = await shipData("example/widget", number, shipRead(number));
      return Response.json(data, { status });
    }
    if (request.url === "/app.js" || request.url === "/syntax.js" || request.url === "/diagram.js") {
      return new Response(await readFile(new URL("build" + request.url.replace(".js", ".txt"), import.meta.url)), { headers: { "content-type": "text/javascript" } });
    }
    if (request.url === "/ui/approvals") return Response.json(world.approvals);
    if (request.url === "/ui/builds") {
      return world.down ? new Response("offline", { status: 503 }) : Response.json({ rows: world.builds, queues: world.queues });
    }
    if (request.url === "/sync") {
      if (world.down) return new Response("offline", { status: 503 });
      return syncPage({ configured: true, progress: { backfilled: world.indexed, repositories: 9, failed: 0 }, hours: [], recent: 0 });
    }
    if (request.url === "/ui/sync") {
      if (world.down) return Response.json({ error: "offline" }, { status: 503 });
      return Response.json(syncData({ configured: true, progress: { backfilled: world.indexed, repositories: 9, failed: 0 }, hours: [], recent: 0 }));
    }
    if (request.url === "/favicon.svg" || request.url.startsWith("/favicon.svg?")) {
      const badge = new URL(request.url, "https://example.org").searchParams.get("badge");
      const svg = faviconSvg({
        inbox: badge === "inbox" || badge === "both",
        ready: badge === "ready" || badge === "both",
      });
      return new Response(svg, { headers: { "content-type": "image/svg+xml; charset=utf-8" } });
    }
    if (request.url === "/ship-status") {
      world.statusReads = (world.statusReads ?? 0) + 1;
      (world.statusBodies ??= []).push(JSON.parse(body));
      if (world.checks) return world.checks(JSON.parse(body));
      return Response.json({ state: world.pullMerged ? "MERGED" : "OPEN", head: "abcdef123", total: 4, failed: 2, running: 0, open: 3, read: at(NOW) });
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
    if (request.url.startsWith("/activity/read")) {
      world.marked = new URLSearchParams(body).get("marks");
      return Response.json({ ok: true });
    }
    if (request.url.startsWith("/ui/activity")) {
      world.activityRequests ??= [];
      world.activityRequests.push(request.url.replace(/^\/ui/, ""));
      if (world.down) return Response.json({ error: "down" }, { status: 503 });
      const { status, data } = await activityData(new URL(request.url, "https://example.org").searchParams, "UTC",
        () => ({ coverage: { repositories: 1, included: 1, stale: 0 }, entries: world.activity ?? [] }));
      return Response.json(data, { status });
    }
    if (request.url.startsWith("/activity")) {
      world.activityRequests ??= [];
      world.activityRequests.push(request.url);
      if (world.down) return new Response("down", { status: 503 });
      return activity(new URL(request.url, "https://example.org").searchParams, "UTC",
        () => ({ coverage: { repositories: 1, included: 1, stale: 0 }, entries: world.activity ?? [] }));
    }
    if (request.url === "/ui/ws") {
      return new Response(null, { status: 426 });
    }
    if (request.url === "/diff") return world.diff(JSON.parse(body));
    if (request.url === "/merge/plan") {
      world.planReads = (world.planReads ?? 0) + 1;
      return Response.json({
        stack: 10, branch: "main", revision: "reviewed", canEnable: true, canMerge: false,
        members: [{ number: 7, head: "abcdef123" }, { number: 8, head: "b1234567" }],
        ...world.plan,
      });
    }
    if (request.url.startsWith("/merge/")) {
      world.sent.push([request.url, JSON.parse(body)]);
      if (world.mergeReply) return world.mergeReply(request.url, JSON.parse(body));
      return Response.json({ message: "Auto-merge enabled.", status: "auto" });
    }
    world.asked++;
    if (world.down) {
      await new Promise((done) => setTimeout(done, world.slow));
      if (request.url === "/ui/inbox" || request.headers.accept?.includes("application/json")) {
        return Response.json({ error: "made up" }, { status: 503 });
      }
      return errorPage("made up", "UTC", NOW);
    }
    if (request.method === "POST") {
      world.origins.push(request.headers.origin);
      const params = new URLSearchParams(body);
      const name = params.get("pull");
      const wantsJson = request.headers.accept?.includes("application/json");
      const reply = () => {
        world.loads++;
        return wantsJson
          ? Response.json(inbox(currentRow(), "UTC", {}, NOW))
          : new Response(null, { status: 303, headers: { location: "/" } });
      };
      if (name) {
        if (request.url === "/park") world.parkRequest = name;
        const [from, to] = request.url === "/park" ? ["stuck", "parked"] : ["parked", "stuck"];
        if (request.url === "/park" && world.ready.some((p) => p.name === name)) {
          world.parked = [...world.parked, ...world.ready.filter((p) => p.name === name).map((p) => ({ ...p, parked: at(NOW) }))];
          world.ready = world.ready.filter((p) => p.name !== name);
        } else {
          world[to] = [...world[to], ...world[from].filter((p) => p.name === name).map((p) => request.url === "/park" ? { ...p, parked: at(NOW) } : p)];
          world[from] = world[from].filter((p) => p.name !== name);
        }
        return reply();
      }
      const id = Number(params.get("item"));
      if (["/failure-done", "/undo-failure"].includes(request.url)) {
        const link = params.get("link");
        world.failures = world.failures.map((it) => (link === `https://github.com/${it.repo}/actions/runs/${it.run}/attempts/${it.attempt}` ? { ...it, done_at: request.url === "/failure-done" ? NOW : null } : it));
        return reply();
      }
      world.sent.push([id, Number(params.get("until"))]);
      const { loads } = world;
      await new Promise((done) => setTimeout(done, world.slow));
      world.meanwhile = world.loads - loads;
      if (request.url === "/ignore-repository") {
        world.repositories = [{ repo_id: Number(params.get("repo")), repo: "example/widget" }];
        world.items = [];
      } else if (request.url === "/unignore-repository") {
        world.repositories = world.repositories.filter((r) => r.repo_id !== Number(params.get("repo")));
      } else if (request.url === "/ignore") {
        world.ignored = [...world.ignored, ...world.items.filter((it) => it.id === id), ...world.unseen.filter((it) => it.id === id)];
        world.items = world.items.filter((it) => it.id !== id);
        world.unseen = world.unseen.filter((it) => it.id !== id);
      } else if (request.url === "/unignore") {
        const back = world.ignored.filter((it) => it.id === id);
        world.ignored = world.ignored.filter((it) => it.id !== id);
        world.items = [...world.items, ...back];
      } else {
        world.items = world.items.map((it) => (it.id === id ? { ...it, done: request.url === "/nothing-to-do" } : it));
      }
      return reply();
    }
    world.loads++;
    if (request.url === "/ui/inbox") {
      return Response.json(inbox(currentRow(), "UTC", {}, NOW));
    }
    return page(currentRow(), "UTC", {}, NOW);
  };
  const server = createServer(async (request, response) => {
    let body = "";
    for await (const part of request) body += part;
    const { status, headers, body: content } = await answer(request, body);
    response.writeHead(status, Object.fromEntries(headers));
    response.end(content ? Buffer.from(await new Response(content).arrayBuffer()) : undefined);
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const wsClients = new Set();
  const wsSend = (socket, text) => {
    const payload = Buffer.from(text, "utf8");
    const header =
      payload.length < 126
        ? Buffer.from([0x81, payload.length])
        : Buffer.from([0x81, 126, payload.length >> 8, payload.length & 0xff]);
    try {
      socket.write(Buffer.concat([header, payload]));
    } catch {}
  };
  // Always intercept upgrades so non-WS tests don't fall through to answer() and skew world.loads.
  server.on("upgrade", (req, socket) => {
    socket.on("error", () => {});
    if (!size?.ws || req.url !== "/ui/ws" || world.wsDown) {
      socket.end("HTTP/1.1 503 Service Unavailable\r\n\r\n");
      return;
    }
    const key = req.headers["sec-websocket-key"];
    const accept = createHash("sha1").update(key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest("base64");
    socket.write(
      "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
        `Sec-WebSocket-Accept: ${accept}\r\n\r\n`,
    );
    wsClients.add(socket);
    let buf = Buffer.alloc(0);
    socket.on("data", (chunk) => {
      buf = Buffer.concat([buf, chunk]);
      while (buf.length >= 2) {
        const opcode = buf[0] & 0x0f;
        const masked = (buf[1] & 0x80) !== 0;
        let len = buf[1] & 0x7f;
        let off = 2;
        if (len === 126) {
          if (buf.length < 4) return;
          len = buf.readUInt16BE(2);
          off = 4;
        }
        const maskLen = masked ? 4 : 0;
        if (buf.length < off + maskLen + len) return;
        const payload = Buffer.from(buf.subarray(off + maskLen, off + maskLen + len));
        if (masked) {
          const mask = buf.subarray(off, off + 4);
          for (let i = 0; i < payload.length; i++) payload[i] ^= mask[i & 3];
        }
        buf = buf.subarray(off + maskLen + len);
        if (opcode === 1 && payload.toString("utf8") === "ping") wsSend(socket, "pong");
        else if (opcode === 8) socket.end();
      }
    });
    socket.on("close", () => wsClients.delete(socket));
    socket.on("error", () => wsClients.delete(socket));
  });
  world.wsClients = wsClients;
  world.push = (topics, source) => {
    const frame = JSON.stringify({ type: "changed", topics, ...(source ? { source } : {}), at: Date.now() });
    for (const socket of wsClients) wsSend(socket, frame);
  };
  world.dropWs = () => {
    for (const socket of [...wsClients]) socket.destroy();
  };
  t.after(() => (world.dropWs(), server.closeAllConnections(), server.close()));
  world.origin = `http://127.0.0.1:${server.address().port}`;
  world.tab = await browser.tab(world.origin, { script: size?.script ?? FASTER, ...size });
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
  const origFetch = window.fetch;
  window.fetch = async function (...args) {
    const res = await origFetch.apply(this, args);
    if (typeof args[0] === "string" && args[0].startsWith("/ui/activity")) {
      res.clone().json().then((d) => { window.fetchedResult = d.entries?.[0]?.title; }).catch(() => {});
    }
    return res;
  };
}`;
const top = (id) => `document.getElementById("${id}").getBoundingClientRect().top`;

// Each has its own tab and server, so they can run at the same time.
describe("in a browser", { concurrency: true, skip }, () => {
  test("Approvals starts unselected and reserves external decisions for the provider", async t => {
    const world = await visit(t, [], { script: "" });
    const { run, until } = world.tab;
    const request = { id: "one", title: "Update <em>widget</em>", target: "sha256:1234",
      risk: "high", summary: "Review this package", mode: "native", expires: NOW + 100 };
    world.deploys = deploys([deployment(502, { url: "https://release.example.org/gate" })]);
    world.approvals = { native: "ready", rows: [
      { provider: "gate", request, state: "pending" },
      { provider: "gate", request: { ...request, id: "two", mode: "external", url: "https://gate.example.org/review" }, state: "pending" },
    ] };
    await run(`document.querySelector('nav a[href="/approvals"]').click()`);
    await until('document.querySelector(".approvals input")');
    assert.equal(await run('document.querySelectorAll(".approvals input").length'), 1);
    assert.equal(await run('document.querySelector(".approvals input").checked'), false);
    assert.equal(await run('document.querySelector(".approvals bdi").textContent'), request.title);
    assert.equal(await run('document.querySelector(".approvals .build-row a").hostname'), "gate.example.org");
    await until('document.querySelector(".approvals .deploy-row .btn")?.href === "https://release.example.org/gate"');
    await run('document.querySelector(".approvals input").click()');
    await until('document.querySelector(".approvals").textContent.includes("Approve 1 with passkey")');
  });

  test("Builds shows provider links, stale reports and refresh failures", async t => {
    const world = await visit(t, [], { ws: true, script: "" });
    const { run, until } = world.tab;
    await until('document.getElementById("state")?.dataset.live === "true"');
    const build = { id: "run-1", repo: "example/widget", task: "test", state: "running",
      logs: "https://ci.example.org/logs", artifacts: [{ name: "Report", url: "https://ci.example.org/report" }] };
    world.builds = [{ provider: "forge", updated: NOW, build, stale: true }];
    await run(`document.querySelector('nav a[href="/builds"]').click()`);
    await until('document.querySelector(".build-state")?.textContent.includes("stale")');
    assert.equal(await run('document.querySelector(".build-links a").href'), build.logs);
    assert.equal(await run('document.querySelector(".build-links a:last-child").textContent'), "Report");
    world.down = true;
    await run('document.querySelector(".builds button").click()');
    await until('!!document.querySelector(".builds [role=alert]")');
    assert.match(await run('document.querySelector(".build-row").textContent'), /forge/);
    world.down = false;
    world.builds = [{ provider: "forge", updated: NOW, build: { ...build, state: "infrastructure_error" } }];
    world.push(["builds"]);
    await until('!!document.querySelector(".build-state.infrastructure_error")');
    for (const query of ["missing", "infrastructure error", "infrastructure_error"]) {
      await run(`{ const input = document.querySelector(".builds input"); input.value = ${JSON.stringify(query)}; input.dispatchEvent(new Event("input", { bubbles: true })); }`);
      assert.equal(await run('!!document.querySelector(".build-row")'), query !== "missing");
    }
  });

  test("Builds shows who waits for a runner, and what it can't be sure of", async t => {
    const world = await visit(t, [], { ws: true, script: "" });
    const { run, until } = world.tab;
    await until('document.getElementById("state")?.dataset.live === "true"');
    const since = Math.floor(Date.now() / 1000) - 4800;
    const job = (id, name) => ({ repo: "example/widget", workflow: "perf", job: name, branch: "<b>main", since, url: `https://github.com/example/widget/actions/runs/1/job/${id}` });
    world.builds = [];
    world.queues = { configured: true, events: true, behind: 1, truncated: false, problems: [],
      runners: [{ runner: "large", usual: 9, waiting: [job(1, "count")], running: [job(2, "bench")] }],
      held: [{ ...job(3, null), url: "https://github.com/example/widget/actions/runs/3" }] };
    await run(`document.querySelector('nav a[href="/builds"]').click()`);
    await until('!!document.querySelector(".queue-runner")');
    const text = () => run('document.querySelector(".queues").textContent');
    assert.match(await text(), /large1 waiting · 1 runninglongest wait 1h 20musually 9s/);
    assert.match(await text(), /1 repository wasn’t checked in time/);
    assert.match(await text(), /Waiting for another run or job1/);
    assert.match(await text(), /<b>main/);
    assert.equal(await run('!!document.querySelector(".queue-runner .stale")'), true);
    assert.equal(await run('document.querySelector(".queue-runner details").open'), false);
    await run('{ const input = document.querySelector(".builds input"); input.value = "bench"; input.dispatchEvent(new Event("input", { bubbles: true })); }');
    await until('document.querySelector(".queue-runner details").open');
    assert.doesNotMatch(await text(), /count/);
    await run('{ const input = document.querySelector(".builds input"); input.value = "waiting"; input.dispatchEvent(new Event("input", { bubbles: true })); }');
    await until('document.querySelector(".queues").textContent.includes("count")');
    assert.doesNotMatch(await text(), /bench/);
  });

  test("Builds charts how a queue grew and how long jobs waited", async t => {
    const world = await visit(t, [], { ws: true, script: "" });
    const { run, until } = world.tab;
    await until('document.getElementById("state")?.dataset.live === "true"');
    const since = Math.floor(Date.now() / 1000) - 60;
    const waiting = Array.from({ length: 48 }, (_, i) => (i < 10 ? null : i === 20 ? 6.5 : 1));
    const chart = { from: since - 86400, step: 1800, waiting, running: waiting.map(n => n && 2),
      days: [null, null, null, null, null, { jobs: 30, median: 9, slow: 4800 }, { jobs: 3, median: 40, slow: 60 }] };
    const job = { repo: "example/widget", workflow: "perf", job: "count", branch: "main", since, url: "https://github.com/example/widget/actions/runs/1/job/1" };
    world.builds = [];
    world.queues = { configured: true, events: true, behind: 0, truncated: false, problems: [], held: [],
      runners: [{ runner: "large", usual: 9, waiting: [job, { ...job, url: job.url + "2" }], running: [], chart }],
      idle: [{ runner: "small", usual: null, waiting: [], running: [], chart }], uncharted: 3 };
    await run(`document.querySelector('nav a[href="/builds"]').click()`);
    await until('!!document.querySelector(".queue-chart svg")');
    const caption = () => run('document.querySelector(".queue-chart-text").textContent');
    assert.match(await run('document.querySelector(".queue-chart svg").getAttribute("aria-label")'), /^Jobs for large .*Most waiting: 6.5, /);
    assert.match(await caption(), /up to 6.5/);
    // What isn't known isn't drawn as zero.
    assert.match(await run('document.querySelector(".queue-chart .waiting").getAttribute("d")'), /^M10 /);
    const press = key => run(`document.querySelector(".queue-chart svg").dispatchEvent(new KeyboardEvent("keydown", { key: "${key}", bubbles: true }))`);
    await press("ArrowLeft");
    await until('document.querySelector(".queue-chart-text").textContent.includes("now: 2 waiting, 0 running")');
    await run('{ const svg = document.querySelector(".queue-chart svg"), { left, width } = svg.getBoundingClientRect(); svg.dispatchEvent(new PointerEvent("pointermove", { clientX: left + width * 20 / 48, bubbles: true })); }');
    await until('document.querySelector(".queue-chart-text").textContent.includes("6.5 waiting, 2 running")');
    assert.match(await run('document.querySelector(".queue-days").textContent'), /Median–––––9s40sSlowest 5%–––––1h 20m1mJobs–––––303/);
    assert.match(await run('document.querySelector(".queues").textContent'), /1 idle runner type/);
    assert.match(await run('document.querySelector(".queues").textContent'), /3 more had jobs in the last week/);
    // With only a part of the jobs, the last point isn't known.
    world.queues = { ...world.queues, truncated: true };
    world.push(["builds"]);
    await until('document.querySelector(".queues").textContent.includes("first 500")');
    await press("ArrowRight");
    for (let i = 0; i < 48; i++) await press("ArrowRight");
    await until('document.querySelector(".queue-chart-text").textContent.includes("now: not known")');
    // A part of the jobs must not stand next to a chart of all.
    await run('{ const input = document.querySelector(".builds input"); input.value = "widget"; input.dispatchEvent(new Event("input", { bubbles: true })); }');
    await until('!document.querySelector(".queue-chart")');
    assert.equal(await run('!!document.querySelector(".queue-job")'), true);
  });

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
    await run('document.querySelector("[name=search]").value = "draft"; document.querySelector("[name=search]").dispatchEvent(new Event("input", { bubbles: true }))');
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
    await run(`{
      const visible = hidden => {
        Object.defineProperty(document, "hidden", { value: hidden, configurable: true });
        document.dispatchEvent(new Event("visibilitychange"));
      };
      visible(true);
      document.querySelector("#activity-toggle").focus();
      visible(false);
    }`);
    await until('!document.querySelector("#activity-show").hidden');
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
    await run('document.querySelector(".row .title").focus()');
    await key("m");
    await eventually(() => world.marked === '[{"read":false}]', "mark read posted");
    await run('document.addEventListener("click", e => { e.preventDefault(); window.opened = e.target.closest("a")?.href; })');
    await key("o");
    assert.equal(await run("window.opened"), world.preview);
  });

  test("saved views reopen the latest page with just the filters", async (t) => {
    const { origin } = await visit(t, []);
    const tab = await browser.tab(origin + "/activity?owner=example&kind=discussion&label=%21help&bot=exclude&after=1.1.issue.example/widget");
    await tab.until('!!document.querySelector("#save-view")');
    await tab.run('{ const el = document.querySelector("[name=owner]"); el.value = " example "; el.dispatchEvent(new Event("input", { bubbles: true })); }');
    assert.ok(await tab.run('document.querySelector(".filters-bar").checkValidity()'));
    const save = `{
      const input = document.querySelector("#view-name");
      input.value = "<img> & friends";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      document.querySelector("#save-view button").click();
    }`;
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
    const reads = world.statusReads;
    world.plan = { canMerge: true };
    release(Response.json({ head: "abcdef123", total: 4, failed: 0, running: 0, open: 0, read: at(NOW) }));
    await until('document.querySelector("#checks").textContent.includes("0 failed")');
    await until('document.querySelector("#merge button")?.textContent.startsWith("Merge")');
    assert.equal(world.statusReads, reads, "the settled retry refreshes the plan before the next poll");
    world.checks = undefined;
  });

  test("Ship shows report navigation only for pulls with a saved report", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    world.diff = () => Response.json({ head: "abcdef123", base: "base1", total: 3, files: [] });
    await run('location.href = "/ship/example/widget/8#report"');
    const withoutReport = async () => {
      await until('document.querySelector("#files")?.dataset.pull === "example/widget#8"');
      assert.equal(await run(`document.querySelector('#report, a[href="#report"]')`), null);
      await run(`document.querySelector('a[href="#files"]').click()`);
      await until('document.querySelector("#files:target") !== null');
    };
    await withoutReport();
    await until('!!document.querySelector("#layers a")');
    await run('document.querySelector("#layers a").click()');
    await until('!!document.querySelector("#current-report")');
    await run(`document.querySelector('a[href="#report"]').click()`);
    await until('!!document.querySelector("#report:target")');
    assert.equal(await run(`document.querySelector('a[href="#report"]').textContent`), "Agent report");
    await run(`document.querySelector('a[href="#files"]').click()`);
    await until('!!document.querySelector("#files:target")');
    await until('!!document.querySelector("#layers a:last-child")');
    await run('document.querySelector("#layers a:last-child").click()');
    await withoutReport();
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
    assert.equal(await run('document.querySelectorAll(".merge-actions button").length'), 0);
    assert.match(await run('document.querySelector("#merge-bottom").textContent'), /Reload to review/);
    assert.equal(await run(`document.querySelector('a[href="#report"]').textContent`), "Outdated report");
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
    // Expand all / Collapse all toggles every file fold in the diff.
    await run('document.querySelector("#toggle-all-files").click()');
    assert.equal(await run('[...document.querySelectorAll(".diff details")].every(d => d.open)'), true);
    await run('document.querySelector("#toggle-all-files").click()');
    assert.equal(await run('[...document.querySelectorAll(".diff details")].every(d => !d.open)'), true);
    await run('document.querySelector("#load-more-files").click()');
    await until('document.querySelector(".diff").textContent.includes("Reload")');
    assert.equal(await run('document.querySelector(".merge-actions button")'), null);
    assert.deepEqual(world.sent, []);
    assert.equal(await run('document.querySelectorAll(".diff details").length'), 2);
    assert.equal(await run('document.querySelector("#report details").open'), false);
    await run('document.querySelector("#report summary").click()');
    assert.equal(await run('document.querySelector("#report .overview p").innerText'), "Saved account");
    assert.equal(await run("location.pathname"), "/ship/example/widget/7");
    assert.equal(await run('document.querySelector("dialog")'), null);
    assert.equal(await run("window.same"), true, "Ship PR navigation stayed inside the SPA");
    await run('document.querySelector(".ship-crumb a").click()');
    await until('location.pathname === "/ship" && !!document.querySelector("#ship .row")');
    assert.equal(await run("window.same"), true, "Returning to Ship stayed inside the SPA");
  });

  for (const stacked of [false, true]) {
    test("Ship refreshes the single merge action for " + (stacked ? "a stack" : "one PR"), async (t) => {
      const world = await visit(t, []);
      const { run, until } = world.tab;
      world.diff = () => Response.json({ head: "abcdef123", base: "base1", total: 3, files: [] });
      world.plan = stacked ? {} : { stack: null, members: [{ number: 7, head: "abcdef123" }] };
      const buttons = '[...document.querySelectorAll(".merge-actions button")].map(b => b.textContent)';
      const expectAction = async (action) => {
        const label = action + (stacked ? " stack (2)" : "") + "…";
        await until(`JSON.stringify(${buttons}) === '${JSON.stringify([label, label])}'`);
      };
      await run('location.pathname = "/ship/example/widget/7"');
      await expectAction("Auto-merge");
      await run('document.querySelector("#merge-bottom .merge-actions button").click()');
      await until('!!document.querySelector(".merge-confirm")');
      world.plan.canMerge = true;
      await expectAction("Merge");
      await run('document.querySelector("#merge .merge-actions button").click()');
      await until('document.querySelector(".merge-confirm p")?.textContent.includes("Squash and merge")');
      world.plan.canMerge = false;
      world.plan.automatic = true;
      await until('document.querySelector("#merge").textContent.includes("Auto-merge on")');
      assert.deepEqual(await run(buttons), []);
      world.plan.automatic = false;
      world.plan.canEnable = false;
      await until('document.querySelector("#merge").textContent.includes("Auto-merge unavailable")');
      assert.deepEqual(await run(buttons), []);
      world.plan.canEnable = true;
      world.plan.blocked = "Waiting for approval";
      await until('document.querySelector("#merge-bottom").textContent.includes("Waiting for approval")');
      assert.deepEqual(await run(buttons), []);
      delete world.plan.blocked;
      world.plan.canMerge = null;
      await until('document.querySelector("#merge").textContent.includes("Merge readiness unknown")');
      assert.deepEqual(await run(buttons), []);
      assert.deepEqual(world.sent, []);
    });
  }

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
    await run('document.querySelector(".merge-actions button").click()');
    await run('document.querySelector(".merge-actions .main").click()');
    await until('document.querySelector("#merge").textContent.includes("Auto-merge enabled.")');
    assert.deepEqual(world.sent, [["/merge/auto", { pull: "example/widget#7", id: "PR_7", head: "abcdef123", base: "base1", revision: "reviewed" }]]);
    assert.equal(await run("location.pathname"), "/ship/example/widget/7");
  });

  test("Ship confirms auto-merge from the bottom panel without losing sync", async (t) => {
    const world = await visit(t, [], { width: 390 });
    const { run, until } = world.tab;
    world.diff = () => Response.json({ head: "abcdef123", base: "base1", total: 3, files: [] });
    await run('location.pathname = "/ship/example/widget/7"');
    await until('!!document.querySelector("#merge-bottom .merge-actions button")');
    assert.equal(await run('document.querySelector("#merge-bottom .layers-bar a:last-child").pathname'), "/ship/example/widget/8");
    assert.equal(await run("document.documentElement.scrollWidth <= innerWidth"), true);
    await run('document.querySelector("#merge-bottom .merge-actions button").click()');
    await until('document.activeElement === document.querySelector("#merge-bottom .merge-confirm-btns button:last-child")');
    await run('document.querySelector("#merge-bottom .merge-confirm-btns button:last-child").click()');
    await until('document.activeElement === document.querySelector("#merge-bottom .merge-actions button")');
    assert.deepEqual(world.sent, []);
    await run('document.querySelector("#merge-bottom .merge-actions button").click()');
    await until('!!document.querySelector("#merge-bottom .merge-confirm")');
    await run('document.querySelector("#merge-bottom .merge-actions .main").click()');
    await until('document.querySelector("#merge-bottom").textContent.includes("Auto-merge enabled.")');
    assert.match(await run('document.querySelector("#merge").textContent'), /Auto-merge enabled\./);
    assert.equal(await run('document.querySelectorAll(".merge-actions button").length'), 0);
    assert.deepEqual(world.sent, [["/merge/auto", { pull: "example/widget#7", id: "PR_7", head: "abcdef123", base: "base1", revision: "reviewed" }]]);
  });

  test("Ship shows merged state on load, detects merges while open, and refreshes Ship on return", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    world.ready = [pull(7)];
    world.plan = { canMerge: true };
    world.diff = () => Response.json({ head: "abcdef123", base: "base1", total: 3, files: [] });
    await run('location.hash = "ship"');
    await until('!!document.getElementById("pr-example/widget#7")');
    await run('document.querySelector("#ship .row").click()');
    await until('!!document.querySelector(".merge-actions button")');

    // A pending async merge triggers fast latest polling until /ship-status reports MERGED.
    world.mergeReply = () => Response.json({ message: "Merge requested. Checking status…", status: "pending" }, { status: 202 });
    await run('document.querySelector(".merge-actions button").click()');
    await run('document.querySelector(".merge-confirm .main").click()');
    await until('document.querySelector("#merge").textContent.includes("Checking status")');

    let polls = 0;
    world.checks = () => {
      polls++;
      return Response.json({
        state: polls >= 2 ? "MERGED" : "OPEN",
        head: "abcdef123", total: 4, failed: 0, running: 0, open: 0, read: at(NOW),
      });
    };
    await until('!!document.querySelector(".pr-state.merged")');
    assert.match(await run('document.querySelector("#merge").textContent'), /Merged\./);
    assert.match(await run('document.querySelector("#merge-bottom").textContent'), /Merged\./);
    assert.equal(await run('document.querySelectorAll(".merge-actions button").length'), 0);
    assert.ok(world.statusBodies.some((b) => b && typeof b === "object" && b.latest === true));

    // Polling stops once merged (wait beyond one full 60s simulated interval = 1000ms).
    const stopped = world.statusReads;
    await sleep(1200);
    assert.equal(world.statusReads, stopped);

    // Opening an already-merged PR shows Merged immediately and skips /merge/plan.
    world.pullState = "closed";
    world.pullMerged = true;
    world.checks = undefined;
    const plansBefore = world.planReads;
    await run('window.beforeOpen = true');
    await run('location.pathname = "/ship/example/widget/7"');
    await until('!window.beforeOpen && !!document.querySelector(".pr-state.merged") && document.querySelector("#merge")?.textContent.includes("Merged.")');
    assert.match(await run('document.querySelector("#merge").textContent'), /Merged\./);
    assert.equal(world.planReads, plansBefore);
    assert.equal(await run('document.querySelectorAll(".merge-actions button").length'), 0);
  });

  test("returning to Ship after a merged or already-closed diff refreshes inside the 10s window", async (t) => {
    const world = await visit(t, [], { script: "window.now = 100000; Date.now = () => window.now" });
    const { run, until } = world.tab;
    world.ready = [pull(7)];
    world.plan = { canMerge: true };
    world.diff = () => Response.json({ head: "abcdef123", base: "base1", total: 3, files: [] });
    await run('window.now += 12000; location.hash = "ship"');
    await until('!!document.getElementById("pr-example/widget#7")');

    // Open a diff that is already MERGED; returning within 2s (< ON_RETURN) must still refresh Ship.
    world.pullState = "closed";
    world.pullMerged = true;
    // Go back as soon as the badge is in the page, before the browser paints it.
    const loadsBefore = world.loads;
    world.ready = [];
    await run(`new MutationObserver((_, observer) => {
      if (!document.querySelector(".pr-state.merged")) return;
      observer.disconnect();
      window.now += 1000;
      document.querySelector(".ship-crumb a").click();
      window.returned = true;
    }).observe(document.body, { childList: true, subtree: true })`);
    await run('window.now += 1000; document.querySelector("#ship .row").click()');
    await until("window.returned");
    await until('location.pathname === "/ship" && !document.getElementById("pr-example/widget#7")');
    assert.equal(world.loads, loadsBefore + 1);
  });

  test("Ship hides merge controls on draft conversion and restores a reopened closed diff on return", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    world.plan = { canMerge: true };
    world.diff = () => Response.json({ head: "abcdef123", base: "base1", total: 3, files: [] });
    let reply = { state: "OPEN", draft: false, head: "abcdef123", total: 4, failed: 0, running: 0, open: 0, read: at(NOW) };
    world.checks = () => Response.json(reply);
    await run('location.pathname = "/ship/example/widget/7"');
    await until('!!document.querySelector(".merge-actions button")');

    // A pending merge followed by draft -> ready restores working merge controls.
    world.mergeReply = () => Response.json({ message: "Merge requested. Checking status…", status: "pending" }, { status: 202 });
    await run('document.querySelector(".merge-actions button").click()');
    await run('document.querySelector(".merge-confirm .main").click()');
    await until('document.querySelector("#merge").textContent.includes("Checking status")');
    assert.equal(world.sent.length, 1);

    // Converting to draft removes merge controls and shows Draft badge.
    reply = { ...reply, draft: true };
    await until('!!document.querySelector(".pr-state.draft")');
    assert.equal(await run('document.querySelectorAll(".merge-actions button").length'), 0);

    // Returning to ready-for-review restores working merge controls that can confirm again.
    world.plan = { canMerge: false, canEnable: true };
    reply = { ...reply, draft: false };
    await until('!!document.querySelector(".merge-actions button")');
    world.mergeReply = () => Response.json({ message: "Auto-merge enabled.", status: "auto" });
    await run('document.querySelector(".merge-actions button").click()');
    await run('document.querySelector(".merge-confirm .main").click()');
    await until('document.querySelector("#merge").textContent.includes("Auto-merge enabled.")');
    assert.equal(world.sent.length, 2);

    // Closing shows Closed badge and stops periodic polling, but returning refreshes and restores if reopened.
    reply = { ...reply, state: "CLOSED", draft: false };
    await until('!!document.querySelector(".pr-state.closed")');
    const closedReads = world.statusReads;
    await sleep(1200);
    assert.equal(world.statusReads, closedReads);

    reply = { ...reply, state: "OPEN", draft: false };
    await run('dispatchEvent(new Event("focus"))');
    await until('!!document.querySelector(".merge-actions button")');
    assert.equal(await run('document.querySelector(".pr-state.closed")'), null);

    // Opening an already-CLOSED diff must not flip back to OPEN from a cached non-latest OPEN read.
    world.pullState = "closed";
    world.pullMerged = false;
    world.checks = () => Response.json({ state: "OPEN", draft: false, head: "abcdef123", total: 4, failed: 0, running: 0, open: 0, read: at(NOW) });
    await run('window.beforeOpen = true');
    await run('location.pathname = "/ship/example/widget/7"');
    await until('!window.beforeOpen && !!document.querySelector(".pr-state.closed") && document.getElementById("checks")?.textContent.includes("4 of 4 checks finished")');
    assert.equal(await run('document.querySelectorAll(".merge-actions button").length'), 0);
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
    await until('document.querySelector("nav [aria-current]")?.pathname === "/ship"');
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
    await until('document.querySelector("nav [aria-current]")?.pathname === "/ship"');
    await run('window.failTap()');
    await until('!!document.getElementById("pr-example/widget#7")');
  });

  test("filtering, folding, repo pills and selection work across SPA views", async (t) => {
    const world = await visit(t, [
      ...many(11),
      item(12, { repo: "Example/Gadget", title: "Gadget issue" }),
    ]);
    const { run, until } = world.tab;
    const selectedTitle = 'document.querySelector(".selected a")?.textContent';
    assert.equal(await run('document.querySelector("#more-waiting button").getAttribute("aria-expanded")'), "false");
    assert.equal(await run('document.querySelector(".selected")'), null);
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }))`);
    assert.equal(await run(selectedTitle), "Example 1");
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "J", bubbles: true }))`);
    assert.equal(await run(selectedTitle), "Example 2");
    world.items = [item(20), ...world.items.map((it) => it.id === 2 ? item(2, { title: "<new>" }) : it)];
    await until(`${selectedTitle} === "<new>"`);
    world.inventory = { owner: "example", checked: NOW, rows: {
      "example/gadget#12": { kind: "issue", title: "Gadget issue", linked: [], updated: at(NOW) },
    } };
    await until('!!document.getElementById("inventory")');
    assert.equal(await run(`document.querySelectorAll('.repo-pills button[title="Example/Gadget"]').length`), 0);
    // Repo filter pill narrows to gadget and clears on Escape.
    await run(`document.querySelector('.repo-pills button[title="example/gadget"]').click()`);
    assert.equal(await run('document.querySelectorAll(".wait").length'), 1);
    assert.equal(await run('document.querySelector(".wait a.title").textContent'), "Gadget issue");
    assert.equal(await run('document.querySelector("#inventory a.title").textContent'), "Gadget issue");
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
    assert.equal(await run('document.querySelectorAll(".wait").length'), 6);
    // Text filter reveals folded items and restores fold on clear.
    await run(`{ const input = document.getElementById("filter"); input.value = "Gadget issue"; input.dispatchEvent(new Event("input", { bubbles: true })); }`);
    assert.equal(await run('!!document.getElementById("w12")'), true);
    await run(`{ const input = document.getElementById("filter"); input.value = ""; input.dispatchEvent(new Event("input", { bubbles: true })); }`);
    assert.equal(await run('document.querySelector("#more-waiting button").getAttribute("aria-expanded")'), "false");
    world.ready = [pull(5)];
    world.work = [{ name: "example/widget#7", url: item(7).url, by: { agent: "helper", session: "abc" }, since: at(NOW) }];
    await until('document.querySelector(\'nav a[href="/agents"] .nav-count\')?.textContent === "1"');
    await run(`document.querySelector('nav a[href="/ship"]').click()`);
    await until('location.pathname === "/ship" && !!document.getElementById("pr-example/widget#5")');
    assert.equal(await run('document.getElementById("pr-example/widget#5").querySelector(".stat-add").textContent'), "+41");
    assert.equal(await run('document.getElementById("pr-example/widget#5").querySelector(".stat-del").textContent'), "−9");
    await run(`document.querySelector('nav a[href="/agents"]').click()`);
    await until('location.pathname === "/agents" && !!document.querySelector("#s-work .agent-row")');
    assert.match(await run('document.getElementById("s-work").textContent'), /helper.*abc/);
  });

  test("Enter follows the selected match and triage hotkeys show Undo toasts", async (t) => {
    const world = await visit(t, many(3), { script: "" });
    const { run, until } = world.tab;
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }));
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }));
      const search = document.getElementById("filter");
      search.focus();
      search.value = "Never answered";
      search.dispatchEvent(new Event("input", { bubbles: true }));
      search.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }))`);
    assert.equal(await run('document.activeElement.closest(".row").id'), "w2");
    // Held 'd' key (repeat: true) does not dismiss multiple rows.
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "d", repeat: true, bubbles: true }))`);
    assert.equal(await run('!!document.getElementById("w2")'), true);
    // Press 'd' to mark w2 done, then Undo from the floating toast.
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "d", bubbles: true }))`);
    await until('!document.getElementById("w2") && !!document.querySelector(".toast-undo")');
    await run('document.querySelector(".toast-undo").click()');
    await until('!!document.getElementById("w2")');
    // Press 'i' to ignore selected item, verify it appears in Settings and can be restored there.
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }));
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "i", bubbles: true }))`);
    await until('!!document.querySelector(".toast-undo")');
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "6", bubbles: true }))`);
    await until('location.pathname === "/settings" && document.querySelectorAll("#ignored li").length === 1');
    await run('document.querySelector("#ignored button").click()');
    await until('document.querySelectorAll("#ignored li").length === 0');
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "1", bubbles: true }))`);
    await until('location.pathname === "/" && document.querySelectorAll(".wait").length === 3');
  });

  test("Settings shows ignored repositories, parked PRs, unseen items and coverage checks", async (t) => {
    const world = await visit(t, [item(1)], { script: "" });
    world.unseen = [{ id: 9, repo_id: 6, name: "example/private#9", url: "https://github.com/example/private/issues/9", title: "Private thread", why: "private" }];
    world.stuck = [pull(4, { why: ["it has a conflict"] })];
    const { run, until } = world.tab;
    await run('document.getElementById("state").click()');
    await until('document.querySelector(\'nav a[href="/ship"] .nav-count\')?.textContent === "1"');
    // Ignore repository from Inbox.
    await run(`document.querySelector('#w1 button[aria-label^="Ignore repository"]').click()`);
    await until('!document.getElementById("w1") && !!document.querySelector(".toast-undo")');
    // Navigate to Ship and park the stuck PR with 'p'.
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "2", bubbles: true }))`);
    await until('!!document.getElementById("pr-example/widget#4")');
    const focused = await run(`{
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }));
      const row = document.activeElement.closest(".row")?.id;
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "p", bubbles: true }));
      row;
    }`);
    assert.equal(focused, "pr-example/widget#4");
    try {
      await until(`!document.getElementById("pr-example/widget#4") && !!document.querySelector(".toast-undo")
        && document.querySelector(".toast-text")?.textContent === "Parked — Example 4"`);
    } catch (error) {
      const state = await run(`({
        rowVisible: !!document.getElementById("pr-example/widget#4"),
        toast: document.querySelector(".toast-text")?.textContent,
        undo: !!document.querySelector(".toast-undo")
      })`);
      t.diagnostic(JSON.stringify({ focused, parkRequest: world.parkRequest ?? null, ...state }));
      throw error;
    }
    // Open Settings and verify every card is populated and restorable.
    await run(`document.querySelector('nav a[href="/settings"]').click()`);
    await until('location.pathname === "/settings" && !!document.querySelector("#ignored-repositories li")');
    assert.equal(await run('document.querySelectorAll("#ignored-repositories li").length'), 1);
    assert.equal(await run('document.querySelectorAll("#parked li").length'), 1);
    assert.equal(await run('document.querySelectorAll("#unseen li").length'), 1);
    assert.ok(await run('document.querySelectorAll("#proof li").length > 0'));
    await run('document.querySelector("#ignored-repositories button").click()');
    await until('document.querySelectorAll("#ignored-repositories li").length === 0');
    await run('document.querySelector("#parked button").click()');
    await until('document.querySelectorAll("#parked li").length === 0');
    await run('document.querySelector("#unseen button").click()');
    await until('document.querySelectorAll("#unseen li").length === 0 && document.querySelectorAll("#ignored li").length === 1');
  });

  test("withdrawn incidents leave the inbox but remain in history", async (t) => {
    const world = await visit(t, [item(1), item(2, { repo: "example/gadget" })]);
    const { run, until } = world.tab;
    const incident = { item: 1, resource: "oak", kind: "disk-pressure", external_id: "disk/1", provider: "fleet", title: "Low disk space", updated: NOW };
    world.incidents = Array.from({ length: 9 }, (_, i) => ({ ...incident, item: i + 1 }));
    await until('document.querySelector("#incident-1 .title")?.textContent === "Low disk space"');
    await run(`document.querySelector('.repo-pills button[title="example/gadget"]').click()`);
    assert.equal(await run('document.querySelectorAll(".wait").length'), 1);
    assert.equal(await run('document.querySelector("#incident-1 .title")?.textContent'), "Low disk space");
    assert.equal(await run('document.getElementById("incident-9")'), null);
    const search = (q) => run(`{ const input = document.getElementById("filter"); input.value = ${JSON.stringify(q)}; input.dispatchEvent(new Event("input", { bubbles: true })); }`);
    await search("unrelated");
    assert.equal(await run('document.getElementById("incident-1")'), null);
    await search("disk");
    await until('!!document.getElementById("incident-1")');
    await search("");
    await run(`document.querySelector('nav a[href="/settings"]').click()`);
    await until('location.pathname === "/settings"');
    await run('location.hash = "incident-9"');
    await until('!!document.getElementById("incident-9")');
    world.incidents = [];
    world.history = [{ ...incident, event: 2, received: NOW, state: "cancelled", title: "Space recovered" }];
    await until('!document.getElementById("s-incidents")');
    await run(`document.querySelector('nav a[href="/settings"]').click()`);
    await until('!!document.querySelector("#incident-history button")');
    assert.equal(await run('document.querySelector("#incident-history li")'), null);
    await run('document.querySelector("#incident-history button").click()');
    await until('document.querySelector("#incident-history .meta")?.textContent.includes("cancelled")');
    assert.equal(await run('document.querySelector("#incident-history .title").textContent'), "Space recovered");
  });

  test("handled workflows retain an anchor and return to the failure list", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    const key = (key) => run(`document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {key:"${key}", bubbles:true}))`);
    const failure = { run: 12, name: "Build", repo: "example/widget", attempt: 1, updated: NOW };
    world.failures = [{ ...failure, quiet: 1, agent: "bot", agent_until: NOW + 60 }];
    await until('!!document.querySelector("#handling #failure-12")');
    await run('location.hash = "failure-12"');
    await until('!!document.querySelector("#handling[open] #failure-12.selected")');
    assert.match(await run('document.getElementById("failure-12").innerText'), /investigating/);
    await key("j");
    await until('document.querySelector(".selected")?.id === "failure-12"');
    world.failures = [{ ...failure, newer_run: 13, newer_attempt: 1, newer_status: "waiting" }];
    await until('document.activeElement.matches("#s-failures #failure-12.selected a")');
    assert.equal(await run('document.querySelector("#failure-12 .newer-run").innerText'), "Newer run waiting");
    assert.equal(await run('document.querySelector("#failure-12 .newer-run").href'), "https://github.com/example/widget/actions/runs/13/attempts/1");
    assert.equal(await run('!!document.getElementById("handling")'), false);
    world.failures = [{ ...failure, quiet: 1 }];
    await until('document.activeElement.matches("#handling[open] #failure-12.selected a")');
  });

  test("a failed workflow can be marked done and taken back", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    world.failures = [1, 2].map((id) => ({ run: id, item: id + 10, name: `Build ${id}`, repo: "example/widget", attempt: 1, updated: NOW }));
    await until('!!document.getElementById("failure-2")');
    await run('document.querySelector("#failure-1 button").focus()');
    await run('document.querySelector("#failure-1 button").click()');
    await until('!document.getElementById("failure-1")');
    await until('document.activeElement.closest(".row")?.id === "failure-2"');
    assert.match(await run('document.getElementById("headline").textContent'), /1 failed workflow/);
    await until('!!document.querySelector(".toast-undo")');
    await run('document.querySelector(".toast-undo").click()');
    await until('!!document.getElementById("failure-1")');
    await until('document.body.innerText.includes("Restored — Build 1")');
    // The same with the keyboard, and from Settings.
    await run('location.hash = "failure-2"');
    await until('document.querySelector(".selected")?.id === "failure-2"');
    await run('document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "d", bubbles: true }))');
    await until('!document.getElementById("failure-2")');
    await run('location.hash = "done"');
    await until('document.querySelector("#done .title")?.textContent === "Build 2"');
    await run('document.querySelector("#done button").click()');
    await until('!document.getElementById("done")');
    assert.equal(world.failures.some((it) => it.done_at), false);
    // A success can end it before Undo.
    await run('location.hash = "failure-1"');
    await until('!!document.querySelector("#failure-1 button")');
    await run('document.querySelector("#failure-1 button").click()');
    await until('!!document.querySelector(".toast-undo")');
    world.failures = [];
    await run('document.querySelector(".toast-undo").click()');
    await until('document.body.innerText.includes("Already changed — Build 1")');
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
    await until('!!document.getElementById("ship")');
    world.ready = [pull(1), pull(7)];
    await until('document.querySelector(".selected")?.id === "pr-example/widget#7"');
  });

  test("old list links open the right view and keyboard navigation works in Agents", async (t) => {
    const world = await visit(t, many(2));
    const { run, until } = world.tab;
    const claim = (n) => ({ name: item(n).name, url: item(n).url, by: { agent: "agent" }, since: at(NOW) });
    world.work = [claim(1), claim(2)];
    world.ready = Array.from({ length: 12 }, (_, i) => pull(i + 1));
    await run('location.hash = "more-ready"');
    await until('document.querySelector("#more-ready button")?.getAttribute("aria-expanded") === "true"');
    await run('location.hash = "s-ready"');
    await until('Math.abs(document.getElementById("s-ready").getBoundingClientRect().top) < 2');
    for (const hash of ["pr-example/widget#7", "pr-example/widget%238"]) {
      await run(`location.hash = "${hash}"`);
      await until(`document.querySelector(".selected")?.id === "${decodeURIComponent(hash)}"`);
    }
    await run('location.hash = "work"');
    await until('document.querySelectorAll("#s-work .agent-row").length === 2');
    await run('document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true })); document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }))');
    world.work.unshift(claim(3));
    await until('document.querySelectorAll("#s-work .agent-row").length === 3');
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
    assert.equal(await run('document.querySelector("#rest .rest-toggle").getAttribute("aria-expanded")'), "false");
    await run(`{ const input = document.getElementById("filter"); input.value = "Example 2"; input.dispatchEvent(new Event("input", { bubbles: true })); }`);
    assert.equal(await run('document.querySelector("#rest .rest-toggle").getAttribute("aria-expanded")'), "true");
    assert.equal(await run('!!document.getElementById("pr-example/widget#2")'), true);
    await run(`{ const input = document.getElementById("filter"); input.value = ""; input.dispatchEvent(new Event("input", { bubbles: true })); }`);
    assert.equal(await run('document.querySelector("#rest .rest-toggle").getAttribute("aria-expanded")'), "false");
    await run(`document.querySelector('nav a[href="/activity"]').click()`);
    await until('location.pathname === "/activity"');
    await run(`document.querySelector('nav a[href="/sync"]').click()`);
    await until('location.pathname === "/sync"');
  });

  test("SPA navigation fetches fresh views on return and recovers from initial load errors", async (t) => {
    const world = await visit(t, []);
    world.indexed = 2;
    const { run, until } = await browser.tab(world.origin + "/sync", { script: "" });
    await until('document.querySelector(".coverage")?.textContent.includes("2 of 9")');
    await run("window.same = true");
    // Navigate away while dashboard is down; initial dashboard load shows retryable error.
    world.down = true;
    await run(`document.querySelector('nav a[href="/"]').click()`);
    await until('document.querySelector("#old")?.textContent.includes("Could not load your lists")');
    world.down = false;
    await run('document.querySelector("#old button").click()');
    await until('!!document.getElementById("inbox")');
    // Returning to Sync fetches fresh data instead of reusing the initial bootstrap snapshot.
    world.indexed = 7;
    await run(`document.querySelector('nav a[href="/sync"]').click()`);
    await until('document.querySelector(".coverage")?.textContent.includes("7 of 9")');
    assert.equal(await run("window.same"), true);
    // A failed initial Sync load reports an error rather than claiming the GitHub App is unconfigured.
    await run(`document.querySelector('nav a[href="/"]').click()`);
    await until('!!document.getElementById("inbox")');
    world.down = true;
    await run(`document.querySelector('nav a[href="/sync"]').click()`);
    await until('document.querySelector("#sync-snapshot .doubt")?.textContent.includes("Could not load sync status")');
    assert.equal(await run('document.querySelector("#sync-snapshot").textContent.includes("GitHub App required")'), false);
    // Opening a collapsed "other pull request" stays inside the SPA.
    world.down = false;
    world.rest = [pull(7, { state: "settling", why: ["waiting on review"] })];
    world.diff = () => Response.json({ head: "abcdef123", base: "base1", total: 3, files: [] });
    await run(`document.querySelector('nav a[href="/ship"]').click()`);
    await until('!!document.getElementById("state")');
    await run('document.getElementById("state").click()');
    await until('!!document.querySelector("#rest .rest-toggle")');
    await run('document.querySelector("#rest .rest-toggle").click()');
    await until('!!document.getElementById("pr-example/widget#7")');
    await run('document.getElementById("pr-example/widget#7").click()');
    await until('location.pathname === "/ship/example/widget/7" && !!document.querySelector(".pr-card")');
    assert.equal(await run("window.same"), true);
  });

  test("Ship Park brightens on hover and keyboard selection on desktop", async (t) => {
    const world = await visit(t, [], { width: 1280, height: 800 });
    const { run, until, point } = world.tab;
    world.ready = [pull(1)];
    await run('location.hash = "ship"');
    await until('!!document.querySelector("#ship .park-btn")');
    await until('Number(getComputedStyle(document.querySelector("#ship .park-btn")).opacity) < 0.6');
    const box = await run('document.querySelector("#ship .row").getBoundingClientRect().toJSON()');
    await point(box.left + 20, box.top + 10);
    await until('getComputedStyle(document.querySelector("#ship .park-btn")).opacity === "1"');
    await point(0, 0);
    await until('Number(getComputedStyle(document.querySelector("#ship .park-btn")).opacity) < 0.6');
    await run(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }))`);
    await until('getComputedStyle(document.querySelector("#ship .park-btn")).opacity === "1"');
  });

  test("an update keeps what is open and where the user is", async (t) => {
    const world = await visit(t, many(20));
    const { run, until } = world.tab;
    await run(`document.querySelector("#more-waiting button").click()`);
    await until(`!!document.getElementById("w12")`);
    await run(`document.getElementById("w12").scrollIntoView(); document.querySelector("#w12 button").focus({ preventScroll: true })`);
    const before = await run(top("w12"));
    world.items = [item(100), ...world.items.filter(({ id }) => id !== 3 && id !== 11), item(101)];
    world.ready = [pull(7)];
    await until(`!!document.getElementById("w101")`);
    assert.ok(Math.abs((await run(top("w12"))) - before) < 1.5, "the row stays in its place");
    assert.equal(await run(`document.querySelector("#more-waiting button").getAttribute("aria-expanded")`), "true");
    assert.equal(await run(`document.activeElement.closest(".row").id`), "w12");
    assert.equal(await run(`document.getElementById("w3")`), null);
    assert.equal(await run("window.same"), true);
    assert.equal(await run("document.title"), "20 waiting for you and 1 ready to merge · guichet");
    const order = await run(`[...document.querySelectorAll(".row")].map(({ id }) => id).join()`);
    assert.equal(order, world.items.map(({ id }) => `w${id}`).join());
  });

  test("on Ship, the row under the pointer stays", async (t) => {
    const world = await visit(t, many(30), { width: 1200 });
    const { run, until, point } = world.tab;
    const ready = Array.from({ length: 30 }, (_, i) => pull(i + 1));
    world.ready = ready;
    const read = "pr-example/widget#9";
    await run(`location.hash = "ship"`);
    await until(`!!document.querySelector("#more-ready button")`);
    await run(`document.querySelector("#more-ready button").click()`);
    await until(`!!document.getElementById("${read}")`);
    await run(`document.getElementById("${read}").scrollIntoView({ block: "center" })`);
    const left = await run(`document.getElementById("${read}").getBoundingClientRect().left`);
    const before = await run(top(read));
    await point(left + 20, before + 10);
    await until(`document.getElementById("${read}").matches(":hover")`);
    world.items = [item(100), ...world.items];
    world.ready = [pull(100), pull(101), pull(102), ...ready];
    await until(`!!document.getElementById("pr-example/widget#100")`);
    assert.ok(Math.abs((await run(top(read))) - before) < 1.5, "the row stays in its place");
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
    assert.equal(await run(`!!document.getElementById("old")`), false, "nothing moves under their finger");
    await run("clearInterval(touching)");
    await until(`!!document.getElementById("w3")`);
    assert.equal(await run(visible("state")), true);
  });

  test("nor when an update fails while they do", async (t) => {
    // Freeze the accelerated clock at the touch, just before fetch returns
    // the failure. A busy browser cannot skip past the four-second guard.
    const world = await visit(t, many(2), { script: FASTER + `{
      const original = window.fetch;
      window.fetch = async function (...args) {
        const response = await original.apply(this, args);
        if (args[0] === "/ui/inbox" && !response.ok && !window.releaseTouch) {
          const clock = Date.now;
          const touched = clock();
          Date.now = () => touched;
          // The page waits four seconds at a time while the touch lasts.
          const wait = window.setTimeout;
          window.looks = 0;
          window.setTimeout = (run, ms) => wait(() => {
            run();
            if (ms === 4000) window.looks++;
          }, ms);
          window.releaseTouch = () => { Date.now = clock; };
          dispatchEvent(new Event("pointerdown"));
        }
        return response;
      };
    }` });
    const { run, until } = world.tab;
    world.down = true;
    await until(`!!window.releaseTouch && !(${visible("state")})`);
    assert.equal(await run(`!!document.getElementById("old")`), false, "nothing moves under their finger");
    await until("window.looks >= 3");
    assert.equal(await run(`!!document.getElementById("old")`), false, "nor later, until the touch ends");
    await run("window.releaseTouch()");
    await until(`!!document.getElementById("old")`);
  });

  test("inventory supports keyboard selection, filters and moving groups", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    const entry = { title: "Quiet work", kind: "issue", linked: [], updated: at(NOW) };
    world.inventory = { owner: "example", checked: NOW, rows: { "example/widget#7": entry } };
    await until('!!document.querySelector("#inventory-Unclaimed button")');
    const key = (key) => run(`document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {key:"${key}", bubbles:true}))`);
    await run('document.querySelector("#inventory-Unclaimed button").click()');
    await until('!!document.querySelector("#inventory-Unclaimed .row")');
    await key("j");
    await until('document.activeElement.matches("#inventory-Unclaimed a.title")');
    entry.reminder = "2099-01-01";
    await until('document.activeElement.matches("#inventory-Deferred a.title")');
    await run('document.querySelector("#inventory-Deferred button").click()');
    await until('!document.querySelector("#inventory .row")');
    await key("/");
    await run('document.activeElement.value = "Quiet"; document.activeElement.dispatchEvent(new Event("input", {bubbles:true}))');
    await until('!!document.querySelector("#inventory-Deferred .row")');
    await key("Enter");
    await until('document.activeElement.matches("#inventory-Deferred a.title")');
    await key("Escape");
    await until('!document.querySelector("#inventory .row")');
    assert.equal(await run('document.activeElement.tagName'), 'INPUT');
    await run('location.hash = "inventory-example/widget%237"');
    await until('!!document.querySelector("#inventory-Deferred .row.selected")');
  });

  for (const keyboard of [false, true]) test(`Done preserves inventory focus (${keyboard ? "keyboard fallback" : "focused link"})`, async (t) => {
    const world = await visit(t, [item(7)]);
    world.inventory = { owner: "example", checked: NOW, rows: {
      "example/widget#7": { kind: "issue", title: "Quiet work", linked: [], updated: at(NOW) },
    } };
    const { run, until } = world.tab;
    await until('!!document.querySelector("#inventory-Needs-you button:not(:disabled)")');
    await run('document.querySelector("#inventory-Needs-you button").click()');
    await until('!!document.querySelector("#inventory-Needs-you a.title")');
    world.slow = 50;
    if (keyboard) {
      await run('document.body.dispatchEvent(new KeyboardEvent("keydown", {key:"j", bubbles:true}))');
      await until('document.activeElement.matches("#w7 a.title")');
      await run('document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {key:"d", bubbles:true}))');
    } else {
      await run('document.querySelector("#w7 button").click(); document.querySelector("#inventory-Needs-you a.title").focus()');
    }
    await until('document.activeElement.matches("#inventory-Unclaimed a.title")');
  });

  test("nothing to do, undo toast, and Settings recovery", async (t) => {
    const world = await visit(t, many(10), {
      script: `{
        window.speed = 1;
        const [wait, now, start] = [setTimeout, Date.now, Date.now()];
        window.setTimeout = (run, ms) => wait(run, ms / window.speed);
        Date.now = () => start + (now() - start) * window.speed;
      }`,
    });
    const { run, until } = world.tab;
    // Observe the Undo button inside the
    // browser so a busy runner cannot miss it between DevTools requests.
    world.slow = 30;
    await run(`{
      window.undoEvents = [];
      const record = (event) => {
        window.undoEvents.push([Math.round(performance.now()), event]);
        if (window.undoEvents.length > 40) window.undoEvents.shift();
      };
      const request = window.fetch;
      window.fetch = async (...args) => {
        record("request " + args[0]);
        const response = await request(...args);
        record("response " + args[0]);
        return response;
      };
      let toast = false;
      const observer = new MutationObserver(() => {
        const visible = !!document.querySelector(".toast-undo");
        if (toast !== visible) record(visible ? "Undo appeared" : "Undo disappeared");
        toast = visible;
        if (document.getElementById("w2") || document.getElementById("w3")) return;
        const btn = document.querySelector(".toast-undo");
        if (!btn) return;
        observer.disconnect();
        window.beforeUndo = document.querySelector("#headline").textContent;
        btn.click();
      });
      observer.observe(document.body, { childList: true, subtree: true });
      for (const id of [2, 3]) {
        record("Done " + id);
        document.querySelector("#w" + id + " button").click();
      }
    }`);
    try {
      await until("window.beforeUndo !== undefined");
    } catch (error) {
      t.diagnostic(JSON.stringify({ sent: world.sent, events: await run("window.undoEvents") }));
      throw error;
    }
    assert.deepEqual(world.sent.slice(0, 2).map(([id]) => id), [2, 3]);
    assert.equal(await run("window.beforeUndo"), "8 waiting");
    await until(`!!document.getElementById("w3")`);
    assert.equal(await run("window.same"), true);
    assert.equal(await run(`document.querySelector("#headline").textContent`), "9 waiting");
    // Undo the other one from Settings, then accelerate timers to verify periodic refresh resumes.
    await run(`window.speed = ${SPEED}; document.querySelector('nav a[href="/settings"]').click()`);
    await until(`document.querySelectorAll("#done li").length === 1`);
    await run(`document.querySelector("#done button").click()`);
    await until(`!document.getElementById("done")`);
    await run(`document.querySelector('nav a[href="/"]').click()`);
    await until(`!!document.getElementById("w2")`);
    // The page still updates itself after several taps.
    world.items = [...world.items, item(50)];
    await until(`document.querySelector("#headline").textContent === "11 waiting"`);
    assert.deepEqual(world.origins, Array(4).fill(world.origin));
  });

  test("a tap is about what the user saw, also if others are still on their way", async (t) => {
    const world = await visit(t, many(4));
    const { run, until } = world.tab;
    world.slow = 200;
    await run(`for (const id of [1, 2, 3]) document.querySelector("#w" + id + " button").click()`);
    // Someone writes before the answers to the first ones arrive.
    world.items = world.items.map((it) => (it.id === 3 ? { ...it, since: at(NOW - 60) } : it));
    await until(`!document.getElementById("w1") && !document.getElementById("w2") && !document.getElementById("w3")`);
    assert.deepEqual(world.sent, [1, 2, 3].map((id) => [id, NOW - 3600]));
  });

  test("the answer to a tap waits while the user touches something else", async (t) => {
    const world = await visit(t, many(4));
    const { run, until } = world.tab;
    const { loads } = world;
    world.slow = 200;
    await run(`document.querySelector("#w1 button").focus(); document.querySelector("#w1 button").click(); ${TOUCH}`);
    await eventually(() => world.loads > loads, "the answer is there");
    await sleep(300);
    assert.equal(await run(`!!document.getElementById("w1")`), true, "nothing moves under their finger");
    // The next tap doesn't wait for that, and shows both.
    await run(`clearInterval(touching); document.querySelector("#w2 button").click()`);
    await until(`!document.getElementById("w1") && !document.getElementById("w2")`);
  });

  test("an insertion after dismissal keeps focus on the last visible neighbor", async (t) => {
    // A scroll after the clock jump can defer refresh until four idle seconds pass.
    const world = await visit(t, many(10), { script: `
      const now = Date.now;
      window.offset = 0;
      Date.now = () => now() + window.offset;
    ` });
    const { run, until } = world.tab;
    const focus = 'document.activeElement.closest(".row")?.id';
    await run('document.querySelector("#w6 button").focus(); document.querySelector("#w6 button").click()');
    await until('!!document.querySelector(".toast-undo") && !!document.getElementById("w7")');
    assert.equal(await run(focus), "w5");
    // Row 7 became visible after dismissal but the next refresh folds it away.
    world.items = [item(100), ...world.items];
    await run('window.offset += 12000; dispatchEvent(new Event("focus"))');
    await until('!!document.getElementById("w100")');
    assert.equal(await run('document.querySelector("#more-waiting button").getAttribute("aria-expanded")'), "false");
    assert.equal(await run(focus), "w5");
  });

  for (const first of ["refresh", "tap"]) {
    test(`dismissing a focused row keeps the fold when the ${first} finishes first`, async (t) => {
      // Hold the first snapshot of each kind until both requests are in flight.
      const world = await visit(t, many(10), { script: `
        window.now = 100000;
        Date.now = () => window.now;
        const original = window.fetch;
        window.fetch = async (...args) => {
          const response = await original(...args);
          const key = args[1]?.method === "POST" ? "tap" : "refresh";
          if (!window[key]) {
            const snapshot = await response.json();
            response.json = () => new Promise(resolve => { window[key] = () => resolve(snapshot); });
          }
          return response;
        };
      ` });
      const { run, until } = world.tab;
      const expanded = 'document.querySelector("#more-waiting button").getAttribute("aria-expanded")';
      const focus = 'document.activeElement.closest(".row")?.id';
      world.items = [item(100), ...world.items];
      await run('window.now += 12000; dispatchEvent(new Event("focus"))');
      await until("!!window.refresh");
      await run('document.querySelector("#w6 button").focus(); document.querySelector("#w6 button").click()');
      await until("!!window.tap");
      await run(`window.${first}()`);
      const refreshed = '!document.getElementById("state").disabled';
      const dismissed = '!!document.querySelector(".toast-undo") && !!document.getElementById("w100")';
      await until(first === "tap" ? dismissed : refreshed);
      await run(first === "tap" ? "window.refresh()" : "window.tap()");
      await until(`${refreshed} && ${dismissed}`);
      assert.equal(await run(expanded), "false");
      assert.equal(await run(focus), "w5");

      await run('document.querySelector("#more-waiting button").click()');
      await until('!!document.getElementById("w7")');
      assert.equal(await run('!!document.getElementById("w6")'), false);
      await run('document.querySelector("#w7 button").focus(); document.querySelector("#w7 button").click()');
      await until('!document.getElementById("w7")');
      assert.equal(await run(expanded), "true");
      assert.equal(await run(focus), "w8");
    });
  }

  test("no update gets in the way of a slow tap", async (t) => {
    const world = await visit(t, many(2));
    const { run, until } = world.tab;
    // Longer than the time between two updates.
    world.slow = 1500;
    await run(`document.querySelector("#w1 button").click()`);
    await until(`!document.getElementById("w1")`);
    assert.equal(world.meanwhile, 0, "it would show the list from before the tap");
    // Afterwards, it goes on.
    world.items = many(3);
    await until(`!!document.getElementById("w3")`);
  });

  test("a page that can't be updated says so, and recovers", async (t) => {
    const world = await visit(t, many(2));
    const { run, until } = world.tab;
    assert.deepEqual([await run(`!!document.getElementById("old")`), await run(visible("state"))], [false, true]);
    world.down = true;
    await until(`!!document.getElementById("old")`);
    assert.equal(await run(visible("state")), false, "it doesn't say that nothing was missed");
    assert.equal(await run(`document.querySelectorAll(".wait").length`), 2, "the lists stay");
    await run(`document.querySelector("#w1 button").click()`);
    await until(`document.querySelector(".toast.error")?.textContent.includes("failed")`);
    assert.equal(await run(`document.querySelector("#w1 button").disabled`), false);
    world.down = false;
    await until(`!document.getElementById("old")`);
    assert.equal(await run(visible("state")), true);
  });

  test("nothing jumps when the page recovers", async (t) => {
    const world = await visit(t, many(20), { height: 115 });
    const { run, until } = world.tab;
    world.down = true;
    await until(`!!document.getElementById("old")`);
    // Only the end of the banner is on the screen, above the headline.
    await run(`scrollTo(0, document.getElementById("old").getBoundingClientRect().bottom + scrollY - 10)`);
    const before = await run(top("headline"));
    world.down = false;
    await until(`!document.getElementById("old")`);
    assert.ok(Math.abs((await run(top("headline"))) - before) < 1.5, "the headline stays in its place");
  });

  test("favicon indicators update live for inbox and ready-to-ship changes, including in the background", async (t) => {
    const world = await visit(t, []);
    const { run, until } = world.tab;
    const icon = 'document.querySelector(\'link[rel="icon"]\')?.getAttribute("href")';
    assert.equal(await run(icon), "/favicon.svg");

    world.items = [item(1)];
    await until(`${icon} === "/favicon.svg?badge=inbox"`);

    world.ready = [pull(7)];
    await until(`${icon} === "/favicon.svg?badge=both"`);

    await run('document.querySelector("#w1 button").click()');
    await until(`${icon} === "/favicon.svg?badge=ready"`);

    await run('Object.defineProperty(document, "hidden", { configurable: true, value: true })');
    world.ready = [];
    await until(`${icon} === "/favicon.svg"`);
    world.items = [item(2)];
    await until(`${icon} === "/favicon.svg?badge=inbox"`);
    await run("delete document.hidden");
  });

  test("the page after an error becomes the lists", async (t) => {
    const world = await visit(t, many(2));
    world.down = true;
    await world.tab.run("location.reload()").catch(() => {});
    await world.tab.until(`document.querySelector("h1").textContent === "guichet can't show your lists"`);
    world.down = false;
    await world.tab.until(`document.querySelectorAll(".wait").length === 2`);
  });

  test("WebSocket push updates dashboard, Activity, Sync and Ship detail immediately and falls back when disconnected", async (t) => {
    // Use real wall-clock timers (no FASTER) so a 60s poll could never fire during this test.
    const world = await visit(t, many(2), { ws: true, script: "" });
    const { run, until } = world.tab;
    await until(`document.getElementById("state")?.dataset.live === "true"`);

    // Push updates Inbox right away without waiting for a poll.
    world.items = many(3);
    world.push(["inbox"]);
    await until(`!!document.getElementById("w3")`);

    // Activity updates on push and stays quiet on unrelated topics.
    world.activity = [{ repo: "example/widget", kind: "issue", number: 1, title: "Initial", updated: at(NOW) }];
    await run(`document.querySelector('nav a[href="/activity"]').click()`);
    await until(`document.querySelector("#activity-results")?.textContent.includes("Initial")`);
    world.activity = [{ repo: "example/widget", kind: "issue", number: 2, title: "Pushed issue", updated: at(NOW) }];
    world.push(["activity"]);
    await until(`document.querySelector("#activity-results")?.textContent.includes("Pushed issue")`);

    // Sync shows Live updates and updates on sync push.
    world.indexed = 2;
    await run(`document.querySelector('nav a[href="/sync"]').click()`);
    await until(`document.querySelector("#sync-status")?.textContent.includes("Live updates") && document.querySelector("#sync-snapshot")?.dataset.indexed === "2"`);
    world.indexed = 5;
    world.push(["sync"]);
    await until(`document.querySelector("#sync-status")?.textContent.includes("3 more indexed")`);

    // Ship detail refreshes checks immediately when a ship push arrives.
    world.diff = () => Response.json({ head: "abcdef123", base: "base1", total: 3, files: [], more: false });
    world.statusReads = 0;
    let checkPass = 0;
    world.checks = () => {
      checkPass++;
      return Response.json({ head: "abcdef123", total: 4, failed: 0, running: checkPass === 1 ? 2 : 0, open: 0, read: new Date().toISOString() });
    };
    const shipTab = await browser.tab(world.origin + "/ship/example/widget/7", { script: "" });
    await shipTab.until(`document.body.textContent.includes("2 of 4 checks finished")`);
    await shipTab.until('document.querySelector("#merge button")?.textContent.startsWith("Auto-merge")');
    await eventually(() => world.wsClients.size >= 1, "ship tab websocket connected");
    // Wait out the 2s burst cooldown before pushing the check update.
    await sleep(2100);
    world.plan = { canMerge: true };
    world.push(["ship"]);
    await shipTab.until(`document.body.textContent.includes("4 of 4 checks finished")`);
    await shipTab.until('document.querySelector("#merge button")?.textContent.startsWith("Merge")');

    // Dropping the WebSocket switches back to disconnected status and resumes 1-minute polling.
    const fallbackTab = await browser.tab(world.origin, { script: FASTER });
    await fallbackTab.until(`document.getElementById("state")?.dataset.live === "true"`);
    world.wsDown = true;
    world.dropWs();
    await fallbackTab.until(`document.getElementById("state")?.dataset.live === "false"`);
    const disconnectedAt = Date.now();
    world.items = many(4);
    await fallbackTab.until(`!!document.getElementById("w4")`);
    // With FASTER (60x), 1-minute polling fires in ~1s while the 5-minute safety poll takes ~5s.
    assert.ok(Date.now() - disconnectedAt < 3_000, "resumed 1-minute fallback polling instead of waiting 5 minutes");
  });
});
