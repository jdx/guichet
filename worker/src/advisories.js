// The security advisories that aren't published yet: reports in triage, and drafts. `index.js`
// answers with them only for a key of their own. They are read from GitHub for each request, with
// a login of the app that is only for this, and guichet neither saves nor logs them.
//
// Whoever asks has to be able to trust an empty list. So everything that couldn't be read is in
// `missing`, with the reason. Archived repositories and forks without the app are only counted, in
// `skipped`.

import { App } from "./app.js";
import { GITHUB } from "./host.js";

const TIMEOUT = 20_000;
/** Cloudflare lets a request have 6 connections that wait for an answer. */
const AT_ONCE = 6;
const MAX_OWNERS = 10;
const MAX_PAGES = 50;
const OWNER = /^[a-z\d](?:-?[a-z\d]){0,38}$/i;
/** The states that need nothing anymore. A state that guichet doesn't know stays in the list. */
const OVER = ["published", "closed"];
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
      const open = installed.filter((repository) => !repository.private);
      repositories.push(...open.map(({ full_name }) => ({ full_name, token })));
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
