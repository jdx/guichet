// guichet's page: what needs the user, from facts alone. `live.js` keeps it up to date in
// the browser.
//
// guichet writes a report after every complete read of GitHub's list; the page adds what
// only the time of reading can tell. It must never say that nothing is missing, or that
// nothing needs the user, while that isn't sure.

import { STYLE } from "./style.js";

const NOTIFICATIONS = "https://github.com/notifications";
/** So many pull requests fit in one confirmation of `guichet-approve`. */
const MOST_APPROVALS = 50;
/** So many rows of a list are shown. The others are behind a line with their number. */
const ROWS = { waiting: 6, ready: 7, stuck: 6 };
/** With more to look at, guichet has just started, and not just fallen behind. */
const FIRST_START = 100;
/**
 * About so many items does the Worker look at in an hour: half of what it may use of GitHub's
 * hourly limit, with almost two requests for each.
 */
const LOOKS_AN_HOUR = 900;

/**
 * `row` is what `Store::page` in `guichet-store` returns, and `settings` has the ones
 * that `approvalPage` and `stuckHours` read.
 */
export function page(row, timeZone, settings, now = Date.now() / 1000) {
  const nonce = crypto.randomUUID();
  return respond(200, nonce, render(row, now, timeZone, nonce, settings));
}

/** For when the lists can't be read. `error` is for whoever signed in. */
export function errorPage(error, timeZone, now = Date.now() / 1000) {
  const nonce = crypto.randomUUID();
  return respond(500, nonce, renderError(error, now, timeZone, nonce));
}

function respond(status, nonce, html) {
  return new Response(html, {
    status,
    headers: {
      "content-type": "text/html; charset=utf-8",
      "cache-control": "no-store",
      "content-security-policy": `default-src 'none'; style-src 'nonce-${nonce}'; script-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'`,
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
  return found;
}

/**
 * Where pull requests are approved, from a setting such as
 * `https://machine.example.ts.net example/widget example/gadget`: the address of
 * `guichet-approve`, and the repositories it is for. guichet only links there.
 *
 * With `cloudflare` between them, it is the one for Cloudflare, which has no list. The word
 * was `single` when that one took one pull request at a time.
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
    list: hosted ? undefined : `${url.origin}/`,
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

function waitingRow(item, now) {
  const { id, done, name, url, title, by, since } = item;
  const text = escape(title ?? name);
  const form = (path, label) =>
    `<form method="post" action="${path}"><input type="hidden" name="item" value="${escape(id)}"><input type="hidden" name="until" value="${seconds(since)}"><button aria-label="${label}: ${text}">${label}</button></form>`;
  if (done) {
    return `<div class="row gone" id="w${escape(id)}"><span>Taken off the list: ${text}</span>${form("/undo", "Undo")}</div>`;
  }
  return `<div class="row wait" id="w${escape(id)}"><span class="kind">${kind(item)}</span><a class="title" href="${escape(url)}">${text}</a><span class="meta">${escape(name)} · ${escape(by)}, ${ago(seconds(since), now)}</span>${form("/nothing-to-do", "Nothing to do")}</div>`;
}

/** GitHub's notification doesn't say which report it is about, or whether it is still open. */
function reportsRow(security, now) {
  const total = security.reduce((sum, { count }) => sum + count, 0);
  const newest = Math.max(...security.map(({ newest }) => seconds(newest)));
  const links = security.map(({ repo, url, count }) => `<a href="${escape(url)}">${escape(repo)}</a> (${number(count)})`);
  const what = total === 1 ? "whether one is still open" : `which of ${number(total)} are still open`;
  return `<div class="row wait reports" id="reports"><span class="kind">Security reports</span><span class="title">guichet can't see ${what}</span><span class="meta">${links.join(", ")} · the newest ${ago(newest, now)}</span></div>`;
}

/** The pull requests that have to be approved for this one, with those below it. */
const unapproved = ({ url, approved, below }) =>
  approved ? [] : [...below.filter((lower) => !lower.approved).map(({ url }) => url), url];

function readyRow(pull, approvals, now) {
  const { name, url, title, updated, approved, onto, below, size, release } = pull;
  const parts = [escape(name)];
  if (size) parts.push(`+${number(size.additions)} −${number(size.deletions)}`);
  if (release) parts.push("release");
  if (below.length) parts.push(`on top of #${below[0].number}`);
  else if (onto) parts.push(`goes into ${escape(onto)}`);
  if (approved) parts.push("approved");
  parts.push(ago(seconds(updated), now));
  const links = approvals.has(url) ? unapproved(pull) : [];
  const label = ["", "Approve", "Approve both"][links.length] ?? `Approve all ${links.length}`;
  const button = links.length > MOST_APPROVALS && !approvals.list
    ? `<a class="button" href="${escape(url)}" aria-label="Open on GitHub: ${escape(title)}">Open on GitHub</a>`
    : links.length > MOST_APPROVALS
    ? `<a class="button" href="${escape(approvals.list)}" aria-label="Approval page: ${escape(title)}">Approval page</a>`
    : links.length
    ? `<a class="button" href="${escape(approvals.confirm(links))}" aria-label="${label}: ${escape(title)}">${label}</a>`
    : `<a class="button" href="${escape(url)}" aria-label="Merge on GitHub: ${escape(title)}">Merge on GitHub</a>`;
  return `<div class="row" id="${pullId(name)}"><a class="title" href="${escape(url)}">${escape(title)}</a><span class="meta">${parts.join(" · ")}</span>${button}</div>`;
}

function stuckRow({ name, url, title, why, updated }, now) {
  const since = ago(seconds(updated), now).replace(/ ago$/, "");
  return `<div class="row" id="${pullId(name)}"><a class="title" href="${escape(url)}">${escape(title)}</a><span class="meta">${escape(name)} · <span class="bad">${escape(why.join(", "))}, and nobody has worked on it for ${since}</span></span></div>`;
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
  if (links.size < 2) return "";
  const isAll = links.size === ready.length && ready.every(({ url }) => links.has(url));
  const which = links.size < wanted.size ? `${links.size} of ${number(wanted.size)}` : `${isAll ? "all" : "these"} ${links.size}`;
  return `<a class="button main all" href="${escape(approvals.confirm([...links]))}">Look at ${which} and approve</a><p class="note">Opens the approval page. It needs ${approvals.needs} and your passkey.</p>`;
}

/** Everything after the first `shown` rows is behind a line that says how many there are. */
function folded(id, rows, shown, text) {
  // One or two more take no more room than that line.
  const counted = rows.filter(({ done }) => !done).length;
  if (counted <= shown + 2) return rows.map(({ html }) => html).join("");
  let left = shown;
  const at = rows.findIndex(({ done }) => !done && left-- === 0);
  const html = (some) => some.map(({ html }) => html).join("");
  return `${html(rows.slice(0, at))}${fold(`more-${id}`, text(counted - shown), html(rows.slice(at)))}`;
}

const fold = (id, summary, body, open = false) =>
  `<details class="fold" id="${id}"${open ? " open" : ""}><summary>${summary}</summary>${body}</details>`;

const list = (rows) => `<ul class="day">${rows.map((row) => `<li>${row}</li>`).join("")}</ul>`;

/** What the independent check found, in a few words. */
function found({ missing, late, unread }) {
  const parts = [`${missing ? number(missing) : "nothing"} missing`];
  if (late) parts.push(`${number(late)} late`);
  if (unread) parts.push(`${number(unread)} not checked`);
  return parts.join(", ");
}

/** How guichet knows that nothing is missing. */
function proof(row, now, time) {
  const { status, longest_without_comparison } = row.report ? JSON.parse(row.report) : {};
  const facts = [];
  let overdue = false;
  if (status?.list) {
    const { list, saved, gaps, first_check, comparison } = status;
    const missing = list.counted - list.saved;
    facts.push(
      `GitHub lists ${count(list.counted, "thread")}, and ${missing ? `${number(missing)} of them aren't saved` : "all of them are saved"}. It was read completely ${ago(seconds(list.at), now)}`,
      `${count(saved.arrivals, "update")} of ${count(saved.threads, "thread")} are saved. GitHub doesn't list ${number(saved.unlisted)} of the threads anymore, and guichet doesn't know what ${number(saved.unrecognized)} are about`,
    );
    if (!gaps.length) facts.push(`No gaps since ${time(first_check)}`);
    for (const gap of gaps) {
      const note = !gap.covered
        ? "not covered"
        : gap.removed
          ? "covered, but threads left the list in it"
          : "covered; a thread marked done in it may not show";
      facts.push(`Gap from ${time(gap.from)} to ${time(gap.to)}: ${note}`);
    }
    // A report from before there was one doesn't have it.
    const compared = comparison && seconds(comparison.at);
    overdue = Boolean(comparison) && now - compared > longest_without_comparison;
    facts.push(
      comparison
        ? `A second, separate check found ${found(comparison)} ${ago(compared, now)}${overdue ? ". It is overdue" : ""}`
        : "The second, separate check hasn't run yet",
    );
  }
  facts.push(row.last_check ? `The last successful check was ${ago(row.last_check, now)}` : "No check was successful yet");
  if (row.error) facts.push(`<span class="bad">The latest check failed: ${escape(row.error)}</span>`);
  facts.push("guichet can't see your pull requests in private repositories");
  return { facts, overdue };
}

/** "At least 5 waiting for you, 2 ready to merge and 1 stuck", with links to the lists. */
function headline(counts, isSure, isBlind) {
  const parts = counts.filter(([n]) => n).map(([n, text, id]) => [`${number(n)} ${text}`, id]);
  if (!parts.length) {
    if (!isSure) return ["guichet can't say if anything needs you"];
    return [isBlind ? "Nothing needs you that guichet can see" : "Nothing needs you"];
  }
  const start = isSure ? "" : "At least ";
  const join = (texts) => {
    const last = texts.pop();
    return `${start}${texts.length ? `${texts.join(", ")} and ` : ""}${last}`;
  };
  return [join(parts.map(([text]) => text)), join(parts.map(([text, id]) => `<a href="#${id}">${text}</a>`))];
}

export function render(row, now, timeZone, nonce, settings = {}) {
  const time = (text) =>
    new Date(text).toLocaleString("en", { timeZone, dateStyle: "medium", timeStyle: "short" });
  const approvals = approvalPage(settings.APPROVALS);
  const missed = doubts(row, now);
  const unsure = [...missed, ...holes(row, now)];
  const { items = [], behind = 0, unseen = [], security = [] } = row.waiting ?? {};
  const { ready = [], stuck = [], rest = [] } = row.pulls ?? {};
  const work = row.work ?? [];

  const waits = items.filter(({ done }) => !done);
  const [title, linked = title] = headline(
    [
      [waits.length, "waiting for you", "waiting"],
      [ready.length, "ready to merge", "ready"],
      [stuck.length, "stuck", "stuck"],
    ],
    !unsure.length,
    unseen.length + security.length > 0,
  );
  const isFirst = !row.report || behind >= FIRST_START;
  const doubt = unsure.length
    ? `<div class="doubt" id="doubt" role="status"><b>${isFirst ? "Not complete yet" : "Something may be missing here"}</b>${unsure.map((why) => `<p>${escape(why)}</p>`).join("")}<p><a href="${NOTIFICATIONS}">Look at GitHub's own list</a></p></div>`
    : "";
  const problems = [approvals.problem, stuckHours(settings.STUCK_HOURS).problem].filter(Boolean);
  const wrong = problems.length
    ? `<div class="doubt" id="settings"><b>A setting is wrong</b>${problems.map((why) => `<p>${escape(why)}</p>`).join("")}</div>`
    : "";
  const state = !unsure.length
    ? `Nothing missed, ${ago(row.last_check, now)}`
    : row.last_check
      ? `Last check ${ago(row.last_check, now)}`
      : "No check yet";

  const more = (n) => `${number(n)} more`;
  const oldest = Math.min(...waits.map(({ since }) => seconds(since)));
  const waiting = folded(
    "waiting",
    items.map((item) => ({ done: item.done, html: waitingRow(item, now) })),
    ROWS.waiting,
    (n) => `${more(n)}, the oldest from ${ago(oldest, now)}`,
  );
  const reports = security.length ? reportsRow(security, now) : "";
  const section = (id, name, body) => (body ? `<section id="s-${id}"><h2 id="${id}">${name}</h2>${body}</section>` : "");
  const rows = (pulls, row) => pulls.map((pull) => ({ html: row(pull) }));
  const merge = folded("ready", rows(ready, (pull) => readyRow(pull, approvals, now)), ROWS.ready, more);
  const halted = folded("stuck", rows(stuck, (pull) => stuckRow(pull, now)), ROWS.stuck, more);

  const link = ({ name, url, title }) => `<a href="${escape(url)}">${escape(title ?? name)}</a>`;
  const meta = (text) => `<br><span class="meta">${text}</span>`;
  const folds = [];
  if (unseen.length) {
    const rows = unseen.map((item) => link(item) + meta(escape(item.name)));
    folds.push(fold("unseen", `${number(unseen.length)} that guichet can't look into`, `<p class="note">They are in private repositories or gone, so guichet doesn't know if someone waits for you there.</p>${list(rows)}`));
  }
  if (rest.length) {
    const rows = rest.map((pull) => link(pull) + meta([pull.name, ...pull.why].map(escape).join(" · ")));
    if (approvals.list) rows.push(`<a href="${escape(approvals.list)}">Everything on the approval page</a>`);
    folds.push(fold("rest", `${count(rest.length, "other pull request")} of yours, not ready yet`, list(rows)));
  }
  if (work.length) {
    const rows = work.map(({ name, url, by, since }) =>
      link({ name, url }) + meta(`${escape(by.agent)}, started ${ago(seconds(since), now)}${by.session && ` · ${escape(by.session)}`}`),
    );
    const isEmpty = !waits.length && !ready.length && !stuck.length;
    folds.push(fold("work", `${number(work.length)} being worked on`, list(rows), isEmpty));
  } else {
    folds.push(`<p class="note" id="work">Nothing is being worked on.</p>`);
  }
  const { facts, overdue } = proof(row, now, time);
  folds.push(
    fold("proof", `How guichet checks that nothing is missing${overdue ? `. <span class="bad">One check is overdue</span>` : ""}`, list(facts)),
  );

  const old = `<div class="doubt" id="old" role="status" hidden><b>This page is old</b><p>It is from ${escape(time(now * 1000))} and couldn't be updated. What changed after that isn't here.</p><p><a href="/">Load it again</a></p></div>`;
  return whole(
    title,
    nonce,
    `<div class="top"><b>guichet</b><span id="state">${state}</span></div>${old}${doubt}${wrong}<h1 id="headline">${linked}</h1><div class="cols" id="lists"><div class="waiting" id="left">${section("waiting", "Waiting for you", reports + waiting)}</div><div class="pulls" id="right">${section("ready", "Ready to merge", merge && merge + approveAll(ready, approvals))}${section("stuck", "Stuck", halted)}</div><div id="rest-of-it">${folds.join("")}</div></div>`,
  );
}

export function renderError(error, now, timeZone, nonce) {
  const time = new Date(now * 1000).toLocaleString("en", { timeZone, dateStyle: "medium", timeStyle: "medium" });
  return whole(
    "guichet can't show your lists",
    nonce,
    `<div class="top"><b>guichet</b></div><h1 id="headline">guichet can't show your lists</h1><p>Nothing that was saved is lost, but this page doesn't know what needs you.</p><div class="buttons"><a class="button main" href="/">Try again</a><a class="button" href="${NOTIFICATIONS}">Look at GitHub's own list</a></div>${fold("why", "What exactly failed", `<p class="meta">${escape(error)}, at ${escape(time)}</p>`)}`,
  );
}

function whole(title, nonce, body) {
  return `<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<title>${title} · guichet</title>
<style nonce="${nonce}">${STYLE}</style>
<script type="module" src="/live.js"></script>
<noscript><meta http-equiv="refresh" content="60"></noscript>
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

function number(n) {
  return n.toLocaleString("en");
}

function count(n, unit) {
  return `${number(n)} ${unit}${n === 1 ? "" : "s"}`;
}

function escape(text) {
  return String(text).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}
