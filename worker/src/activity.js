// The signed-in view over the same cross-repository feed as the CLI.
// Only the aggregate query is allowed here. A page view never starts a backfill.
import { BRAND_MARK } from "./brand.js";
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
    </div>`;
  const actions = `${live}<p id="activity-keys" class="note" hidden>J / K move · P preview · M mark read · O open on GitHub</p>
    <dialog id="activity-preview" aria-labelledby="preview-title">
      <form method="dialog"><button autofocus>Close</button></form>
      <h2 id="preview-title"></h2><h3></h3><p role="status" dir="auto"></p>
    </dialog><script type="module" src="/activity-live.js"></script>`;
  const send = (status, body) => respond(status, nonce, whole(title, nonce,
    `<header class="top"><a class="brand" href="/">${BRAND_MARK}<b>guichet</b></a><nav aria-label="Work"><a href="/">Inbox</a><a href="/ship">Ship</a><a href="/agents">Agents</a><a href="/activity" aria-current="page">Activity</a><a href="/sync">Sync</a><a href="/settings">Settings</a></nav></header>`
    + `<div class="activity"><div class="bar"><h1>${title}</h1><a href="/activity">Clear filters</a></div>${form}${views}${status === 200 ? actions : ""}<div id="activity-results">${body}</div></div>`, false));
  const search = params.get("search")?.trim() || undefined;
  const owner = params.get("owner")?.trim() || undefined;
  const since = params.get("since") || undefined;
  const kind = params.get("kind") || "all";
  const state = params.get("state") || "all";
  const kinds = [...KINDS].map(([value, label]) =>
    `<option value="${value}"${kind === value ? " selected" : ""}>${label}</option>`).join("");
  const options = [...STATES].map(([value, label]) =>
    `<option value="${value}"${state === value ? " selected" : ""}>${label}</option>`).join("");
  const fields = [["repository", "Repository", "owner/repo"], ["author", "Author", "Login"],
    ["label", "Label", "Exact name"], ["assignee", "Assignee", "Login"]];
  const extra = {};
  const unread = params.get("unread") === "1";
  const bot = params.get("bot") || "all";
  if (bot !== "all") extra.bot = bot;
  const inputs = fields.map(([key, label, hint]) => {
    const value = params.get(key)?.trim() ?? "";
    if (value) extra[key] = value;
    return `<label>${label}<input name="${key}" placeholder="${hint}" value="${escape(value)}" maxlength="512"></label>`;
  }).join("");
  const form = `<form class="filters" action="/activity">
    <label>Title<input type="search" name="search" value="${escape(search ?? "")}" placeholder="Search activity"></label>
    <label>Owner<input name="owner" pattern="\\s*[A-Za-z0-9\\-]*\\s*" value="${escape(owner ?? "")}" placeholder="All owners"></label>
    <label>Updated since (UTC)<input name="since" type="date" value="${escape(since ?? "")}"></label>
    <label>Kind<select name="kind">${kinds}</select></label>
    <label>State<select name="state">${options}</select></label>
    <label class="unread-only"><input type="checkbox" name="unread" value="1"${unread ? " checked" : ""}> Unread only</label>
    <details class="more-filters"${Object.keys(extra).length ? " open" : ""}>
      <summary>More filters</summary>
      <p class="note">Prefix a name with ! to exclude it. Only entries with known filter data can match.</p>
      <div>${inputs}<label>Bot authors<select name="bot">
        <option value="all">All authors</option>
        <option value="only"${bot === "only" ? " selected" : ""}>Only bots</option>
        <option value="exclude"${bot === "exclude" ? " selected" : ""}>Exclude bots</option>
      </select></label></div>
    </details>
    <button class="main">Apply</button></form>`;
  if (!["only", "exclude", "all"].includes(bot)
      || Object.values(extra).some(v => !v.replace(/^!+/, "").trim() || new TextEncoder().encode(v).length > 512)
      || (extra.repository && !/^!?[a-z0-9-]+\/[a-z0-9_.-]+$/i.test(extra.repository))) {
    return send(400, '<p class="doubt">Check the repository (owner/repo), filter names and bot setting. Each filter needs 1 to 512 bytes.</p>');
  }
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
    feed = await read({ ...extra, ...(unread ? { unread: true } : {}), kind, owner, search, since: since && `${since}T00:00:00Z`, after,
      open: state === "open", unanswered: state === "unanswered" });
  } catch (error) {
    return send(503, `<p class="doubt">Unable to load activity. ${escape(error?.message ?? error)}</p>`);
  }
  const { included, repositories, stale, freshness } = feed.coverage;
  const date = new Intl.DateTimeFormat("en", { timeZone, dateStyle: "medium", timeStyle: "short" });
  const checked = feed.checked ? ` · Oldest check ${date.format(new Date(feed.checked))}` : "";
  const coverage = `<p class="note">${included} of ${repositories} repositories included${checked}</p>`;
  const warning = [
    feed.missing_metadata ? `Skipped ${feed.missing_metadata} entries on this page with missing filter data.` : "",
    feed.scanning || included < repositories ? "Coverage is incomplete. Some activity may be missing." : "",
    freshness && included < repositories
      ? `Excluded ${freshness.failed} with failed checks, ${freshness.expired} older than 24 hours, ${freshness.unchecked} awaiting initial checks.` : "",
    freshness?.overdue ? `Overdue checks (older than 12 hours and 15 minutes) for ${freshness.overdue} of the included repositories.` : "",
    !freshness && stale ? `Checks older than 15 minutes for ${stale} of the included repositories.` : "",
  ].filter(Boolean).join(" ");
  const source = ["all", "pull_request", "workflow"].includes(kind)
    ? '<p class="note">Pull requests and failed workflows on main come from the last seven days of webhooks. Missed deliveries can leave gaps.</p>' : "";
  // Each form submits exactly the revisions that were on screen.
  const mark = (marks, label, name) => `<form class="read-activity" method="post" action="/activity/read?${escape(params.toString())}">
    <button name="marks" value="${escape(JSON.stringify(marks))}" aria-label="${escape(name)}">${label}</button></form>`;
  const newItems = feed.entries.map(e => e.receipt).filter(r => r && !r.read);
  const bulk = newItems.length ? mark(newItems, "Mark page read", "Mark this page read in guichet") : "";
  const rows = feed.entries.map((entry) => {
    const { repo, title, number, closed, updated, comments } = entry;
    const path = { issue: "issues", discussion: "discussions", pull_request: "pull", workflow: "actions/runs" }[entry.kind];
    const url = `https://github.com/${repo}/${path}/${number}`;
    const label = entry.kind === "workflow" ? "Failed workflow" :
      `${closed ? "Closed" : "Open"} ${entry.kind.replace("_", " ")}`;
    const count = comments == null ? "" : ` · ${comments} comment${comments === 1 ? "" : "s"}`;
    const previewButton = entry.kind === "workflow" ? "" :
      `<button class="activity-preview-button" aria-label="Preview ${escape(repo)}#${number}">Preview</button>`;
    const receipt = entry.receipt;
    const action = !receipt ? "" : receipt.read ? '<span class="meta">Read</span>'
      : mark([receipt], "Mark read", "Mark " + repo + "#" + number + " read in guichet");
    return `<li class="row"><a class="title" href="${escape(url)}">${receipt && !receipt.read ? '<span class="unread-dot" aria-label="Unread">●</span> ' : ""}<bdi>${escape(title)}</bdi></a>
      <span class="meta"><span class="kind${closed ? " closed" : ""}">${label}</span> · ${escape(repo)}#${number}${count}</span>
      <div class="activity-actions"><time class="meta" datetime="${escape(updated)}">${date.format(new Date(updated))}</time>${previewButton}${action}</div></li>`;
  });
  const more = new URLSearchParams({ kind, state, ...extra });
  if (unread) more.set("unread", "1");
  if (owner) more.set("owner", owner);
  if (search) more.set("search", search);
  if (since) more.set("since", since);
  if (feed.next) more.set("after", feed.next);
  return send(200, coverage + source + (warning ? `<p class="doubt">${warning}</p>` : "")
    + bulk + '<h2>Last updated</h2>' + (rows.length ? `<ul>${rows.join("")}</ul>` : '<p class="empty">No matching entries on this page.</p>')
    + (feed.next ? `<a class="button all" href="/activity?${escape(more)}">Older activity</a>` : ""));
}

// Keep conversation text off the timeline until someone asks for one item.
// Only return plain text from visible posts, never a complete review or copy.
export function preview({ topic, pull }) {
  const conversation = topic ?? pull;
  if (!conversation) return null;
  let latest;
  function consider(post) {
    if (post.hidden || post.deleted || !post.body?.trim()) return;
    if (!latest || Date.parse(post.at) >= Date.parse(latest.at)) latest = post;
  }
  for (const comment of conversation.comments) {
    consider(comment);
    for (const reply of comment.replies ?? []) consider(reply);
  }
  // Only conversation comments and replies carry visibility flags in
  // shared copies. A review thread can include minimized posts.
  const post = latest ?? topic?.opening;
  if (!post) return { text: "No visible comments yet." };
  const body = post.body.trim();
  return {
    label: (latest ? "Latest comment" : "Opening post") + " by " + (post.by?.name ?? "ghost"),
    text: body.length > 600 ? body.slice(0, 600) + "…" : body,
  };
}
