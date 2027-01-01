// The signed-in view over the same cross-repository feed as the CLI.
// Only the aggregate query is allowed here. A page view never starts a backfill.
import { spaResponse } from "./page.js";

const KINDS = new Set(["all", "issue", "discussion", "pull_request", "workflow"]);
const STATES = new Set(["all", "open", "unanswered"]);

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

export async function activityData(params, timeZone, read) {
  const search = params.get("search")?.trim() || undefined;
  const owner = params.get("owner")?.trim() || undefined;
  const since = params.get("since") || undefined;
  const kind = params.get("kind") || "all";
  const state = params.get("state") || "all";
  const after = params.get("after") || undefined;
  const unread = params.get("unread") === "1";
  const bot = params.get("bot") || "all";
  const extra = {};
  if (bot !== "all") extra.bot = bot;
  for (const key of ["repository", "author", "label", "assignee"]) {
    const value = params.get(key)?.trim() ?? "";
    if (value) extra[key] = value;
  }

  const filters = {
    search: search ?? "",
    owner: owner ?? "",
    since: since ?? "",
    kind,
    state,
    unread,
    bot,
    repository: extra.repository ?? "",
    author: extra.author ?? "",
    label: extra.label ?? "",
    assignee: extra.assignee ?? "",
    after: after ?? "",
  };

  const fail = (status, error) => ({ status, data: { view: "activity", filters, error } });

  if (!["only", "exclude", "all"].includes(bot)
      || Object.values(extra).some((v) => !v.replace(/^!+/, "").trim() || new TextEncoder().encode(v).length > 512)
      || (extra.repository && !/^!?[a-z0-9-]+\/[a-z0-9_.-]+$/i.test(extra.repository))) {
    return fail(400, "Check the repository (owner/repo), filter names and bot setting. Each filter needs 1 to 512 bytes.");
  }
  if (!KINDS.has(kind) || !STATES.has(state) || (since && !validDate(since))) {
    return fail(400, "Check the kind, state and start date.");
  }
  if (owner && !/^[a-z0-9-]+$/i.test(owner)) {
    return fail(400, "Enter a GitHub owner without an @ or repository name.");
  }
  if (search && new TextEncoder().encode(search).length > 512) {
    return fail(400, "Shorten the title search to 512 bytes or less.");
  }
  if (after && !validCursor(after)) {
    return fail(400, "Invalid page link. Select Apply to return to the latest activity.");
  }

  let feed;
  try {
    feed = await read({
      ...extra,
      ...(unread ? { unread: true } : {}),
      kind,
      owner,
      search,
      since: since && `${since}T00:00:00Z`,
      after,
      open: state === "open",
      unanswered: state === "unanswered",
    });
  } catch (error) {
    return fail(503, `Unable to load activity. ${error?.message ?? error}`);
  }

  const { included, repositories, stale, freshness } = feed.coverage;
  const date = new Intl.DateTimeFormat("en", { timeZone, dateStyle: "medium", timeStyle: "short" });
  const checkedLabel = feed.checked ? date.format(new Date(feed.checked)) : null;
  const warnings = [
    feed.missing_metadata ? `Skipped ${feed.missing_metadata} entries on this page with missing filter data.` : "",
    feed.scanning || included < repositories ? "Coverage is incomplete. Some activity may be missing." : "",
    freshness && included < repositories
      ? `Excluded ${freshness.failed} with failed checks, ${freshness.expired} older than 24 hours, ${freshness.unchecked} awaiting initial checks.` : "",
    freshness?.overdue ? `Overdue checks (older than 12 hours and 15 minutes) for ${freshness.overdue} of the included repositories.` : "",
    !freshness && stale ? `Checks older than 15 minutes for ${stale} of the included repositories.` : "",
  ].filter(Boolean);
  const sourceNote = ["all", "pull_request", "workflow"].includes(kind)
    ? "Pull requests and failed workflows on main come from the last seven days of webhooks. Missed deliveries can leave gaps."
    : null;

  const entries = feed.entries.map((entry) => {
    const { repo, title, number, closed, updated, comments, receipt } = entry;
    const path = { issue: "issues", discussion: "discussions", pull_request: "pull", workflow: "actions/runs" }[entry.kind];
    const url = `https://github.com/${repo}/${path}/${number}`;
    const label = entry.kind === "workflow"
      ? "Failed workflow"
      : `${closed ? "Closed" : "Open"} ${entry.kind.replace("_", " ")}`;
    return {
      repo,
      kind: entry.kind,
      number,
      title,
      closed: Boolean(closed),
      updated,
      updatedLabel: date.format(new Date(updated)),
      comments: comments ?? null,
      url,
      label,
      receipt: receipt ?? null,
    };
  });

  const more = new URLSearchParams({ kind, state, ...extra });
  if (unread) more.set("unread", "1");
  if (owner) more.set("owner", owner);
  if (search) more.set("search", search);
  if (since) more.set("since", since);
  if (feed.next) more.set("after", feed.next);

  return {
    status: 200,
    data: {
      view: "activity",
      filters,
      error: null,
      coverage: { included, repositories, stale, freshness: freshness ?? null },
      checked: feed.checked ?? null,
      checkedLabel,
      warnings,
      sourceNote,
      entries,
      next: feed.next ?? null,
      moreQuery: feed.next ? more.toString() : null,
    },
  };
}

export async function activity(params, timeZone, read) {
  const { status, data } = await activityData(params, timeZone, read);
  return spaResponse("Repository activity", data, status);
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
