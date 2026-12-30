// What the Rust code gets from JavaScript: the database, and the way to GitHub.
// This is the only place that uses the user's GitHub token. `app.js` has the app's login.

import { App } from "./app.js";

export const GITHUB = "https://api.github.com";
// `TURN` in `crates/guichet-worker` leaves time for this.
const TIMEOUT = 30_000;

export class Host {
  #env;
  #app;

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
    return JSON.stringify(results.map(({ results }) => results));
  }

  /** Whether there is a GitHub App for lookups. */
  hasApp() {
    return Boolean(this.#app);
  }

  /** Make sure that the app can log in. Throws the reason if it can't. */
  async logIn() {
    await this.#app.token();
  }

  /** Read `path` from GitHub, with the app's login or the user's. guichet never changes
   * anything there, so there is no way to send anything but a GET. `known` is an `ETag` or
   * a `Last-Modified` from before. */
  async get(path, known, asApp) {
    if (!asApp) return JSON.stringify(await this.#read(path, known, this.#env.GITHUB_TOKEN));
    // Never with the user's token instead: that would use up their limit without a word.
    const token = await this.#app.token();
    let answer = await this.#read(path, known, token);
    if (answer.status === 401) {
      // GitHub can end a token early.
      this.#app.forget(token);
      answer = await this.#read(path, known, await this.#app.token());
    }
    return JSON.stringify(answer);
  }

  async #read(path, known, token) {
    const isTag = /^(W\/)?"/.test(known ?? "");
    const response = await fetch(`${this.#env.GITHUB_API ?? GITHUB}/${path}`, {
      method: "GET",
      headers: {
        accept: "application/vnd.github+json",
        authorization: `Bearer ${token}`,
        "user-agent": "guichet",
        ...(known && { [isTag ? "if-none-match" : "if-modified-since"]: known }),
      },
      cache: "no-store",
      // The token is only for GitHub.
      redirect: "manual",
      signal: AbortSignal.timeout(TIMEOUT),
    });
    return {
      status: response.status,
      headers: [...response.headers],
      body: await response.text(),
    };
  }
}
