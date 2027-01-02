// The login of guichet's own GitHub App. Lookups use it, because it has a request limit of
// its own. This is the only place that uses the app's key. Its only POST asks for a
// token. All of guichet shares one that can read what is public. To see who had the last word in a
// private repository, there is one for each of them, which can read nothing else. `advisories.js`
// gets others, which can read security advisories too. Only Ship's confirmed merge actions request
// a write token. That token is never cached or returned to the browser.

const TIMEOUT = 20_000;
/** A token isn't used in its last minutes, so that it doesn't end during a run. */
const SPARE = 5 * 60_000;

// One token for all requests while Cloudflare keeps the Worker in memory. It is never saved.
let known;

/** What the app has to be allowed to read. GitHub has a pull request's comments with the issues. */
const READS = { Issue: ["issues"], PullRequest: ["issues", "pull_requests"], Discussion: ["discussions"] };
const NAMES = { issues: "Issues", pull_requests: "Pull requests", discussions: "Discussions" };
const canRead = (permission) => ["read", "write"].includes(permission);

const UNREADABLE = "GitHub's answer has an unexpected form";
const NO_ADVISORIES = `the app can't read security advisories here. Set its permission "Repository security advisories" to read-only, and accept that in the settings of its installation`;

const base64 = (bytes) => btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
const encode = (value) => base64(new TextEncoder().encode(JSON.stringify(value)));

export class App {
  #id;
  #key;
  #github;
  /** What this run has asked GitHub about private repositories, by ID, with the token. The next run
   * asks again, because the user can change the access at any time. */
  #asked = new Map();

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

  /** Why the app can't read things of this kind in a private repository, such as `Issue`. Nothing if
   * it can. The reason is shown on the page. */
  async noAccess(repo, kind) {
    const { why, permissions } = await this.#reader(repo);
    if (why) return why;
    const missing = (READS[kind] ?? [kind]).filter((one) => !canRead(permissions[one]));
    const names = missing.map((one) => `"${NAMES[one] ?? one}"`);
    if (!names.length) return undefined;
    return `the app may not read this. Set its permission${names.length > 1 ? "s" : ""} ${names.join(" and ")} to read-only, and accept that in the settings of its installation`;
  }

  /** A token that can only read the issues, pull requests and discussions of one private repository.
   * `Host.getPrivate` is the only one that may use it. */
  async privateToken(repo) {
    const { why, token } = await this.#reader(repo);
    if (!token) throw new Error(why ?? "the app may not read this");
    return token;
  }

  /** The access to this repository may have changed. */
  forgetPrivate(repo) {
    this.#asked.delete(repo);
  }

  async #reader(repo) {
    if (!Number.isSafeInteger(repo) || repo <= 0) throw new Error(UNREADABLE);
    const asked = this.#asked.get(repo);
    if (asked && !(asked.until <= Date.now())) return asked;
    const found = await this.#newReader(repo);
    this.#asked.set(repo, found);
    return found;
  }

  async #newReader(repo) {
    const login = await this.#login();
    // By its ID, so that another repository with an old name of this one is never read.
    const installed = await this.#ask(`repositories/${repo}/installation`, login, undefined, { 404: null });
    if (!installed) return { why: "it is private, and the app isn't installed on this repository. Add it to the app's installation" };
    if (installed.suspended_at) return { why: "the app's installation is suspended. Unsuspend it on GitHub" };
    if (!Number.isSafeInteger(installed.id)) throw new Error(UNREADABLE);
    // GitHub refuses if this asks for more than the app has.
    const kinds = Object.keys(NAMES).filter((kind) => canRead(installed.permissions?.[kind]));
    if (!kinds.length) return { permissions: {} };
    const permissions = Object.fromEntries(["metadata", ...kinds].map((kind) => [kind, "read"]));
    const body = JSON.stringify({ repository_ids: [repo], permissions });
    const answer = await this.#ask(`app/installations/${installed.id}/access_tokens`, login, body);
    const until = Date.parse(answer.expires_at) - SPARE;
    if (typeof answer.token !== "string" || !answer.token || !(until > Date.now())) throw new Error(UNREADABLE);
    return { token: answer.token, permissions: answer.permissions ?? {}, until };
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
    const login = await this.#login();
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
    const login = await this.#login();
    const { active: installed } = await this.#installed(login);
    for (const id of installed) {
      if (known?.installation === id && known.id === this.#id && known.key === this.#key && Date.now() < known.until) {
        yield known.token;
      } else {
        yield await this.#metadata(login, id, id === installed[0]);
      }
    }
  }

  async ownerCatalog(owner) {
    if (!/^[a-z0-9-]+$/.test(owner)) throw new Error(UNREADABLE);
    const login = await this.#login();
    const installation = await this.#ask(`users/${owner}/installation`, login);
    const { id, suspended_at, account, repository_selection } = installation;
    if (!Number.isSafeInteger(id) || suspended_at || account?.login?.toLowerCase() !== owner) throw new Error(UNREADABLE);
    const token = await this.#metadata(login, id, false);
    return { token, id, issues: canRead(installation.permissions?.issues), all: repository_selection === "all" };
  }

  async issueReader(repo, installation) {
    const login = await this.#login();
    const body = JSON.stringify({ repository_ids: [repo], permissions: { metadata: "read", issues: "read" } });
    const answer = await this.#ask(`app/installations/${installation}/access_tokens`, login, body);
    if (!canRead(answer.permissions?.issues) || typeof answer.token !== "string" || !answer.token) throw new Error(UNREADABLE);
    return answer.token;
  }

  /** A token that can read the security advisories of the account's repositories, also those that
   * aren't published. `isEverything` is whether the app is installed on all of them. Nothing else in
   * guichet gets this token, and it isn't kept. */
  async advisoryLogin(account) {
    const login = await this.#login();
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

  /** The installation, including any repository selection, is Ship's access list. */
  async mergeInstallation(repo) {
    const installed = await this.#ask(`repos/${repo}/installation`, await this.#login(), undefined, { 404: null });
    if (!installed || installed.suspended_at || installed.permissions?.contents !== "write" ||
        installed.permissions?.pull_requests !== "write") return null;
    if (!Number.isSafeInteger(installed.id) || installed.id <= 0) throw new Error(UNREADABLE);
    return installed.id;
  }

  async mergeToken(installation, id) {
    if (!Number.isSafeInteger(id) || id <= 0 || !Number.isSafeInteger(installation) || installation <= 0) throw new Error(UNREADABLE);
    const body = JSON.stringify({ repository_ids: [id], permissions: { contents: "write", pull_requests: "write" } });
    const { token } = await this.#ask(`app/installations/${installation}/access_tokens`, await this.#login(), body);
    if (typeof token !== "string" || !token) throw new Error(UNREADABLE);
    return token;
  }

  /** Proves for some minutes that this is the app. */
  async #login() {
    if (!this.#id) throw new Error("the setting GITHUB_APP_ID is missing");
    if (!this.#key) throw new Error("the setting GITHUB_APP_KEY is missing");
    let key;
    try {
      const der = Uint8Array.fromBase64(this.#key.replace(/-----[^-]+-----/g, "").replace(/\s/g, ""));
      const algorithm = { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" };
      key = await crypto.subtle.importKey("pkcs8", der, algorithm, false, ["sign"]);
    } catch {
      // Its own message could be about the key.
      throw new Error("the key in GITHUB_APP_KEY can't be read. It has to be in the PKCS#8 format");
    }
    const now = Math.floor(Date.now() / 1000);
    // The clocks may differ a little. GitHub allows at most 10 minutes.
    const text = `${encode({ alg: "RS256", typ: "JWT" })}.${encode({ iss: this.#id, iat: now - 60, exp: now + 300 })}`;
    const signature = await crypto.subtle.sign(key.algorithm.name, key, new TextEncoder().encode(text));
    return `${text}.${base64(new Uint8Array(signature))}`;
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
