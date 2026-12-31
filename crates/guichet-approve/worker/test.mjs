// Run the real native enrollment, WASM verifier and SQLite Durable Object.
// Only the GitHub HTTP boundary is replaced. No live bindings or credentials.
import { runInNewContext } from "node:vm";
import { test } from "node:test";
import assert from "node:assert/strict";
import { generateKeyPairSync, createHash, sign, randomBytes } from "node:crypto";
import { mkdtempSync, readFileSync, writeFileSync, rmSync, cpSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { createServer } from "node:http";
import { connect, createServer as createProxy } from "node:net";
import { pipeline } from "node:stream";
import { once } from "node:events";
import { setTimeout as delay } from "node:timers/promises";

// Passkeys are for one address, so all tests have the same. This server keeps
// its port, and passes everything on to the Worker of the test that runs.
let worker;
const front = createProxy({ noDelay: true }, (client) => {
  const upstream = connect({ port: worker, host: "127.0.0.1", noDelay: true });
  pipeline(client, upstream, client, () => {});
});
front.listen(Number(process.env.APPROVAL_TEST_PORT || 0), "localhost");
await once(front, "listening");
front.unref();
const { port } = front.address();
const origin = "http://localhost:" + port;
const pr = (number) => "https://github.com/example/widget/pull/" + number;
const hash = (data) => createHash("sha256").update(data).digest();
const text = (data) => data.toString("base64url");
const { publicKey, privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
const key = publicKey.export({ format: "jwk" });
const id = randomBytes(32);

function credential(options, registration = false, flags = 5) {
  const client = Buffer.from(JSON.stringify({
    origin, challenge: options.publicKey.challenge,
    type: registration ? "webauthn.create" : "webauthn.get",
  }));
  const auth = Buffer.concat([hash("localhost"), Buffer.from([flags | (registration ? 64 : 0), 0, 0, 0, 0])]);
  const response = { clientDataJSON: text(client) };
  if (registration) {
    // A 'none' attestation with a COSE EC2 public key.
    const data = Buffer.concat([auth, Buffer.alloc(17), Buffer.from([32]), id,
      Buffer.from("a5010203262001215820", "hex"), Buffer.from(key.x, "base64url"),
      Buffer.from("225820", "hex"), Buffer.from(key.y, "base64url")]);
    response.attestationObject = text(Buffer.concat([
      Buffer.from("a363666d74646e6f6e656761747453746d74a068617574684461746158", "hex"),
      Buffer.from([data.length]), data]));
  } else {
    response.authenticatorData = text(auth);
    response.signature = text(sign("sha256", Buffer.concat([auth, hash(client)]), privateKey));
  }
  return { id: text(id), rawId: text(id), type: "public-key", response };
}

const program = resolve(process.env.CARGO_TARGET_DIR || "target", "debug/guichet-approve");

async function enroll() {
  let enrollmentLink, enrollmentOptions;
  const child = spawn(program, ["enroll-worker", origin]);
  const done = once(child, "close");
  let result = "";
  const messages = [];
  child.stdout.on("data", (chunk) => { result += chunk; });
  createInterface({ input: child.stderr }).on("line", (line) => {
    messages.push(line);
    if (!line.startsWith(origin + "/enroll#")) return;
    enrollmentLink = line;
    const link = new URL(line);
    assert.equal(link.search, "");
    enrollmentOptions = JSON.parse(new URLSearchParams(link.hash.slice(1)).get("options"));
    child.stdin.end(JSON.stringify(credential(enrollmentOptions, true)) + "\n");
  });
  assert.equal((await done)[0], 0);
  const { rp, user } = enrollmentOptions.publicKey;
  assert.equal(rp.id, "localhost");
  assert.equal(rp.name, "Guichet Approvals");
  assert.equal(user.name, "Guichet Approvals (localhost)");
  assert.equal(user.displayName, "Guichet Approvals");
  assert.ok(messages.includes("Passkey verified locally for " + origin + "."));
  assert.ok(JSON.parse(result).cred.cred_id);
  return { passkey: result.trim(), enrollmentLink, enrollmentOptions };
}

test("a long paste over a terminal verifies without echoing the response", {
  skip: !["darwin", "linux"].includes(process.platform), timeout: 15000,
}, async (t) => {
  // script allocates a real pseudo-terminal, as an interactive SSH session does.
  // macOS script needs a pipe instead of Node's socket for standard input.
  const command = process.platform === "darwin"
    ? 'cat | script -q /dev/null "$PROGRAM" enroll-worker "$ORIGIN"'
    : `exec script -qec 'exec "$PROGRAM" enroll-worker "$ORIGIN"' /dev/null`;
  const child = spawn("/bin/sh", ["-c", command], {
    stdio: ["pipe", "pipe", "inherit"],
    env: { ...process.env, SHELL: "/bin/sh", PROGRAM: program, ORIGIN: origin },
  });
  t.after(() => child.kill());
  const done = once(child, "close");
  let options;
  const lines = [];
  for await (const line of createInterface({ input: child.stdout })) {
    lines.push(line);
    if (line.startsWith(origin + "/enroll#")) {
      options = JSON.parse(new URLSearchParams(new URL(line).hash.slice(1)).get("options"));
    }
    if (line.includes("input hidden")) {
      const response = credential(options, true);
      // Exceed both the macOS and Linux canonical line limits.
      child.stdin.end(" ".repeat(8192) + JSON.stringify(response) + "\r");
    }
  }
  assert.equal((await done)[0], 0);
  assert.ok(lines.some(line => line.includes("Passkey verified locally")));
  assert.ok(!lines.some(line => line.includes("attestationObject")));
  assert.equal(JSON.parse(lines.find(line => line.startsWith('{"cred":'))).cred.cred_id, text(id));
  const retry = (await enroll()).enrollmentOptions;
  assert.equal(retry.publicKey.user.id, options.publicKey.user.id);
  assert.notEqual(retry.publicKey.challenge, options.publicKey.challenge);
});

/** Run the Worker with a passkey, and with `hub.js` as GitHub. */
async function serve(t, settings = {}) {
  const dir = mkdtempSync(join(tmpdir(), "approval-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  for (const file of ["index.js", "page.js", "browser.js", "preview.js", "page.css", "github.js", "hub.js", "build"]) {
    cpSync(join(import.meta.dirname, file), join(dir, file), { recursive: true });
  }
  const config = JSON.parse(readFileSync(join(import.meta.dirname, "wrangler.jsonc")));
  config.access = { dev: { aud: "test", identity: { email: "owner@example.org" } } };
  config.main = "test.js";
  writeFileSync(join(dir, "wrangler.jsonc"), JSON.stringify(config));
  writeFileSync(join(dir, "test.js"), `
    import worker, { ApprovalDesk as Desk } from "./index.js";
    import { answer, fresh } from "./hub.js";
    let hub = fresh();
    let resume;
    const real = globalThis.fetch;
    // With \`hub.real\`, the request goes over the network to a server of the test.
    globalThis.fetch = async (url, options) => hub.real
      ? real(url.replace("https://api.github.com", hub.real), options)
      : fake(url, options);
    async function fake(url, options) {
      const response = answer(hub, url, options);
      if (hub.pauseList && new URL(url).pathname === "/installation/repositories") {
        hub.pauseList = false;
        hub.paused = true;
        await new Promise(resolve => { resume = resolve; });
      }
      return response;
    }
    // Whatever the Worker isolate shares with the object, the test only changes it here.
    export class ApprovalDesk extends Desk {
      constructor(ctx, env) {
        super(ctx, env);
        // The test says when to look, and how much later that is.
        this.soon = this.every = 3_600_000;
        this.pace = 5;
        this.toMerge = 400;
        this.ahead = 0;
      }
      now() {
        return Date.now() + this.ahead;
      }
      async fetch(request) {
        const { pathname } = new URL(request.url);
        if (pathname === "/hub") {
          const change = await request.json();
          if (change) hub = change;
          if (hub.resumeList) {
            resume();
            delete hub.resumeList;
          }
          return Response.json(hub);
        }
        if (pathname === "/abort") this.ctx.abort();
        if (pathname === "/settings") {
          this.original ??= this.env;
          this.env = { ...this.original, ...await request.json() };
          if (this.env.REPOSITORIES === null) delete this.env.REPOSITORIES;
          this.rules = this.keyless = this.ready = this.github = null;
          return new Response();
        }
        if (pathname === "/round") {
          this.ahead += (await request.json()) * 60_000;
          await this.alarm();
          return Response.json(null);
        }
        if (pathname === "/set") {
          Object.assign(this, await request.json());
          return Response.json(null);
        }
        if (pathname === "/sql") {
          return Response.json(this.sql.exec(...await request.json()).toArray());
        }
        if (pathname === "/alarm") {
          const what = await request.json();
          if (what === "delete") await this.ctx.storage.deleteAlarm();
          if (what === "break") this.ctx.storage.setAlarm = async () => { throw Error("no alarm"); };
          if (what === "repair") delete this.ctx.storage.setAlarm;
          return Response.json(await this.ctx.storage.getAlarm());
        }
        if (pathname === "/log") return Response.json(this.entries().map((entry) => JSON.parse(entry)));
        if (pathname === "/earlier") {
          this.sql.exec("INSERT INTO journal VALUES (?, ?, ?, ?)", ...await request.json());
          return new Response();
        }
        return super.fetch(request);
      }
    }
    export default {
      async fetch(req, env, ctx) {
        const { pathname } = new URL(req.url);
        const desk = env.DESK.getByName("owner");
        switch (pathname) {
          case "/unsigned": return worker.fetch(new Request(new URL("/", req.url)), env, {});
          case "/direct": return desk.fetch("https://desk/api/confirm/start", { method: "POST", body: "{}" });
          case "/hub": case "/log": case "/earlier": case "/abort": case "/settings":
          case "/round": case "/set": case "/sql": case "/alarm":
            return desk.fetch("https://desk" + pathname, { method: "POST", body: await req.text() });
          default: return worker.fetch(req, env, ctx);
        }
      },
    };
  `);
  const app = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const { passkey, enrollmentLink, enrollmentOptions } = await enroll();
  const vars = {
    ORIGIN: origin, OWNER: "owner@example.org", APP_ID: "8",
    REPOSITORIES: JSON.stringify({ "example/widget": 9 }),
    APP_KEY: app.privateKey.export({ type: "pkcs8", format: "der" }).toString("base64"),
    INTERNAL_KEY: text(randomBytes(32)), PASSKEY: passkey, GUICHET: "https://guichet.example.org/", ...settings,
  };
  writeFileSync(join(dir, ".dev.vars"), Object.entries(vars).map(([k,v]) => k+"='"+v+"'").join("\n"));
  const child = spawn("wrangler", ["dev", "--local", "--ip", "127.0.0.1", "--port", "0", "--inspector-port", "0"], {
    cwd: dir,
    // Wrangler lists the Workers that run here. Other runs have one with the same name.
    env: { ...process.env, WRANGLER_REGISTRY_PATH: join(dir, "registry") },
    stdio: ["ignore", "pipe", "pipe"],
  });
  const stopped = once(child, "exit");
  // Otherwise a connection that is still open leads the next test to this Worker.
  t.after(() => {
    child.kill();
    return stopped;
  });
  let log = "";
  for (const stream of [child.stdout, child.stderr]) stream.on("data", (chunk) => { log += chunk; });
  async function request(path, body, from = origin, signal) {
    const headers = { host: "localhost:" + port, origin: from, "sec-fetch-site": "same-origin", "content-type": "application/json" };
    return fetch(origin + path, body !== undefined ? { method: "POST", headers, body: JSON.stringify(body), signal } : {});
  }
  for (let i=0; i<60; i++) {
    worker = Number(/Ready on http:\/\/127\.0\.0\.1:(\d+)/.exec(log)?.[1]);
    if (worker && await request("/").catch(() => null)) break;
    if (child.exitCode !== null) break;
    await delay(300);
  }
  t.after(() => { if (!t.passed) console.log(log.slice(-1800)); });
  assert.equal((await request("/")).status, 200);
  return { request, enrollmentLink, enrollmentOptions };
}

/** What a browser does with the pages. */
function owner({ request }) {
  const post = async (path, body, signal) => (await request(path, body, origin, signal)).json();
  const hub = async (change) => {
    const now = await post("/hub", null);
    if (!change) return now;
    change(now);
    return post("/hub", now);
  };
  const open = (numbers, action) => {
    const query = numbers.map((number) => "pr=" + pr(number)).join("&");
    return look("/confirm?" + (action ? "action=" + action + "&" : "") + query);
  };
  async function look(path) {
    const response = await request(path);
    assert.equal(response.status, 200);
    const html = await response.text();
    const page = /data-page="([^"]+)"/.exec(html)?.[1];
    const unescape = (value) => JSON.parse(value.replaceAll("&quot;", '"'));
    const boxes = [...html.matchAll(/data-target="([^"]+)"/g)].map((match) => unescape(match[1]));
    // Next to Approve, there can be a second button for the same ones.
    const [button = []] = [...html.matchAll(/data-targets="([^"]+)"/g)].map((match) => unescape(match[1]));
    return { html, page, targets: boxes.length ? boxes : button };
  }
  const start = (page, targets, action = "approve") => request("/api/confirm/start", { action, targets, page });
  async function confirm({ page, targets }, action, flags) {
    const response = await start(page, targets, action);
    const answer = await response.json();
    assert.equal(response.status, 200, answer.error);
    return { id: answer.id, targets, credential: credential(answer.options, false, flags) };
  }
  async function approve(shown, action) {
    const { outcomes, error } = await post("/api/confirm/finish", await confirm(shown, action));
    assert.ok(outcomes, error);
    return outcomes;
  }
  return { post, hub, open, look, start, confirm, approve };
}

const done = (outcomes) => Object.fromEntries(outcomes.map((o) => [o.number, o.done]));

test("a signed-in owner enrolls a passkey, and the pages load", { timeout: 60000 }, async (t) => {
  const server = await serve(t);
  const { request, enrollmentLink, enrollmentOptions } = server;
  const { hub, open } = owner(server);
  const { html: unknown } = await open([7]);
  assert.match(unknown, /can't tell whether CI has passed/);
  // Loading it again is enough once the app may read more.
  await hub((now) => { now.statuses = now.actions = true; });
  const { html: allowed } = await open([7]);
  assert.match(allowed, /CI has passed/);
  assert.doesNotMatch(allowed, /can't tell whether CI has passed/);
  for (const path of ["/page.css", "/page.js", "/choice.js"]) assert.equal((await request(path)).status, 200);
  const css = await request("/enroll.css");
  assert.equal(css.headers.get("content-type"), "text/css");
  assert.match(await css.text(), /color-scheme: light dark/);
  // Use the served script without any Worker globals.
  const script = await (await request("/enroll.js")).text();
  const html = await (await request("/enroll")).text();
  assert.match(html, /href="\/enroll">Start over<\/a>/);
  const selectors = new Set([...html.matchAll(/ id="([^"]+)"/g)].map(match => "#" + match[1]));
  if (html.includes('role="status"')) selectors.add("[role=status]");
  for (const tag of ["form", "section"]) {
    if (html.includes("<" + tag)) selectors.add(tag);
  }
  let elements = {};
  const document = {
    querySelector(selector) {
      assert.ok(selectors.has(selector), "Missing element " + selector);
      return elements[selector] ??= {
        hidden: true, textContent: "", value: "", focus() {}, select() {},
        classList: { toggle() {} }, setAttribute() {}, removeAttribute() {},
      };
    },
  };
  const PublicKeyCredential = { parseCreationOptionsFromJSON: options => options };
  const location = new URL(enrollmentLink);
  const context = {
    document, location, URL, URLSearchParams, PublicKeyCredential,
    window: { PublicKeyCredential },
    history: { replaceState: (_, __, path) => { location.href = new URL(path, origin); } },
    navigator: { credentials: { create: async options => {
      assert.equal(options.publicKey.challenge, enrollmentOptions.publicKey.challenge);
      return { toJSON: () => credential(options, true) };
    } } },
  };
  await runInNewContext(script, context);
  assert.equal(location.hash, "");
  const create = elements["#create"];
  assert.equal(create.disabled, false);
  await create.onclick();
  assert.equal(elements["#result"].hidden, false);
  assert.equal(JSON.parse(elements["#response"].value).id, text(id));
  await elements["#copy-response"].onclick();
  assert.equal(elements["#fallback"].open, true);
  // Direct visits require input. Keep supporting older CLIs that print JSON.
  elements = {};
  await runInNewContext(script, context);
  const manual = elements["#create"];
  assert.equal(manual.disabled, true);
  const input = elements["#options"];
  input.value = "broken";
  input.oninput();
  assert.equal(manual.disabled, true);
  input.value = JSON.stringify(enrollmentOptions);
  input.oninput();
  assert.equal(manual.disabled, false);
});

test("one passkey confirms exactly what was shown", { timeout: 180000 }, async (t) => {
  const server = await serve(t);
  const { request } = server;
  const { post, hub, open, look, start, confirm, approve } = owner(server);
  const marks = async () => (await hub()).marks;
  const finish = (body) => request("/api/confirm/finish", body);
  const anew = async (change = () => {}) => {
    const { fresh } = await import("./hub.js");
    await post("/hub", fresh());
    await hub(change);
  };
  /** The list, with an app that may read everything and no token from before. */
  const fromList = async (change = () => {}) => {
    await anew((now) => { now.statuses = true; change(now); });
    await request("/settings", {});
    return look("/");
  };

  await t.test("only the selected installation supplies repository IDs", async () => {
    await anew();
    for (const name of ["APP_ID", "APP_KEY"]) {
      await request("/settings", { REPOSITORIES: null, [name]: "invalid" });
      assert.match((await look("/")).html, new RegExp(name));
    }
    await request("/settings", { REPOSITORIES: null });
    const shown = await open([7]);
    assert.equal(shown.targets.length, 1);
    // GitHub replies to the older request last, after removal.
    await hub(h => { h.pauseList = true; });
    const older = start(shown.page, shown.targets);
    try {
      for (let i = 0; i < 100 && !(await hub()).paused; i++) await delay(10);
      assert.ok((await hub()).paused);
      await hub(h => { h.selected = []; });
      assert.equal((await start(shown.page, shown.targets)).status, 422);
    } finally {
      await hub(h => { h.resumeList = true; delete h.selected; });
    }
    assert.equal((await older).status, 422);
    const selected = { id: 10, app_id: 8, repository_selection: "selected" };
    for (const installs of [[], [selected, selected], [{ ...selected, repository_selection: "all" }],
      [{ ...selected, suspended_at: "2026-01-01" }], [{ ...selected, id: 11 }]]) {
      await hub(h => { h.installs = installs; });
      assert.equal((await start(shown.page, shown.targets)).status, 422);
    }
    await hub(h => { delete h.installs; });
    for (const selected of [[], [{ id: 12, full_name: "example/widget" }],
      [{ id: 9, full_name: "example/other" }], [{ id: 9, full_name: "example/.." }]]) {
      await hub(h => { h.selected = selected; });
      const response = await request("/confirm?pr=" + pr(7));
      assert.doesNotMatch(await response.text(), /data-targets?=/);
      assert.equal((await start(shown.page, shown.targets)).status, 422);
    }
    await anew();
    assert.ok((await look("/")).targets.length);
    await approve(await open([7]));
    assert.equal((await marks()).length, 1);
    await request("/settings", {});
    await anew();
  });

  await t.test("only a verified first attempt of the pinned preview can proceed", async () => {
    const path = "/api/preview/";
    const start = target => request(path + "start", { target });
    const finish = body => request(path + "finish", body);
    assert.equal((await request(path + "list", {})).status, 403);
    assert.equal((await request("/previews")).status, 403);
    const repository = { id: 9, full_name: "example/widget" };
    const run = { repository, head_repository: repository, id: 123, run_attempt: 1,
      path: ".github/workflows/release-preview.yml", event: "workflow_dispatch",
      created_at: new Date().toISOString(), head_branch: "main", head_sha: "a".repeat(40), status: "waiting" };
    const blob = "b".repeat(40);
    await request("/settings", { REPOSITORIES: null, PREVIEW: JSON.stringify({ repository: repository.full_name, workflow_blob: blob }) });
    await anew(h => Object.assign(h, { preview: run, callbacks: [], blob }));
    await hub(h => {
      h.selected = Array.from({ length: 100 }, (_, i) => ({ id: 100 + i, full_name: "example/lib-" + i }));
      h.selected.push(repository);
    });
    const { waiting: [target] } = await post(path + "list", {});
    await hub(h => { delete h.selected; });
    assert.deepEqual(target, { repository: repository.full_name, run: 123, commit: run.head_sha, workflow: blob });
    const sign = async (flags = 5) => {
      const { id, options } = await (await start(target)).json();
      return { id, target, credential: credential(options, false, flags) };
    };
    const qualified = run.path + "@refs/heads/main";
    for (const path of [qualified, repository.full_name + "/" + qualified]) {
      await hub(h => { h.preview = { ...run, path }; });
      assert.equal((await start(target)).status, 200);
    }
    for (const change of [{ status: "completed" }, { run_attempt: 2 }, { event: "pull_request" },
      { path: run.path + "@refs/tags/main" }, { path: "example/other/" + qualified },
      { path: run.path + "@refs/heads/dev" },
      { head_branch: "dev" }, { head_repository: { ...repository, id: 8 } }, { path: "publish.yml" },
      { created_at: "2020-01-01T00:00:00Z" }, { id: 124 }]) {
      await hub(h => { h.preview = { ...run, ...change }; });
      assert.equal((await start(target)).status, 422);
    }
    await hub(h => { h.preview = run; });
    assert.equal((await finish(await sign(1))).status, 422);
    const altered = await sign();
    altered.target = { ...target, run: 124 };
    assert.equal((await finish(altered)).status, 422);
    const changed = await sign();
    await hub(h => { h.blob = "c".repeat(40); });
    assert.equal((await finish(changed)).status, 422);
    await hub(h => { h.blob = blob; });
    const retried = await sign();
    await hub(h => { h.preview.run_attempt++; });
    assert.equal((await finish(retried)).status, 422);
    await hub(h => { h.preview = run; });
    const signed = await sign();
    assert.equal((await request("/api/confirm/finish", signed)).status, 422);
    assert.deepEqual((await hub()).callbacks, []);
    assert.deepEqual(await (await finish(signed)).json(), { approved: true });
    assert.deepEqual(await (await finish(signed)).json(), { approved: true });
    assert.equal((await finish({ ...signed, target: { ...target, run: 124 } })).status, 422);
    assert.deepEqual((await hub()).callbacks, [{ environment_name: "release-preview",
      state: "approved", comment: "Preview only. Confirmed with a passkey in Guichet." }]);
    // Exercise the served script through the same endpoints as the owner.
    const controls = [];
    const status = {};
    const element = () => ({ append(child) { controls.push(child); }, replaceChildren() {} });
    const document = {
      querySelector: name => name === "form" ? {} : status,
      getElementById: name => name === "previews" ? element() : null,
      createElement: element,
    };
    assert.match(await (await request("/")).text(), /href="\/previews"/);
    assert.match(await (await request("/previews")).text(), /src="\/preview.js"/);
    let simulate;
    runInNewContext(await (await request("/preview.js")).text(), {
      document, location: new URL(origin),
      fetch: (path, init) => simulate && path.endsWith("/finish")
        ? Response.json({ error: "Expired" }, { status: simulate }) : request(path, JSON.parse(init.body)),
      PublicKeyCredential: { parseRequestOptionsFromJSON: options => options },
      navigator: { credentials: { get: async options => ({ toJSON: () => credential(options) }) } },
    });
    await controls.find(c => c.textContent === "Check waiting runs").onclick();
    assert.ok(controls.some(c => c.href === "https://github.com/example/widget/actions/runs/123"));
    const confirmPreview = controls.find(c => c.textContent === "Confirm preview with a passkey");
    simulate = 422;
    await confirmPreview.onclick();
    assert.equal(status.textContent, "Expired");
    simulate = 500;
    await confirmPreview.onclick();
    assert.match(status.textContent, /Confirmation uncertain/);
    simulate = undefined;
    await confirmPreview.onclick();
    assert.match(status.textContent, /Confirmed preview run 123/);
    assert.equal((await hub()).callbacks.length, 2);
    await hub(h => { h.callbackStatus = 403; });
    const unclear = await sign();
    assert.equal((await finish(unclear)).status, 500);
    assert.equal((await finish(unclear)).status, 500);
    await request("/settings", {});
    await anew();
  });

  await t.test("only the signed-in owner gets anywhere", async () => {
    assert.equal((await request("/unsigned")).status, 403);
    assert.equal((await request("/direct")).status, 403);
    const { page, targets } = await open([7]);
    const body = { action: "approve", targets, page };
    assert.equal((await request("/api/confirm/start", body, "https://other.example")).status, 403);
    assert.equal((await request("/confirm?other=1")).status, 400);
  });

  await t.test("a page shows what it is about", async () => {
    await anew((now) => { now.files[8] = ".github/workflows/ci.yml"; });
    const { html, targets } = await open([7, 8]);
    assert.match(html, /Reading 2 pull requests from GitHub/);
    assert.match(html, /Approve these pull requests\?/);
    assert.match(html, /\.github\/workflows\/ci\.yml/);
    assert.match(html, /href="https:\/\/guichet\.example\.org\/"/);
    // Its check runs passed, but the app may not read commit statuses here.
    assert.match(html, /CI isn't known to have passed on 2 of these 2/);
    assert.match(html, /can't tell whether CI has passed/);
    assert.deepEqual(targets.map((t) => t.number).sort(), [7, 8]);
    assert.match((await open(Array.from({ length: 51 }, (_, i) => i + 1))).html, /At most 50/);
    const { html: other } = await open([99]);
    assert.match(other, /Nothing can be approved here/);
    const elsewhere = await (await request("/confirm?pr=https://github.com/example/other/pull/7")).text();
    assert.match(elsewhere, /isn't a pull request in a configured repository/);
  });

  await t.test("a page says what is left to set up", async () => {
    await anew();
    const settings = [
      ["APP_KEY", "not a key", "APP_KEY can't be read"],
      ["APP_KEY", "", "APP_KEY isn't set yet"],
      ["APP_ID", "not a number", "APP_ID has to be the number"],
      ["PASSKEY", "not a passkey", "PASSKEY can't be read"],
      ["PASSKEY", "", "PASSKEY isn't set yet"],
      ["REPOSITORIES", "not a list", "REPOSITORIES has to be JSON"],
      ["REPOSITORIES", "", "REPOSITORIES isn't set yet"],
      ["REPOSITORIES", "{}", "REPOSITORIES has to be JSON"],
      ["REPOSITORIES", '{"example/widget":"9"}', "REPOSITORIES has to be JSON"],
    ];
    for (const path of ["/", "/confirm?pr=" + pr(7)]) {
      for (const [name, value, expected] of settings) {
        await request("/settings", { [name]: value });
        const text = await (await request(path)).text();
        assert.ok(text.includes(expected), expected + text);
        // A setting can be secret.
        if (value.length > 2) assert.ok(!text.includes(value), text);
        assert.doesNotMatch(text, /data-action/);
        // Only the passkey is missing, and the way to one is right there.
        assert.equal(/One step is left/.test(text) && text.includes('href="/enroll"'), name === "PASSKEY", name + text);
      }
    }
    await request("/settings", {});
    // Everything is set, but GitHub says no.
    const list = async (change) => (await fromList(change)).html;
    const uninstalled = await list((now) => { now.uninstalled = true; });
    assert.match(uninstalled, /One step is left.*the app isn't installed in example\/widget/s);
    assert.match(uninstalled, /choose Install App/);
    assert.match(await list((now) => { now.stranger = true; }), /One step is left.*GitHub doesn't accept the app's key/s);
    const refused = await list((now) => { now.refused = true; });
    assert.match(refused, /<details class="fold" open>.*no token, but answered 422\. Check the repository's id/s);
    // Both are said if the passkey is missing too.
    await hub((now) => { now.refused = false; now.uninstalled = true; });
    await request("/settings", { PASSKEY: "" });
    assert.match((await look("/")).html, /isn't set up yet.*isn't installed in.*PASSKEY isn't set yet/s);
    await anew();
    await request("/settings", {});
    assert.match((await open([7])).html, /Approve this pull request\?/);
    assert.match((await open([98])).html, /GitHub answered 404/);
    assert.deepEqual(await marks(), []);
  });

  await t.test("the list shows what is open, and approves it", async () => {
    const shown = await fromList((now) => {
      now.files[8] = ".github/workflows/ci.yml";
      now.pulls[9].base.ref = "release";
    });
    // What is open is there before the rest is read.
    const [early, main] = shown.html.split("<main>");
    assert.match(early, /5 open pull requests/);
    assert.match(early, /href="\/confirm\?pr=https:\/\/github\.com\/example\/widget\/pull\/7"/);
    assert.match(main, /5 pull requests wait for your approval/);
    assert.match(main, /1 that can't be approved here/);
    assert.match(main, /name="pr"/);
    assert.deepEqual(shown.targets.map((t) => t.number), [8, 7, 1, 2, 3]);
    // Only the one with a workflow isn't ticked.
    const boxes = [...main.matchAll(/<input type="checkbox"[^>]*>/g)].map(([box]) => box.includes(" checked"));
    assert.deepEqual(boxes, [false, true, true, true, true]);
    const ticked = { ...shown, targets: shown.targets.slice(1) };
    assert.deepEqual(done(await approve(ticked)), { 1: true, 2: true, 3: true, 7: true });
    const after = await look("/");
    assert.deepEqual(after.targets.map((t) => t.number), [8]);
    assert.match(after.html, /Approved, not merged yet.*action=withdraw&amp;pr=[^"]*\/pull\/7"/s);
  });

  await t.test("what changed after the list isn't approved", async () => {
    const other = "9".repeat(40);
    const shown = await fromList();
    await hub((now) => {
      now.pulls[7].head.sha = other;
      now.pulls[8].base.sha = other;
      now.pulls[2].base.sha = other;
    });
    // The log keeps every approval, and a test below needs one that never had any.
    const some = { ...shown, targets: shown.targets.filter((t) => t.number !== 9) };
    assert.deepEqual(done(await approve(some)), { 1: true, 2: false, 3: false, 7: false, 8: false });
    assert.equal((await start(shown.page, [{ ...shown.targets[0], commit: other }])).status, 422);
    // After a push below, those above wait.
    const { html, targets } = await fromList((now) => { now.pulls[1].head.sha = other; });
    assert.match(html, /2 that aren't up to date yet/);
    assert.deepEqual(targets.map((t) => t.number), [9, 8, 7, 1]);
  });

  await t.test("the list stays quick with many open ones", async () => {
    const { html, targets } = await fromList((now) => {
      for (let number = 100; number < 220; number++) {
        now.pulls[number] = { ...now.pulls[7], number, head: { ...now.pulls[7].head, sha: number.toString(16).padStart(40, "0") } };
      }
    });
    assert.match(html, /126 open pull requests/);
    assert.equal(targets.length, 30);
    assert.equal(targets[0].number, 219);
    assert.match(html, /96 that this page didn't read/);
    assert.match(html, /At least 30 pull requests wait/);
    // Nothing is asked about the others.
    const { reads } = await hub();
    assert.ok(reads <= 2 + 30 * 8, String(reads));
    // One that was approved is known all the same.
    const seven = await open([7]);
    await approve(seven);
    assert.match((await look("/")).html, /Approved, not merged yet.*example\/widget #7/s);
  });

  await t.test("the list says when GitHub can't be read", async () => {
    await anew((now) => { now.down = true; });
    const { html, targets } = await look("/");
    assert.match(html, /GitHub can't be read now/);
    assert.deepEqual(targets, []);
    await anew((now) => { now.pulls = {}; });
    assert.match((await look("/")).html, /Nothing waits for your approval/);
  });

  await t.test("several and a whole stack go together", async () => {
    await anew();
    // What #3 is on top of comes along.
    const shown = await open([7, 3]);
    assert.deepEqual(shown.targets.map((t) => t.number).sort(), [1, 2, 3, 7]);
    const outcomes = await approve(shown);
    assert.deepEqual(done(outcomes), { 1: true, 2: true, 3: true, 7: true });
    const stack = (await marks()).map(([commit]) => commit).filter((commit) => commit !== "d");
    assert.deepEqual(stack, ["a", "b", "c"]);
    assert.match((await open([7, 3])).html, /Already approved/);
  });

  await t.test("the lowest of a stack goes alone, and an upper one doesn't", async () => {
    await anew();
    const shown = await open([3]);
    const only = (number) => ({ ...shown, targets: shown.targets.filter((t) => t.number === number) });
    const [refused] = await approve(only(2));
    assert.match(refused.message, /on top of #1, which isn't approved/);
    assert.deepEqual(done(await approve(only(1))), { 1: true });
    assert.deepEqual(await marks(), [["a", "success"]]);
    // Now it is approved already, so this is enough.
    assert.deepEqual(done(await approve(only(2))), { 2: true });
  });

  await t.test("what changed after the page isn't approved", async () => {
    const other = "9".repeat(40);
    const cases = {
      "a new commit": [(p) => { p[7].head.sha = other; }, { 7: false, 8: true }],
      "another base commit": [(p) => { p[7].base.sha = other; }, { 7: false, 8: true }],
      "another branch": [(p) => { p[7].base.ref = "release"; }, { 7: false, 8: true }],
      closed: [(p) => { p[7].state = "closed"; }, { 7: false, 8: true }],
      merged: [(p) => { p[7].merged_at = "2026-01-02T03:04:05Z"; }, { 7: false, 8: true }],
      "another repository": [(p) => { p[7].base.repo.id = 4; }, { 7: false, 8: true }],
      "a new commit below": [(p) => { p[1].head.sha = other; }, { 1: false, 2: false, 3: false }],
      "the middle of a stack": [(p) => { p[2].base.sha = other; }, { 1: true, 2: false, 3: false }],
      "one put in between": [(p, now) => {
        p[4] = { ...p[8], number: 4, head: { ...p[8].head, ref: "part-4" }, base: p[2].base, stack: p[2].stack };
        p[2] = { ...p[2], base: { ...p[2].base, ref: "part-4", sha: p[8].head.sha } };
        now.stack = [1, 4, 2, 3];
      }, { 1: true, 2: false, 3: false }],
      "GitHub is down": [(_, now) => { now.down = true; }, { 7: false, 8: false }],
    };
    for (const [what, [change, expected]] of Object.entries(cases)) {
      await anew();
      const shown = await open(Object.keys(expected));
      const body = await confirm(shown);
      await hub((now) => change(now.pulls, now));
      const { outcomes } = await post("/api/confirm/finish", body);
      assert.deepEqual(done(outcomes), expected, what);
      assert.equal((await marks()).length, Object.values(expected).filter(Boolean).length, what);
    }
  });

  await t.test("only what this page showed can be confirmed", async () => {
    await anew();
    const seven = await open([7]);
    const eight = await open([8]);
    const refused = async (page, targets, action) => {
      const response = await start(page, targets, action);
      assert.equal(response.status, 422);
      return (await response.json()).error;
    };
    assert.match(await refused(seven.page, eight.targets), /isn't what the page showed/);
    assert.match(await refused(seven.page, seven.targets, "withdraw"), /isn't what the page showed/);
    assert.match(await refused(undefined, seven.targets), /too old/);
    assert.match(await refused("unknown", seven.targets), /too old/);
    assert.match(await refused(seven.page, []), /nothing is selected/);
    assert.match(await refused(seven.page, [...seven.targets, ...seven.targets]), /twice/);
    // Another tab showed the same commit with another base. This one didn't.
    await hub((now) => { now.pulls[7].base.sha = "9".repeat(40); });
    await open([7]);
    assert.deepEqual(done(await approve(seven)), { 7: false });
    // The list has to be the same at the end too.
    const both = await open([7, 8]);
    const body = await confirm(both);
    const fewer = { ...body, targets: body.targets.slice(1) };
    assert.equal((await finish(fewer)).status, 422);
    assert.equal((await finish(body)).status, 422); // it was used up
    assert.deepEqual(await marks(), []);
  });

  await t.test("the passkey has to be fresh and check who it is", async () => {
    await anew();
    const shown = await open([7]);
    assert.equal((await finish(await confirm(shown, "approve", 1))).status, 422);
    const first = await confirm(shown);
    const second = await confirm(shown);
    assert.equal((await finish(first)).status, 422); // only the latest one counts
    assert.equal((await finish({ ...second, credential: first.credential })).status, 422);
    assert.deepEqual(await marks(), []);
    const body = await confirm(shown);
    // Looking at the changes takes a while. Without the timer, the object would be
    // evicted meanwhile, and its state with it.
    await delay(40_000);
    const answer = await (await finish(body)).json();
    assert.deepEqual(done(answer.outcomes), { 7: true });
    // Sent again, it only says what happened.
    assert.deepEqual(await (await finish(body)).json(), answer);
    assert.deepEqual(await marks(), [["d", "success"]]);
  });

  await t.test("it says what worked and what didn't", async () => {
    await anew((now) => { now.broken = { b: "refuse", d: "lose" }; });
    const outcomes = await approve(await open([1, 2, 3, 7, 8]));
    assert.deepEqual(done(outcomes), { 1: true, 2: false, 3: false, 7: false, 8: true });
    const of = (number) => outcomes.find((o) => o.number === number);
    assert.match(of(2).message, /GitHub didn't take it/);
    assert.match(of(3).message, /on top of #2, whose approval didn't work/);
    assert.deepEqual([of(2).unclear, of(7).unclear], [false, true]);
    // The log says the same, all with one confirmation.
    const log = (await post("/log", null)).slice(-10);
    assert.equal(new Set(log.map((entry) => entry.confirmation)).size, 1);
    const last = (number) => log.findLast((entry) => entry.number === number).event;
    assert.deepEqual([1, 2, 3, 7, 8].map(last), ["approved", "refused", "refused", "unconfirmed", "approved"]);
  });

  await t.test("it goes on when the connection breaks", async () => {
    await anew((now) => { now.broken = { d: "hold" }; });
    const body = await confirm(await open([7]));
    await assert.rejects(post("/api/confirm/finish", body, AbortSignal.timeout(700)));
    assert.deepEqual(await post("/api/confirm/result", { id: body.id }), { outcomes: null });
    await delay(3500);
    const { outcomes } = await post("/api/confirm/result", { id: body.id });
    assert.deepEqual(done(outcomes), { 7: true });
    assert.equal((await request("/api/confirm/result", { id: "unknown" })).status, 422);
  });

  await t.test("it isn't a refusal when the program is cut off", async () => {
    await anew((now) => { now.broken = { d: "hold" }; });
    const body = await confirm(await open([7]));
    const cut = finish(body);
    await delay(700);
    await request("/abort", null).catch(() => {});
    assert.equal((await cut).status, 502);
    // It was marked, and only the intent is known. So nothing claims a result.
    assert.deepEqual(await marks(), [["d", "success"]]);
    assert.equal((await request("/api/confirm/result", { id: body.id })).status, 422);
    assert.equal((await finish(body)).status, 500);
    assert.equal((await marks()).length, 1);
    assert.equal((await post("/log", null)).at(-1).event, "approving");
  });

  await t.test("requests really reach GitHub, and no redirect is followed", async (t) => {
    const paths = [];
    const github = createServer((incoming, response) => {
      paths.push(incoming.url);
      const answers = {
        "/repos/example/widget/installation": { id: 10, permissions: {} },
        "/app/installations/10/access_tokens": { token: "a token" },
      };
      const found = answers[incoming.url];
      response.writeHead(found ? 200 : 302, { location: "/elsewhere", "content-type": "application/json" });
      response.end(JSON.stringify(found ?? {}));
    });
    github.listen(0, "127.0.0.1");
    await once(github, "listening");
    t.after(() => github.close());
    await anew((now) => { now.real = "http://127.0.0.1:" + github.address().port; });
    // The object forgets the token that it has.
    await request("/abort", null).catch(() => {});
    const { html } = await open([7]);
    assert.ok(paths.includes("/repos/example/widget/pulls/7"), String(paths));
    assert.ok(!paths.includes("/elsewhere"));
    assert.match(html, /GitHub answered 302/);
    await anew();
    await request("/abort", null).catch(() => {});
  });

  await t.test("an approval can be withdrawn, with those on top", async () => {
    await anew();
    await approve(await open([3]));
    // The page of what is approved leads there.
    const { html } = await open([1, 2]);
    for (const number of [1, 2]) {
      const link = "/confirm?action=withdraw&amp;pr=" + pr(number);
      assert.ok(html.includes(`example/widget #${number} (<a href="${link}">Withdraw</a>)`), html);
    }
    const shown = await open([1], "withdraw");
    assert.deepEqual(shown.targets.map((t) => t.number), [1, 2, 3]);
    assert.deepEqual(done(await approve(shown, "withdraw")), { 1: true, 2: true, 3: true });
    assert.deepEqual((await marks()).slice(3).map(([, conclusion]) => conclusion), Array(3).fill("failure"));
    assert.match((await open([9], "withdraw")).html, /it has no approval/);
    // One from before this version, of a commit that isn't the newest anymore.
    const target = { repository: "example/widget", number: 9, base: "0".repeat(40), commit: "9".repeat(40) };
    await request("/earlier", ["old", Date.now(), JSON.stringify(target), "confirmed 99"]);
    const old = await open([9], "withdraw");
    assert.deepEqual(old.targets.map((t) => t.commit), [target.commit]);
  });

  await t.test("without the log, the list says that approvals may be missing", async () => {
    await request("/earlier", ["broken", Date.now(), "not JSON", "confirmed 1"]);
    const { html, targets } = await fromList();
    assert.match(html, /Some approvals may not be shown/);
    assert.equal(targets.length, 6);
  });
});

test("a pull request is merged when it's done", { timeout: 180000 }, async (t) => {
  const settings = (change = {}) => JSON.stringify({ owner: "someone", repositories: {
    "example/widget": { ci: ["github-actions:final"], reviewers: ["coderabbitai"], ...change },
  } });
  const server = await serve(t, { WHEN_DONE: settings() });
  const { request } = server;
  const { post, hub, open, look, start, confirm, approve } = owner(server);
  const { fresh } = await import("./hub.js");

  const check = (app, name, conclusion) => ({
    __typename: "CheckRun", name, status: conclusion ? "COMPLETED" : "IN_PROGRESS", conclusion, title: null,
    summary: null, completedAt: conclusion && "2026-01-01T00:00:00Z",
    checkSuite: { databaseId: 2, app: { databaseId: 1, slug: app } },
  });
  const checks = (ci, review = "SUCCESS") =>
    [check("github-actions", "final", ci), check("coderabbitai", "CodeRabbit", review)];
  const comment = (login, body = "Hello.", kind = "User") => ({
    url: pr(7) + "#issuecomment-" + body.length, createdAt: "2026-01-01T00:00:00Z", lastEditedAt: null, body,
    author: { __typename: kind, login }, editor: null,
  });
  const thread = (isResolved) => ({
    id: "thread", isResolved, resolvedBy: isResolved ? { login: "someone" } : null,
    comments: { totalCount: 1, nodes: [{ ...comment("coderabbitai", "This is wrong.", "Bot"), originalCommit: { oid: "d".repeat(40) } }] },
  });
  const other = "9".repeat(40);
  const covered = comment("someone", `guichet: ${other} is covered by the go-ahead\nIt fixes a typo.`);
  /** Changes of GitHub, as `hub.then` has them. */
  const talk = (change) => ({ talk: { comments: [], reviews: [], threads: [], checks: checks("SUCCESS"), ...change } });
  const push = (change, comments = [covered]) =>
    ({ pull: { head: { ref: "part-7", sha: other, repo: { id: 9, full_name: "example/widget", default_branch: "main" } } }, ...talk({ comments }), ...change });
  const happen = ({ pull, ...change }) => hub((now) => {
    Object.assign(now, change);
    Object.assign(now.pulls[7], pull);
  });

  const row = async () => {
    const [found] = await post("/sql", ["SELECT text FROM pending WHERE number = 7"]);
    return found && JSON.parse(found.text);
  };
  const known = async () => JSON.parse((await post("/sql", ["SELECT text FROM known WHERE number = 7"]))[0].text);
  const asks = async (why) => {
    const found = await row();
    assert.ok(found?.asks.some((one) => one.includes(why)), why + " " + JSON.stringify(found?.asks));
  };
  const marks = async () => (await hub()).marks.map(([, conclusion]) => conclusion);
  const round = (minutes = 3) => post("/round", minutes);
  const events = async () => (await post("/log", null)).map((entry) => entry.event);
  /** Only #7 with a go-ahead, whose CI still runs. */
  const given = async (settings = {}) => {
    for (const table of ["pending", "known", "log"]) await post("/sql", ["DELETE FROM " + table]);
    await request("/settings", settings);
    await post("/set", { ahead: 0 });
    await post("/hub", { ...fresh(), statuses: true, ...talk({ checks: checks(null) }) });
    assert.deepEqual(done(await approve(await open([7]), "when-done")), { 7: true });
    await round();
    assert.match((await known()).waits.join(), /final is still running/);
    assert.deepEqual(await marks(), []);
  };

  await t.test("it is off unless a setting turns it on", async () => {
    await post("/hub", { ...fresh(), statuses: true, ...talk() });
    await request("/settings", { WHEN_DONE: "" });
    const shown = await open([7]);
    assert.doesNotMatch(shown.html, /data-action="when-done"/);
    const refused = await start(shown.page, shown.targets, "when-done");
    assert.equal(refused.status, 422);
    assert.match((await refused.json()).error, /isn't on for example\/widget/);
    const wrongs = [
      ["{", "has to be JSON"], [settings().replace("widget", "a-secret"), "isn't in repositories"],
      [settings({ ci: ["a-secret"] }), "isn't like github-actions:final"],
    ];
    for (const [wrong, why] of wrongs) {
      await request("/settings", { WHEN_DONE: wrong });
      const { html } = await look("/");
      assert.match(html, new RegExp("WHEN_DONE can't be used: .*" + why, "s"));
      // The page names the problem, but not what the setting has.
      assert.doesNotMatch(html, /a-secret/);
    }
    await request("/settings", {});
    assert.equal((await post("/alarm", null)), null);
  });

  await t.test("the alarm refreshes the installation before using a go-ahead", async () => {
    await given({ REPOSITORIES: null });
    await happen(talk());
    await hub(h => { h.selected = []; });
    await round();
    assert.deepEqual(await marks(), []);
    assert.ok(await row());
    await hub(h => { delete h.selected; h.merges = 1; h.pauseList = true; });
    const alarm = round();
    try {
      for (let i = 0; i < 100 && !(await hub()).paused; i++) await delay(10);
      assert.ok((await hub()).paused);
      await open([7]);
    } finally {
      await hub(h => { h.resumeList = true; });
    }
    await alarm;
    assert.deepEqual(await marks(), ["success"]);
  });

  await t.test("it is marked at the end, and merged", async () => {
    await given();
    await happen(talk());
    await hub((now) => { now.merges = 2; });
    await round();
    assert.deepEqual(await marks(), ["success"]);
    assert.equal(await row(), undefined);
    assert.deepEqual(await events(), ["go-ahead", "approving", "approved", "merged"]);
    assert.equal((await post("/log", null)).at(-1).detail, undefined);
    // Nothing is left to look at.
    assert.equal(await post("/alarm", null), null);
  });

  await t.test("a harmless later fix goes through without another approval", async () => {
    await given();
    await happen(push({ patches: { 7: "a better line" } }));
    await hub((now) => { now.merges = 1; });
    await round();
    assert.deepEqual(await marks(), []); // It has just changed.
    await round();
    const { marks: [mark] } = await hub();
    assert.deepEqual(mark, ["9", "success"]);
    assert.equal((await events()).at(-1), "merged");
  });

  // What has to stop a merge, with why the owner is asked.
  const stops = {
    "a person's comment": [talk({ comments: [comment("a-person")] }), "a-person wrote something"],
    "a declined finding": [talk({ threads: [thread(true)] }), "closed without a fix"],
    "a workflow": [push({ files: { 7: ".github/workflows/ci.yml" } }), "touches .github/workflows/ci.yml"],
    "a lock file": [push({ files: { 7: "Cargo.lock" } }), "touches Cargo.lock"],
    "a new ordinary file": [push({ files: { 7: "src/other.rs" } }), "src/other.rs wasn't changed before"],
    "an agent that isn't sure": [talk({ comments: [comment("someone", "guichet: 999 needs a new go-ahead")] }), "needs you"],
    "an unknown bot": [talk({ comments: [comment("a-bot", "Hello.", "Bot")] }), "an unknown bot"],
    "threads that don't block": [{ blocks: false }, "requires review threads to be resolved"],
    "another branch": [{ pull: { base: { ref: "release", sha: "0".repeat(40), repo: { id: 9, full_name: "example/widget", default_branch: "main" } } } }, "straight into the default branch"],
  };

  await t.test("whatever is new stops it before the mark", async () => {
    for (const [what, [change, why]] of Object.entries(stops)) {
      await given();
      await happen({ ...talk(), ...change });
      await round();
      await asks(why);
      assert.deepEqual(await marks(), [], what);
      // The reason stays, also when it is gone.
      const { marks: before } = await hub();
      await happen({ ...fresh(), statuses: true, marks: before, ...talk() });
      for (let i = 0; i < 3; i++) await round();
      await asks(why);
      assert.deepEqual(await marks(), [], what);
      assert.equal(await post("/alarm", null), null, what);
    }
  });

  await t.test("whatever is new takes the mark back", async () => {
    for (const [what, [change, why]] of Object.entries(stops)) {
      await given();
      await happen(talk());
      await hub((now) => { now.then = change; });
      await round();
      assert.deepEqual(await marks(), ["success", "failure"], what);
      // A new commit has to be looked at first.
      await round();
      await asks(why);
      await round();
      assert.equal((await marks()).length, 2, what);
    }
  });

  await t.test("it waits as long as something is open", async () => {
    const waits = {
      "a new finding": [talk({ threads: [thread(false)] }), "aren't resolved: 1"],
      "CI that failed": [talk({ checks: checks("FAILURE") }), "final hasn't passed"],
      "a review that isn't finished": [talk({ checks: checks("SUCCESS", null) }), "hasn't finished its review"],
      "a change that nobody vouched for": [push({ patches: { 7: "a better line" } }, []), "no agent has said"],
      "a conflict": [{ pull: { conflict: true } }, "it has a conflict"],
      "a draft": [{ pull: { draft: true } }, "it is a draft"],
      "no auto-merge": [{ pull: { manual: true } }, "auto-merge is off"],
    };
    for (const [what, [change, why]] of Object.entries(waits)) {
      await given();
      await happen({ ...talk(), ...change });
      for (let i = 0; i < 3; i++) await round();
      assert.ok((await known()).waits.some((one) => one.includes(why)), what);
      assert.deepEqual((await row()).asks, [], what);
      assert.deepEqual(await marks(), [], what);
      assert.notEqual(await post("/alarm", null), null, what);
      // The same after a mark takes it back, without asking.
      await given();
      await happen(talk());
      await hub((now) => { now.then = change; });
      await round();
      assert.deepEqual(await marks(), ["success", "failure"], what);
    }
  });

  await t.test("time and settings end it", async () => {
    const ends = {
      "it expired": [() => round(3 * 24 * 60), "expired"],
      "a silent bot": [async () => {
        await happen(talk({ checks: checks("SUCCESS").slice(0, 1) }));
        await round(121);
      }, "coderabbitai hasn't reviewed"],
      "it was turned off": [() => request("/settings", { WHEN_DONE: "" }), "was turned off"],
      "the passkey is gone": [() => request("/settings", { PASSKEY: "" }), "passkey that it was given with was removed"],
      "GitHub can't be read": [async () => {
        await hub((now) => { now.down = true; });
        await round();
        await round(121);
        await hub((now) => { now.down = false; });
      }, "couldn't be looked at for too long"],
      "the app may not read issues": [async () => {
        await hub((now) => { now.issues = false; });
        await request("/abort", null).catch(() => {});
        await post("/set", { ahead: 6 * 60_000 });
        await round();
        assert.match((await known()).waits.join(), /needs the permission to read issues/);
        await round(121);
      }, "couldn't be looked at for too long"],
    };
    for (const [what, [end, why]] of Object.entries(ends)) {
      await given();
      await end();
      await round();
      await asks(why);
      await request("/settings", {});
      await happen(talk());
      await round();
      assert.deepEqual(await marks(), [], what);
    }
  });

  await t.test("the owner can stop it", async () => {
    await given();
    assert.deepEqual(done(await approve(await open([7], "withdraw"), "withdraw")), { 7: true });
    await happen(talk());
    for (let i = 0; i < 3; i++) await round();
    assert.equal(await row(), undefined);
    assert.deepEqual(await marks(), ["failure"]);

    // Also while GitHub is told about the mark. The withdrawal waits for its turn.
    await given();
    await happen(talk());
    const body = await confirm(await open([7], "withdraw"), "withdraw");
    await hub((now) => { now.broken = { d: "hold" }; now.hold = 700; });
    const running = round();
    while (!(await marks()).length) await delay(20);
    await post("/api/confirm/finish", body);
    await running;
    assert.equal(await row(), undefined);
    assert.ok((await marks()).slice(1).every((conclusion) => conclusion === "failure"));
    assert.equal((await marks()).at(-1), "failure");
    const order = await events();
    assert.ok(order.indexOf("approved") < order.indexOf("withdrawing"), String(order));
  });

  await t.test("an approval takes its place", async () => {
    await given();
    await approve(await open([7]));
    assert.equal(await row(), undefined);
    await happen(talk());
    await round();
    // Nothing takes the approval back.
    assert.deepEqual(await marks(), ["success"]);
  });

  await t.test("a decision after the go-ahead counts even if the go-ahead is still there", async () => {
    await given();
    const [{ text }] = await post("/sql", ["SELECT text FROM pending"]);
    await approve(await open([7], "withdraw"), "withdraw");
    await post("/sql", ["INSERT INTO pending VALUES ('example/widget', 7, ?)", text]);
    await happen(talk());
    await round();
    await round();
    await asks("you approved or withdrew it after the go-ahead");
    assert.deepEqual(await marks(), ["failure"]);
    // One that the log doesn't have doesn't count.
    await given();
    await post("/sql", ["DELETE FROM log"]);
    await happen(talk());
    await round();
    await asks("the log doesn't have it");
    assert.deepEqual(await marks(), []);
  });

  await t.test("GitHub gets a minute to merge", async () => {
    await given();
    await happen(talk());
    await round();
    assert.deepEqual(await marks(), ["success", "failure"]);
    await asks("didn't merge it within a minute");
    for (let i = 0; i < 3; i++) await round();
    assert.equal((await marks()).length, 2);
  });

  const interrupted = async (offline) => {
    await given({ REPOSITORIES: null });
    await post("/set", { toMerge: 60_000, pace: 100 });
    await request("/settings", { REPOSITORIES: null });
    await happen(talk());
    await post("/alarm", "delete");
    const cut = round().catch(() => {});
    while (!(await marks()).length) await delay(20);
    await request("/abort", null).catch(() => {});
    await cut;
    assert.equal((await row()).marked, "d".repeat(40));
    // The alarm was set before the work began.
    assert.notEqual(await post("/alarm", null), null);
    await hub((now) => { now.marks = [["d", "success"]]; Object.assign(now, { statuses: true }, talk()); });
    await post("/sql", ["UPDATE repository_pins SET name = 'Example/Widget' WHERE name = 'example/widget'"]);
    // Cold start with no in-memory client.
    await request("/settings", { REPOSITORIES: null });
    await hub(h => {
      if (offline) h.installs = [];
      else h.selected = [{ id: 9, full_name: "Example/Widget" }];
    });
    await round(6);
    assert.equal((await marks()).at(-1), "failure");
    assert.equal((await row()).marked, null);
  };
  await t.test("a mark is taken back after a restart and a change of case", () => interrupted(false));
  await t.test("a mark is taken back after a restart without discovery", () => interrupted(true));

  await t.test("a merge that nobody could stop is reported", async () => {
    await given();
    await happen(talk());
    await hub((now) => { now.then = { ...talk({ comments: [comment("a-person")] }), merges: 0 }; });
    await round();
    const last = (await post("/log", null)).at(-1);
    assert.equal(last.event, "merged");
    assert.match(last.detail, /a-person wrote something/);
  });

  await t.test("the alarm looks by itself, as long as there is something to look at", async () => {
    await given();
    await happen(talk());
    await hub((now) => { now.merges = 0; });
    await post("/set", { every: 300 });
    await post("/sql", ["DELETE FROM known"]);
    await request("/settings", {});
    // This page sets the alarm again if it is missing.
    await post("/alarm", "delete");
    await look("/");
    assert.notEqual(await post("/alarm", null), null);
    await post("/set", { ahead: 3 * 60_000 });
    await round();
    for (let i = 0; i < 50 && (await row()); i++) {
      await post("/set", { ahead: (i + 2) * 180_000 });
      await delay(100);
    }
    assert.equal(await row(), undefined);
    assert.equal((await events()).at(-1), "merged");
    await delay(400);
    assert.equal(await post("/alarm", null), null);
    await post("/set", { every: 3_600_000 });
  });

  await t.test("a damaged go-ahead merges nothing and can be withdrawn", async () => {
    await given();
    await post("/sql", ["UPDATE pending SET text = '{'"]);
    await happen(talk());
    await round();
    assert.deepEqual(await marks(), []);
    const again = await open([7]);
    assert.match(again.html, /its go-ahead can't be read/);
    await approve(await open([7], "withdraw"), "withdraw");
    assert.equal((await post("/sql", ["SELECT * FROM pending"])).length, 0);
  });

  await t.test("only what the page showed gets a go-ahead", async () => {
    await given();
    const shown = await open([7]);
    await hub((now) => { now.pulls[7].base.sha = other; });
    const refused = async (targets) => (await (await start(shown.page, targets, "when-done")).json()).error;
    assert.match(await refused(shown.targets), /what it goes into has changed/);
    assert.match(await refused([{ ...shown.targets[0], commit: other }]), /isn't what the page showed/);
    const two = await open([7, 8]);
    const both = await (await start(two.page, two.targets, "when-done")).json();
    assert.match(both.error, /one pull request at a time/);
    // A stack has no button.
    assert.doesNotMatch((await open([1])).html, /data-action="when-done"/);
    // Something was decided between the page and the passkey.
    await given();
    const body = await confirm(await open([7]), "when-done");
    const [{ entry }] = await post("/sql", ["SELECT entry FROM log"]);
    await post("/sql", ["INSERT INTO log (entry) VALUES (?)", entry]);
    const { outcomes: [late] } = await post("/api/confirm/finish", body);
    assert.equal(late.done, false);
    assert.match(late.message, /something else was decided/);
  });

  await t.test("a slow start doesn't replace a newer one", async () => {
    await given();
    const shown = await open([7]);
    await hub((now) => { now.slow = 500; });
    const slow = start(shown.page, shown.targets, "when-done");
    await delay(150);
    const body = await confirm(await open([8]));
    const late = await slow;
    assert.equal(late.status, 422);
    assert.match((await late.json()).error, /another confirmation was started/);
    assert.deepEqual(done((await post("/api/confirm/finish", body)).outcomes), { 8: true });

    // The same with a release preview, whichever comes first.
    const repository = { id: 9, full_name: "example/widget" };
    const blob = "b".repeat(40);
    await request("/settings", { PREVIEW: JSON.stringify({ repository: repository.full_name, workflow_blob: blob }) });
    const preview = {
      repository, head_repository: repository, id: 123, run_attempt: 1, event: "workflow_dispatch", status: "waiting",
      path: ".github/workflows/release-preview.yml", created_at: new Date().toISOString(),
      head_branch: "main", head_sha: "a".repeat(40),
    };
    const speed = (slow) => hub((now) => { Object.assign(now, { preview, blob, callbacks: [], slow }); });
    const target = { repository: repository.full_name, run: 123, commit: preview.head_sha, workflow: blob };
    const startPreview = () => request("/api/preview/start", { target });

    const again = await open([7]);
    await speed(500);
    const slowGoAhead = start(again.page, again.targets, "when-done");
    await delay(150);
    await speed(0);
    const { id, options } = await (await startPreview()).json();
    assert.equal((await slowGoAhead).status, 422);
    const finished = await post("/api/preview/finish", { id, target, credential: credential(options) });
    assert.deepEqual(finished, { approved: true });

    const nine = await open([9]);
    await speed(500);
    const slowPreview = startPreview();
    await delay(150);
    const newer = await confirm(nine);
    assert.equal((await slowPreview).status, 422);
    assert.deepEqual(done((await post("/api/confirm/finish", newer)).outcomes), { 9: true });
  });

  await t.test("a comment before the passkey isn't covered, and earlier ones are shown", async () => {
    await given();
    await happen(talk({ comments: [comment("a-person")] }));
    const shown = await open([7]);
    const { covers } = await (await start(shown.page, shown.targets, "when-done")).json();
    assert.deepEqual(covers, ["a-person wrote something"]);
    await happen(talk());
    const body = await confirm(await open([7]), "when-done");
    await happen(talk({ comments: [comment("a-person")] }));
    assert.deepEqual(done((await post("/api/confirm/finish", body)).outcomes), { 7: true });
    await round();
    await asks("a-person wrote something");
  });

  await t.test("the list shows what waits, what needs the owner and what was merged", async () => {
    await given();
    const { html, targets } = await look("/");
    assert.match(html, /Merge when they're done.*Waits for: <bdi>final is still running/s);
    assert.ok(!targets.some((target) => target.number === 7));
    assert.doesNotMatch(html, /Nothing has looked at it/);
    await post("/set", { ahead: 20 * 60_000 });
    assert.match((await look("/")).html, /Nothing has looked at it for more than 10 minutes/);

    // Something comes up.
    await happen(talk({ comments: [comment("a-person")] }));
    await round();
    const stopped = await look("/");
    assert.match(stopped.html, /doesn't cover it anymore: <\/strong><bdi>a-person wrote something/);
    assert.ok(stopped.targets.some((target) => target.number === 7));
    assert.match((await open([7])).html, /doesn't cover it anymore/);
    await hub((now) => { now.down = true; });
    assert.match((await look("/")).html, /These need you.*a-person wrote something/s);
    // The reason also stays if its files can't be read, it goes elsewhere now, or there are
    // too many others.
    const { pulls: before } = await hub();
    const others = Object.fromEntries(Array.from({ length: 3000 }, (_, i) =>
      [1000 + i, { ...before[8], number: 1000 + i, head: { ...before[8].head, sha: (1000 + i).toString(16).padStart(40, "0") } }]));
    const hidden = {
      "Not everything|isn't everything": (now) => { now.pulls[7].changed_files = 2; },
      "can't be approved here": (now) => { now.pulls[7].base.ref = "release"; },
      "more open pull requests than this page shows": (now) => { Object.assign(now.pulls, others); },
    };
    for (const [why, change] of Object.entries(hidden)) {
      await hub((now) => { now.down = false; now.pulls = structuredClone(before); change(now); });
      const { html } = await look("/");
      assert.match(html, new RegExp(why), why);
      const [, needed] = html.match(/<h2>These need you<\/h2>(.*?)<\/section>/s) ?? [];
      assert.match(needed ?? "nothing", /#7<.*a-person wrote something/s, why);
      assert.equal(html.split("a-person wrote something").length, 2, why);
    }
    await hub((now) => { now.pulls = before; });

    // The reason stays if it is now on top of one that is too old to be read.
    const { pulls } = await hub();
    await hub((now) => {
      now.down = false;
      now.stack = [6, 7];
      for (const number of [1, 2, 3]) delete now.pulls[number];
      const stack = (position) => ({ number: 5, position, base: { ref: "main" } });
      now.pulls[6] = { ...now.pulls[8], number: 6, stack: stack(1), head: { ...now.pulls[8].head, ref: "part-6", sha: "6".repeat(40) } };
      Object.assign(now.pulls[7], { stack: stack(2), base: { ...now.pulls[7].base, ref: "part-6", sha: "6".repeat(40) } });
      for (let number = 100; number < 140; number++) {
        now.pulls[number] = { ...now.pulls[8], number, head: { ...now.pulls[8].head, sha: number.toString(16).padStart(40, "0") } };
      }
    });
    const top = await look("/");
    const [, needed] = top.html.match(/<h2>These need you<\/h2>(.*?)<\/section>/s);
    assert.match(needed, /#7<.*doesn't cover it anymore: <\/strong><bdi>a-person wrote something/s);
    // Its own page has the whole stack.
    const [, own] = needed.match(/href="(\/confirm\?pr=[^"]*\/pull\/7)"/);
    assert.deepEqual((await look(own)).targets.map((target) => target.number).sort(), [6, 7]);
    assert.ok(!top.targets.some((target) => target.number === 7));
    // It isn't kept once the pull request is closed.
    await hub((now) => { now.pulls = structuredClone(pulls); now.stack = [1, 2, 3]; now.pulls[7].state = "closed"; });
    await look("/");
    assert.equal(await row(), undefined);

    // One that was merged, and one where something came too late.
    for (const [comments, title] of [[[], /1 merged when done, in the last week/], [[comment("a-person")], /Look at these again.*a-person wrote/s]]) {
      await given();
      await happen(talk());
      await hub((now) => { now.then = { ...talk({ comments }), merges: 0 }; });
      await round();
      assert.match((await look("/")).html, title);
    }

    // One that can't be read has a way to remove it.
    await given();
    await post("/sql", ["UPDATE pending SET text = '{'"]);
    assert.match((await look("/")).html, /its go-ahead can't be read.*action=withdraw&amp;pr=[^"]*\/pull\/7"/s);
    // Without GitHub, it is still named, and may have left a mark.
    await hub((now) => { now.down = true; });
    assert.match((await look("/")).html, /These need you.*#7.*its go-ahead can't be read.*may still count as approved/s);
  });

  await t.test("without an alarm, there is no go-ahead", async () => {
    await given();
    await approve(await open([7], "withdraw"), "withdraw");
    await post("/alarm", "delete");
    const body = await confirm(await open([7]), "when-done");
    await post("/alarm", "break");
    const answer = await request("/api/confirm/finish", body);
    assert.notEqual(answer.status, 200);
    assert.equal(await row(), undefined);
    await post("/alarm", "repair");
    assert.deepEqual(done(await approve(await open([7]), "when-done")), { 7: true });
    assert.notEqual(await post("/alarm", null), null);
  });

  await t.test("at most 15 are looked at", async () => {
    await given();
    const text = JSON.stringify(await row());
    // One of the 15 is there already.
    for (let number = 100; number < 114; number++) {
      const one = text.replace('"number":7', '"number":' + number);
      await post("/sql", ["INSERT INTO pending VALUES ('example/widget', ?, ?)", number, one]);
    }
    const shown = await open([8]);
    const { error } = await (await start(shown.page, shown.targets, "when-done")).json();
    assert.match(error, /15 pull requests wait/);
  });
});
