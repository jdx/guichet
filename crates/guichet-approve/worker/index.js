import wasm from "./build/guichet_approval_bg.wasm";
import { Challenge, Program, asset, initSync, setup, when_done_problem } from "./build/guichet_approval.js";
import { GitHub, Preview } from "./github.js";
import { page, script, style, previewPage, previewScript } from "./page.js";

initSync({ module: wasm });

const denied = () => new Response("Approval unavailable", { status: 403 });
const headers = {
  "cache-control": "no-store",
  "content-security-policy": "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
  "referrer-policy": "no-referrer",
  "x-content-type-options": "nosniff",
};
const reply = (body, type) => new Response(body, { headers: { ...headers, "content-type": type } });
const html = (body) => reply(body, "text/html;charset=utf-8");
const previews = ["/api/preview/list", "/api/preview/start", "/api/preview/finish"];
const actions = [...previews, "/api/confirm/start", "/api/confirm/finish", "/api/confirm/result"];
/** How long a page can be confirmed, and a result be asked for. */
const DAY = 24 * 60 * 60 * 1000;
/** Between two looks at the go-aheads. */
const MINUTE = 60 * 1000;
/** Cloudflare ends an alarm after 15 minutes. */
const TOO_LONG = 14 * MINUTE;

/** Tables that are the same except for what `text` is. See `Memory` in `pending.rs`. */
const TABLES = ["pending", "known"];

/** Something that the page can show. Nothing was changed. */
class Refused extends Error {}

/** Something may have been changed. */
class Unclear extends Error {}

function asked(condition, message) {
  if (!condition) throw new Refused(message);
}

/** Only the name of a setting is shown, because an error could quote its value. */
function setting(name, read) {
  let value;
  try {
    value = read();
  } catch {}
  asked(value, "the approval page isn't set up correctly. Check " + name);
  return value;
}

export default {
  async fetch(request, env, ctx) {
    try {
      const url = new URL(request.url);
      const identity = await ctx.access?.getIdentity();
      if (!env.OWNER || identity?.email !== env.OWNER || url.origin !== env.ORIGIN ||
          (url.protocol !== "https:" && url.hostname !== "localhost")) return denied();
      if (!env.INTERNAL_KEY || env.INTERNAL_KEY.length < 32) return denied();
      const site = request.headers.get("sec-fetch-site");
      const send = async (path, body) => {
        const answer = env.DESK.getByName("owner").fetch("https://desk" + path, {
          method: "POST", headers: { authorization: env.INTERNAL_KEY }, body,
        });
        // A phone that loses its connection doesn't stop it.
        ctx.waitUntil(answer.catch(() => {}));
        return await answer;
      };
      if (request.method === "GET") {
        // Other sites may link here, but not load anything from here.
        if (site && !["same-origin", "none"].includes(site) &&
            request.headers.get("sec-fetch-dest") !== "document") return denied();
        if (url.pathname === "/") return await send("/list");
        if (url.pathname === "/confirm") return await send("/confirm", url.search.slice(1));
        if (url.pathname === "/enroll.css") return reply(style, "text/css");
        if (url.pathname === "/enroll.js") return reply(script, "text/javascript");
        if (url.pathname === "/previews") return await send("/previews");
        if (url.pathname === "/preview.js") return reply(previewScript, "text/javascript");
        if (url.pathname === "/enroll") return html(page);
        const text = asset(url.pathname);
        if (text) return reply(text, url.pathname.endsWith(".css") ? "text/css" : "text/javascript");
      }
      if (request.method !== "POST" || !actions.includes(url.pathname) ||
          request.headers.get("origin") !== env.ORIGIN || site !== "same-origin" ||
          request.headers.get("content-type") !== "application/json") return denied();
      const text = await request.text();
      if (text.length > 65536) return denied();
      try {
        return await send(url.pathname, text);
      } catch {
        // The object may have been cut off in the middle, so this can't be a refusal.
        return Response.json({ error: "the program was cut off" }, { status: 502, headers });
      }
    } catch {
      return denied();
    }
  },
};

// Use a fetch-only Durable Object. A binding from another Worker in the same
// account must not be sufficient to use it. No database or service is shared.
export class ApprovalDesk {
  constructor(ctx, env) {
    this.ctx = ctx;
    this.env = env;
    this.sql = ctx.storage.sql;
    // Whoever marks, withdraws or gives something waits for this. Only one does at a time,
    // so that the log has the same order as the check runs on GitHub.
    this.turn = Promise.resolve();
    // Until the next look, until the first one after a confirmation, between two looks after
    // a mark, and how long GitHub gets to merge.
    this.every = MINUTE;
    this.soon = 0;
    this.pace = 1000;
    this.toMerge = MINUTE;
    this.running = new Set();
    this.sql.exec("CREATE TABLE IF NOT EXISTS repository_pins (name TEXT PRIMARY KEY COLLATE NOCASE, id INTEGER NOT NULL)");
    this.sql.exec("CREATE TABLE IF NOT EXISTS counters (credential TEXT PRIMARY KEY, value INTEGER)");
    this.sql.exec("CREATE TABLE IF NOT EXISTS previews (id TEXT PRIMARY KEY, at INTEGER, target TEXT, result TEXT)");
    // From before several could be approved at once. Nothing is added to it anymore.
    this.sql.exec("CREATE TABLE IF NOT EXISTS journal (id TEXT, at INTEGER, target TEXT, result TEXT)");
    this.sql.exec("CREATE TABLE IF NOT EXISTS log (number INTEGER PRIMARY KEY AUTOINCREMENT, entry TEXT NOT NULL)");
    this.sql.exec("CREATE TABLE IF NOT EXISTS pages (id TEXT PRIMARY KEY, at INTEGER NOT NULL, page TEXT NOT NULL)");
    this.sql.exec("CREATE TABLE IF NOT EXISTS results (id TEXT PRIMARY KEY, at INTEGER NOT NULL, outcomes TEXT)");
    // The go-aheads for "merge it when it's done", and what the last look at each found.
    for (const table of TABLES) {
      this.sql.exec("CREATE TABLE IF NOT EXISTS " + table +
        " (repository TEXT, number INTEGER, text TEXT NOT NULL, PRIMARY KEY (repository, number))");
    }
    // Each look asks the log about one pull request.
    this.sql.exec("CREATE INDEX IF NOT EXISTS log_pull ON log " +
      "(json_extract(entry, '$.repository'), json_extract(entry, '$.number'))");
  }

  // Refresh on each page and before starting a confirmation. Do not
  // keep a removed repository alive via a cached read token.
  async refresh(alarm = false) {
    if (this.env.REPOSITORIES !== undefined) return;
    let lookup = this.lookup = {};
    lookup.done = this.discover(lookup);
    // An alarm can use a newer validated selection. A stale interactive
    // request must stop before starting a confirmation.
    for (;;) {
      try {
        await lookup.done;
      } catch (error) {
        if (!alarm || lookup === this.lookup) throw error;
      }
      if (lookup === this.lookup) return;
      asked(alarm, "Another repository lookup started. Reload the page.");
      lookup = this.lookup;
    }
  }

  async discover(lookup) {
    const github = new GitHub(this.env);
    try {
      await github.discover();
    } catch {
      throw new Refused("Cannot list repositories. Check the App key and install the App once with selected repositories.");
    }
    asked(this.lookup === lookup, "Another repository lookup started. Reload the page.");
    this.ctx.storage.transactionSync(() => {
      const pin = (name, id) => {
        this.sql.exec("INSERT OR IGNORE INTO repository_pins VALUES (?, ?)", name, id);
        const [saved] = this.sql.exec("SELECT id FROM repository_pins WHERE name = ?", name);
        asked(saved.id === id, "An installation or repository ID changed. Check GitHub before setting REPOSITORIES manually.");
      };
      // Pages saved before discovery did not record numeric IDs.
      if (!this.sql.exec("SELECT 1 FROM repository_pins LIMIT 1").toArray().length) {
        this.sql.exec("DELETE FROM pages");
      }
      pin("installation", github.installationId);
      for (const [name, id] of Object.entries(github.repositories)) pin(name, id);
    });
    if (this.github?.installationId === github.installationId &&
        JSON.stringify(this.github.repositories) === JSON.stringify(github.repositories)) return;
    this.github = github;
    this.rules = this.keyless = this.ready = null;
  }

  /** The rules, which are in Rust. What they need from here is below. */
  program() {
    if (!this.rules) {
      this.credential = setting("PASSKEY", () => this.passkey());
      this.rules = this.build(this.credential);
    }
    return this.rules;
  }

  passkey() {
    const id = JSON.parse(this.env.PASSKEY).cred.cred_id;
    return typeof id === "string" && id;
  }

  /** `passkey` can be empty. Then no go-ahead counts anymore, but a mark can be taken back. */
  build(passkey, recovery) {
    const { env } = this;
    if (env.REPOSITORIES !== undefined) this.github = setting("REPOSITORIES", () => new GitHub(env));
    const github = recovery ?? this.github;
    return setting("APP_ID and GUICHET", () => new Program({
      read: (repository, path) => github.read(repository, path),
      query: (repository, body) => github.query(repository, body),
      mark: (repository, body) => {
        if (recovery) asked(JSON.parse(body).conclusion === "failure", "Only withdrawal is available");
        return github.mark(repository, body);
      },
      log: (entry) => this.log(entry),
      entries: () => this.entries(),
      entriesOf: (repository, number) => this.entriesOf(repository, number),
      now: () => this.now(),
      takeTurn: () => this.takeTurn(),
      pause: (time) => new Promise((resolve) => setTimeout(resolve, time)),
      pace: this.pace,
      toMerge: this.toMerge,
      all: (table) => this.sql.exec("SELECT text FROM " + table).toArray().map(({ text }) => text),
      keys: (table) => this.sql.exec("SELECT repository, number FROM " + table).toArray()
        .map(({ repository, number }) => JSON.stringify([repository, number])),
      get: (table, repository, number) => {
        const [found] = this.sql.exec(
          "SELECT text FROM " + table + " WHERE repository = ? AND number = ?", repository, number);
        return found?.text;
      },
      save: (table, repository, number, text) => {
        this.sql.exec("INSERT OR REPLACE INTO " + table + " VALUES (?, ?, ?)", repository, number, text);
      },
      remove: (repository, number) => {
        for (const table of TABLES) {
          this.sql.exec("DELETE FROM " + table + " WHERE repository = ? AND number = ?", repository, number);
        }
      },
    }, JSON.stringify(Object.keys(github.repositories)), env.APP_ID, env.GUICHET || undefined, passkey,
    recovery ? undefined : env.WHEN_DONE || undefined));
  }

  now() {
    return Date.now();
  }

  /** Wait until nobody else marks, withdraws or gives anything. */
  async takeTurn() {
    const before = this.turn;
    let release;
    this.turn = new Promise((resolve) => { release = resolve; });
    await before;
    return { release };
  }

  /** Look at the go-aheads for "merge it when it's done". */
  async alarm() {
    // Cloudflare can start one twice.
    if (this.looking) return;
    this.looking = true;
    // Something that never ends would keep the turn. The next alarm begins with a new object.
    const cut = setTimeout(() => this.ctx.abort("the look took too long"), TOO_LONG);
    try {
      // Set before the work begins, so that the looking goes on whatever happens to it.
      await this.ctx.storage.setAlarm(Date.now() + this.every);
      await this.ctx.storage.sync();
      try {
        await this.refresh(true);
      } catch {
        // The previous object may have stopped after sending a success check.
        // Use the saved IDs for withdrawal only. Keep the retry alarm above.
        const github = new GitHub(this.env);
        const [app] = this.sql.exec("SELECT id FROM repository_pins WHERE name = 'installation'");
        if (!app) return;
        github.installationId = app.id;
        // Match the pin case-insensitively but use each pending PR's spelling.
        for (const { repository, id } of this.sql.exec(
          "SELECT DISTINCT p.repository, r.id FROM pending p JOIN repository_pins r ON r.name = p.repository"
        )) github.repositories[repository] = id;
        if (Object.keys(github.repositories).length) await this.build("", github).round(true);
        return;
      }
      await this.looker().round(false);
    } catch {
      // The next one tries again.
    } finally {
      clearTimeout(cut);
      this.looking = false;
    }
    await this.wake(this.every);
  }

  /** Without a passkey, marks still have to be taken back. */
  looker() {
    let passkey;
    try {
      passkey = this.passkey();
    } catch {}
    const program = passkey ? this.program() : this.keyless ??= this.build("");
    // Only a new token has a new permission.
    this.github.renew();
    return program;
  }

  /** Look again after `time`, if there is anything to look at. */
  async wake(time) {
    let needed = true;
    try {
      needed = (this.rules ?? this.looker()).needs_a_look();
    } catch {
      // A setting can be broken. It may be repaired by then.
    }
    if (!needed) return await this.ctx.storage.deleteAlarm();
    const known = await this.ctx.storage.getAlarm();
    const at = Date.now() + time;
    if (known === null || known > at) await this.ctx.storage.setAlarm(at);
  }

  /** A page that says what is left to set up, if anything is. */
  async unready() {
    // It has worked, and a changed setting starts the object again.
    const refreshed = this.ready;
    if (refreshed) {
      await this.refresh();
      if (this.ready) return null;
    }
    const { env } = this;
    const missing = (...names) => {
      const list = names.filter((name) => !env[name]).join(" and ");
      return list && list + (list.includes(" ") ? " aren't" : " isn't") + " set yet.";
    };
    const works = async (what, wrong) => {
      try {
        return (await what()) ? undefined : wrong;
      } catch {
        // Its own message could quote the setting.
        return wrong;
      }
    };
    let github = this.github;
    const problems = {
      repositories: env.REPOSITORIES === undefined ? undefined : missing("REPOSITORIES") || await works(() => {
        github = new GitHub(env);
        const names = Object.keys(github.repositories);
        return names.length && names.every((name) => github.id(name));
      }, "REPOSITORIES has to be JSON such as {\"example/widget\":12345}."),
      app: missing("APP_ID", "APP_KEY") || await works(() => /^\d+$/.test(env.APP_ID),
        "APP_ID has to be the number of the app.") || await works(() => new GitHub({ ...env, REPOSITORIES: "{}" }).login(),
        "APP_KEY can't be read. It has to be the app's PKCS#8 key in base64."),
      passkey: missing("PASSKEY") || await works(() => typeof JSON.parse(env.PASSKEY).cred.cred_id === "string",
        "PASSKEY can't be read. Enroll again and save the whole line that the command prints."),
    };
    if (!problems.app && env.REPOSITORIES === undefined && !refreshed) {
      await this.refresh();
      github = this.github;
    }
    if (env.WHEN_DONE && github && !problems.repositories) {
      const names = JSON.stringify(Object.keys(github.repositories));
      const problem = when_done_problem(env.WHEN_DONE, names);
      if (problem) problems.when_done = "WHEN_DONE can't be used: " + problem + ".";
    }
    if (!Object.values(problems).some(Boolean)) {
      this.ready = true;
      return null;
    }
    problems.installed = problems.app || problems.repositories || !github
      ? "This can be checked once the steps above are done." : await this.uninstalled(github);
    return html(setup(JSON.stringify(problems)));
  }

  /** Why the app can't be used in any of the repositories, if that is so. */
  async uninstalled(github) {
    try {
      const login = await github.login();
      await Promise.any(Object.keys(github.repositories).map((name) => github.installation(name, login)));
    } catch (error) {
      const [first] = error.errors ?? [error];
      return "It couldn't be found: " + first.message + ".";
    }
  }

  async log(entry) {
    this.sql.exec("INSERT INTO log (entry) VALUES (?)", entry);
    await this.ctx.storage.sync();
  }

  entries() {
    const earlier = this.sql.exec("SELECT * FROM journal ORDER BY rowid").toArray();
    return [
      ...earlier.map(({ id, at, target, result }) => {
        const { repository, number, commit } = JSON.parse(target);
        const event = { sending: "approving", unconfirmed: "unconfirmed" }[result] ?? "approved";
        return JSON.stringify({
          at: new Date(at).toISOString(), event, passkey: "passkey", passkey_id: "",
          confirmation: id, repository, number, commit,
        });
      }),
      ...this.sql.exec("SELECT entry FROM log ORDER BY number").toArray().map(({ entry }) => entry),
    ];
  }

  /** What the log has about one pull request. No go-ahead is older than this table. */
  entriesOf(repository, number) {
    return this.sql.exec("SELECT entry FROM log WHERE json_extract(entry, '$.repository') = ? " +
      "AND json_extract(entry, '$.number') = ? ORDER BY number", repository, number)
      .toArray().map(({ entry }) => entry);
  }

  /** Delete the state of the open confirmation, and return it. */
  take() {
    const { pending } = this;
    clearTimeout(pending?.timer);
    this.pending = null;
    return pending;
  }

  /** The beginning is sent at once and says what is being read. */
  confirm(query) {
    const program = this.program();
    const begun = program.begin(query);
    if (!begun) return new Response("This link isn't understood", { status: 400, headers });
    const page = JSON.parse(begun);
    if (page.whole) return html(page.whole);
    return this.stream(page, (id) => program.content(query, id));
  }

  /** What is open comes first, and then everything about it. */
  list() {
    const program = this.program();
    const page = JSON.parse(program.begin_list());
    if (this.env.PREVIEW) page.before += '<p><a href="/previews">Release previews</a></p>';
    return this.stream(page, async (id, send) => {
      const opened = await program.open();
      await send(opened.content());
      return program.list(opened, id);
    });
  }

  /** A page whose middle takes a while. `read` can send something until it is there. */
  stream({ before, after }, read) {
    const rules = this.rules;
    this.github.renew();
    const { readable, writable } = new TransformStream();
    const writer = writable.getWriter();
    const text = new TextEncoder();
    const send = (part) => writer.write(text.encode(part));
    const write = async () => {
      await send(before);
      let main;
      try {
        const id = crypto.randomUUID();
        const { content, remember } = JSON.parse(await read(id, send));
        this.sql.exec("DELETE FROM pages WHERE at < ?", Date.now() - DAY);
        this.sql.exec("INSERT INTO pages VALUES (?, ?, ?)", id, Date.now(), remember);
        main = content;
      } catch {
        // It is too late for another status.
        main = rules.failed();
      }
      await send(main + after);
      await writer.close();
    };
    // Nobody may be there to read it anymore.
    this.ctx.waitUntil(write().catch(() => {}));
    return html(readable);
  }

  async start({ action, targets, page }) {
    const program = this.program();
    asked(typeof page === "string", "this page is too old. Load it again");
    const [found] = this.sql.exec("SELECT page FROM pages WHERE id = ? AND at >= ?", page, Date.now() - DAY);
    asked(found, "this page is too old. Load it again");
    const checked = program.check(String(action), JSON.stringify(targets), found.page);
    for (const target of JSON.parse(checked)) {
      asked(Object.hasOwn(this.github.repositories, target.repository), "Repository access changed. Reload the page.");
    }
    const newest = this.newest();
    // Only what is there now is covered, also if something comes before the passkey.
    const { go, covers } = action === "when-done" ? JSON.parse(await program.when_done(checked, found.page)) : {};
    newest();
    return { ...this.begin({ targets: checked, page: found.page, go, program }), covers };
  }

  /**
   * Reading what a confirmation is about can take a while. What this returns has to be
   * called after that, so that a slow start doesn't replace a confirmation that began later.
   */
  newest() {
    const mine = this.starting = Symbol("start");
    return () => asked(this.starting === mine, "another confirmation was started after this one");
  }

  begin(details) {
    const challenge = new Challenge(this.env.ORIGIN, this.env.PASSKEY);
    const lifetime = challenge.lifetime() * 1000;
    const id = crypto.randomUUID();
    this.take()?.challenge.free();
    // Without the timer, the object could be evicted while the owner looks at the page.
    const timer = setTimeout(() => this.take()?.challenge.free(), lifetime);
    this.pending = { id, ...details, challenge, timer, expires: Date.now() + lifetime };
    return { id, options: JSON.parse(challenge.options()) };
  }

  verify(challenge, credential) {
    const counter = challenge.finish(JSON.stringify(credential));
    const id = setting("PASSKEY", () => this.passkey());
    // Synced passkeys may always return zero. Once a hardware key reports a
    // counter, require it to advance even after the object restarts.
    const [last] = this.sql.exec("SELECT value FROM counters WHERE credential = ?", id);
    asked(!last || counter > last.value, "the passkey's counter didn't advance. Nothing was changed");
    if (counter) this.sql.exec("INSERT OR REPLACE INTO counters VALUES (?, ?)", id, counter);
  }

  async preview(path, body) {
    if (path !== "/api/preview/finish") await this.refresh();
    const app = path === "/api/preview/finish" ? this.pending?.app
      : new Preview(this.env, this.env.REPOSITORIES === undefined ? this.github : new GitHub(this.env));
    if (path === "/api/preview/list") return { waiting: await app.waiting() };
    const { target, id, credential } = body;
    const same = (a, b) => a.repository === b.repository && a.run === b.run &&
      a.commit === b.commit && a.workflow === b.workflow;
    if (path === "/api/preview/start") {
      const newest = this.newest();
      const preview = await app.verify(target.run);
      newest();
      asked(same(preview, target), "The preview changed. Refresh the list.");
      return this.begin({ preview, app });
    }
    const restart = "Start a new preview confirmation.";
    asked(path === "/api/preview/finish" && typeof id === "string", restart);
    if (!this.pending?.preview || id !== this.pending.id) {
      const read = () => this.sql.exec("SELECT target, result FROM previews WHERE id = ?", id).toArray()[0];
      let earlier = read();
      // Only unfinished requests need to wait for GitHub.
      if (earlier?.result !== "approved") {
        await this.turn;
        earlier = read();
      }
      asked(earlier && target && same(JSON.parse(earlier.target), target), restart);
      if (earlier.result === "approved") return { approved: true };
      throw new Unclear("Check the run on GitHub before retrying.");
    }
    const { preview, challenge, expires } = this.take();
    if (Date.now() >= expires || !target || !same(preview, target)) {
      challenge.free();
      throw new Refused("This confirmation expired or changed.");
    }
    this.verify(challenge, credential);
    const work = this.turn.then(async () => {
      const checked = await app.verify(preview.run);
      asked(same(checked, preview) && Date.now() < expires, "The preview changed or expired.");
      this.sql.exec("INSERT INTO previews VALUES (?, ?, ?, ?)", id, Date.now(), JSON.stringify(preview), "sending");
      await this.ctx.storage.sync();
      try {
        await app.approve(preview.run);
        this.sql.exec("UPDATE previews SET result = 'approved' WHERE id = ?", id);
        await this.ctx.storage.sync();
        return { approved: true };
      } catch {
        throw new Unclear("Check the run on GitHub before retrying.");
      }
    });
    this.turn = work.catch(() => {});
    this.ctx.waitUntil(this.turn);
    return work;
  }

  async finish({ id, targets, credential }) {
    const over = "this confirmation is over. Load the page again";
    // Sent again after it was accepted. That is no refusal, whatever became of it.
    const [earlier] = this.sql.exec("SELECT outcomes FROM results WHERE id = ?", String(id));
    if (earlier?.outcomes) return { outcomes: JSON.parse(earlier.outcomes) };
    if (earlier) throw new Unclear("this was already confirmed, and the result isn't known");
    asked(this.pending && !this.pending.preview && id === this.pending.id, over);
    // Consume before verification or any await. Eviction also cancels it.
    const { targets: started, page, go, challenge, expires, program } = this.take();
    const plain = (list) => JSON.stringify(list.map((t) => [t.repository, t.number, t.commit]));
    if (Date.now() >= expires || !Array.isArray(targets) || plain(targets) !== plain(JSON.parse(started))) {
      challenge.free();
      throw new Refused(over);
    }
    this.verify(challenge, credential);
    this.sql.exec("DELETE FROM results WHERE at < ?", Date.now() - DAY);
    this.sql.exec("INSERT INTO results VALUES (?, ?, NULL)", id, Date.now());
    this.running.add(id);
    const carryOut = async () => {
      const { release } = await this.takeTurn();
      try {
        // Without an alarm, nothing would look at a go-ahead, so there is none then.
        if (go && await this.ctx.storage.getAlarm() === null) {
          await this.ctx.storage.setAlarm(Date.now() + this.every);
        }
        const outcomes = go ? await program.give(started, go, id) : await program.carry_out(started, page, id);
        this.sql.exec("UPDATE results SET outcomes = ? WHERE id = ?", outcomes, id);
        return { outcomes: JSON.parse(outcomes) };
      } finally {
        this.running.delete(id);
        release();
        // There may be something to look at, or a mark to take back.
        await this.wake(this.soon).catch(() => {});
      }
    };
    const work = carryOut();
    this.ctx.waitUntil(work.catch(() => {}));
    try {
      return await work;
    } catch {
      // Some of it may have been done, so this can't be a refusal.
      throw new Unclear("the program failed. Look at the pull requests on GitHub");
    }
  }

  /** For a page whose connection broke. */
  result({ id }) {
    const [found] = this.sql.exec("SELECT outcomes FROM results WHERE id = ?", String(id));
    // Without a result, it was cut off.
    asked(found && (found.outcomes || this.running.has(id)), "the result isn't known");
    return { outcomes: JSON.parse(found.outcomes) };
  }

  async fetch(request) {
    const { env } = this;
    const key = request.headers.get("authorization");
    if (!key || !env.INTERNAL_KEY || env.INTERNAL_KEY.length < 32 || key.length !== env.INTERNAL_KEY.length ||
        !crypto.subtle.timingSafeEqual(new TextEncoder().encode(key), new TextEncoder().encode(env.INTERNAL_KEY))) {
      return denied();
    }
    const path = new URL(request.url).pathname;
    try {
      const text = await request.text();
      if (path === "/previews") return env.PREVIEW ? html(previewPage) : denied();
      if (path === "/confirm" || path === "/list") {
        const setupPage = await this.unready();
        // It should be set already. Without it, nothing would look at the go-aheads.
        this.ctx.waitUntil(this.wake(this.every).catch(() => {}));
        return setupPage ?? (path === "/list" ? this.list() : this.confirm(text));
      }
      const body = JSON.parse(text);
      if (previews.includes(path)) {
        if (!env.PREVIEW) return denied();
        try {
          return Response.json(await this.preview(path, body), { headers });
        } catch (error) {
          if (error instanceof Unclear || error instanceof Refused) throw error;
          // Never send raw configuration, passkey or API errors to the browser.
          throw new Refused("Cannot verify the preview. Check the waiting run, workflow pin and preview App settings.");
        }
      }
      switch (path) {
        case "/api/confirm/start":
          await this.refresh();
          return Response.json(await this.start(body), { headers });
        case "/api/confirm/result": return Response.json(this.result(body), { headers });
        case "/api/confirm/finish": return Response.json(await this.finish(body), { headers });
        default: return denied();
      }
    } catch (error) {
      if (path === "/confirm" || path === "/list") {
        const why = error instanceof Refused ? error.message : "the program failed";
        return new Response("Nothing can be shown: " + why, { status: 500, headers });
      }
      const status = error instanceof Unclear ? 500 : 422;
      return Response.json({ error: error?.message || "the program failed" }, { status, headers });
    }
  }
}
