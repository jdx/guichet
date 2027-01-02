// What the Rust code gets from JavaScript: the database, and the way to GitHub.
// This is the only place that uses the user's GitHub token. `app.js` has the app's login.

import { privateInventory } from "./private-inventory.js";
import { App } from "./app.js";
import { deploymentSite, previewSite, waitingDeployments } from "./deployments.js";

export const GITHUB = "https://api.github.com";
// `TURN` in `crates/guichet-worker` leaves time for this.
const TIMEOUT = 30_000;
/** All that is read in a private repository: who wrote last in an issue, pull request or discussion.
 * GitHub redirects to an address with the repository's ID. */
const PRIVATE = /^(repos\/[\w.-]+\/[\w.-]+|repositories\/\d+)\/((issues|discussions)\/\d+(\/comments\?[\w=&]+)?|pulls\/\d+\/reviews\?[\w=&]+)$/;

/** The header to hear only what has changed. */
function unless(known) {
  const isTag = /^(W\/)?"/.test(known ?? "");
  return known && { [isTag ? "if-none-match" : "if-modified-since"]: known };
}

export class Host {
  #env;
  #app;
  #usage = { read: 0, written: 0, unavailable: 0, budget: null };

  usage() {
    return JSON.stringify(this.#usage);
  }

  hasWrites() {
    return this.#usage.written > 0 || this.#usage.unavailable > 0;
  }

  constructor(env) {
    this.#env = env;
    // The tests have a GitHub of their own.
    this.#app = App.from(env, env.GITHUB_API ?? GITHUB);
  }

  /** Run statements in one transaction. Returns the rows of each. */
  async batch(statements) {
    const { DB } = this.#env;
    const results = await DB.batch(
      JSON.parse(statements).map(({ sql, params }) => DB.prepare(sql).bind(...params)),
    );
    for (const { meta } of results) {
      if (Number.isSafeInteger(meta?.rows_read) && Number.isSafeInteger(meta.rows_written)) {
        this.#usage.read += meta.rows_read;
        this.#usage.written += meta.rows_written;
      } else this.#usage.unavailable++;
    }
    return JSON.stringify(results.map(({ results }) => results));
  }

  hasFeedQueue() {
    return Boolean(this.#env.FEED_REFRESH);
  }

  hasUser() {
    return Boolean(this.#env.GITHUB_TOKEN);
  }

  /** Where the user approves deployments, if a setting says so. */
  deploymentSite() {
    return deploymentSite(this.#env.DEPLOYMENTS).address;
  }

  /** Where they confirm release previews of a repository, if another setting says so. */
  previewPage(repo) {
    return previewSite(this.#env.PREVIEWS).page(repo);
  }

  /** What waits for them there. */
  async waitingDeployments() {
    return waitingDeployments(this.#env);
  }

  /** Whether there is a GitHub App for lookups. */
  hasApp() {
    return Boolean(this.#app);
  }

  /** Make sure that the app can log in. Throws the reason if it can't. */
  async logIn() {
    await this.#app.token();
  }

  /** Read `path` from GitHub, with the app's login or the user's. This host never changes
   * anything there, so the user's token is never sent with anything but a GET. `known` is an `ETag` or
   * a `Last-Modified` from before. */
  async get(path, known, asApp) {
    const headers = unless(known);
    const read = (token) => this.#send(path, token, { method: "GET", headers });
    return JSON.stringify(asApp ? await this.#asApp(read) : await read(this.#env.GITHUB_TOKEN));
  }

  /** Why the app can't read things of this kind in a private repository. Nothing if it can. */
  async noAccess(repo, kind) {
    return this.#app.noAccess(repo, kind);
  }

  /** Read who had the last word in a private repository, with a token for only that. Whoever asks
   * must not save or show what is written there. */
  async getPrivate(repo, path, known) {
    if (!PRIVATE.test(path)) throw new Error("guichet doesn't read this in a private repository");
    const send = async () => {
      const answer = await this.#send(path, await this.#app.privateToken(repo), { method: "GET", headers: unless(known) });
      // The installation can have changed since guichet got the token.
      if ([401, 403].includes(answer.status)) this.#app.forgetPrivate(repo);
      return answer;
    };
    const answer = await send();
    return JSON.stringify(answer.status === 401 ? await send() : answer);
  }

  async privateIssues(owner, turn = 0) {
    return privateInventory(owner, turn, this.#app, this.#send.bind(this), this.#catalog.bind(this));
  }

  async *#catalog(token) {
    const seen = new Set();
    let total;
    for (let page = 1; ; page++) {
      const result = await this.#send(`installation/repositories?per_page=100&page=${page}`, token, { method: "GET" });
      if (result.status !== 200) {
        this.#app.forget(token);
        throw new Error("cannot list the app's repositories");
      }
      const { total_count, repositories } = JSON.parse(result.body);
      total ??= total_count;
      if (!Number.isSafeInteger(total) || total !== total_count || !Array.isArray(repositories)) {
        throw new Error("the repository count changed");
      }
      for (const repository of repositories) {
        const { id, full_name, private: hidden } = repository;
        if (!Number.isSafeInteger(id) || seen.has(id) || typeof hidden !== "boolean" || typeof full_name !== "string") {
          throw new Error("incomplete repository list");
        }
        seen.add(id);
        yield repository;
      }
      if (seen.size === total) break;
      if (seen.size > total || repositories.length !== 100) throw new Error("incomplete repository list");
    }
  }

  /** Publish only complete installation lists. A page that moved while we
   * were reading must never make us discard an existing feed. */
  async repositories() {
    const repos = new Map();
    const archived = [];
    const nonpublic = [];
    const timestamp = (value) => typeof value === "string" ? Date.parse(value) || 0 : 0;
    for await (const token of this.#app.installations()) {
      for await (const { id, full_name, private: hidden, visibility, archived: inactive, updated_at, pushed_at } of this.#catalog(token)) {
        if (inactive === true) archived.push([full_name.toLowerCase(), id]);
        else if (!hidden && visibility === "public") {
          // These dates are only hints for the first sweep. Actual conversations
          // come from the feed queries, and webhooks can jump the queue.
          const activity = Math.max(timestamp(updated_at), timestamp(pushed_at));
          repos.set(full_name.toLowerCase(), { id, activity });
        } else nonpublic.push(id);
      }
    }
    // Sort across all pages and installations before dropping the timestamps.
    const ordered = [...repos].sort(([a, x], [b, y]) =>
      y.activity - x.activity || a.localeCompare(b, "en"));
    return JSON.stringify({ active: ordered.map(([name, { id }]) => [name, id]), archived, nonpublic });
  }

  /** Ask GitHub's GraphQL API, which only takes POST. This is always with the app's token. It
   * can't change anything, and guichet has no query that would. */
  async query(body) {
    if (!/^query\b/.test(JSON.parse(body).query)) throw new Error("guichet only reads");
    const answer = this.#asApp((token) => this.#send("graphql", token, { method: "POST", body }));
    // With the login, and with a second try. Each of them has a limit of its own too.
    let timer;
    const late = new Promise((_, fail) => {
      timer = setTimeout(() => fail(new Error("GitHub is too slow")), TIMEOUT);
    });
    return JSON.stringify(await Promise.race([answer, late]).finally(() => clearTimeout(timer)));
  }

  async pause(milliseconds) {
    await new Promise((done) => setTimeout(done, milliseconds));
  }

  async #asApp(send) {
    // Never with the user's token instead: that would use up their limit without a word.
    const token = await this.#app.token();
    const answer = await send(token);
    if (answer.status !== 401) return answer;
    // GitHub can end a token early.
    this.#app.forget(token);
    return send(await this.#app.token());
  }

  async #send(path, token, { method, headers, body }) {
    const response = await fetch(`${this.#env.GITHUB_API ?? GITHUB}/${path}`, {
      method,
      headers: {
        accept: "application/vnd.github+json",
        authorization: `Bearer ${token}`,
        "user-agent": "guichet",
        ...headers,
      },
      body,
      cache: "no-store",
      // The token is only for GitHub.
      redirect: "manual",
      signal: AbortSignal.timeout(TIMEOUT),
    });
    if (path === "graphql") {
      const value = (key) => response.headers.get("x-ratelimit-" + key);
      const fields = ["limit", "remaining", "reset"].map(value);
      const [quota, remaining, reset] = fields.map(Number);
      if (fields.every((n) => /^\d+$/.test(n)) && Number.isSafeInteger(quota) && quota > 0 &&
          remaining <= quota && Number.isSafeInteger(reset * 1000) && reset * 1000 < 8640000000000000) {
        this.#usage.budget = { quota, remaining, resets: reset * 1000, observed: Date.now() };
      }
    }
    return {
      status: response.status,
      headers: [...response.headers],
      body: await response.text(),
    };
  }
}

// Public signing keys for Actions ID tokens. No GitHub API or provider credential
// goes to the issuer. The key location never comes from a token or a report.
export function actionsKeys(_url, { signal }) {
  return fetch("https://token.actions.githubusercontent.com/.well-known/jwks", {
    method: "GET", redirect: "manual", signal,
  });
}
