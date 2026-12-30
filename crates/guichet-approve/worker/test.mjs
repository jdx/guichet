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
import { once } from "node:events";
import { setTimeout as delay } from "node:timers/promises";

const port = Number(process.env.APPROVAL_TEST_PORT || 8894);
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
async function serve(t) {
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
          this.rules = null;
          return new Response();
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
    INTERNAL_KEY: text(randomBytes(32)), PASSKEY: passkey, GUICHET: "https://guichet.example.org/",
  };
  writeFileSync(join(dir, ".dev.vars"), Object.entries(vars).map(([k,v]) => k+"='"+v+"'").join("\n"));
  const child = spawn("wrangler", ["dev", "--local", "--port", String(port)], { cwd: dir, stdio: ["ignore", "pipe", "pipe"] });
  t.after(() => child.kill());
  let log = "";
  for (const stream of [child.stdout, child.stderr]) stream.on("data", (chunk) => { log += chunk; });
  async function request(path, body, from = origin, signal) {
    const headers = { host: "localhost:" + port, origin: from, "sec-fetch-site": "same-origin", "content-type": "application/json" };
    return fetch(origin + path, body !== undefined ? { method: "POST", headers, body: JSON.stringify(body), signal } : {});
  }
  for (let i=0; i<60; i++) {
    if (await request("/").catch(() => null)) break;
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
    const button = [...html.matchAll(/data-targets="([^"]+)"/g)].flatMap((match) => unescape(match[1]));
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
