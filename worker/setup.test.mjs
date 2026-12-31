import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { generateKeyPairSync } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { deployedURL, install } from "./setup.mjs";

const url = "https://guichet.example.workers.dev";
const result = JSON.stringify({ type: "deploy", worker_name: "guichet", targets: ["schedule: * * * * *", url] });
const missing = { status: 1, stderr: "Worker not found [code: 10007]" };

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), "setup-test-"));
  t.after(() => rmSync(dir, { force: true, recursive: true }));
  const key = join(dir, "app.pem");
  const { privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  writeFileSync(key, privateKey.export({ type: "pkcs1", format: "pem" }), { mode: 0o600 });
  return { dir, account: "a".repeat(32), id: "123", key };
}

test("setup passes the app key via stdin and writes private CLI files", (t) => {
  const args = fixture(t);
  const calls = [];
  const run = (cmd, argv, opts) => {
    assert.equal(opts.env.CLOUDFLARE_ACCOUNT_ID, args.account);
    calls.push([cmd, ...argv].join(" "));
    if (argv[0] === "deployments") return missing;
    if (cmd === "./deploy.sh") writeFileSync(opts.env.WRANGLER_OUTPUT_FILE_PATH, result);
    if (argv[0] === "secret") {
      const input = JSON.parse(opts.input);
      assert.equal(input.GITHUB_APP_ID, args.id);
      assert.ok(input.GITHUB_APP_KEY.startsWith("-----BEGIN PRIVATE KEY-----"));
    }
    return { status: 0 };
  };
  assert.equal(install(args, run), url);
  assert.deepEqual(calls, ["wrangler deployments list --name guichet --json", "./deploy.sh", "wrangler secret bulk --name guichet"]);
  const token = join(args.dir, "token");
  assert.equal(statSync(token).mode & 0o077, 0);
  assert.equal(readFileSync(join(args.dir, "config.toml"), "utf8"), 'url = "' + url + '"\n');
  assert.throws(() => install(args, run), /already exists/);
  assert.equal(calls.length, 3);
});

test("setup refuses an existing Worker or an inconclusive lookup before writing a token", (t) => {
  const args = fixture(t);
  assert.throws(() => install(args, () => ({ status: 0 })), /already has/);
  assert.throws(() => install(args, () => ({ status: 1, stderr: "not signed in" })), /Could not check/);
  assert.equal(existsSync(join(args.dir, "token")), false);
  writeFileSync(join(args.dir, "config.toml"), "[proxy]");
  assert.throws(() => install(args, assert.fail), /already exists/);
});

test("failed deployment keeps the token for a retry without sending the key", (t) => {
  const args = fixture(t);
  assert.throws(() => install(args, (cmd, argv) => {
    if (argv[0] === "deployments") return missing;
    assert.equal(cmd, "./deploy.sh");
    return { status: 1 };
  }), (error) => {
    assert.match(error.message, /retry/);
    assert.ok(error.message.includes("export CLOUDFLARE_ACCOUNT_ID='" + args.account + "'"));
    assert.ok(error.message.includes("export GUICHET_CONFIG_DIR='" + args.dir + "'"));
    return true;
  });
  assert.equal(existsSync(join(args.dir, "token")), true);
  assert.equal(existsSync(join(args.dir, "config.toml")), false);
  assert.throws(() => deployedURL(result.replace(url, url + ".example.org")), /address/);
});

test("setup fails on end of input", () => {
  const path = fileURLToPath(new URL("./setup.mjs", import.meta.url));
  assert.equal(spawnSync(process.execPath, [path], { input: "" }).status, 1);
});

test("failed secret upload reports the selected account and quotes the config path", (t) => {
  const args = fixture(t);
  args.dir = join(args.dir, "user's files");
  assert.throws(() => install(args, (cmd, argv, opts) => {
    if (argv[0] === "deployments") return missing;
    if (cmd === "./deploy.sh") writeFileSync(opts.env.WRANGLER_OUTPUT_FILE_PATH, result);
    return { status: argv[0] === "secret" ? 1 : 0 };
  }), (error) => {
    assert.ok(error.message.includes("export CLOUDFLARE_ACCOUNT_ID='" + args.account + "'"));
    assert.ok(error.message.endsWith("/user'\"'\"'s files'"));
    return true;
  });
});
