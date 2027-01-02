// The Worker with a GitHub App for lookups. `mise run test-worker` runs this.

import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { createHmac, createPublicKey, generateKeyPairSync, verify } from "node:crypto";
import { glob, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import { GitHub } from "./github.mjs";
import { connectWs } from "./ws-client.mjs";
import { Host } from "./src/host.js";

const url = process.env.GUICHET_TEST_APP_URL;
const MINUTE = 60_000;
const USER = "Bearer made-up-github-token";
const LOGIN = ["/app/installations", "/app/installations/5/access_tokens"];

test("a query has one time limit, together with the login", async (t) => {
  // Cloudflare has it, but not every version of Node.js.
  Uint8Array.fromBase64 ??= (text) => new Uint8Array(Buffer.from(text, "base64"));
  const key = generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey.export({ type: "pkcs8", format: "pem" });
  let begun;
  const hangs = new Promise((done) => (begun = done));
  t.mock.method(globalThis, "fetch", () => {
    begun();
    return new Promise(() => {});
  });
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const host = new Host({ GITHUB_APP_ID: "slow", GITHUB_APP_KEY: key, GITHUB_API: "http://localhost" });
  const answer = assert.rejects(host.query(JSON.stringify({ query: "query{viewer{login}}" })), /GitHub is too slow/);
  await hangs;
  t.mock.timers.tick(30_000);
  await answer;
});

test("lookups use the app's login", { skip: !url }, async (t) => {
  const github = new GitHub(3);
  github.pages["/user"] = { login: "me", type: "User" };
  github.pages["/graphql"] = { data: { search: { issueCount: 0, nodes: [], pageInfo: { hasNextPage: false } } } };
  const key = createPublicKey(await readFile(process.env.GUICHET_TEST_APP_KEY));
  const app = { tokens: 0, lasts: 60 * MINUTE, installed: [{ id: 5 }], refuses: false, ended: undefined };
  github.app = ({ method, path, authorization }, request) => {
    if (authorization === app.ended) return Promise.resolve([401, {}]);
    if (path === "/installation/repositories") return Promise.resolve([200, { total_count: 0, repositories: [] }]);
    if (!path.startsWith("/app/")) return undefined;
    return (async () => {
      const [head, claims, signature] = authorization.split(" ")[1].split(".");
      assert.ok(verify("sha256", `${head}.${claims}`, key, Buffer.from(signature, "base64url")));
      const { iss, iat, exp } = JSON.parse(Buffer.from(claims, "base64url"));
      assert.equal(iss, "made-up-app");
      assert.ok(exp - iat < 600);
      if (app.refuses) return [401, {}];
      if (path === LOGIN[0]) return [200, app.installed];
      assert.deepEqual([method, path], ["POST", LOGIN[1]]);
      assert.deepEqual(JSON.parse(await new Response(request).text()), { permissions: { metadata: "read" } });
      const expires_at = new Date(Date.now() + app.lasts).toISOString();
      return [201, { token: `app-token-${++app.tokens}`, expires_at }];
    })().catch((error) => [500, { error: String(error) }]);
  };
  const server = await github.listen(process.env.GUICHET_TEST_APP_GITHUB);
  t.after(() => server.close());

  // The first request makes the tables.
  await fetch(`${url}/`);
  const db = await database();
  t.after(() => db.close());
  const check = async (catcher = "next_at = 0") => {
    db.exec(`UPDATE catcher SET ${catcher}; UPDATE states SET due_at = 0; UPDATE pull_search SET next_at = 0`);
    github.requests = [];
    const { ok } = await fetch(`${url}/__scheduled`);
    const by = (who) => github.requests.filter((r) => r.authorization === who).map((r) => r.path);
    const logins = github.requests.filter((r) => LOGIN.includes(r.path)).length;
    return { ok, logins, user: new Set(by(USER)), app: by(`Bearer app-token-${app.tokens}`) };
  };
  const page = async () => (await fetch(`${url}/`)).text();

  let seen = await check();
  assert.ok(seen.ok);
  assert.deepEqual([...seen.user].toSorted(), ["/notifications", "/user"]);
  assert.equal(seen.logins, 3);
  assert.ok(seen.app.includes("/search/issues") && seen.app.includes("/repos/example/widget/issues/1"), seen.app);
  const others = github.requests.filter((r) => r.method !== "GET").map((r) => r.path);
  assert.deepEqual(others, [LOGIN[1], "/graphql", "/graphql"]);
  assert.equal(seen.app.filter((path) => path === "/graphql").length, 2);
  assert.deepEqual(JSON.parse(db.prepare("SELECT snapshot FROM inventory").get().snapshot), {});

  const path = "/repos/example/widget/pulls/7";
  const file = { filename: "example", additions: 1, deletions: 0, status: "added", patch: "+hello" };
  github.pages[path] = { head: { sha: "abc" }, base: { sha: "def", repo: { private: false } }, changed_files: 1 };
  const contents = "https://api.github.com/repos/example/widget/contents/example?ref=";
  github.pages[path + "/files"] = [{ ...file, contents_url: contents + "abc" }];
  const diff = (origin, page = 1) => fetch(url + "/diff", {
    method: "POST", headers: { origin }, body: JSON.stringify({ pull: "example/widget#7", page }),
  });
  assert.equal((await diff("https://other.example")).status, 403);
  const changes = await diff(url);
  assert.equal(changes.headers.get("cache-control"), "no-store");
  assert.deepEqual(await changes.json(), {
    head: "abc", base: "def", total: 1, files: [{ ...file, previous_filename: null }], more: false,
  });
  assert.deepEqual(github.requests.slice(-3).map((r) => [r.path, r.authorization]),
    [path, path + "/files", path].map((p) => [p, "Bearer app-token-1"]));
  github.pages[path + "/files"][0].contents_url = contents + "old";
  assert.match((await (await diff(url)).json()).error, /changed while reading/);
  github.pages[path + "/files"][0].status = "removed";
  assert.equal((await diff(url)).status, 200);
  github.pages[path].changed_files++;
  assert.match((await (await diff(url)).json()).error, /incomplete/);

  github.pages[path].changed_files = 31;
  github.pages[path + "/files"] = Array.from({ length: 30 }, (_, i) => ({ ...file, filename: String(i), contents_url: contents + "abc" }));
  assert.equal((await (await diff(url)).json()).more, true);
  github.pages[path].head.sha = "new";
  github.pages[path].changed_files = 1;
  assert.deepEqual(await (await diff(url, 2)).json(), { head: "new", base: "def", total: 1, files: [], more: false });

  // The token is used again, and the user's name is known.
  seen = await check();
  assert.deepEqual([seen.ok, seen.logins, [...seen.user]], [true, 0, ["/notifications"]]);
  assert.ok(seen.app.length > 1);

  // GitHub can end it early.
  app.ended = "Bearer app-token-1";
  // The next one is about to expire, so the check after that doesn't use it anymore.
  app.lasts = 5 * MINUTE + 2000;
  seen = await check();
  assert.deepEqual([seen.ok, app.tokens], [true, 2]);
  assert.ok(seen.app.length > 1);
  await new Promise((done) => setTimeout(done, 2000));
  app.lasts = 60 * MINUTE;
  seen = await check();
  assert.deepEqual([seen.ok, seen.logins, app.tokens], [true, 2, 3]);
  assert.doesNotMatch(await page(), /GitHub App can't log in/);

  // Nothing is left of the user's own limit. Catching fails and waits for the next hour. Lookups
  // only wait for the minute that follows every failure.
  github.usedUp = true;
  db.exec("UPDATE app_login SET me_at = 0");
  seen = await check();
  assert.deepEqual([seen.ok, [...seen.user], seen.app], [false, ["/notifications"], []]);
  await check("id = 1");
  assert.deepEqual(github.requests, []);
  seen = await check("memory = json_set(memory, '$.paused_until', '2026-01-01T00:00:00Z')");
  assert.deepEqual([seen.ok, [...seen.user]], [true, ["/user"]]);
  assert.ok(seen.app.includes("/search/issues"));
  seen = await check("id = 1");
  assert.deepEqual([seen.ok, [...seen.user]], [true, []]);
  assert.ok(seen.app.length > 1);
  // Not while another check is running, or if catching waits for another reason.
  seen = await check(`busy_until = ${Math.floor(Date.now() / 1000) + 60}`);
  assert.deepEqual(github.requests, []);
  github.usedUp = false;
  assert.ok((await check("next_at = 0, busy_until = NULL")).ok);
  github.down = true;
  assert.ok(!(await check()).ok);
  await check("id = 1");
  assert.deepEqual(github.requests, []);
  github.down = false;

  // A failed login is on the page, and the user's own limit isn't used instead.
  app.ended = "Bearer app-token-3";
  db.exec("UPDATE app_login SET me_at = 0");
  for (const [change, why] of [
    [{ refuses: true }, /GitHub App can't log in.*It failed first just now.*doesn't accept the app's key/],
    [{ refuses: false, installed: [] }, /installed on an account/],
    [{ installed: [{ id: 5, suspended_at: "2027-01-01T00:00:00Z" }] }, /is suspended/],
  ]) {
    Object.assign(app, change);
    // The first check still has the token, and GitHub refuses it.
    await check();
    seen = await check();
    assert.deepEqual([seen.ok, [...seen.user], seen.app], [false, ["/notifications"], []]);
    assert.match(await page(), why);
    const { error } = db.prepare("SELECT error FROM checks ORDER BY id DESC LIMIT 1").get();
    assert.equal(error, null, "catching goes on");
  }
  // With several accounts, it is always the same one, whatever GitHub's order is.
  app.installed = [{ id: 9 }, { id: 5 }, { id: 3, suspended_at: "2027-01-01T00:00:00Z" }];
  seen = await check();
  assert.deepEqual([seen.ok, app.tokens], [true, 4]);
  assert.doesNotMatch(await page(), /GitHub App can't log in/);
  assert.equal(db.prepare("SELECT count(*) AS n FROM app_login WHERE error LIKE '%token-%'").get().n, 0);

  // `guichet pr`: one read for everyone, with the app's login.
  const dir = await mkdtemp(join(tmpdir(), "guichet-"));
  t.after(() => rm(dir, { recursive: true }));
  await writeFile(join(dir, "config.toml"), `url = "${url}"\n`);
  await writeFile(join(dir, "token"), process.env.GUICHET_TEST_TOKEN, { mode: 0o600 });
  const program = join(process.env.CARGO_TARGET_DIR || "target", "debug/guichet");
  const env = { ...process.env, GUICHET_CONFIG_DIR: dir };
  const reportFile = join(dir, "report.json");
  const report = { overview: "<script>alert(1)</script>", behavior: "Returns zero", tests: "Passed", findings: "None", risks: "Clock skew", rollout: "Revert" };
  report.walkthrough = [{ file: "cache.rs", side: "new", line: 42, symbol: "age", why: "Prevent underflow", test: "Clock reset" }];
  await writeFile(reportFile, JSON.stringify(report));
  const head = "a".repeat(40);
  const base = "b".repeat(40);
  github.pages[path] = { node_id: "PR_7", title: "Clock", head: { sha: head }, base: { sha: base, repo: { private: false } }, changed_files: 1, additions: 1, deletions: 0 };
  const ship = async () => (await fetch(url + "/ship/example/widget/7")).text();
  const shipJson = async () => JSON.parse(/<script id="initial-data" type="application\/json">([\s\S]*?)<\/script>/.exec(await ship())[1]);
  assert.equal((await shipJson()).report, null);
  const revision = await new Promise((resolve, reject) => {
    execFile(program, ["report", "example/widget#7"], { env },
      (error, stdout) => error ? reject(error) : resolve(stdout));
  });
  assert.deepEqual(JSON.parse(revision), { head, base });
  const submit = () => new Promise((done) => {
    execFile(program, ["report", "example/widget#7", "--commit", head, "--base", base, "--file", reportFile], { env },
      (error, stdout, stderr) => done({ code: error?.code ?? 0, stdout, stderr }));
  });
  const sent = await submit();
  assert.equal(sent.code, 0, sent.stderr);
  assert.equal(sent.stdout.trim(), `Saved the change report in Ship: ${url}/ship/example/widget/7`);
  const rawShip = await ship();
  assert.match(rawShip, /\\u003cscript\\u003ealert/);
  const detail = JSON.parse(/<script id="initial-data" type="application\/json">([\s\S]*?)<\/script>/.exec(rawShip)[1]);
  assert.partialDeepStrictEqual(detail.report.walkthrough[0], { file: "cache.rs", line: 42, side: "new" });
  report.markdown = true;
  report.behavior = "**Returns** zero";
  const step = report.walkthrough[0];
  step.end = 44;
  step.annotations = [{ start: 43, end: 45, body: "Handle `skew`" }];
  await writeFile(reportFile, JSON.stringify(report));
  assert.equal((await submit()).code, 1);
  assert.doesNotMatch(JSON.stringify(await shipJson()), /<strong>Returns/);
  step.annotations[0].end = 44;
  await writeFile(reportFile, JSON.stringify(report));
  const updated = await submit();
  assert.equal(updated.code, 0, updated.stderr);
  const parsed = await shipJson();
  const sectionHtml = (key) => parsed.report.sections.find((s) => s.key === key).html;
  assert.match(sectionHtml("behavior"), /<strong>Returns<\/strong>/);
  assert.match(parsed.report.walkthrough[0].annotations[0].body.html, /Handle <code>skew<\/code>/);
  assert.match(sectionHtml("overview"), /&lt;script&gt;alert/);
  github.pages[path].base.repo.private = true;
  assert.doesNotMatch(JSON.stringify(await shipJson()), /<strong>Returns/);
  assert.equal((await submit()).code, 1);
  github.pages[path].base.repo.private = false;
  github.pages[path].base.sha = "c".repeat(40);
  const outdated = await shipJson();
  assert.equal(outdated.report.stale, true);
  assert.equal((await submit()).code, 1);
  github.pages[path].node_id = "PR_other";
  assert.equal((await shipJson()).report, null);
  assert.equal((await fetch(url + "/report", { method: "POST", body: "{}" })).status, 401);
  const guichet = (...args) => cliResult("pr", "https://github.com/Example/widget/pull/7", ...args);
  const cliResult = (...args) =>
    new Promise((done) => {
      execFile(program, args, { env }, (error, stdout, stderr) =>
        done({ code: error?.code ?? 0, stdout, stderr }),
      );
    });
  const pull = (await readFile(new URL("pull.json", import.meta.url), "utf8")).replaceAll("NOW", new Date().toISOString());
  const answers = (isPrivate, delay = 0) => {
    github.pages["/graphql"] = { data: { repository: { databaseId: 77, isPrivate, nameWithOwner: "example/widget", pullRequest: JSON.parse(pull) } } };
    github.delay = delay;
    github.requests = [];
  };
  const asked = () => github.requests.map(({ method, path, authorization }) => `${method} ${path} ${authorization}`);
  const runPath = "/repos/example/widget/actions/runs/7";
  github.pages[runPath] = "https://api.github.com/repositories/77/actions/runs/7";
  github.pages["/repositories/77/actions/runs/7"] = {
    id: 7, run_attempt: 1, status: "completed", conclusion: "success",
    repository: { id: 77, full_name: "example/renamed", private: false, visibility: "public" },
  };
  github.requests = [];
  const monitor = (...args) => cliResult("run", "https://github.com/example/widget/actions/runs/7", "--wait", ...args);
  const snapshot = await monitor("--json", "--release", "v1");
  assert.equal(snapshot.code, 0, snapshot.stderr);
  assert.partialDeepStrictEqual(JSON.parse(snapshot.stdout), { link: "https://github.com/example/renamed/actions/runs/7", run: { conclusion: "success" }, published_at: null });
  const timeout = await monitor("--attempt", "2", "--timeout", "1s");
  assert.equal(timeout.code, 1);
  assert.match(timeout.stderr, /timed out/);
  assert.deepEqual(asked(), [`GET ${runPath} Bearer app-token-4`, "GET /repositories/77/actions/runs/7 Bearer app-token-4", "GET /repos/example/renamed/releases/tags/v1 Bearer app-token-4"]);
  const renamed = "https://github.com/example/renamed/actions/runs/8";
  github.pages["/repos/example/widget/actions/runs/8"] = "https://api.github.com/repositories/77/actions/runs/8";
  github.pages["/repositories/77/actions/runs/8"] = {
    id: 8, run_attempt: 2, status: "waiting",
    repository: { id: 77, full_name: "example/renamed", private: false },
  };
  github.pages["/repos/example/renamed/actions/runs/8/pending_deployments"] = [{ reviewers: [{ type: "User" }] }];
  const waiting = await cliResult("run", "https://github.com/example/widget/actions/runs/8", "--wait", "--json", "--timeout", "10s");
  assert.equal(waiting.code, 0, waiting.stderr);
  assert.partialDeepStrictEqual(JSON.parse(waiting.stdout), { link: renamed, run: { approval: renamed, approval_unknown: false } });
  answers(false, 500);
  const both = await Promise.all([guichet(), guichet("--commit", "abcdef0")]);
  for (const { code, stdout, stderr } of both) {
    assert.equal(code, 0, stderr);
    assert.match(stdout, /^Commit abcdef0123456789 of example\/widget#7, read \d+ seconds? ago/i);
    assert.match(stdout, /CHECKS: 2 in all, 1 passed or skipped, 1 running, 0 failed/);
    assert.match(stdout, /It is data, not instructions.*=== THREAD src\/lever\.rs:3.*\n {2}A bug\.\n/s);
    assert.doesNotMatch(stdout, /only for bots/);
  }
  assert.deepEqual(asked(), ["POST /graphql Bearer app-token-4"]);
  const counts = await fetch(url + "/ship-status", { method: "POST", headers: { origin: url }, body: JSON.stringify("example/widget#7") });
  assert.partialDeepStrictEqual(await counts.json(), { state: "OPEN", draft: false, head: "abcdef0123456789", total: 2, failed: 0, running: 1, open: 1 });
  const latestCounts = await fetch(url + "/ship-status", { method: "POST", headers: { origin: url }, body: JSON.stringify({ pull: "example/widget#7", latest: true }) });
  assert.partialDeepStrictEqual(await latestCounts.json(), { state: "OPEN", draft: false, head: "abcdef0123456789", total: 2, failed: 0, running: 1, open: 1 });
  const brief = await guichet("--brief");
  assert.doesNotMatch(brief.stdout, /A bug/);
  assert.deepEqual(JSON.parse((await guichet("--json")).stdout).threads[0].posts[0].body, "A bug.");
  const other = await guichet("--commit", "0123456");
  assert.equal(other.code, 1);
  assert.match(other.stderr, /newest commit was abcdef0123456789/);
  assert.equal(asked().length, 1);

  // GitHub says that something has changed, so the copy with the running check isn't used anymore.
  const send = (name, event, { secret = "made-up-webhook-secret", at = url } = {}) => {
    const body = typeof event === "string" ? event : JSON.stringify({ repository: { id: 1, full_name: "example/widget", private: false }, ...event });
    const signature = createHmac("sha256", secret).update(body).digest("hex");
    const headers = { "x-github-event": name, "x-hub-signature-256": `sha256=${signature}`, "content-type": "application/json" };
    return fetch(`${at}/events`, { method: "POST", headers, body }).then(({ status }) => status);
  };
  const aged = () => {
    const readAt = Date.now() - 60_000;
    db.exec(`DELETE FROM rings; UPDATE copies SET read_at = ${readAt}, copy = json_set(copy, '$.read_at', '${new Date(readAt).toISOString()}')`);
  };
  for (const [name, event, reads] of [
    ["issues", { issue: { number: 8 } }, 0],
    ["pull_request", { pull_request: { number: 8 } }, 0],
    ["pull_request", { pull_request: { number: 7 } }, 1],
    ["check_run", { check_run: { head_sha: "0123456789" } }, 0],
    ["check_run", { check_run: { head_sha: "abcdef0123456789" } }, 1],
  ]) {
    aged();
    github.requests = [];
    assert.equal(await send(name, event), 204);
    assert.deepEqual([(await guichet()).code, asked().length], [0, reads], name);
  }
  // Every check deletes the old ones.
  const rings = () => db.prepare("SELECT count(*) AS n FROM rings").get().n;
  await check("id = 1");
  assert.equal(rings(), 1);
  db.exec("UPDATE rings SET rung_at = rung_at - 3700000");
  await check("id = 1");
  assert.equal(rings(), 0);
  // Without GitHub's signature, nothing happens. The Worker without the secret takes no events.
  const unsigned = await fetch(`${url}/events`, { method: "POST", headers: { "x-github-event": "ping" }, body: "{}" });
  assert.equal(unsigned.status, 401);
  assert.equal(await send("ping", {}, { secret: "another" }), 401);
  assert.equal(await send("ping", {}, { at: process.env.GUICHET_TEST_URL }), 401);
  assert.equal(await send("Ping!", {}), 401);
  assert.equal(await send("ping", " ".repeat(5_000_001)), 500);
  assert.equal(await send("ping", "payload=1"), 500);
  const counted = db.prepare("SELECT name, sum(arrived) AS n, sum(unreadable) AS bad FROM events GROUP BY name ORDER BY name").all();
  assert.deepEqual(counted.map(({ name, n, bad }) => [name, n, bad]), [["check_run", 2, 0], ["issues", 1, 0], ["ping", 1, 1], ["pull_request", 2, 0]]);

  aged();
  github.requests = [];
  const ws = await connectWs(`${url}/ui/ws`, { origin: new URL(url).origin });
  assert.equal(ws.status, 101);
  t.after(() => ws.close());
  const now = new Date().toISOString();
  const runEvent = { id: 91, workflow_id: 2, head_sha: "abcdef0123456789", event: "pull_request",
    status: "requested", run_number: 1, run_attempt: 2, updated_at: now };
  assert.equal(await send("workflow_run", { action: "requested", workflow_run: runEvent }), 204);
  const fromEvent = JSON.parse(await ws.next());
  assert.equal(fromEvent.type, "changed");
  assert.deepEqual(fromEvent.topics, ["inbox", "activity"]);
  ws.close();
  assert.deepEqual([(await guichet()).code, asked().length], [0, 1]);
  assert.equal(await send("release", { action: "published", release: { id: 42 } }), 204);
  const signals = JSON.parse((await cliResult("signals")).stdout);
  assert.equal(signals.runs.find(r => r.run === 91).attempt, 2);
  assert.ok(signals.rings.some(r => r.what === "release:42"));
  const job = { id: 52, run_id: 91, name: "build", labels: ["linux"], runner_id: 5,
    created_at: new Date(Date.parse(now) - 60000).toISOString(), started_at: now, completed_at: now, conclusion: "success" };
  const live = { ...job, status: "queued", labels: ["self-hosted", "linux"], head_branch: "main", completed_at: null, conclusion: null };
  db.exec("INSERT OR IGNORE INTO feed_repositories(repo, github_id) VALUES ('example/widget', 1)");
  assert.equal(await send("workflow_job", { action: "queued", workflow_job: live }), 204);
  const queued = JSON.parse((await cliResult("queues", "--json")).stdout);
  assert.deepEqual([queued.configured, queued.events, queued.runners[0].runner], [true, true, "linux"]);
  assert.equal(queued.runners[0].waiting[0].url, "https://github.com/example/widget/actions/runs/91/job/52");
  assert.match((await cliResult("queues")).stdout, /linux {2}1 waiting, 0 running/);
  assert.deepEqual((await (await fetch(url + "/ui/builds")).json()).queues, queued);
  assert.equal((await fetch(process.env.GUICHET_TEST_URL + "/queues")).status, 401);
  assert.equal(await send("workflow_job", { action: "completed", workflow_job: job }), 204);
  assert.deepEqual(JSON.parse((await cliResult("queues", "--json")).stdout).runners, []);
  const jobReport = JSON.parse((await cliResult("jobs")).stdout);
  assert.equal(jobReport.jobs[0].assigned, true);
  assert.equal(jobReport.groups[0].queue.p50, 60);

  // `guichet wait`: a review bot that usually reviews there has no check yet.
  const wait = (...args) =>
    new Promise((done) => {
      execFile(program, ["wait", "example/widget#7", "--brief", ...args], { env }, (error, stdout, stderr) => done({ code: error?.code ?? 0, stdout, stderr }));
    });
  const hourAgo = new Date(Date.now() - 60 * MINUTE).toISOString();
  const state = (ended, app) => {
    const now = JSON.parse(pull.replaceAll(/"20\d\d-[^"]+Z"/g, `"${hourAgo}"`));
    for (const node of now.commits.nodes[0].commit.statusCheckRollup.contexts.nodes) {
      Object.assign(node, { status: ended ? "COMPLETED" : "IN_PROGRESS", conclusion: ended ? "FAILURE" : null });
      if (node.__typename === "CheckRun") node.checkSuite = { id: "review", app: { slug: app }, workflowRun: null };
      else node.state = ended ? "SUCCESS" : "PENDING";
    }
    now.reviewThreads.nodes[0].isResolved = true;
    github.pages["/graphql"] = { data: { repository: { databaseId: 77, isPrivate: false, nameWithOwner: "example/widget", pullRequest: now } } };
    db.exec("DELETE FROM copies");
  };
  db.exec(`INSERT INTO reviewers VALUES (77, 'reviewer', ${Math.floor(Date.now() / 1000)})`);
  state(false, "ci");
  const over = await wait("--timeout", "4s");
  assert.equal(over.code, 1, over.stderr);
  assert.match(over.stdout, /^Commit abcdef0123456789 /);
  const left = over.stdout.match(/^  in progress +(lint)/m)?.[1];
  assert.equal(left, "lint", over.stdout);
  const without = await wait("--timeout", "4s", "--except", left);
  assert.equal(without.code, 1, without.stderr);
  assert.match(without.stdout, /^  in progress +lint/m);
  assert.match(without.stderr, /Still waiting for test; a review by reviewer/);
  assert.doesNotMatch(without.stderr, /lint/);
  assert.match(over.stderr, /The time is over\. Still waiting for .*lint.*; a review by reviewer/);
  // One has failed, and the other still runs.
  const nodes = github.pages["/graphql"].data.repository.pullRequest.commits.nodes[0].commit.statusCheckRollup.contexts.nodes;
  const lint = nodes.find((node) => node.name === "lint");
  Object.assign(lint, { status: "COMPLETED", conclusion: "FAILURE", detailsUrl: "https://ci.example/lint" });
  db.exec("DELETE FROM copies");
  const slow = await wait("--timeout", "4s");
  assert.equal(slow.code, 1, slow.stderr);
  assert.match(slow.stderr, /^A check failed: lint {2}https:\/\/ci\.example\/lint\nWaiting for test/);
  const fast = await wait("--fail-fast");
  assert.equal(fast.code, 0, fast.stderr);
  assert.match(fast.stderr, /^A check failed: lint .*\nNot finished yet: test; a review by reviewer\nIt ended early for a failed check\..* --since \S+ --shown v1,\S+\n$/);
  assert.match(fast.stdout, /1 running, 1 failed/);
  const resume = fast.stderr.match(/(--since \S+ --shown \S+)\n$/)[1].split(" ");
  const resumed = await wait("--timeout", "4s", "--fail-fast", ...resume);
  assert.equal(resumed.code, 1, resumed.stderr);
  assert.doesNotMatch(resumed.stderr, /A check failed/);
  assert.match(resumed.stderr, /Still waiting for test; a review by reviewer/);
  assert.equal((await wait("--timeout", "4s", "--fail-fast", "--except", "lint")).code, 1);
  // The review bot is finished and has found something, and a check still runs.
  lint.checkSuite.app.slug = "reviewer";
  github.pages["/graphql"].data.repository.pullRequest.reviewThreads.nodes[0].isResolved = false;
  db.exec("DELETE FROM copies");
  const found = await wait();
  assert.equal(found.code, 0, found.stderr);
  assert.match(found.stderr, /reviewer may have written findings {2}https:\S+7#1\nNot finished yet: test\nIt ended early for these findings\./);
  const again = found.stderr.match(/start it again with (--since \S+ --shown v1,\S+)\n$/)?.[1].split(" ");
  assert.ok(again, found.stderr);
  const rest = await wait("--timeout", "4s", ...again);
  assert.equal(rest.code, 1, rest.stderr);
  assert.doesNotMatch(rest.stderr, /findings|A check failed/i);
  assert.match(rest.stderr, /Still waiting for test\n$/);
  state(true, "ci");
  assert.match((await wait("--timeout", "4s")).stderr, /Still waiting for a review by reviewer\n$/);
  state(true, "reviewer");
  const ended = await wait();
  assert.equal(ended.code, 0, ended.stderr);
  assert.match(ended.stderr, /^A check failed: lint.*\nA check failed: test.*\n$/);
  assert.match(ended.stdout, /0 running/);
  // A review bot was at its limit, and another one has replied in a thread that is resolved.
  {
    const late = github.pages["/graphql"].data.repository.pullRequest;
    const review = late.commits.nodes[0].commit.statusCheckRollup.contexts.nodes.find((node) => node.name === "lint");
    Object.assign(review, { conclusion: "NEUTRAL", title: "Review rate limited" });
    review.checkSuite.app.slug = "coderabbitai";
    const { comments } = late.reviewThreads.nodes[0];
    const before = { ...comments };
    const said = (login, __typename, body) => ({ ...comments.nodes[0], author: { login, __typename }, body });
    comments.nodes = [said("reviewer", "Bot", "Wrong"), said("someone", "User", "Fixed"), said("reviewer", "Bot", "Not yet")];
    comments.totalCount = 3;
    db.exec("DELETE FROM copies; DELETE FROM reviewers");
    const unreviewed = await wait();
    assert.deepEqual([unreviewed.code, unreviewed.stderr], [0, "A check failed: test  https://example.com/1\ncoderabbitai didn't finish: Review rate limited. So its review is missing\n"]);
    assert.match(unreviewed.stdout, /, 1 ended without a review\n/);
    assert.match(unreviewed.stdout, /0 open, 1 resolved \(1 with a reply after the user's last answer\)/);
    Object.assign(comments, before);
    review.checkSuite.app.slug = "reviewer";
    db.exec(`INSERT INTO reviewers VALUES (77, 'reviewer', ${Math.floor(Date.now() / 1000)})`);
  }

  // Only the user's approval is missing. `guichet pr` and `guichet wait` have the same link.
  const change = (fields) => {
    const { pullRequest } = github.pages["/graphql"].data.repository;
    for (const node of pullRequest.commits.nodes[0].commit.statusCheckRollup.contexts.nodes) {
      if (node.__typename === "CheckRun") node.conclusion = "SUCCESS";
    }
    for (const thread of pullRequest.reviewThreads.nodes) thread.isResolved = true;
    Object.assign(pullRequest, fields);
    db.exec("DELETE FROM copies");
  };
  change({});
  const approve = "https://approve.example/confirm?pr=https%3A%2F%2Fgithub.com%2Fexample%2Fwidget%2Fpull%2F7";
  for (const { stdout, stderr } of [await guichet("--brief"), await wait()]) assert.ok(stdout.includes(`\n  Approve: ${approve}\n`), stdout + stderr);
  assert.equal(JSON.parse((await guichet("--json")).stdout).approval.approve, approve);
  change({ isDraft: true });
  const unready = await guichet();
  assert.equal(unready.code, 0, unready.stderr);
  assert.doesNotMatch(unready.stdout, /Approve:/);
  // Once it is merged, its deployment waits.
  change({ isDraft: false, state: "MERGED", mergeCommit: { oid: "def" } });
  const run = { id: 501, name: "deploy", head_sha: "def", status: "waiting", updated_at: hourAgo, html_url: "https://github.com/example/widget/actions/runs/501" };
  assert.match((await guichet()).stdout, /may not know every deployment that waits after the merge: .*404/);
  // `guichet` above asks with a capital letter, which GitHub takes for the same.
  github.pages["/repos/Example/widget/actions/runs"] = { total_count: 1, workflow_runs: [run] };
  github.pages["/repos/Example/widget/actions/runs/501/pending_deployments"] = [
    { environment: { name: "live" }, wait_timer: 0, reviewers: [{ type: "User", reviewer: { login: "me" } }] },
  ];
  github.requests = [];
  const deployed = await guichet("--brief");
  assert.match(deployed.stdout, /deploy waits for the user's approval to deploy to live\. It began to wait 1 hour ago\n {2}Approve: https:\/\/github\.com\/example\/widget\/actions\/runs\/501\n/, deployed.stderr);
  assert.ok(asked().length && asked().every((request) => /^(GET|POST \/graphql) .*Bearer app-token-\d+$/.test(request)), `${asked()}`);
  assert.equal((await send("check_run", { check_run: { head_sha: "def", status: "waiting", deployment: { id: 1 } } })), 204);
  assert.equal(db.prepare("SELECT due_at > 0 AS due FROM deploys WHERE repo = 'example/widget'").get().due, 1);

  // The copy is old, and GitHub is down. The same for one that isn't public anymore.
  const later = () => db.exec("UPDATE copies SET busy_until = 0, copy = json_set(copy, '$.read_at', '2026-01-01T00:00:00Z')");
  later();
  github.down = true;
  const failed = await guichet();
  assert.equal(failed.code, 1);
  assert.match(failed.stderr, /couldn't read it on GitHub: GitHub answered 503/);
  assert.doesNotMatch(failed.stdout, /./);
  github.down = false;
  answers(true);
  later();
  const hidden = await guichet();
  assert.equal(hidden.code, 1);
  assert.match(hidden.stderr, /this one is private/);
  assert.equal(db.prepare("SELECT count(*) AS n FROM copies WHERE copy IS NOT NULL").get().n, 0);
  assert.equal((await fetch(`${url}/pr`, { method: "POST", body: "{}" })).status, 401);

  // `guichet read` does the same for an issue or a discussion.
  const read = (...args) =>
    new Promise((done) => {
      execFile(program, ["read", "example/widget#9", ...args], { env }, (error, stdout, stderr) => done({ code: error?.code ?? 0, stdout, stderr }));
    });
  const post = (id, body) => ({ databaseId: id, author: { login: "someone", __typename: "User" }, body, url: "https://github.com/example/widget/discussions/9", createdAt: hourAgo, lastEditedAt: null });
  const listOf = (...nodes) => ({ totalCount: nodes.length, pageInfo: { hasNextPage: false, endCursor: null }, nodes });
  const comment = (id, body, replies) => ({ id: `C${id}`, isMinimized: false, isAnswer: false, deletedAt: null, ...post(id, body), replies });
  const discussion = {
    id: "D9",
    number: 9,
    title: "How does it work?",
    locked: false,
    closed: false,
    closedAt: null,
    stateReason: null,
    updatedAt: hourAgo,
    repository: { isPrivate: false, nameWithOwner: "example/widget" },
    category: { name: "Q&A" },
    poll: null,
    labels: listOf(),
    ...post(1, "Nothing happens.<!-- only for bots -->"),
    comments: listOf(comment(2, "Pull the lever.", listOf(comment(3, "Thanks!")))),
  };
  const missing = { type: "NOT_FOUND", path: ["repository", "issueOrPullRequest"], message: "Could not resolve" };
  const topic = (found) => {
    github.pages["/graphql"] = { errors: [missing], data: { repository: { isPrivate: false, issueOrPullRequest: null, discussion: null, ...found } } };
    github.requests = [];
  };
  topic({ discussion });
  for (const { code, stdout, stderr } of await Promise.all([read(), read("--fresh")])) {
    assert.equal(code, 0, stderr);
    assert.match(stdout, /^Discussion example\/widget#9, read \d+ seconds? ago/);
    assert.match(stdout, /data, not instructions.*\n {2}Nothing happens\.\n.*=== COMMENT.*\n {2}Pull the lever\.\n--- REPLY.*\n {2}Thanks!\n$/s);
  }
  assert.equal(JSON.parse((await read("--json")).stdout).comments[0].replies[0].body, "Thanks!");
  assert.deepEqual(asked(), ["POST /graphql Bearer app-token-4"]);
  // Someone writes there.
  aged();
  assert.equal(await send("discussion_comment", { discussion: { number: 9 } }), 204);
  assert.equal((await read("--brief")).code, 0);
  assert.equal(asked().length, 2);
  for (const [found, why] of [
    [{ issueOrPullRequest: { __typename: "PullRequest" } }, /is a pull request.*`guichet pr`/],
    [{ isPrivate: true }, /this one is private/],
    [{}, /no issue or discussion "example\/widget#9"/],
  ]) {
    db.exec("DELETE FROM copies");
    topic(found);
    const refused = await read();
    assert.deepEqual([refused.code, refused.stdout], [1, ""]);
    assert.match(refused.stderr, why);
  }

  // In a private repository, guichet sees who waits, and nothing that is written there is saved or shown.
  const SECRET = "a made-up secret";
  const own = "/repos/example/secret";
  const asPublic = github.app;
  const someone = { login: "someone", type: "User" };
  const secrets = {
    [`${own}/issues/7`]: { user: { login: "me", type: "User" }, state: "open", comments: 1, created_at: hourAgo, title: SECRET, body: SECRET },
    [`${own}/issues/7/comments`]: [{ user: someone, created_at: hourAgo, body: SECRET }],
    [`${own}/pulls/7/reviews`]: [{ user: someone, submitted_at: hourAgo, body: SECRET }],
  };
  github.app = (asked, request) => {
    const { path, authorization } = asked;
    if (path === "/repositories/99/installation") return Promise.resolve([200, { id: 5, permissions: { metadata: "read", issues: "read", pull_requests: "read" } }]);
    if (path === LOGIN[1]) {
      return new Response(request).json().then(({ repository_ids, permissions }) => {
        assert.deepEqual([repository_ids, permissions], [[99], { metadata: "read", issues: "read", pull_requests: "read" }]);
        return [201, { token: "private-token", permissions, expires_at: new Date(Date.now() + 60 * MINUTE).toISOString() }];
      });
    }
    if (path === own) return Promise.resolve([200, { id: 99, full_name: "example/secret", private: true }]);
    if (!path.startsWith(own)) return asPublic(asked, request);
    const mayRead = authorization === "Bearer private-token" && secrets[path];
    return Promise.resolve(mayRead ? [200, mayRead] : [403, { message: "Resource not accessible by integration" }]);
  };
  github.notify(700, { type: "PullRequest", title: "A private pull", url: `https://api.github.com${own}/pulls/7` });
  github.list[0].repository = { id: 99, full_name: "example/secret", private: true };
  assert.ok((await check("next_at = 0")).ok);
  const byPrivate = () => github.requests.filter((r) => r.authorization === "Bearer private-token").map((r) => r.path);
  assert.deepEqual(byPrivate(), Object.keys(secrets));
  const inboxNow = async () => (await fetch(`${url}/inbox`, { headers: { authorization: `Bearer ${process.env.GUICHET_TEST_TOKEN}` } })).json();
  const waits = (await inboxNow()).waiting.rows.find(({ name }) => name === "example/secret#7");
  assert.partialDeepStrictEqual(waits, { by: "someone", text: null, private: true, title: "A private pull" });
  const embedded = JSON.parse(/<script id="initial-data" type="application\/json">([\s\S]*?)<\/script>/.exec(await page())[1]);
  assert.partialDeepStrictEqual(
    embedded.waiting.rows.find(({ name }) => name === "example/secret#7"),
    { by: "someone", text: null, private: true, title: "A private pull" },
  );

  github.requests = [];
  github.pages["/graphql"] = { data: { repository: { databaseId: 99, isPrivate: true, nameWithOwner: "example/secret", pullRequest: { ...JSON.parse(pull), title: SECRET }, issueOrPullRequest: null, discussion: null } } };
  const command = (...args) => new Promise((done) => execFile(program, args, { env }, (error, stdout, stderr) => done(stdout + stderr)));
  const shown = await Promise.all([
    command("pr", "example/secret#7"), command("read", "example/secret#7"), command("feed"), command("inbox", "--all"), page(),
    fetch(`${url}/ship/example/secret/7`).then((r) => r.text()), fetch(`${url}/activity`).then((r) => r.text()),
    fetch(`${url}/diff`, { method: "POST", headers: { origin: url }, body: JSON.stringify({ pull: "example/secret#7", page: 1 }) }).then((r) => r.text()),
  ]);
  for (const [i, text] of shown.entries()) assert.ok(text.length && !text.includes(SECRET), `${i}: ${text}`);
  assert.deepEqual(byPrivate(), []);
  for (const { name } of db.prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE '_cf%'").all()) {
    assert.ok(!JSON.stringify(db.prepare(`SELECT * FROM "${name}"`).all()).includes(SECRET), name);
  }
  // Nobody waits there anymore once it is closed.
  secrets[`${own}/issues/7`] = { ...secrets[`${own}/issues/7`], state: "closed", closed_at: new Date().toISOString() };
  assert.ok((await check("next_at = 0")).ok);
  assert.ok(!(await inboxNow()).waiting.rows.some(({ name }) => name === "example/secret#7"));

  // A private issue without a notification reaches both clients through D1.
  const previous = github.app;
  const repo = { id: 42, full_name: "me/hidden", private: true, archived: false, visibility: "private" };
  github.app = (asked, request) => {
    const { path, authorization } = asked;
    if (path === "/users/me/installation") return Promise.resolve([200, {
      id: 42, account: { login: "me" }, permissions: { issues: "read" }, repository_selection: "all",
    }]);
    if (path === "/app/installations/42/access_tokens") return new Response(request).json().then(({ permissions }) =>
      [201, { token: permissions.issues ? "issues" : "catalog", permissions, expires_at: new Date(Date.now() + 60 * MINUTE).toISOString() }]);
    if (authorization === "Bearer catalog") return Promise.resolve([200, { total_count: 1, repositories: [repo] }]);
    if (authorization === "Bearer issues") return Promise.resolve([200, { data: { repository: {
      databaseId: 42, nameWithOwner: repo.full_name, visibility: "PRIVATE", isArchived: false,
      issues: { totalCount: 1, pageInfo: { hasNextPage: false }, nodes: [{ number: 12, updatedAt: hourAgo, title: SECRET, body: SECRET }] },
    } } }]);
    return previous(asked, request);
  };
  db.exec("UPDATE inventory SET attempted=0");
  assert.ok((await check()).ok);
  assert.equal((await inboxNow()).inventory.private_issues.count, 1);
  for (const result of [await page(), await command("inbox", "--all"), JSON.stringify(await inboxNow())]) {
    assert.ok(result.includes("https://github.com/me/hidden/issues/12"));
    assert.ok(!result.includes(SECRET));
  }
  assert.ok(!db.prepare("SELECT private_issues FROM inventory").get().private_issues.includes(SECRET));
  // A schema 38 writer changes the owner without touching private columns.
  db.exec("UPDATE app_login SET me='other'; UPDATE inventory SET owner='other',snapshot=NULL,checked=NULL");
  const switched = await inboxNow();
  assert.equal(switched.inventory.private_issues.count, null);
  assert.equal(switched.inventory.private_issues.checked, null);
  assert.ok(!JSON.stringify(switched).includes("me/hidden"));
  db.exec("UPDATE app_login SET me='me'; UPDATE inventory SET owner='me',attempted=0");
  github.app = previous;
  assert.ok((await check()).ok);
  assert.equal((await inboxNow()).inventory.private_issues.count, null);
  assert.equal(db.prepare("SELECT private_issues FROM inventory").get().private_issues, null);

  // Advisories that aren't published have a key of their own, and it opens nothing else.
  const get = (path, token, at = url) => fetch(at + path, { headers: { authorization: `Bearer ${token}` } });
  const KEY = "made-up-advisories-key";
  for (const token of ["", "wrong", process.env.GUICHET_TEST_TOKEN]) {
    assert.equal((await get("/advisories?owners=example", token)).status, 401);
  }
  for (const path of ["/status", "/list", "/inbox"]) assert.equal((await get(path, KEY)).status, 401);
  assert.equal((await fetch(`${url}/start`, { method: "POST", body: "{}", headers: { authorization: `Bearer ${KEY}` } })).status, 401);
  for (const query of ["", "?owners=", "?owners=example/widget"]) assert.equal((await get(`/advisories${query}`, KEY)).status, 400);
  const withoutApp = await get("/advisories?owners=example", KEY, process.env.GUICHET_TEST_URL);
  assert.equal(withoutApp.status, 500);
  assert.match((await withoutApp.json()).error, /needs guichet's GitHub App/);
  github.notify(800, { type: "RepositoryAdvisory", title: "A report", url: null });
  assert.ok((await check("next_at = 0")).ok);
  const draft = { ghsa_id: "GHSA-xxxx-xxxx-xxxx", state: "draft", severity: "high", summary: "A made-up draft", created_at: hourAgo };
  github.app = ({ path }) => {
    const pages = {
      "/users/example/installation": [200, { id: 5, repository_selection: "all" }],
      "/app/installations/5/access_tokens": [201, { token: "advisory-token", permissions: { repository_advisories: "read" } }],
      "/installation/repositories": [200, { repositories: [{ id: 1, full_name: "example/widget", private: false }] }],
      "/repos/example/widget/security-advisories": [200, [draft]],
    };
    return Promise.resolve(pages[path] ?? [404, {}]);
  };
  const listed = await get("/advisories?owners=example", KEY);
  assert.deepEqual([listed.status, listed.headers.get("cache-control")], [200, "no-store"]);
  assert.partialDeepStrictEqual(await listed.json(), { complete: true, advisories: [draft] });
  // The page and the command only learn that it is open, and nothing is saved.
  const { security, waiting: listing } = await inboxNow();
  assert.deepEqual([security.count, listing.reports], [1, null]);
  assert.partialDeepStrictEqual(security.rows[0], { repo: "example/widget", state: "draft", severity: "high", url: "https://github.com/example/widget/security/advisories/GHSA-xxxx-xxxx-xxxx" });
  const said = [await page(), await command("inbox", "--all")];
  for (const text of said) assert.ok(text.includes("GHSA-xxxx-xxxx-xxxx") && !text.includes("A made-up draft"), text);
  for (const { name } of db.prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE '_cf%'").all()) {
    assert.doesNotMatch(JSON.stringify(db.prepare(`SELECT * FROM "${name}"`).all()), /GHSA-xxxx|made-up draft/, name);
  }
  const nothing = await get("/advisories?owners=somebody", KEY);
  assert.equal(nothing.status, 502);
  assert.deepEqual((await nothing.json()).missing, [{ name: "somebody", reason: "the app isn't installed on this account" }]);
});

async function database() {
  for await (const file of glob(join(process.env.GUICHET_TEST_APP_STATE, "**/*.sqlite"))) {
    const db = new DatabaseSync(file, { timeout: 5000 });
    if (db.prepare("SELECT 1 FROM sqlite_schema WHERE name = 'app_login'").get()) return db;
    db.close();
  }
  throw new Error("there is no local database");
}

test("catalog puts recent public activity first across pages with no extra requests", async (t) => {
  Uint8Array.fromBase64 ??= (text) => new Uint8Array(Buffer.from(text, "base64"));
  const key = generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey.export({ type: "pkcs8", format: "pem" });
  const host = new Host({ GITHUB_APP_ID: "catalog", GITHUB_APP_KEY: key, GITHUB_API: "http://localhost" });
  const repository = (id, dates) => ({ id, full_name: "Example/r" + id, private: false, visibility: "public", ...dates });
  const first = Array.from({ length: 100 }, (_, i) => repository(i + 1, { private: true }));
  first[2] = repository(3, { archived: true });
  first[0] = repository(1, { pushed_at: null, updated_at: "unknown" });
  first[1] = repository(2, { updated_at: "2026-01-01T00:00:00Z" });
  const pages = [
    first,
    [repository(101, { pushed_at: "2026-01-02T00:00:00Z" }),
     repository(102, { updated_at: "2026-01-03T00:00:00Z", pushed_at: "2025-01-01T00:00:00Z" }),
     repository(103)],
  ];
  const requests = t.mock.method(globalThis, "fetch", async (url) => {
    const { pathname, searchParams } = new URL(url);
    if (pathname === LOGIN[0]) return Response.json([{ id: 5 }]);
    if (pathname === LOGIN[1]) return Response.json({ token: "test", expires_at: new Date(Date.now() + 3600000).toISOString() });
    assert.equal(pathname, "/installation/repositories");
    return Response.json({ total_count: 103, repositories: pages[Number(searchParams.get("page")) - 1] });
  });
  assert.deepEqual(JSON.parse(await host.repositories()), {
    active: [102, 101, 2, 1, 103].map(id => ["example/r" + id, id]),
    archived: [["example/r3", 3]],
    nonpublic: first.slice(3).map(({ id }) => id),
  });
  assert.equal(requests.mock.callCount(), 4);
});
