// The login of guichet's own GitHub App. Lookups use it, because it has a request limit of
// its own. This is the only place that uses the app's key, and the only one that sends a
// POST to GitHub: it asks for a token, and nothing else.

const TIMEOUT = 20_000;
/** A token isn't used in its last minutes, so that it doesn't end during a run. */
const SPARE = 5 * 60_000;

// One token for all requests while Cloudflare keeps the Worker in memory. It is never saved.
let known;

const base64 = (bytes) => btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
const encode = (value) => base64(new TextEncoder().encode(JSON.stringify(value)));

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

  async #renew() {
    const login = await this.#login();
    const installed = await this.#ask("app/installations?per_page=2", login);
    if (!Array.isArray(installed) || installed.length !== 1) {
      throw new Error("the app has to be installed on exactly one account");
    }
    const [{ id, suspended_at }] = installed;
    if (suspended_at) throw new Error("the app's installation is suspended");
    if (!Number.isSafeInteger(id)) throw new Error("GitHub's answer has an unexpected form");
    // Even if the app gets more permissions, the token can't do more than this.
    const body = JSON.stringify({ permissions: { metadata: "read" } });
    const { token, expires_at } = await this.#ask(`app/installations/${id}/access_tokens`, login, body);
    const until = Date.parse(expires_at) - SPARE;
    if (typeof token !== "string" || !token || !(until > Date.now())) {
      throw new Error("GitHub's answer has an unexpected form");
    }
    known = { id: this.#id, key: this.#key, token, until };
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

  async #ask(path, login, body) {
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
    if (response.status === 401) {
      throw new Error("GitHub doesn't accept the app's key. GITHUB_APP_ID and GITHUB_APP_KEY have to be from the same app");
    }
    if (response.status === 422) throw new Error("the app needs the permission to read metadata");
    if (!response.ok) throw new Error(`GitHub answered ${response.status}`);
    return response.json();
  }
}
