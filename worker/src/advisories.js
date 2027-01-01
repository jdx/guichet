// The security advisories that aren't published yet: reports in triage, and drafts. `index.js`
// answers with them only for a key of their own. They are read from GitHub for each request, with
// a login of the app that is only for this, and guichet neither saves nor logs them.
//
// The page and `guichet inbox` show that there are open ones, with a link: `openReports`. It gives
// away neither title nor text nor who reported it.
//
// Whoever asks has to be able to trust an empty list. So everything that couldn't be read is in
// `missing`, with the reason. Archived repositories and uninstalled forks are only counted, in
// `skipped`.

import { App } from "./app.js";
import { GITHUB } from "./host.js";

const TIMEOUT = 20_000;
/** Cloudflare lets a request have 6 connections that wait for an answer. */
const AT_ONCE = 6;
const MAX_OWNERS = 10;
const MAX_PAGES = 50;
const OWNER = /^[a-z\d](?:-?[a-z\d]){0,38}$/i;
/** The page can wait for so long. Then it says which ones it couldn't read. */
const LONGEST = 8_000;
/** The page loads itself every minute. So long, guichet uses what it has read, in memory only. */
const KEPT = 10 * 60_000;
/** The same if something couldn't be read, which can be a permission that the user gives now. */
const KEPT_UNREAD = 2 * 60_000;
const GHSA = /^GHSA(-[a-z\d]{4}){3}$/i;
/** The states that need nothing anymore. A state that guichet doesn't know stays in the list. */
const OVER = ["published", "closed", "withdrawn"];
const UNREADABLE = "GitHub's answer has an unexpected form";

/** The accounts in `text`, such as `octocat,octo-org`. Nothing if one of them can't be a name. */
export function owners(text) {
  const names = [...new Set((text ?? "").split(",").map((name) => name.trim().toLowerCase()))];
  return names.length <= MAX_OWNERS && names.every((name) => OWNER.test(name)) ? names : undefined;
}

/** What isn't published on the repositories of `accounts`, and what couldn't be read. */
export async function advisories(env, accounts) {
  const github = env.GITHUB_API ?? GITHUB;
  const app = App.from(env, github);
  if (!app) throw new Error("reading security advisories needs guichet's GitHub App");
  const missing = [];
  const attempt = async (name, read) => {
    try {
      return await read();
    } catch (error) {
      missing.push({ name, reason: String(error?.message ?? error) });
    }
  };

  const repositories = [];
  let skipped = 0;
  for (const account of accounts) {
    await attempt(account, async () => {
      const { token, isEverything } = await app.advisoryLogin(account);
      const installed = await all(github, "installation/repositories", token, (body) => body?.repositories);
      // GitHub only has advisories for public repositories.
      for (const { full_name, private: hidden, archived } of installed) {
        if (hidden) continue;
        if (archived === true) skipped++;
        else repositories.push({ full_name, token });
      }
      if (isEverything) return;
      const names = new Set(installed.map(({ full_name }) => full_name));
      const others = await all(github, `users/${account}/repos`, token, (body) => body);
      for (const { full_name, archived, fork } of others) {
        if (names.has(full_name)) continue;
        if (archived || fork) skipped++;
        else missing.push({ name: full_name, reason: "the app isn't installed on this repository" });
      }
    });
  }

  const found = [];
  let read = 0;
  const waiting = repositories.values();
  const work = async () => {
    for (const { full_name, token } of waiting) {
      await attempt(full_name, async () => {
        const listed = await all(github, `repos/${full_name}/security-advisories`, token, (body) => body);
        found.push(...listed.filter(({ state }) => !OVER.includes(state)).map((one) => shown(full_name, one)));
        read++;
      });
    }
  };
  await Promise.all(Array.from({ length: AT_ONCE }, work));

  const byName = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
  found.sort((a, b) => byName(a.repository, b.repository) || byName(a.created_at ?? "", b.created_at ?? ""));
  missing.sort((a, b) => byName(a.name, b.name));
  return { complete: !missing.length, repositories_read: read, skipped, missing, advisories: found };
}

let kept;
let listing = 0;
// Overlapping requests can ask about different sets of notifications.
const reading = new Map();

/**
 * The open reports in the repositories that sent a notification about one, for the page. `asked` are
 * their rows from `Store::waiting`. Each repository that couldn't be read is in `unread`, with the
 * reason in `why`, and nothing is known about it then. This never throws.
 */
export async function openReports(env, asked, longest = LONGEST) {
  const key = JSON.stringify([env.GITHUB_APP_ID, env.GITHUB_API, asked]);
  const known = () => (kept?.key === key && Date.now() < kept.until ? kept : undefined);
  if (known()) return known().found;
  const keys = asked.map(({ repo_id, repo }) => JSON.stringify([env.GITHUB_APP_ID, env.GITHUB_API, repo_id ?? repo]));
  for (const id of keys) {
    if (!reading.has(id)) reading.set(id, { readers: 0 });
    reading.get(id).readers++;
  }
  let timer;
  const late = new Promise((_, fail) => {
    timer = setTimeout(() => fail(new Error("GitHub is too slow")), longest);
  });
  // What is known about each of `asked` so far: its open `reports`, or `why` they couldn't be read.
  const results = new Map();
  let reason;
  try {
    await Promise.race([readOpen(env, asked, results), late]);
  } catch (error) {
    reason = String(error?.message ?? error);
  } finally {
    clearTimeout(timer);
  }
  const found = { read: 0, open: [], unread: [] };
  for (const [at, one] of asked.entries()) {
    // Use the newest successful listing for this repository even if another
    // notification invalidated the whole-page cache in the meantime.
    const id = keys[at];
    const shared = reading.get(id);
    const result = results.get(one);
    if (result?.order > (shared.latest?.order ?? 0)) shared.latest = result;
    if (--shared.readers === 0) reading.delete(id);
    if (shared.latest?.archived) continue;
    const reports = shared.latest?.reports;
    const why = results.get(one)?.why ?? reason;
    if (reports) {
      found.read++;
      found.open.push(...reports);
    } else {
      found.unread.push({ ...one, why });
    }
  }
  found.at = new Date().toISOString();
  kept = { key, found, until: Date.now() + (found.unread.length ? KEPT_UNREAD : KEPT) };
  return found;
}

async function readOpen(env, asked, results) {
  const github = env.GITHUB_API ?? GITHUB;
  const app = App.from(env, github);
  if (!app) throw new Error("reading them needs guichet's GitHub App");
  const attempt = async (which, read) => {
    try {
      await read();
    } catch (error) {
      const why = String(error?.message ?? error);
      for (const one of which) results.set(one, { why });
    }
  };
  const inTurn = turns(AT_ONCE);
  // No account and no repository waits for another one, except for a turn.
  const readOne = (one, installed, token, order) => attempt([one], async () => {
    const repository = installed.find(({ id }) => id === one.repo_id);
    if (!repository) throw new Error("the app isn't installed on this repository");
    if (repository.archived === true) return results.set(one, { order, archived: true });
    if (repository.private !== false) throw new Error("GitHub only shows advisories of public repositories, and this one is private");
    const repo = repository.full_name;
    const listed = await inTurn(() => all(github, `repos/${repo}/security-advisories`, token, (body) => body));
    const reports = listed.filter(({ state }) => !OVER.includes(state)).map((advisory) => sketch(repo, advisory));
    results.set(one, { order, reports });
  });
  const accounts = Map.groupBy(asked, ({ repo }) => repo.split("/")[0].toLowerCase());
  await Promise.all([...accounts].map(([account, which]) => attempt(which, async () => {
    if (!OWNER.test(account)) throw new Error(UNREADABLE);
    const { token, installed, order } = await inTurn(async () => {
      const { token } = await app.advisoryLogin(account);
      // For any other repository, GitHub lists only what is published, as if there were nothing else.
      return { token, order: ++listing, installed: await all(github, "installation/repositories", token, (body) => body?.repositories) };
    });
    await Promise.all(which.map((one) => readOne(one, installed, token, order)));
  })));
}

/** Run what it is called with, but at most `most` at once. */
function turns(most) {
  const waiting = [];
  return async (run) => {
    if (most) most--;
    else await new Promise((start) => waiting.push(start));
    try {
      return await run();
    } finally {
      const next = waiting.shift();
      if (next) next();
      else most++;
    }
  };
}

/** All that the page may know about an open advisory. */
function sketch(repo, { ghsa_id, state, severity, created_at }) {
  if (!GHSA.test(ghsa_id) || typeof state !== "string" || !Date.parse(created_at)) throw new Error(UNREADABLE);
  const url = `https://github.com/${repo}/security/advisories/${ghsa_id}`;
  return { repo, state, severity: typeof severity === "string" ? severity : null, since: created_at, url };
}

/** What it takes to decide what to do about an advisory. Not who reported it. */
function shown(repository, advisory) {
  const { ghsa_id, cve_id, html_url, state, severity, summary, description, created_at, updated_at } = advisory;
  if (typeof ghsa_id !== "string" || typeof state !== "string") throw new Error(UNREADABLE);
  const vulnerabilities = advisory.vulnerabilities?.map(({ package: of, vulnerable_version_range, patched_versions }) => {
    return { package: of, vulnerable_version_range, patched_versions };
  });
  return { repository, ghsa_id, cve_id, html_url, state, severity, summary, description, created_at, updated_at, vulnerabilities };
}

/** Every page of a list. */
async function all(github, path, token, pick) {
  const found = [];
  let next = `${github}/${path}?per_page=100`;
  for (let page = 0; next; page++) {
    if (page === MAX_PAGES) throw new Error("GitHub's list is too long");
    let response;
    try {
      response = await fetch(next, {
        headers: { accept: "application/vnd.github+json", authorization: `Bearer ${token}`, "user-agent": "guichet" },
        cache: "no-store",
        redirect: "manual",
        signal: AbortSignal.timeout(TIMEOUT),
      });
    } catch {
      throw new Error("GitHub can't be reached");
    }
    if (response.status !== 200) throw new Error(`GitHub answered ${response.status}`);
    const entries = pick(await response.json().catch(() => undefined));
    if (!Array.isArray(entries)) throw new Error(UNREADABLE);
    found.push(...entries);
    next = /<([^>]*)>;\s*rel="next"/.exec(response.headers.get("link") ?? "")?.[1];
    // The token is only for GitHub.
    if (next && new URL(next).origin !== new URL(github).origin) throw new Error(UNREADABLE);
  }
  return found;
}
