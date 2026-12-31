// The signed-in view over the same cross-repository feed as the CLI.
// Only the aggregate query is allowed here. A page view never starts a backfill.
import { escape, respond, whole } from "./page.js";

const STATES = new Map([["all", "All states"], ["open", "Open"], ["unanswered", "Open without comments"]]);

function validDate(value) {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value)) return false;
  const date = new Date(value);
  return Number.isFinite(date.getTime()) && date.toISOString().slice(0, 10) === value;
}

// The aggregate cursor includes the repository, which may itself contain dots.
function validCursor(value) {
  const match = /^(-?\d+)\.(\d+)\.(issue|discussion)\.[a-z0-9-]+\/[a-z0-9_.-]+$/i.exec(value);
  return match && Number.isSafeInteger(Number(match[1])) && Number.isSafeInteger(Number(match[2]));
}

export async function activity(params, timeZone, read) {
  const nonce = crypto.randomUUID();
  const title = "Repository activity";
  const send = (status, body) => respond(status, nonce, whole(title, nonce,
    `<header class="top"><b>guichet</b><nav aria-label="Work"><a href="/">Inbox</a><a href="/#ship">Ship</a><a href="/#agents">Agents</a><a href="/activity" aria-current="page">Activity</a></nav></header>`
    + `<div class="activity"><div class="bar"><h1>${title}</h1><a href="/activity">Clear filters</a></div>${form}${body}</div>`, false));
  const search = params.get("search")?.trim() || undefined;
  const owner = params.get("owner")?.trim() || undefined;
  const since = params.get("since") || undefined;
  const state = params.get("state") || "all";
  const after = params.get("after") || undefined;
  const options = [...STATES].map(([value, label]) =>
    `<option value="${value}"${state === value ? " selected" : ""}>${label}</option>`).join("");
  const form = `<form class="filters" action="/activity">
    <label>Title<input type="search" name="search" value="${escape(search ?? "")}" placeholder="Search issues and discussions"></label>
    <label>Owner<input name="owner" value="${escape(owner ?? "")}" placeholder="All owners"></label>
    <label>Updated since (UTC)<input name="since" type="date" value="${escape(since ?? "")}"></label>
    <label>State<select name="state">${options}</select></label>
    <button class="main">Apply</button></form>`;
  if (!STATES.has(state) || (since && !validDate(since))) {
    return send(400, '<p class="doubt">Check the state and start date.</p>');
  }
  if (owner && !/^[a-z0-9-]+$/i.test(owner)) {
    return send(400, '<p class="doubt">Enter a GitHub owner without an @ or repository name.</p>');
  }
  if (search && new TextEncoder().encode(search).length > 512) {
    return send(400, '<p class="doubt">Shorten the title search to 512 bytes or less.</p>');
  }
  if (after && !validCursor(after)) {
    return send(400, '<p class="doubt">Invalid page link. Select Apply to return to the latest activity.</p>');
  }
  let feed;
  try {
    feed = await read({ owner, search, since: since && `${since}T00:00:00Z`, after,
      open: state === "open", unanswered: state === "unanswered" });
  } catch (error) {
    return send(503, `<p class="doubt">Unable to load activity. ${escape(error?.message ?? error)}</p>`);
  }
  const { included, repositories, stale, freshness } = feed.coverage;
  const date = new Intl.DateTimeFormat("en", { timeZone, dateStyle: "medium", timeStyle: "short" });
  const checked = feed.checked ? ` · Oldest check ${date.format(new Date(feed.checked))}` : "";
  const coverage = `<p class="note">${included} of ${repositories} repositories included${checked}</p>`;
  const warning = [
    feed.scanning || included < repositories ? "Coverage is incomplete. Some activity may be missing." : "",
    freshness && included < repositories
      ? `Excluded ${freshness.failed} with failed checks, ${freshness.expired} older than 24 hours, ${freshness.unchecked} awaiting initial checks.` : "",
    freshness?.overdue ? `Overdue checks (older than 12 hours and 15 minutes) for ${freshness.overdue} of the included repositories.` : "",
    !freshness && stale ? `Checks older than 15 minutes for ${stale} of the included repositories.` : "",
  ].filter(Boolean).join(" ");
  const rows = feed.entries.map((entry) => {
    const { repo, title, number, closed, updated, comments } = entry;
    const issue = entry.kind === "issue";
    const url = `https://github.com/${repo}/${issue ? "issues" : "discussions"}/${number}`;
    const count = comments == null ? "" : ` · ${comments} comment${comments === 1 ? "" : "s"}`;
    return `<li class="row"><a class="title" href="${escape(url)}"><bdi>${escape(title)}</bdi></a>
      <span class="meta"><span class="kind${closed ? " closed" : ""}">${closed ? "Closed" : "Open"} ${issue ? "issue" : "discussion"}</span> · ${escape(repo)}#${number}${count}</span>
      <time class="meta" datetime="${escape(updated)}">${date.format(new Date(updated))}</time></li>`;
  });
  const more = new URLSearchParams({ state });
  if (owner) more.set("owner", owner);
  if (search) more.set("search", search);
  if (since) more.set("since", since);
  if (feed.next) more.set("after", feed.next);
  return send(200, coverage + (warning ? `<p class="doubt">${warning}</p>` : "")
    + '<h2>Last updated</h2>' + (rows.length ? `<ul>${rows.join("")}</ul>` : '<p class="empty">No matching entries on this page.</p>')
    + (feed.next ? `<a class="button all" href="/activity?${escape(more)}">Older activity</a>` : ""));
}
