// The signed-in view over the same cross-repository feed as the CLI.
// Only the aggregate query is allowed here. A page view never starts a backfill.
import { escape, respond, whole } from "./page.js";

const KINDS = new Map([["all", "All activity"], ["issue", "Issues"], ["discussion", "Discussions"],
  ["pull_request", "Pull requests"], ["workflow", "Failed workflows"]]);
const STATES = new Map([["all", "All states"], ["open", "Open"], ["unanswered", "Open without comments"]]);

function validDate(value) {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(value)) return false;
  const date = new Date(value);
  return Number.isFinite(date.getTime()) && date.toISOString().slice(0, 10) === value;
}

// The aggregate cursor includes the repository, which may itself contain dots.
function validCursor(value) {
  const match = /^(-?\d+)\.(\d+)\.(issue|discussion|pull_request|workflow)\.[a-z0-9-]+\/[a-z0-9_.-]+$/i.exec(value);
  return match && Number.isSafeInteger(Number(match[1])) && Number.isSafeInteger(Number(match[2]));
}

export async function activity(params, timeZone, read) {
  const nonce = crypto.randomUUID();
  const title = "Repository activity";
  const week = new Date(Date.now() - 6 * 86400000).toISOString().slice(0, 10);
  const views = `<div class="views" aria-label="Activity views" role="group">
    <a class="button" href="/activity?kind=issue&amp;state=unanswered">Unanswered issues</a>
    <a class="button" href="/activity?kind=discussion&amp;since=${week}">Discussions · 7 days</a>
    <a class="button" href="/activity?kind=workflow">Failed workflows</a>
    <span id="saved-views"></span></div>
    <form id="save-view" hidden><label for="view-name">Save filters in this browser</label>
      <input id="view-name" placeholder="View name" maxlength="60" required>
      <button>Save view</button></form>
    <p id="view-feedback" class="note" role="status"></p>
    <script type="module" src="/saved-views.js"></script>`;
  const after = params.get("after") || undefined;
  const live = after ? "" : `<div class="note buttons" hidden>
    <button id="activity-toggle">Pause</button><button id="activity-show" hidden>Show updates</button>
    <span id="activity-status" role="status">Updates every minute</span>
    </div><script type="module" src="/activity-live.js"></script>`;
  const send = (status, body) => respond(status, nonce, whole(title, nonce,
    `<header class="top"><b>guichet</b><nav aria-label="Work"><a href="/">Inbox</a><a href="/#ship">Ship</a><a href="/#agents">Agents</a><a href="/activity" aria-current="page">Activity</a></nav></header>`
    + `<div class="activity"><div class="bar"><h1>${title}</h1><a href="/activity">Clear filters</a></div>${form}${views}${status === 200 ? live : ""}<div id="activity-results">${body}</div></div>`, false));
  const search = params.get("search")?.trim() || undefined;
  const owner = params.get("owner")?.trim() || undefined;
  const since = params.get("since") || undefined;
  const kind = params.get("kind") || "all";
  const state = params.get("state") || "all";
  const kinds = [...KINDS].map(([value, label]) =>
    `<option value="${value}"${kind === value ? " selected" : ""}>${label}</option>`).join("");
  const options = [...STATES].map(([value, label]) =>
    `<option value="${value}"${state === value ? " selected" : ""}>${label}</option>`).join("");
  const form = `<form class="filters" action="/activity">
    <label>Title<input type="search" name="search" value="${escape(search ?? "")}" placeholder="Search activity"></label>
    <label>Owner<input name="owner" pattern="\\s*[A-Za-z0-9\\-]*\\s*" value="${escape(owner ?? "")}" placeholder="All owners"></label>
    <label>Updated since (UTC)<input name="since" type="date" value="${escape(since ?? "")}"></label>
    <label>Kind<select name="kind">${kinds}</select></label>
    <label>State<select name="state">${options}</select></label>
    <button class="main">Apply</button></form>`;
  if (!KINDS.has(kind) || !STATES.has(state) || (since && !validDate(since))) {
    return send(400, '<p class="doubt">Check the kind, state and start date.</p>');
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
    feed = await read({ kind, owner, search, since: since && `${since}T00:00:00Z`, after,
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
  const source = ["all", "pull_request", "workflow"].includes(kind)
    ? '<p class="note">Pull requests and failed workflows on main come from the last seven days of webhooks. Missed deliveries can leave gaps.</p>' : "";
  const rows = feed.entries.map((entry) => {
    const { repo, title, number, closed, updated, comments } = entry;
    const path = { issue: "issues", discussion: "discussions", pull_request: "pull", workflow: "actions/runs" }[entry.kind];
    const url = `https://github.com/${repo}/${path}/${number}`;
    const label = entry.kind === "workflow" ? "Failed workflow" :
      `${closed ? "Closed" : "Open"} ${entry.kind.replace("_", " ")}`;
    const count = comments == null ? "" : ` · ${comments} comment${comments === 1 ? "" : "s"}`;
    return `<li class="row"><a class="title" href="${escape(url)}"><bdi>${escape(title)}</bdi></a>
      <span class="meta"><span class="kind${closed ? " closed" : ""}">${label}</span> · ${escape(repo)}#${number}${count}</span>
      <time class="meta" datetime="${escape(updated)}">${date.format(new Date(updated))}</time></li>`;
  });
  const more = new URLSearchParams({ kind, state });
  if (owner) more.set("owner", owner);
  if (search) more.set("search", search);
  if (since) more.set("since", since);
  if (feed.next) more.set("after", feed.next);
  return send(200, coverage + source + (warning ? `<p class="doubt">${warning}</p>` : "")
    + '<h2>Last updated</h2>' + (rows.length ? `<ul>${rows.join("")}</ul>` : '<p class="empty">No matching entries on this page.</p>')
    + (feed.next ? `<a class="button all" href="/activity?${escape(more)}">Older activity</a>` : ""));
}
