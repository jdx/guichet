// The login of guichet's own GitHub App. Lookups use it, because it has a request limit of
// its own. This is the only place that uses the app's key. Its only POST asks for a
// token. All of guichet shares one that can read what is public. `advisories.js` gets others, which
// can read security advisories too.

import { loginAsApp } from "./login.js";

const TIMEOUT = 20_000;
/** A token isn't used in its last minutes, so that it doesn't end during a run. */
const SPARE = 5 * 60_000;

// One token for all requests while Cloudflare keeps the Worker in memory. It is never saved.
let known;

const UNREADABLE = "GitHub's answer has an unexpected form";
const NO_ADVISORIES = "the app can't read security advisories here. It needs the permission, and the account has to accept it";

export class App {
  #id;
  #key;
  #github;

  /** The app from the settings, or nothing if there is none. */
  static from({ GITHUB_APP_ID: id, GITHUB_APP_KEY: key }, github) {
    return id || key ? new App(id?.trim(), key, github) : undefined;
  }

  constructor(id, key, github) {
    this.#id = id;
    this.#key = key;
    this.#github = github;
  }

  /** A token that can read what is public. Throws if there is none. The reason is shown on
   * the page, so it never says anything about the key. */
  async token() {
    const isGood = known && known.id === this.#id && known.key === this.#key && Date.now() < known.until;
    return isGood ? known.token : await this.#renew();
  }

  /** GitHub doesn't accept this token anymore. */
  forget(token) {
    if (known?.token === token) known = undefined;
  }

  async #installed(login) {
    const active = [];
    const seen = new Set();
    for (let page = 1; ; page++) {
      const batch = await this.#ask(`app/installations?per_page=100&page=${page}`, login);
      if (!Array.isArray(batch)) throw new Error(UNREADABLE);
      for (const { id, suspended_at } of batch) {
        if (!Number.isSafeInteger(id) || seen.has(id)) throw new Error(UNREADABLE);
        seen.add(id);
        if (!suspended_at) active.push(id);
      }
      if (batch.length < 100) break;
    }
    return { active: active.sort((a, b) => a - b), empty: !seen.size };
  }

  async #renew() {
    const login = await loginAsApp(this.#id, this.#key);
    const { active: [oldest], empty } = await this.#installed(login);
    if (empty) throw new Error("the app has to be installed on an account");
    if (!oldest) throw new Error("the app's installation is suspended");
    return this.#metadata(login, oldest, true);
  }

  async #metadata(login, id, oldest) {
    // Even if the app gets more permissions, the token can't do more than this.
    const body = JSON.stringify({ permissions: { metadata: "read" } });
    const { token, expires_at } = await this.#ask(`app/installations/${id}/access_tokens`, login, body);
    const until = Date.parse(expires_at) - SPARE;
    if (typeof token !== "string" || !token || !(until > Date.now())) throw new Error(UNREADABLE);
    // Use the oldest installation's limit consistently for public lookups.
    if (oldest) known = { id: this.#id, key: this.#key, token, until, installation: id };
    return token;
  }

  /** Only metadata tokens go to the host, even for installations with advisory permissions. */
  async *installations() {
    const login = await loginAsApp(this.#id, this.#key);
    const { active: installed } = await this.#installed(login);
    for (const id of installed) {
      if (known?.installation === id && known.id === this.#id && known.key === this.#key && Date.now() < known.until) {
        yield known.token;
      } else {
        yield await this.#metadata(login, id, id === installed[0]);
      }
    }
  }

  /** A token that can read the security advisories of the account's repositories, also those that
   * aren't published. `isEverything` is whether the app is installed on all of them. Nothing else in
   * guichet gets this token, and it isn't kept. */
  async advisoryLogin(account) {
    const login = await loginAsApp(this.#id, this.#key);
    let installed;
    for (const kind of ["users", "orgs"]) {
      installed ??= await this.#ask(`${kind}/${account}/installation`, login, undefined, { 404: null });
    }
    if (!installed) throw new Error("the app isn't installed on this account");
    if (installed.suspended_at) throw new Error("the app's installation is suspended");
    if (!Number.isSafeInteger(installed.id)) throw new Error(UNREADABLE);
    const body = JSON.stringify({ permissions: { metadata: "read", repository_advisories: "read" } });
    const answer = await this.#ask(`app/installations/${installed.id}/access_tokens`, login, body, { 422: null });
    // Without the permission, GitHub would list only what is published, as if there were nothing else.
    if (!["read", "write"].includes(answer?.permissions?.repository_advisories)) throw new Error(NO_ADVISORIES);
    if (typeof answer.token !== "string" || !answer.token) throw new Error(UNREADABLE);
    return { token: answer.token, isEverything: installed.repository_selection === "all" };
  }

  /** `expected` has what to return for a status that isn't an error here. */
  async #ask(path, login, body, expected = {}) {
    let response;
    try {
      response = await fetch(`${this.#github}/${path}`, {
        method: body ? "POST" : "GET",
        headers: { accept: "application/vnd.github+json", authorization: `Bearer ${login}`, "user-agent": "guichet" },
        body,
        redirect: "manual",
        signal: AbortSignal.timeout(TIMEOUT),
      });
    } catch {
      throw new Error("GitHub can't be reached");
    }
    if (Object.hasOwn(expected, response.status)) return expected[response.status];
    if (response.status === 401) {
      throw new Error("GitHub doesn't accept the app's key. GITHUB_APP_ID and GITHUB_APP_KEY have to be from the same app");
    }
    if (response.status === 422) throw new Error("the app needs the permission to read metadata");
    if (!response.ok) throw new Error(`GitHub answered ${response.status}`);
    return response.json();
  }
}
