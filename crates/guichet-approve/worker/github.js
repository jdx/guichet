// Only this module holds the GitHub App key. Mint a token for one repository
// and one operation. Never follow a rename or a URL supplied in a response.
// What the answers mean is decided in Rust, in `crates/guichet-approval`.

const base64 = (bytes) => btoa(String.fromCharCode(...bytes))
  .replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
const encode = (value) => base64(new TextEncoder().encode(JSON.stringify(value)));

/** An error whose fields say what it means. See `Problem` in `worker.rs`. */
const problem = (message, fields) => Object.assign(new Error(message), fields);

async function send(path, token, body) {
  try {
    const response = await fetch("https://api.github.com" + path, {
      method: body ? "POST" : "GET",
      headers: {
        "User-Agent": "guichet-approve",
        Authorization: "Bearer " + token,
        Accept: "application/vnd.github+json",
        "Content-Type": "application/json",
        "X-GitHub-Api-Version": "2022-11-28",
      },
      // Not followed: the answer is then the redirect itself, which counts as an error.
      // Workers don't know "error" at this compatibility date.
      redirect: "manual",
      signal: AbortSignal.timeout(20_000),
      body,
    });
    return {
      status: response.status,
      date: response.headers.get("date") ?? undefined,
      body: new Uint8Array(await response.arrayBuffer()),
    };
  } catch {
    // Its own message could name more than the page should.
    throw problem("GitHub can't be reached", { unavailable: true });
  }
}

const parse = ({ body }) => JSON.parse(new TextDecoder().decode(body));

/** `what` is what the app wanted, and `check` which settings could be wrong. */
async function ask(what, check, path, token, body) {
  const answer = await send(path, token, body && JSON.stringify(body));
  if (answer.status < 200 || answer.status >= 300) {
    const unavailable = answer.status >= 500;
    throw problem("GitHub gave the app no " + what + ", but answered " + answer.status +
      (unavailable ? "" : ". Check " + check), { unavailable });
  }
  return parse(answer);
}

export class GitHub {
  constructor(env) {
    this.env = env;
    this.repositories = JSON.parse(env.REPOSITORIES);
    this.tokens = new Map();
  }

  /** The id of a repository. A new one with an old name has another. */
  id(repository) {
    const id = Object.hasOwn(this.repositories, repository) && this.repositories[repository];
    if (!Number.isSafeInteger(id) || id <= 0) {
      throw problem("the repository has no valid id. Check the setting REPOSITORIES");
    }
    return id;
  }

  async login() {
    let key;
    try {
      key = await crypto.subtle.importKey("pkcs8",
        Uint8Array.from(atob(this.env.APP_KEY), (c) => c.charCodeAt(0)),
        { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, false, ["sign"]);
    } catch {
      // Its own message could be about the key.
      throw problem("the app's key can't be read. Check that APP_KEY is a PKCS#8 key in base64");
    }
    const now = Math.floor(Date.now() / 1000);
    const input = encode({ alg: "RS256", typ: "JWT" }) + "." +
      encode({ iss: this.env.APP_ID, iat: now - 60, exp: now + 300 });
    const signature = await crypto.subtle.sign(key.algorithm.name, key, new TextEncoder().encode(input));
    return input + "." + base64(new Uint8Array(signature));
  }

  async token(repository, choose) {
    const id = this.id(repository);
    const login = await this.login();
    const installation = await ask("installation",
      "APP_ID, APP_KEY and whether the app is installed in the repository",
      "/repos/" + repository + "/installation", login);
    if (!Number.isSafeInteger(installation.id)) throw problem("GitHub's answer has an unexpected form");
    const { token } = await ask("token",
      "the repository's id in REPOSITORIES and the permissions of the app",
      "/app/installations/" + installation.id + "/access_tokens", login, {
      repository_ids: [id], permissions: choose(installation.permissions ?? {}),
    });
    if (typeof token !== "string" || !token) throw problem("GitHub's answer has an unexpected form");
    return token;
  }

  /** Reads of one repository share a token. GitHub's last for an hour. */
  readToken(repository) {
    const known = this.tokens.get(repository);
    if (known && Date.now() < known.until) return known.token;
    const token = this.token(repository, (allowed) => ({
      checks: "read", pull_requests: "read",
      // Asking for more than the app has would fail.
      ...(allowed.statuses && { statuses: "read" }),
      // Only private repositories need it, for cancelled checks that a newer run replaced.
      ...(allowed.actions && { actions: "read" }),
    }));
    const entry = { token, until: Date.now() + 45 * 60_000 };
    this.tokens.set(repository, entry);
    token.catch(() => {
      if (this.tokens.get(repository) === entry) this.tokens.delete(repository);
    });
    return token;
  }

  async read(repository, path) {
    const id = this.id(repository);
    const answer = await send(path, await this.readToken(repository));
    if (answer.status === 200 && /\/pulls\/\d+$/.test(path) && parse(answer).base?.repo?.id !== id) {
      throw problem("GitHub answered with another repository. Check its id in REPOSITORIES");
    }
    return answer;
  }

  /** Only this can change anything. */
  async mark(repository, body) {
    let token;
    try {
      token = await this.token(repository, () => ({ checks: "write" }));
    } catch (error) {
      throw problem(error.message, { unsent: true });
    }
    return send("/repos/" + repository + "/check-runs", token, body);
  }
}
