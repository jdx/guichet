// Interactive first install for repository feeds. Reuse the normal deployment
// script so only the hash of the local CLI token goes to Cloudflare.
import { spawnSync } from "node:child_process";
import { createPrivateKey, randomBytes } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline/promises";
import { fileURLToPath } from "node:url";

const worker = fileURLToPath(new URL(".", import.meta.url));
const options = { flag: "wx", mode: 0o600 };

export function deployedURL(output) {
  const deployment = output.trim().split("\n").map((line) => JSON.parse(line)).find((entry) =>
    entry.type === "deploy" && entry.worker_name === "guichet");
  const url = deployment?.targets.find((target) => /^https:\/\/guichet\.[a-z0-9-]+\.workers\.dev$/.test(target));
  if (!url) throw new Error("No guichet workers.dev address found. Check the deployment and finish configuration manually.");
  return url;
}

export function install({ dir, account, id, key }, run = spawnSync) {
  const token = join(dir, "token");
  const config = join(dir, "config.toml");
  if (existsSync(token) || existsSync(config)) {
    throw new Error("A token or config.toml already exists. Use the manual setup instructions to change an installation.");
  }
  if (!/^[0-9a-f]{32}$/i.test(account) || !/^[1-9][0-9]*$/.test(id)) {
    throw new Error("Expected a Cloudflare account ID and a numeric GitHub App ID.");
  }
  const privateKey = createPrivateKey(readFileSync(key));
  if (privateKey.asymmetricKeyType !== "rsa") throw new Error("Expected a GitHub App RSA key.");
  const env = { ...process.env, CLOUDFLARE_ACCOUNT_ID: account, GUICHET_CONFIG_DIR: dir };
  const args = { cwd: worker, env, encoding: "utf8" };
  const probe = run("wrangler", ["deployments", "list", "--name", "guichet", "--json"], args);
  if (probe.status === 0) throw new Error("This account already has a guichet Worker. Use the manual setup instructions.");
  // Only continue on Cloudflare's explicit missing Worker errors.
  if (!/\[code: (10007|10090)\]/.test(probe.stderr ?? "")) {
    throw new Error("Could not check for an existing Worker. Check your account ID and Wrangler login.");
  }
  const temp = mkdtempSync(join(tmpdir(), "guichet-setup-"));
  try {
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    writeFileSync(token, randomBytes(32).toString("hex") + "\n", options);
    console.log("Created a private CLI token in " + dir + ". Keep it if you need to resume setup.");
    const output = join(temp, "output.jsonl");
    const deploy = run("./deploy.sh", [], {
      ...args, env: { ...env, WRANGLER_OUTPUT_FILE_PATH: output }, stdio: "inherit",
    });
    if (deploy.status !== 0) throw new Error("Deployment failed. Keep your token and retry with mise run deploy-worker.");
    const url = deployedURL(readFileSync(output, "utf8"));
    writeFileSync(config, 'url = "' + url + '"\n', options);
    const input = JSON.stringify({
      GITHUB_APP_ID: id,
      GITHUB_APP_KEY: privateKey.export({ type: "pkcs8", format: "pem" }),
    });
    const secrets = run("wrangler", ["secret", "bulk", "--name", "guichet"], { ...args, input });
    if (secrets.status !== 0) throw new Error("Worker deployed. Finish the App ID and private key steps in the manual setup.");
    return url;
  } catch (error) {
    const quote = (value) => "'" + value.replaceAll("'", "'\"'\"'") + "'";
    throw new Error(error.message + "\nBefore resuming setup in this shell, run:\n"
      + "export CLOUDFLARE_ACCOUNT_ID=" + quote(account) + "\n"
      + "export GUICHET_CONFIG_DIR=" + quote(dir));
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}

async function main() {
  const { GUICHET_CONFIG_DIR, XDG_CONFIG_HOME, CLOUDFLARE_ACCOUNT_ID } = process.env;
  const dir = resolve(GUICHET_CONFIG_DIR || join(XDG_CONFIG_HOME || join(homedir(), ".config"), "guichet"));
  const rl = createInterface({ input: process.stdin, output: process.stdout });
  try {
    const account = CLOUDFLARE_ACCOUNT_ID || (await rl.question("Cloudflare account ID: ")).trim();
    const id = (await rl.question("GitHub App ID: ")).trim();
    const path = (await rl.question("Path to the downloaded private key (.pem): ")).trim();
    const key = path.startsWith("~/") ? join(homedir(), path.slice(2)) : path;
    console.log("Create Worker guichet and D1 in account %s, upload credentials for App %s and write config in %s.", account, id, dir);
    if ((await rl.question("Continue? [y/N] ")).toLowerCase() !== "y") return;
    const url = install({ dir, account, id, key });
    console.log("Deployed " + url + ". Run guichet status, then guichet feed. Webhook URL: " + url + "/events");
  } finally {
    rl.close();
  }
}

if (import.meta.main) {
  // EOF can leave a readline question pending when Node exits.
  process.exitCode = 1;
  main().then(() => { process.exitCode = 0; }).catch((error) => {
    console.error("Setup failed: " + error.message);
  });
}
