// guichet's page: what needs the user, from facts alone. `live.js` keeps it up to date in
// the browser.
//
// `view` decides what is listed, in which order and why. `render` only turns that into HTML,
// and `guichet inbox` prints the same, so both always agree.
//
// guichet writes a report after every complete read of GitHub's list; the page adds what
// only the time of reading can tell. It must never say that nothing is missing, or that
// nothing needs the user, while that isn't sure.

import { BRAND_MARK } from "./brand.js";
import { deploymentSite } from "./deployments.js";
import { STYLE } from "./style.js";

const NOTIFICATIONS = "https://github.com/notifications";
/** So many pull requests fit in one confirmation of `guichet-approve`. */
const MOST_APPROVALS = 50;
/** So many rows of a list are shown. The others are behind a line with their number. */
const ROWS = { failures: 6, deployments: 6, security: 6, waiting: 6, ready: 7, ci: 7, stuck: 6 };
/** With more to look at, guichet has just started, and not just fallen behind. */
const FIRST_START = 100;
/**
 * About so many items does the Worker look at in an hour: half of what it may use of GitHub's
 * hourly limit, with almost two requests for each.
 */
const LOOKS_AN_HOUR = 900;

/**
 * `row` is what `Store::page` in `guichet-store` returns, and `settings` has the ones
 * that `approvalPage`, `deploymentSite` and `stuckHours` read.
 */
export function page(row, timeZone, settings, now = Date.now() / 1000) {
  const nonce = crypto.randomUUID();
  return respond(200, nonce, render(row, now, timeZone, nonce, settings));
}

/** The same for `guichet inbox`, as JSON. */
export function inbox(row, timeZone, settings, now = Date.now() / 1000) {
  const result = view(row, now, timeZone, settings);
  if (row.failures === null) result.failures = null;
  return result;
}

/** For when the lists can't be read. `error` is for whoever signed in. */
export function errorPage(error, timeZone, now = Date.now() / 1000) {
  const nonce = crypto.randomUUID();
  return respond(500, nonce, renderError(error, now, timeZone, nonce));
}

export function respond(status, nonce, html) {
  return new Response(html, {
    status,
    headers: {
      "content-type": "text/html; charset=utf-8",
      "cache-control": "no-store",
      "content-security-policy": `default-src 'none'; style-src 'nonce-${nonce}'; script-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'`,
      // With `no-referrer`, the browser doesn't say where the page's own forms are from.
      "referrer-policy": "same-origin",
      "x-content-type-options": "nosniff",
    },
  });
}

/** Why guichet can't be sure now. Empty if it can. */
export function doubts(row, now) {
  if (!row.report) return ["guichet hasn't read the list completely yet."];
  const { status, longest_without_check, longest_without_list } = JSON.parse(row.report);
  const found = [...status.doubts];
  if (now - row.last_check > longest_without_check) {
    const last = row.last_check ? ago(row.last_check, now) : "never";
    found.unshift(
      `The last successful check was ${last}. What arrived after that isn't on this page. guichet keeps trying.${row.error ? ` The latest check failed: ${row.error}` : ""}`,
    );
  }
  const listed = status.list ? Date.parse(status.list.at) / 1000 : 0;
  if (now - listed > longest_without_list) {
    found.push(`The last complete read of the list was ${ago(listed, now)}.`);
  } else if (!row.current) {
    found.push("The list was read again, but this page didn't get the result.");
  }
  return found;
}

/** Why the lists may be incomplete, although every notification is saved. */
export function holes(row, now) {
  const { behind = 0, total, failed = 0 } = row.waiting ?? {};
  const found = [];
  if (row.app_error) {
    found.push(`guichet's GitHub App can't log in, so guichet can't look at anything new on GitHub. It failed first ${ago(row.app_failed_since, now)}, and the last reason was: ${row.app_error}.`);
  }
  if (behind >= FIRST_START) {
    const hours = Math.max(1, Math.round(behind / LOOKS_AN_HOUR));
    found.push(
      `guichet still has to look at ${number(behind)} of ${count(total, "thing")} that sent a notification. That takes about ${count(hours, "more hour")}. The newest and what has waited longest take turns.`,
    );
  } else if (behind) {
    found.push(`guichet still has to look at ${count(behind, "thing")} that sent a notification.`);
  }
  if (failed) found.push(`guichet couldn't look at ${count(failed, "thing")}. It tries again within half an hour.`);
  // There is none before the first look.
  const { searched, partial = true, behind: late = 0 } = row.pulls ?? {};
  if (!searched) {
    found.push("guichet hasn't searched for your pull requests yet.");
  } else if (partial) {
    found.push(`Some pull requests may be missing. The last search for them was ${ago(seconds(searched), now)}.`);
  }
  if (late) found.push(`guichet still has to look at ${count(late, "pull request")}.`);
  if (row.failures === null) found.push("Failed workflows are hidden until guichet checks repository access again.");
  const { failed: unread = [], behind: unchecked = 0 } = row.deploys ?? {};
  for (const { repo, why } of unread) found.push(`Deployments that wait for you in ${repo} may be missing: ${why}.`);
  if (unchecked) found.push(`guichet still has to look for waiting deployments in ${count(unchecked, "repository", "repositories")}.`);
  return found;
}

/**
 * Where pull requests are approved, from a setting such as
 * `https://machine.example.ts.net example/widget example/gadget`: the address of
 * `guichet-approve`, and the repositories it is for. guichet only links there.
 *
 * With `cloudflare` between them, it is the one for Cloudflare, which needs a sign-in. The
 * word was `single` when that one took one pull request at a time.
 */
export function approvalPage(setting) {
  const [address, ...names] = (setting ?? "").split(/[\s,]+/).filter(Boolean);
  const none = { has: () => false };
  if (!address) return none;
  const url = URL.parse(address);
  if (url?.protocol !== "https:") {
    return { ...none, problem: "The setting APPROVALS doesn't start with an https address." };
  }
  const repos = new Set(names.map((name) => name.toLowerCase()));
  const hosted = ["cloudflare", "single"].filter((word) => repos.delete(word)).length > 0;
  const wrong = [...repos].find((name) => !name.includes("/"));
  return {
    list: `${url.origin}/`,
    needs: hosted ? "your sign-in" : "your private network",
    problem: wrong && `The setting APPROVALS has "${wrong}", which isn't a repository.`,
    /** This is a pull request in one of the repositories. */
    has(link) {
      const [, repo] = /^https:\/\/github\.com\/([^/]+\/[^/]+)\/pull\/\d+$/.exec(link) ?? [];
      return repos.has(repo?.toLowerCase());
    },
    /** Where these are approved together. */
    confirm: (links) => `${url.origin}/confirm?${links.map((link) => `pr=${encodeURIComponent(link)}`).join("&")}`,
  };
}

/** Where these are approved together, the lowest first. Null if that isn't on the approval page. */
export function approveLink(links, setting) {
  const approvals = approvalPage(setting);
  if (!links.length || !links.every(approvals.has)) return null;
  return links.length > MOST_APPROVALS ? approvals.list : approvals.confirm(links);
}

/** After how many hours a pull request that needs work is stuck, from a setting. */
export function stuckHours(setting) {
  const hours = Number(setting?.trim() || 4);
  if (Number.isInteger(hours) && hours >= 0 && hours <= 8760) return { hours };
  return { hours: 4, problem: "The setting STUCK_HOURS isn't a whole number of hours, so it is 4." };
}

/** Why someone waits for the user. */
function kind({ closed, mine, answered, url }) {
  if (closed) return "Wrote after it was closed";
  if (mine && /^https:\/\/github\.com\/[^/]+\/[^/]+\/pull\//.test(url)) return "Wrote on your pull request";
  if (answered === false) return "Never answered";
  return answered ? "Replied after you" : "Had the last word";
}

function waitingView(item, now) {
  const { id, name, url, by, since, closed, claim } = item;
  const claimed = claim ? ` · claimed by ${claim.by.agent} ${ago(seconds(claim.since), now)}, but not answered` : "";
  const meta = `${name} · ${by}, ${ago(seconds(since), now)}${claimed}`;
  return { id, why: kind(item), title: item.title ?? name, name, url, by, since, text: item.text ?? null, private: Boolean(item.private), closed, claim: claim ?? null, meta };
}

const form = (path, label, field, value, title, more = "") =>
  `<form method="post" action="${path}"><input type="hidden" name="${field}" value="${escape(value)}">${more}<button aria-label="${label}: ${escape(title)}">${label}</button></form>`;

// Keep the fields separate so the browser never has to parse a title or a status line.
function inspect(title, status, fields) {
  return `<button type="button" class="inspect" aria-label="Details: ${escape(title)}" data-status="${escape(status)}" data-fields="${escape(JSON.stringify(fields))}">›</button>`;
}

function waitingRow({ id, why, title, url, since, meta, name, by, claim, text, private: hidden }) {
  const said = text ? `<q class="said">${escape(text)}</q>` : hidden ? `<span class="meta">The text is private, so it is only on GitHub.</span>` : "";
  const until = `<input type="hidden" name="until" value="${seconds(since)}">`;
  const does = (path, label, more) => form(path, label, "item", id, title, more);
  const details = inspect(title, why, { Item: name, From: by, Since: since, Agent: claim?.by.agent, Session: claim?.by.session });
  return `<div class="row wait" id="w${escape(id)}"><span class="kind">${why}</span><a class="title" href="${escape(url)}">${escape(title)}</a><span class="meta">${escape(meta)}</span>${said}<div class="does">${does("/nothing-to-do", "Done", until)}${does("/ignore", "Ignore")}</div>${details}</div>`;
}

/** The worst come first. What nobody has rated yet can be bad too, so it comes right after them. */
const SEVERITIES = ["critical", "high", null, "medium", "low"];

/** `advisories.js` knows no more about a report than this. */
function securityView({ repo, state, severity, since, url }, now) {
  const why = `${severity ? `Severity ${severity}` : "No severity yet"}, ${state === "triage" ? "in triage" : state}`;
  return { title: `Security report in ${repo}`, name: repo, url, repo, state, severity, since, why, meta: `${repo} · open for ${lasted(seconds(since), now)}` };
}

function securityRow({ title, name, url, why, meta, since }) {
  const details = inspect(title, why, { Repository: name, Since: since });
  return `<div class="row wait reports" id="report-${escape(url.split("/").pop())}"><span class="kind">${escape(why)}</span><a class="title" href="${escape(url)}">${escape(title)}</a><span class="meta">${escape(meta)}</span>${details}</div>`;
}

/** Reports that guichet can't read. GitHub's notification doesn't say which one it is about, or
 * whether it is still open. */
function reportsView(security, now) {
  if (!security.length) return null;
  const total = security.reduce((sum, { count }) => sum + count, 0);
  const newest = Math.max(...security.map(({ newest }) => seconds(newest)));
  const what = total === 1 ? "whether one is still open" : `which of ${number(total)} are still open`;
  return {
    why: "Security reports",
    title: `guichet can't see ${what}`,
    repos: security.map(({ repo, url, count, why }) => ({ repo, url, count, why: why ?? null })),
    meta: [`the newest ${ago(newest, now)}`, ...new Set(security.map(({ why }) => why).filter(Boolean))].join(" · "),
  };
}

function reportsRow({ why, title, repos, meta }) {
  const links = repos.map(({ repo, url, count }) => `<a href="${escape(url)}">${escape(repo)}</a> (${number(count)})`);
  return `<div class="row wait reports" id="reports"><span class="kind">${why}</span><span class="title">${escape(title)}</span><span class="meta">${links.join(", ")} · ${escape(meta)}</span></div>`;
}

// Keep each status section intact. Order a stack from its base, at the
// position of its first member in that section. Stack numbers are per repo.
function grouped(pulls) {
  const groups = new Map();
  for (const pull of pulls) {
    if (pull.release) continue;
    const key = pull.stack ? pull.name.split("#")[0].toLowerCase() + ":" + pull.stack.number : pull.name;
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(pull);
  }
  return [...groups.values()].flatMap((group) => group.sort((a, b) => a.stack.position - b.stack.position));
}

/** The lists without the pull requests that release a new version, and how many those are. */
function withoutReleases({ ready = [], ci = [], stuck = [], hidden = [], rest = [] } = {}) {
  const releases = [...ready, ...ci, ...stuck, ...hidden, ...rest].filter(({ release }) => release).length;
  const [others, running, halted, quiet, unready] = [ready, ci, stuck, hidden, rest].map(grouped);
  return { releases, ready: others, ci: running, stuck: halted, hidden: quiet, rest: unready };
}

function deploymentView({ repo, workflow, environment, commit, pull, since, url, run, note }, now) {
  const by = pull ? [`#${pull.number} ${pull.title}`] : [];
  const waits = `waiting for ${lasted(seconds(since), now)}`;
  const meta = [repo, ...by, `commit ${commit.slice(0, 7)}`, waits, ...(note ? [note] : [])].join(" · ");
  return { title: `${workflow} wants to deploy to ${environment}`, name: repo, repo, workflow, environment, commit, pull, since, url, run, note, meta, next: { label: note ? "Look" : "Approve", url } };
}

function deploymentRow({ title, repo, environment, run, meta, commit, pull, since, note, next }) {
  const details = inspect(title, "Waits for your approval", { Repository: repo, Pull: pull && `${repo}#${pull.number}`, Commit: commit, Since: since, Note: note });
  const id = `run-${run.split("/").pop()}-${encodeURIComponent(environment)}`;
  return `<div class="row" id="${escape(id)}"><a class="title" href="${escape(run)}">${escape(title)}</a><span class="meta">${escape(meta)}</span><a class="button" href="${escape(next.url)}" aria-label="${next.label}: ${escape(title)}">${next.label}</a>${details}</div>`;
}

/** The pull requests that have to be approved for this one, with those below it. */
const unapproved = ({ url, approved, below }) =>
  approved ? [] : [...below.filter((lower) => !lower.approved).map(({ url }) => url), url];

function readyView(pull, approvals, now) {
  const { name, url, title, state, updated, approved, auto_merge, report_current, check_counts, stack, onto, below, size } = pull;
  const parts = [name];
  if (size) parts.push(`+${number(size.additions)} −${number(size.deletions)}`);
  if (below.length) parts.push(`on top of #${below[0].number}`);
  else if (onto) parts.push(`goes into ${onto}`);
  if (approved) parts.push("approved");
  parts.push(ago(seconds(updated), now));
  const links = approvals.has(url) ? unapproved(pull) : [];
  const next = links.length > MOST_APPROVALS
    ? { label: "Approval page", url: approvals.list }
    : links.length
    ? { label: ["", "Approve", "Approve both"][links.length] ?? `Approve all ${links.length}`, url: approvals.confirm(links) }
    : { label: "Merge on GitHub", url };
  return { title, name, url, state, updated, approved, auto_merge, report_current, check_counts, stack, meta: parts.join(" · "), next };
}

export function githubIcon(url, name) {
  const label = "Open " + escape(name) + " on GitHub in a new tab";
  return `<a class="github" href="${escape(url)}" target="_blank" rel="noopener noreferrer" aria-label="${label}" title="${label}"><svg aria-hidden="true" viewBox="0 0 24 24" width="18" height="18" fill="currentColor"><path d="M12 .6a11.7 11.7 0 0 0-3.7 22.8c.6.1.8-.3.8-.6v-2.2c-3.3.7-4-1.4-4-1.4-.5-1.3-1.3-1.7-1.3-1.7-1.1-.7.1-.7.1-.7 1.2.1 1.8 1.2 1.8 1.2 1 1.8 2.7 1.3 3.4 1 .1-.7.4-1.3.8-1.6-2.6-.3-5.4-1.3-5.4-5.8 0-1.3.5-2.4 1.2-3.2-.1-.3-.5-1.5.1-3.1 0 0 1-.4 3.3 1.2a11.6 11.6 0 0 1 5.9 0c2.2-1.6 3.2-1.2 3.2-1.2.7 1.6.3 2.8.2 3.1.7.8 1.2 1.9 1.2 3.2 0 4.5-2.8 5.5-5.4 5.8.4.4.8 1.1.8 2.2v3.2c0 .3.2.7.8.6A11.7 11.7 0 0 0 12 .6Z"/></svg></a>`;
}

function checkBadge(counts) {
  if (!counts?.total) return "";
  const { total, running, failed } = counts;
  const done = total - running;
  const state = failed ? "failed" : running ? "pending" : "passed";
  const label = `${done} of ${total} checks finished, ${failed} failed, ${running} pending`;
  const mark = failed ? "×" : running ? "◷" : "✓";
  return `<span class="check-badge ${state}" role="img" data-done="${done}" data-total="${escape(total)}" aria-label="${escape(label)}" title="${escape(label)}"><b>${mark}</b> ${done}/${escape(total)}${failed ? " · " + escape(failed) + " failed" : ""}</span> `;
}

function shipLinks({ name, title, url, stack, report_current, check_counts }) {
  const report = report_current == null ? "" : report_current
    ? '<span class="report-tag">Agent report</span> '
    : '<span class="report-tag outdated">Outdated report</span> ';
  const badge = stack ? `<span class="layer">Stack #${escape(stack.number)} · ${escape(stack.position)}/${escape(stack.size)}</span> ` : "";
  return `<a class="title" href="/ship/${escape(name.replace("#", "/"))}">${checkBadge(check_counts)}${badge}${report}${escape(title)}</a>` + githubIcon(url, name);
}

const hidePull = (name, title) => form("/hide", "Hide", "pull", name, title);

function readyRow(pull) {
  const { title, name, meta, updated } = pull;
  const details = inspect(title, "Ready to merge", { Pull: name, Updated: updated });
  return `<div class="row" id="${pullId(name)}">${shipLinks(pull)}<span class="meta">${escape(meta)}</span>${hidePull(name, title)}${details}</div>`;
}

/** One that isn't ready, or that GitHub merges by itself, with all the reasons. */
const unreadyView = ({ name, url, title, state, why, updated, auto_merge, report_current, check_counts, stack, merges_itself }) =>
  ({ title, name, url, state, updated, auto_merge, report_current, check_counts, stack, merges_itself, why, meta: [name, ...why].join(" · ") });

/** What the line says that the others are behind. */
function restText(rest) {
  const merging = rest.filter(({ merges_itself }) => merges_itself).length;
  const which = !merging
    ? "not ready yet"
    : merging < rest.length
    ? `not ready yet, or merging by ${merging === 1 ? "itself" : "themselves"}`
    : `merging by ${merging === 1 ? "itself" : "themselves"}`;
  return `${count(rest.length, "other pull request")} of yours, ${which}`;
}

function ciRow(pull) {
  const { name, title, why, meta, updated } = pull;
  return `<div class="row" id="${pullId(name)}">${shipLinks(pull)}<span class="meta">${escape(meta)}</span>${hidePull(name, title)}${inspect(title, "Only CI is left", { Pull: name, Updated: updated, Reason: why.join(", ") })}</div>`;
}

function stuckView({ name, url, title, state, why, updated, auto_merge, report_current, check_counts, stack }, now) {
  return { title, name, url, state, updated, auto_merge, report_current, check_counts, stack, why: `${why.join(", ")}, and nobody has worked on it for ${lasted(seconds(updated), now)}` };
}

function stuckRow(pull) {
  const { name, title, why, updated } = pull;
  return `<div class="row" id="${pullId(name)}">${shipLinks(pull)}<span class="meta">${escape(name)} · <span class="bad">${escape(why)}</span></span>${hidePull(name, title)}${inspect(title, "Stuck", { Pull: name, Updated: updated, Reason: why })}</div>`;
}

const pullId = (name) => `pr-${escape(name)}`;

/** The large button: approve what can be approved, as far as it fits. */
function approveAll(ready, approvals) {
  const [links, wanted] = [new Set(), new Set()];
  for (const pull of ready) {
    if (!approvals.has(pull.url)) continue;
    const all = unapproved(pull);
    all.forEach((link) => wanted.add(link));
    // Never one without what is below it.
    const more = all.filter((link) => !links.has(link));
    if (links.size + more.length <= MOST_APPROVALS) more.forEach((link) => links.add(link));
  }
  if (links.size < 2) return null;
  const isAll = links.size === ready.length && ready.every(({ url }) => links.has(url));
  const which = links.size < wanted.size ? `${links.size} of ${number(wanted.size)}` : `${isAll ? "all" : "these"} ${links.size}`;
  return {
    label: `Look at ${which} and approve`,
    url: approvals.confirm([...links]),
    note: `Opens the approval page. It needs ${approvals.needs} and your passkey.`,
  };
}

/** A list. Everything from row `more.from` on is behind a line that says how many there are. */
function listView(rows, shown, text) {
  const total = rows.length;
  // One or two more take no more room than that line.
  if (total <= shown + 2) return { count: total, rows, more: null };
  return { count: total, rows, more: { from: shown, text: text(total - shown) } };
}

function listRows(id, { rows, more }, row) {
  const html = (some) => some.map(row).join("");
  if (!more) return html(rows);
  return `${html(rows.slice(0, more.from))}${fold(`more-${id}`, more.text, html(rows.slice(more.from)))}`;
}

const fold = (id, summary, body, open = false) =>
  `<details class="fold" id="${id}"${open ? " open" : ""}><summary>${summary}</summary>${body}</details>`;

const list = (rows, key) => `<ul class="day">${rows.map((row, i) => {
  const id = key?.(i);
  return `<li${id ? ` id="${escape(id)}"` : ""}>${row}</li>`;
}).join("")}</ul>`;

/** What the independent check found, in a few words. */
function found({ missing, late, unread }) {
  const parts = [`${missing ? number(missing) : "nothing"} missing`];
  if (late) parts.push(`${number(late)} late`);
  if (unread) parts.push(`${number(unread)} not checked`);
  return parts.join(", ");
}

/** How guichet knows that nothing is missing. */
function proof(row, now, time, releases, others) {
  const { status, longest_without_comparison } = row.report ? JSON.parse(row.report) : {};
  const facts = [];
  const fact = (text, bad = false) => facts.push({ text, bad });
  let overdue = false;
  if (status?.list) {
    const { list, saved, gaps, first_check, comparison } = status;
    const missing = list.counted - list.saved;
    fact(
      `GitHub lists ${count(list.counted, "thread")}, and ${missing ? `${number(missing)} of them aren't saved` : "all of them are saved"}. It was read completely ${ago(seconds(list.at), now)}`,
    );
    fact(
      `${count(saved.arrivals, "update")} of ${count(saved.threads, "thread")} are saved. GitHub doesn't list ${number(saved.unlisted)} of the threads anymore, and guichet doesn't know what ${number(saved.unrecognized)} are about`,
    );
    if (!gaps.length) fact(`No gaps since ${time(first_check)}`);
    for (const gap of gaps) {
      const note = !gap.covered
        ? "not covered"
        : gap.removed
          ? "covered, but threads left the list in it"
          : "covered; a thread marked done in it may not show";
      fact(`Gap from ${time(gap.from)} to ${time(gap.to)}: ${note}`);
    }
    // A report from before there was one doesn't have it.
    const compared = comparison && seconds(comparison.at);
    overdue = Boolean(comparison) && now - compared > longest_without_comparison;
    fact(
      comparison
        ? `A second, separate check found ${found(comparison)} ${ago(compared, now)}${overdue ? ". It is overdue" : ""}`
        : "There is no result of a second, separate check",
    );
  }
  fact(row.last_check ? `The last successful check was ${ago(row.last_check, now)}` : "No check was successful yet");
  if (row.error) fact(`The latest check failed: ${row.error}`, true);
  fact("guichet can't find your own pull requests in private repositories");
  if (releases) fact(`${count(releases, "release pull request")} of yours ${releases === 1 ? "isn't" : "aren't"} listed`);
  if (others) fact(`${count(others, "waiting deployment")} ${others === 1 ? "isn't" : "aren't"} listed, because you can't approve ${others === 1 ? "it" : "them"} as far as guichet can tell`);
  return { facts, overdue };
}

/** "At least 1 deployment to approve, 5 waiting for you, 2 ready to merge, 3 with only CI left and 1 stuck". `link` can lead to the lists. */
function headline({ failures, deployments, security, waiting, ready, ci, stuck, sure, blind }, link = (text) => text) {
  const parts = [
    [deployments.count, `${deployments.count === 1 ? "deployment" : "deployments"} to approve`, "deployments"],
    [failures.count, `${failures.count === 1 ? "failed workflow" : "failed workflows"} on main`, "failures"],
    [security.count, `open security ${security.count === 1 ? "report" : "reports"}`, "security"],
    [waiting.count, "waiting for you", "waiting"],
    [ready.count, "ready to merge", "ready"],
    [ci.count, "with only CI left", "ci"],
    [stuck.count, "stuck", "stuck"],
  ]
    .filter(([n]) => n)
    .map(([n, text, id]) => link(`${number(n)} ${text}`, id));
  if (!parts.length) {
    if (!sure) return "guichet can't say if anything needs you";
    return blind ? "Nothing needs you that guichet can see" : "Nothing needs you";
  }
  const last = parts.pop();
  return `${sure ? "" : "At least "}${parts.length ? `${parts.join(", ")} and ` : ""}${last}`;
}

/**
 * All that the page says, as plain text: what is listed, in which order and why. Text from
 * GitHub isn't escaped in it.
 */
export function view(row, now, timeZone, settings = {}) {
  const time = (text) =>
    new Date(text).toLocaleString("en", { timeZone, dateStyle: "medium", timeStyle: "short" });
  const approvals = approvalPage(settings.APPROVALS);
  const missed = doubts(row, now);
  const unsure = [...missed, ...holes(row, now)];
  const sure = !unsure.length;
  const { items: listed = [], behind = 0, unseen = [], security = [], ignored = [] } = row.waiting ?? {};
  // Without an answer about them, nothing is known about any.
  const { open: reported = [], unread = security, read = 0, at: readAt } = row.advisories ?? {};
  const worst = ({ severity }) => SEVERITIES.includes(severity) ? SEVERITIES.indexOf(severity) : SEVERITIES.length;
  const reports = reported.toSorted((a, b) => worst(a) - worst(b) || seconds(a.since) - seconds(b.since));
  // What is done is only there for Undo.
  const [items, done] = [listed.filter(({ done }) => !done), listed.filter(({ done }) => done)];
  // The user releases when they choose, so a release never needs them here.
  const { releases, ready, ci, stuck, hidden, rest } = withoutReleases(row.pulls);
  const work = row.work ?? [];

  const isFirst = !row.report || behind >= FIRST_START;
  const more = (n) => `${number(n)} more`;
  const oldest = Math.min(...items.map(({ since }) => seconds(since)));
  const { waiting: deploys = [], others = 0 } = row.deploys ?? {};
  const lists = {
    failures: listView((row.failures ?? []).map(({ repo, name, run, attempt, updated }) => ({
      title: name, name: repo, runId: run, attempt, updated,
      url: `https://github.com/${repo}/actions/runs/${run}/attempts/${attempt}`,
      meta: `${repo} · main · ${ago(updated, now)}`,
    })), ROWS.failures, more),
    deployments: listView(deploys.map((deployment) => deploymentView(deployment, now)), ROWS.deployments, more),
    security: listView(reports.map((report) => securityView(report, now)), ROWS.security, more),
    waiting: {
      reports: reportsView(unread, now),
      ...listView(
        items.map((item) => waitingView(item, now)),
        ROWS.waiting,
        (n) => `${more(n)}, the oldest from ${ago(oldest, now)}`,
      ),
    },
    ready: {
      ...listView(ready.map((pull) => readyView(pull, approvals, now)), ROWS.ready, more),
      approve: approveAll(ready, approvals),
    },
    ci: listView(ci.map(unreadyView), ROWS.ci, more),
    stuck: listView(stuck.map((pull) => stuckView(pull, now)), ROWS.stuck, more),
  };
  const isEmpty = !lists.failures.count && !lists.deployments.count && !lists.security.count && !lists.waiting.count && !lists.ready.count && !lists.ci.count && !lists.stuck.count;
  const { facts, overdue } = proof(row, now, time, releases, others);
  if (read) facts.push({ text: `guichet read the security reports of ${count(read, "repository", "repositories")} ${ago(seconds(readAt), now)}. It only looks where a notification about one came from`, bad: false });
  const said = { sure, blind: unseen.length + unread.length > 0, ...lists };
  return {
    at: new Date(now * 1000).toISOString(),
    time: time(now * 1000),
    headline: headline(said),
    state: sure
      ? `Nothing missed, ${ago(row.last_check, now)}`
      : row.last_check
        ? `Last check ${ago(row.last_check, now)}`
        : "No check yet",
    doubt: sure ? null : { title: isFirst ? "Not complete yet" : "Something may be missing here", reasons: unsure },
    problems: [approvals.problem, deploymentSite(settings.DEPLOYMENTS).problem, stuckHours(settings.STUCK_HOURS).problem].filter(Boolean),
    ...said,
    unseen: unseen.length
      ? {
          text: `${number(unseen.length)} that guichet can't look into`,
          note: "guichet doesn't know if someone waits for you there. If you give its GitHub App more access, it looks again within 6 hours, or at once if GitHub sends it events.",
          rows: unseen.map(({ name, url, title, why }) => ({ title: title ?? name, name, url, why: why ?? null, meta: why ? `${name} · ${why}` : name })),
        }
      : null,
    hidden: hidden.length
      ? {
          text: `${count(hidden.length, "pull request")} of yours hidden`,
          note: "They stay hidden until another person writes there. Whoever does is waiting for you, as usual.",
          rows: hidden.map(({ name, url, title, state, why, updated, auto_merge, report_current, check_counts, stack, hidden: since }) => ({ title, name, url, state, updated, auto_merge, report_current, check_counts, stack, why, since, meta: [name, ...why, `hidden ${ago(seconds(since), now)}`].join(" · ") })),
        }
      : null,
    rest: rest.length
      ? {
          text: restText(rest),
          rows: rest.map(unreadyView),
          approvals: approvals.list ?? null,
        }
      : null,
    work: work.length
      ? {
          text: `${number(work.length)} being worked on`,
          open: isEmpty,
          rows: work.map(({ name, url, by, since }) => ({
            title: name,
            name,
            url,
            by,
            since,
            meta: `${by.agent}, started ${ago(seconds(since), now)}${by.session && ` · ${by.session}`}`,
          })),
        }
      : null,
    done: done.length
      ? {
          text: `${number(done.length)} just taken off the list`,
          note: "Each is here for 10 minutes. It is back on the list if someone writes there again.",
          rows: done.map(({ id, name, url, title, by, since }) => ({ id, title: title ?? name, name, url, by, since, meta: `${name} · ${by}, ${ago(seconds(since), now)}` })),
        }
      : null,
    ignored: ignored.length
      ? {
          text: `${number(ignored.length)} ignored`,
          note: "They aren't listed as waiting for you, whoever writes there.",
          rows: ignored.map(({ id, name, url, title, since }) => ({ id, title: title ?? name, name, url, since, meta: `${name} · ignored ${ago(seconds(since), now)}` })),
        }
      : null,
    proof: { overdue, facts },
  };
}

export function render(row, now, timeZone, nonce, settings = {}) {
  // Legacy approval links are still part of the CLI response.
  const seen = view(row, now, timeZone, { ...settings, APPROVALS: undefined });
  const { failures, deployments, security, waiting, ready, ci, stuck, unseen, hidden, rest, work, done, ignored, proof } = seen;
  const paragraphs = (texts) => texts.map((text) => `<p>${escape(text)}</p>`).join("");
  const doubt = seen.doubt
    ? `<div class="doubt" id="doubt" role="status"><b>${seen.doubt.title}</b>${paragraphs(seen.doubt.reasons)}<p><a href="${NOTIFICATIONS}">Look at GitHub's own list</a></p></div>`
    : "";
  const wrong = seen.problems.length
    ? `<div class="doubt" id="settings"><b>A setting is wrong</b>${paragraphs(seen.problems)}</div>`
    : "";

  const section = (id, name, body) => (body ? `<section id="s-${id}"><h2 id="${id}">${name}</h2>${body}</section>` : "");
  const deploys = listRows("deployments", deployments, deploymentRow);
  const failed = listRows("failures", failures, ({ runId, url, title, meta, name, attempt }) => {
    const details = inspect(title, "Failed on main", { Repository: name, Run: String(runId), Attempt: String(attempt) });
    return `<div class="row" id="failure-${runId}"><a class="title" href="${escape(url)}">${escape(title)}</a><span class="meta">${escape(meta)}</span>${details}</div>`;
  });
  const reported = listRows("security", security, securityRow);
  const waits = (waiting.reports ? reportsRow(waiting.reports) : "") + listRows("waiting", waiting, waitingRow);
  const merge = listRows("ready", ready, readyRow);
  const running = listRows("ci", ci, ciRow);
  const halted = listRows("stuck", stuck, stuckRow);

  const links = (rows) =>
    rows.map(({ url, title, meta }) => `<a href="${escape(url)}">${escape(title)}</a><br><span class="meta">${escape(meta)}</span>`);
  let unknown = "";
  const pullLinks = (pull) => shipLinks(pull) + `<span class="meta">${escape(pull.meta)}</span>`;
  const undoable = (id, { text, note, rows }, path, label, field = "item", key = "id") => {
    const titles = field === "pull" ? rows.map(pullLinks) : links(rows);
    const items = titles.map((link, i) => link + form(path, label, field, rows[i][key], rows[i].title));
    return fold(id, text, `<p class="note">${note}</p>${list(items)}`);
  };
  const removed = done ? undoable("done", done, "/undo", "Undo") : "";
  const muted = ignored ? undoable("ignored", ignored, "/unignore", "Stop ignoring") : "";
  const quiet = hidden ? undoable("hidden", hidden, "/unhide", "Show again", "pull", "name") : "";
  let pending = "";
  if (unseen) unknown = fold("unseen", unseen.text, `<p class="note">${unseen.note}</p>${list(links(unseen.rows))}`);
  if (rest) {
    const rows = rest.rows.map((row) => {
      const { name, title, why, updated, merges_itself } = row;
      return pullLinks(row) + hidePull(name, title) + inspect(title, merges_itself ? "Merges by itself" : "Not ready", { Pull: name, Updated: updated, Reason: why.join(", ") });
    });
    pending = fold("rest", rest.text, list(rows, (i) => rest.rows[i] && `pr-${rest.rows[i].name}`));
  }
  const agents = work ? fold("work", work.text, list(links(work.rows).map((link, i) => {
    const { name, by, since } = work.rows[i];
    return link + inspect(name, "Claimed", { Item: name, Agent: by.agent, Session: by.session, Since: since });
  }), (i) => `claim-${work.rows[i].name}`), work.open) : `<p class="empty" id="work">Nothing is being worked on.</p>`;
  const facts = proof.facts.map(({ text, bad }) => (bad ? `<span class="bad">${escape(text)}</span>` : escape(text)));
  const checks = fold("proof", `How guichet checks that nothing is missing${proof.overdue ? `. <span class="bad">One check is overdue</span>` : ""}`, list(facts));

  const old = `<div class="doubt" id="old" role="status" hidden><b>This page is old</b><p>It is from ${escape(seen.time)} and couldn't be updated. What changed after that isn't here.</p><p><a href="/">Load it again</a></p></div>`;
  const linked = headline(seen, (text, id) => `<a href="#${id}">${text}</a>`);
  const tab = (id, label, total, path) =>
    `<a href="#${id}"><svg aria-hidden="true" viewBox="0 0 24 24"><path d="${path}"/></svg>${label}<span>${number(total)}</span></a>`;
  const nav = `<nav aria-label="Work">${tab("inbox", "Inbox", deployments.count + failures.count + security.count + waiting.count, "M3 13l3-9h12l3 9v7H3z M3 13h5l2 3h4l2-3h5")}${tab("ship", "Ship", ready.count + ci.count + stuck.count + (rest?.rows.length ?? 0), "M6 6v12 M18 18v-8q0-5-5-5h-2m3-3-3 3 3 3 M4 5a2 2 0 1 0 4 0 2 2 0 1 0-4 0 M4 19a2 2 0 1 0 4 0 2 2 0 1 0-4 0 M16 19a2 2 0 1 0 4 0 2 2 0 1 0-4 0")}${tab("agents", "Agents", work?.rows.length ?? 0, "M4 7h16v13H4z M12 3v4 M9 12v2m6-2v2 M1 11v5m22-5v5")}</nav>`;
  const empty = (text) => `<p class="empty">${seen.sure ? text : "No results yet. Coverage is incomplete."}</p>`;
  const inbox = `<div id="inbox">${section("deployments", "Deployments to approve", deploys)}${section("failures", "Failed workflows on main", failed)}${section("security", "Open security reports", reported)}${section("waiting", "Waiting for you", waits) || (deploys || failed || reported ? "" : empty("No visible items waiting for you."))}</div>`;
  const ship = `<div id="ship">${section("ready", "Ready to merge", merge)}${section("ci", "Only CI is left", running)}${section("stuck", "Stuck", halted)}${pending || quiet || merge || running || halted ? "" : empty("No visible pull requests.")}</div>`;
  const claims = `<div id="agents"><h2>Agent claims</h2>${agents}<p class="note">guichet can't see whether a session still runs. If you have answered and no pull request linked there is open, a claim ends after a quiet day. An agent that goes on can start again.</p></div>`;
  return whole(
    seen.headline,
    nonce,
    `<header class="top"><b>${BRAND_MARK}guichet</b>${nav}<span id="state">${seen.state}</span></header>${old}${doubt}${wrong}` +
    `<div class="bar"><h1 id="headline">${linked}</h1><div class="links"><a class="button" href="/activity">Repository activity</a><a class="button" href="/sync">Feed sync</a><a class="button" href="/preview/report">View sample report</a></div><input id="filter" type="search" placeholder="Filter this view   /" aria-label="Filter this view"></div>` +
    `<div class="desk"><div id="lists">${inbox}${ship}${removed}${unknown}${pending}${quiet}${claims}${muted}<p id="no-results" class="empty" hidden>No matches in this view.</p></div>` +
    `<aside id="detail" aria-label="Item details" hidden></aside></div>${checks}` +
    `<footer><kbd>J</kbd> <kbd>K</kbd> Navigate　<kbd>Enter</kbd> Open　<kbd>/</kbd> Filter　<kbd>Esc</kbd> Clear</footer>`,
  );
}

export function renderError(error, now, timeZone, nonce) {
  const time = new Date(now * 1000).toLocaleString("en", { timeZone, dateStyle: "medium", timeStyle: "medium" });
  return whole(
    "guichet can't show your lists",
    nonce,
    `<div class="top"><b>${BRAND_MARK}guichet</b></div><h1 id="headline">guichet can't show your lists</h1><p>Nothing that was saved is lost, but this page doesn't know what needs you.</p><div class="buttons"><a class="button main" href="/">Try again</a><a class="button" href="${NOTIFICATIONS}">Look at GitHub's own list</a></div>${fold("why", "What exactly failed", `<p class="meta">${escape(error)}, at ${escape(time)}</p>`)}`,
  );
}

export function whole(title, nonce, body, live = true) {
  return `<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<link rel="icon" type="image/svg+xml" href="/favicon.svg">
<title>${title} · guichet</title>
<style nonce="${nonce}">${STYLE}</style>
${live ? '<script type="module" src="/live.js"></script>' : ""}
${live ? '<noscript><meta http-equiv="refresh" content="60"></noscript>' : ""}
<body><main class="wrap" id="page">${body}</main></body>
</html>
`;
}

const seconds = (time) => Date.parse(time) / 1000;

function ago(then, now) {
  const secs = Math.max(0, Math.floor(now - then));
  if (secs < 60) return "just now";
  if (secs < 3600) return `${Math.floor(secs / 60)} min ago`;
  if (secs < 86400) return `${Math.floor(secs / 3600)} h ago`;
  return `${count(Math.floor(secs / 86400), "day")} ago`;
}

/** The same for how long something has lasted. */
const lasted = (since, now) => ago(since, now).replace(/^just now$/, "less than a minute").replace(/ ago$/, "");

function number(n) {
  return n.toLocaleString("en");
}

function count(n, unit, units = `${unit}s`) {
  return `${number(n)} ${n === 1 ? unit : units}`;
}

export function escape(text) {
  return String(text).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}
