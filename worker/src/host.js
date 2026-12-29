// What the Rust code gets from JavaScript: the database, and the way to GitHub.
// This is the only place that uses the GitHub token.

const GITHUB = "https://api.github.com";
// `TURN` in `crates/guichet-worker` leaves time for this.
const TIMEOUT = 30_000;

export class Host {
  #env;

  constructor(env) {
    this.#env = env;
  }

  /** Run statements in one transaction. Returns the rows of each. */
  async batch(statements) {
    const { DB } = this.#env;
    const results = await DB.batch(
      JSON.parse(statements).map(({ sql, params }) => DB.prepare(sql).bind(...params)),
    );
    return JSON.stringify(results.map(({ results }) => results));
  }

  /** Read `path` from GitHub. guichet never changes anything there, so there is
   * no way to send anything but a GET. */
  async get(path, etag) {
    // The tests have a GitHub of its own.
    const response = await fetch(`${this.#env.GITHUB_API ?? GITHUB}/${path}`, {
      method: "GET",
      headers: {
        accept: "application/vnd.github+json",
        authorization: `Bearer ${this.#env.GITHUB_TOKEN}`,
        "user-agent": "guichet",
        ...(etag && { "if-none-match": etag }),
      },
      cache: "no-store",
      // The token is only for GitHub.
      redirect: "manual",
      signal: AbortSignal.timeout(TIMEOUT),
    });
    return JSON.stringify({
      status: response.status,
      headers: [...response.headers],
      body: await response.text(),
    });
  }
}
