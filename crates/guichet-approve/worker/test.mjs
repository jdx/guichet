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
import { once } from "node:events";
import { setTimeout as delay } from "node:timers/promises";

const port = Number(process.env.APPROVAL_TEST_PORT || 8894);
const origin = "http://localhost:" + port;
const pr = "https://github.com/example/widget/pull/7";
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

test("only a signed-in owner and a fresh passkey can mark the exact PR", { timeout: 120000 }, async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "approval-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  for (const file of ["index.js", "page.js", "browser.js", "page.css", "github.js", "build"]) {
    cpSync(join(import.meta.dirname, file), join(dir, file), { recursive: true });
  }
  const config = JSON.parse(readFileSync(join(import.meta.dirname, "wrangler.jsonc")));
  config.access = { dev: { aud: "test", identity: { email: "owner@example.org" } } };
  config.main = "test.js";
  writeFileSync(join(dir, "wrangler.jsonc"), JSON.stringify(config));
  writeFileSync(join(dir, "test.js"), `
    import worker, { ApprovalDesk } from "./index.js";
    export { ApprovalDesk };
    export default {
      fetch(req, env, ctx) {
        switch (new URL(req.url).pathname) {
          case "/unsigned": return worker.fetch(new Request(new URL("/", req.url)), env, {});
          case "/direct": return env.DESK.getByName("owner").fetch("https://desk/start", { method: "POST", body: "{}" });
          default: return worker.fetch(req, env, ctx);
        }
      },
    };
    let reads = 0;
    globalThis.fetch = async (url, init) => {
      // Exercise workerd's request validation before simulating GitHub.
      const request = new Request(url, init);
      if (request.redirect === "follow") throw Error("must not forward credentials");
      const { body, headers, signal } = init;
      if (!(signal instanceof AbortSignal)) throw Error("missing GitHub deadline");
      if (url.endsWith("/redirect/installation")) {
        return Response.json({ id: 10 }, { status: 302, headers: { Location: "https://example.org/" } });
      }
      if (url.endsWith("/installation")) return Response.json({ id: 10 });
      if (url.endsWith("/access_tokens")) {
        const {repository_ids, permissions} = JSON.parse(body);
        if (String(repository_ids) !== "9") throw Error();
        return Response.json({ token: JSON.stringify(permissions) });
      }
      if (url.endsWith("/pulls/7") && headers.Authorization === 'Bearer {"pull_requests":"read"}') {
        reads++;
        return Response.json({number:7, state:"open", merged_at:null,
          base:{ref:"main",repo:{id:9, full_name:"example/widget",default_branch:"main"},sha:"b".repeat(40)},
          head:{sha:(reads === 2 ? "c" : "a").repeat(40)}});
      }
      if (url.endsWith("/check-runs") && headers.Authorization === 'Bearer {"checks":"write"}') {
        const check = JSON.parse(body);
        if (check.head_sha !== "a".repeat(40) || check.name !== "owner-approval") throw Error();
        return Response.json({...check, id:99, app:{id:8}});
      }
      throw Error("unknown request");
    };
  `);
  const app = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const { passkey, enrollmentLink, enrollmentOptions } = await enroll();
  const vars = {
    ORIGIN: origin, OWNER: "owner@example.org", APP_ID: "8",
    REPOSITORIES: JSON.stringify({ "example/widget": 9, "example/redirect": 10 }),
    APP_KEY: app.privateKey.export({ type: "pkcs8", format: "der" }).toString("base64"),
    INTERNAL_KEY: text(randomBytes(32)), PASSKEY: passkey,
  };
  writeFileSync(join(dir, ".dev.vars"), Object.entries(vars).map(([k,v]) => k+"='"+v+"'").join("\n"));
  const child = spawn("wrangler", ["dev", "--local", "--port", String(port)], { cwd: dir, stdio: ["ignore", "pipe", "pipe"] });
  t.after(() => child.kill());
  let log = "";
  for (const stream of [child.stdout, child.stderr]) stream.on("data", (chunk) => { log += chunk; });
  async function request(path, body, from = origin) {
    const headers = { host: "localhost:" + port, origin: from, "sec-fetch-site": "same-origin", "content-type": "application/json" };
    return fetch(origin + path, body ? { method: "POST", headers, body: JSON.stringify(body) } : {});
  }
  for (let i=0; i<60; i++) {
    if (await request("/").catch(() => null)) break;
    if (child.exitCode !== null) break;
    await delay(300);
  }
  t.after(() => { if (!t.passed) console.log(log.slice(-1800)); });
  assert.equal((await request("/")).status, 200);
  const css = await request("/page.css");
  assert.equal(css.headers.get("content-type"), "text/css");
  assert.match(await css.text(), /color-scheme: light dark/);
  // Use the served script without any Worker globals.
  const script = await (await request("/page.js")).text();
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
  await runInNewContext(script, { document, location: new URL(origin), URL });
  assert.equal(elements.form.hidden, false);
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
  assert.equal(elements.section.hidden, false);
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
  assert.equal((await request("/unsigned")).status, 403);
  assert.equal((await request("/direct")).status, 403);
  assert.equal((await request("/start", { pr }, "https://other.example")).status, 403);
  assert.equal((await request("/start", { pr: pr.replace("widget", "other") })).status, 403);
  for (const [url, stage, message] of [
    [pr + "/files", "link", /URL/],
    [pr.replace("widget", "other"), "repository", /REPOSITORIES/],
    [pr.replace("widget", "redirect"), "installation", /installation/],
    [pr.replace("/7", "/8"), "read", /Cannot read/],
  ]) {
    elements = {};
    const response = await request("/start", { pr: url });
    assert.equal(response.status, 403);
    assert.deepEqual(await response.clone().json(), { stage });
    await runInNewContext(script, {
      document, URL, location: new URL(origin + "/confirm?pr=" + encodeURIComponent(url)),
      fetch: async () => response,
    });
    assert.equal(elements["#url"].value, url);
    assert.match(elements["[role=status]"].textContent, message);
  }
  async function start(flags) {
    const response = await request("/start", { pr });
    assert.equal(response.status, 200);
    const { id, options, target } = await response.json();
    return { id, target, credential: credential(options, false, flags) };
  }
  assert.equal((await request("/finish", await start())).status, 403); // head moved
  assert.equal((await request("/finish", await start(1))).status, 403); // no user verification
  const changed = await start();
  changed.target.number++;
  assert.equal((await request("/finish", changed)).status, 403);
  const body = await start();
  // An idle object forgets everything after about ten seconds, and the deadline of the last
  // request to GitHub keeps it for twenty. The owner may take longer.
  await delay(40_000);
  const result = await request("/finish", body);
  assert.equal(result.status, 200);
  assert.deepEqual(await result.json(), { check: 99 });
  assert.equal((await request("/finish", body)).status, 403);
});
