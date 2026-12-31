// The Worker with a GitHub App for lookups. `mise run test-worker` runs this.

import assert from "node:assert/strict";
import { createPublicKey, verify } from "node:crypto";
import { glob, readFile } from "node:fs/promises";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { test } from "node:test";
import { GitHub } from "./github.mjs";

const url = process.env.GUICHET_TEST_APP_URL;
const MINUTE = 60_000;
const USER = "Bearer made-up-github-token";
const LOGIN = ["/app/installations", "/app/installations/5/access_tokens"];

test("lookups use the app's login", { skip: !url }, async (t) => {
  const github = new GitHub(3);
  github.pages["/user"] = { login: "me", type: "User" };
  const key = createPublicKey(await readFile(process.env.GUICHET_TEST_APP_KEY));
  const app = { tokens: 0, lasts: 60 * MINUTE, installed: [{ id: 5 }], refuses: false, ended: undefined };
  github.app = ({ method, path, authorization }, request) => {
    if (authorization === app.ended) return Promise.resolve([401, {}]);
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
  const server = await github.listen(process.env.GUICHET_TEST_APP_GITHUB_PORT);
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
  assert.equal(seen.logins, 2);
  assert.ok(seen.app.includes("/search/issues") && seen.app.includes("/repos/example/widget/issues/1"), seen.app);
  const others = github.requests.filter((r) => r.method !== "GET").map((r) => r.path);
  assert.deepEqual(others, [LOGIN[1]]);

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
  assert.doesNotMatch(await page(), /GitHub App/);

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
    [{ refuses: true }, /GitHub App can&#39;t log in.*It failed first just now.*doesn&#39;t accept the app&#39;s key/],
    [{ refuses: false, installed: [] }, /exactly one account/],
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
  app.installed = [{ id: 5 }];
  seen = await check();
  assert.deepEqual([seen.ok, app.tokens], [true, 4]);
  assert.doesNotMatch(await page(), /GitHub App/);
  assert.equal(db.prepare("SELECT count(*) AS n FROM app_login WHERE error LIKE '%token-%'").get().n, 0);
});

async function database() {
  for await (const file of glob(join(process.env.GUICHET_TEST_APP_STATE, "**/*.sqlite"))) {
    const db = new DatabaseSync(file, { timeout: 5000 });
    if (db.prepare("SELECT 1 FROM sqlite_schema WHERE name = 'app_login'").get()) return db;
    db.close();
  }
  throw new Error("there is no local database");
}
