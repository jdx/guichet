// Only this module holds the GitHub App key. Mint a token for one repository
// and one operation, except for metadata-only installation discovery. Never follow a rename or a URL supplied in a response.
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
function accepted(answer, what, check) {
  if (answer.status < 200 || answer.status >= 300) {
    if (answer.status === 401) {
      throw problem("GitHub doesn't accept the app's key. Check that APP_ID and APP_KEY are from the same app",
        { setup: "app" });
    }
    const unavailable = answer.status >= 500;
    throw problem("GitHub gave the app no " + what + ", but answered " + answer.status +
      (unavailable ? "" : ". Check " + check), { unavailable });
  }
  return parse(answer);
}

export class GitHub {
  constructor(env) {
    this.env = env;
    this.repositories = env.REPOSITORIES === undefined ? {} : JSON.parse(env.REPOSITORIES);
    if (!this.repositories || typeof this.repositories !== "object" || Array.isArray(this.repositories)) {
      throw problem("REPOSITORIES has an unexpected form");
    }
    this.tokens = new Map();
    /** Repositories where a token wasn't allowed to read something. */
    this.refused = new Set();
  }

  /** The id of a repository. A new one with an old name has another. */
  id(repository) {
    // Pending work retains the spelling that was current at confirmation.
    const id = this.discoveredIds ? this.discoveredIds.get(repository.toLowerCase())
      : Object.hasOwn(this.repositories, repository) && this.repositories[repository];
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
      throw problem("the app's key can't be read. Check that APP_KEY is a PKCS#8 key in base64", { setup: "app" });
    }
    const now = Math.floor(Date.now() / 1000);
    const input = encode({ alg: "RS256", typ: "JWT" }) + "." +
      encode({ iss: this.env.APP_ID, iat: now - 60, exp: now + 300 });
    const signature = await crypto.subtle.sign(key.algorithm.name, key, new TextEncoder().encode(input));
    return input + "." + base64(new Uint8Array(signature));
  }

  // Discovery never requests a check or deployment permission. Only the
  // private App's single, explicitly selected installation is eligible.
  async discover() {
    const login = await this.login();
    const check = "the App installation";
    const installs = accepted(await send("/app/installations?per_page=2", login), "installations", check);
    const app = installs[0];
    if (!Array.isArray(installs) || installs.length !== 1 || app.repository_selection !== "selected" ||
        app.suspended_at || !Number.isSafeInteger(app.id) || app.id <= 0 || String(app.app_id) !== this.env.APP_ID) {
      throw problem("Expected one active installation with selected repositories");
    }
    const { token } = accepted(await send("/app/installations/" + app.id + "/access_tokens", login,
      JSON.stringify({ permissions: { metadata: "read" } })), "metadata token", check);
    if (typeof token !== "string" || !token) throw problem("Missing metadata token");
    const found = Object.create(null);
    const ids = new Set();
    const names = new Map();
    let total;
    for (let page = 1; ; page++) {
      const { total_count, repositories } = accepted(await send(
        "/installation/repositories?per_page=100&page=" + page, token), "repositories", check);
      total ??= total_count;
      if (!Number.isSafeInteger(total) || total <= 0 || total_count !== total ||
          !Array.isArray(repositories) || repositories.length !== Math.min(100, total - ids.size)) {
        throw problem("Incomplete repository list");
      }
      for (const { id, full_name: name } of repositories) {
        if (!Number.isSafeInteger(id) || id <= 0 || ids.has(id) || typeof name !== "string" ||
            !/^[\w-]+\/[\w.-]+$/.test(name) || name.endsWith("/.") || name.endsWith("/..") || names.has(name.toLowerCase())) {
          throw problem("Unexpected repository");
        }
        ids.add(id);
        names.set(name.toLowerCase(), id);
        found[name] = id;
      }
      if (ids.size === total) break;
    }
    this.repositories = found;
    this.discoveredIds = names;
    this.installationId = app.id;
  }

  async installation(repository, login) {
    const answer = await send("/repos/" + repository + "/installation", login);
    if (answer.status === 404) {
      throw problem("the app isn't installed in " + repository, { setup: "installed" });
    }
    return accepted(answer, "installation", "APP_ID and APP_KEY");
  }

  async token(repository, choose) {
    const id = this.id(repository);
    const login = await this.login();
    const installation = await this.installation(repository, login);
    if (!Number.isSafeInteger(installation.id) || (this.installationId &&
        (installation.id !== this.installationId || installation.repository_selection !== "selected"))) {
      throw problem("Check the App installation");
    }
    const answer = await send("/app/installations/" + installation.id + "/access_tokens", login, JSON.stringify({
      repository_ids: [id], permissions: choose(installation.permissions ?? {}),
    }));
    const { token } = accepted(answer, "token",
      "the repository's id in REPOSITORIES and the permissions of the app");
    if (typeof token !== "string" || !token) throw problem("GitHub's answer has an unexpected form");
    return token;
  }

  /** Reads of one repository share a token. GitHub's last for an hour. */
  readToken(repository) {
    return this.shared(repository, () => this.token(repository, (allowed) => ({
      checks: "read", pull_requests: "read",
      // Asking for more than the app has would fail.
      ...(allowed.statuses && { statuses: "read" }),
      // Only private repositories need it, for cancelled checks that a newer run replaced.
      ...(allowed.actions && { actions: "read" }),
    })));
  }

  shared(name, make) {
    const known = this.tokens.get(name);
    if (known && Date.now() < known.until) return known.token;
    const token = make();
    const entry = { token, until: Date.now() + 45 * 60_000 };
    this.tokens.set(name, entry);
    token.catch(() => {
      if (this.tokens.get(name) === entry) this.tokens.delete(name);
    });
    return token;
  }

  /** The app may have got more permissions since the last page. Only a new token has them. */
  renew() {
    for (const repository of this.refused) {
      this.tokens.delete(repository);
      this.tokens.delete("issues " + repository);
    }
    this.refused.clear();
  }

  /** A token for GraphQL. Without the permission, the list of issues could be empty and look complete. */
  issuesToken(repository) {
    return this.shared("issues " + repository, () => this.token(repository, (allowed) => {
      const missing = ["issues", "statuses"].filter((name) => !allowed[name]);
      if (missing.length) {
        throw problem("the app needs the permission to read " + missing.join(" and ") + " for \"merge when it's done\"");
      }
      return { checks: "read", pull_requests: "read", statuses: "read", issues: "read" };
    }));
  }

  async read(repository, path) {
    const id = this.id(repository);
    const answer = await send(path, await this.readToken(repository));
    if (answer.status === 401 || answer.status === 403) this.refused.add(repository);
    if (answer.status === 200 && /\/pulls\/\d+$/.test(path) && parse(answer).base?.repo?.id !== id) {
      throw problem("GitHub answered with another repository. Check its id in REPOSITORIES");
    }
    return answer;
  }

  /** A query to GraphQL. Its token can't change anything. */
  async query(repository, body) {
    const answer = await send("/graphql", await this.issuesToken(repository), body);
    if (answer.status === 401 || answer.status === 403) this.refused.add(repository);
    return answer;
  }

  /** Only this can change a pull request check. */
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

// One independently pinned preview repository. No caller supplies a URL,
// environment name, callback path or credential.
const workflow = ".github/workflows/release-preview.yml";
const sha = /^[0-9a-f]{40}$/;

export class Preview {
  constructor(env, github) {
    const { repository, workflow_blob } = JSON.parse(env.PREVIEW);
    if (typeof repository !== "string" || !/^[\w.-]+\/[\w.-]+$/.test(repository) ||
        repository.split("/").some(part => part === "." || part === "..") ||
        typeof workflow_blob !== "string" || !sha.test(workflow_blob)) {
      throw problem("Check the preview settings");
    }
    this.github = github;
    this.repository = repository;
    this.repoId = this.github.id(repository);
    this.blob = workflow_blob;
    this.root = "/repos/" + repository + "/";
  }

  async reader() {
    const token = await this.github.token(this.repository, () => ({ actions: "read", contents: "read" }));
    return async path => accepted(await send(this.root + path, token), "preview", "the preview App permissions");
  }

  target(info) {
    const ours = repo => repo?.id === this.repoId && repo.full_name === this.repository;
    const age = Date.now() - Date.parse(info.created_at);
    // Accept qualified paths only for this repository and this exact branch.
    const qualified = workflow + "@refs/heads/main";
    const paths = [workflow, qualified, this.repository + "/" + qualified];
    if (!ours(info.repository) || !ours(info.head_repository) || !paths.includes(info.path) ||
        !Number.isSafeInteger(info.id) || info.id < 1 || info.run_attempt !== 1 ||
        !["workflow_dispatch", "schedule"].includes(info.event) || info.status !== "waiting" ||
        info.head_branch !== "main" || typeof info.head_sha !== "string" || !sha.test(info.head_sha) || !(age >= 0 && age < 12 * 3600000)) {
      return null;
    }
    return { repository: this.repository, run: info.id, commit: info.head_sha, workflow: this.blob };
  }

  async waiting() {
    const get = await this.reader();
    const runs = new Map();
    const query = "actions/workflows/release-preview.yml/runs?status=waiting&branch=main&per_page=100";
    for (let page = 1; page <= 10; page++) {
      const { workflow_runs, total_count } = await get(query + "&page=" + page);
      for (const run of workflow_runs) {
        const target = this.target(run);
        if (target) runs.set(target.run, target);
      }
      if (workflow_runs.length < 100 || page * 100 >= total_count) return [...runs.values()];
    }
    throw problem("Too many waiting previews to list");
  }

  async verify(run) {
    if (!Number.isSafeInteger(run) || run < 1) throw problem("Invalid run");
    const get = await this.reader();
    const target = this.target(await get("actions/runs/" + run));
    if (!target || target.run !== run) throw problem("Expected a recent preview waiting on main");
    const file = await get("contents/" + workflow + "?ref=" + target.commit);
    if (file.path !== workflow || file.type !== "file" || file.sha !== this.blob) {
      throw problem("Review the changed preview workflow");
    }
    return target;
  }

  async approve(run) {
    const token = await this.github.token(this.repository, () => ({ deployments: "write" }));
    const result = await send(this.root + "actions/runs/" + run + "/deployment_protection_rule",
      token, JSON.stringify({ environment_name: "release-preview", state: "approved",
        comment: "Preview only. Confirmed with a passkey in Guichet." }));
    if (result.status !== 204) throw problem("GitHub did not confirm the preview");
  }
}
