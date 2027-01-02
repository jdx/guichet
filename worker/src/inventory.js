/**
 * Whether an open pull request of the user's will close this issue, and nobody wrote there after
 * it was opened. GitHub shows that pull request on the issue, so it needs no other answer. What
 * the last scan can't confirm is never hidden.
 */
export function fixUnderway(snapshot, now) {
  const { owner, checked, failed, rows = {} } = snapshot ?? {};
  const opened = new Map();
  if (checked && !failed && now - checked <= 900) {
    for (const { kind, author, created, linked } of Object.values(rows)) {
      const at = Date.parse(created);
      if (kind !== "pr" || author?.toLowerCase() !== owner || Number.isNaN(at)) continue;
      for (const issue of linked) {
        if (rows[issue]?.kind === "issue") opened.set(issue, Math.max(opened.get(issue) ?? at, at));
      }
    }
  }
  // A repository can have become private after the scan.
  return ({ name, since, closed, private: hidden }) => !closed && !hidden && Date.parse(since) <= opened.get(name.toLowerCase());
}

// One partition of the last complete owner search. The short action lists
// remain independent, including work outside this owner.
export function inventory(snapshot, { replies, work, states, ignored, ignoredRepositories }, now) {
  const { owner, checked, attempted, failed, rows: publicRows = {}, private_checked, private_issues } = snapshot ?? {};
  const scan = private_checked != null && now - private_checked <= 900 ? private_issues : null;
  const rows = { ...publicRows };
  for (const [name, updated] of scan?.rows ?? []) {
    rows[name] = { title: `Private issue · ${name}`, kind: "issue", private: true, updated, linked: [] };
  }
  const privateMissing = replies.some((r) => r.private && !r.closed && /\/issues\/\d+$/.test(r.url) &&
    r.name.toLowerCase().startsWith(owner + "/") && !rows[r.name.toLowerCase()]?.private);
  const privateWarning = !scan ? "Private issue coverage is unknown. Check the owner's GitHub App installation."
    : [
      privateMissing && "A private issue awaiting a reply is missing from the scan.",
      !scan.all && "Private issue coverage is limited to selected repositories.",
      scan.failed && `Could not verify private issues in ${scan.failed} ${scan.failed === 1 ? "repository" : "repositories"}. Check Issues read access.`,
    ].filter(Boolean).join(" ");
  const groups = Object.fromEntries(
    ["Needs you", "Unclaimed", "In progress", "Waiting", "Deferred"].map((label) =>
      [label, { label, rows: [] }]),
  );
  const { ready = [], unreviewed = [], stuck = [], ci = [], rest = [], parked = [] } = states ?? {};
  const index = (items) => new Map(items.map((item) => [item.name.toLowerCase(), item]));
  const claims = index(work);
  const waiting = index(replies);
  const muted = index(ignored);
  const mutedRepos = new Set(ignoredRepositories.map(({ repo }) => repo.toLowerCase()));
  const status = index([...ready, ...unreviewed, ...stuck, ...ci, ...rest, ...parked]);
  const readyByName = index(ready);
  const unreviewedByName = index(unreviewed);
  const stuckByName = index(stuck);
  const running = index(ci);
  const parkedByName = index(parked);
  const others = index(rest);
  const links = new Map();
  for (const [pr, item] of Object.entries(rows)) {
    for (const issue of item.linked) {
      if (!links.has(issue)) links.set(issue, []);
      links.get(issue).push(pr);
    }
  }
  // Require a successful observation after the grace period. A cached row
  // must never age into an alert without another look at GitHub.
  const fresh = checked > 0 && checked <= now && now - checked <= 900 && !failed && !(attempted > checked);
  const today = new Date(now * 1000).toISOString().slice(0, 10);
  let issues = 0;
  let pulls = 0;
  for (const [name, { merged_fix: fix, ...item }] of Object.entries(rows)) {
    const [repo, number] = name.split("#");
    const pr = item.kind === "pr";
    if (pr) pulls++;
    else issues++;
    const url = `https://github.com/${repo}/${pr ? "pull" : "issues"}/${number}`;
    const claim = claims.get(name);
    const linked = links.get(name) ?? [];
    const reply = waiting.get(name);
    const merged = Date.parse(fix?.merged_at);
    const review = fresh && fix && item.kind === "issue" && !item.private && !reply?.private && !reply?.closed &&
      !linked.length && !rows[fix.name] && !claim && !(item.reminder > today) &&
      (!reply || Date.parse(reply.since) < merged) && merged <= (checked - 900) * 1000;
    const other = others.get(name);
    const last = Math.max(Date.parse(item.updated), ...linked.map((key) => Date.parse(rows[key].updated)));
    const stale = now - last / 1000 >= 7 * 86400;
    const put = (group, why) => {
      const pull = status.get(name);
      const extra = {};
      if (review && group === "Needs you") {
        why = [why, `Still open after ${fix.name} merged · Check whether to close`].filter(Boolean).join(" · ");
        extra.merged_fix = { ...fix, url: `https://github.com/${fix.name.replace("#", "/pull/")}` };
      }
      const meta = [name, pull?.release && "Release", item.draft && "Draft", item.author, why].filter(Boolean).join(" · ");
      groups[group].rows.push({ ...item, ...extra, name, url, meta, why, state: pull?.state ?? null, parked: parkedByName.has(name), release: Boolean(pull?.release), claim: claim ?? null, linked_pulls: linked });
    };
    if (readyByName.has(name)) put("Needs you", "Ready to merge");
    else if (unreviewedByName.has(name)) put("Needs you", ["Only a review is missing", ...unreviewedByName.get(name).why].join(" · "));
    else if (stuckByName.has(name)) put("Needs you", stuckByName.get(name).why.join(", ") || "Stuck");
    else if (muted.has(name)) put("Waiting", "Ignored");
    else if (mutedRepos.has(repo)) put("Waiting", "Repository ignored");
    else if (waiting.has(name)) put("Needs you", "Waiting for your reply");
    else if (item.reminder > today) put("Deferred", `Reminder on ${item.reminder} UTC`);
    else if (item.reminder) put("Needs you", `Reminder due ${item.reminder}`);
    else if (review) put("Needs you", "");
    else if (claim) {
      const lastActive = claim.activity ?? Date.parse(claim.since) / 1000;
      const reason = claim.waiting ? ` · waiting for ${claim.waiting}` : "";
      if (now - lastActive >= 4 * 3600) put("Needs you", `Check stale claim by ${claim.by.agent}${reason}`);
      else if (claim.waiting) put(claim.waiting === "user" ? "Needs you" : "Waiting", `${claim.by.agent}${reason}`);
      else put("In progress", `Claimed by ${claim.by.agent}`);
    } else if (parkedByName.has(name)) {
      const pull = parkedByName.get(name);
      put("Waiting", ["Parked", pull.state, ...pull.why].join(" · "));
    } else if (stale) put("Needs you", "No update for a week");
    else if (other?.merges_itself) put("Waiting", "Auto-merge");
    else if (running.has(name)) put("Waiting", "Only CI is left");
    else if (linked.length) put("In progress", `Linked to ${linked.join(", ")}`);
    else if (other?.why?.length) put("Waiting", other.why.join(", "));
    else put("Unclaimed", "No next action recorded");
  }
  // Compare independent views. Never copy private or unverified titles
  // into this snapshot, even when a newly opened item is still indexing.
  const known = [
    ...replies.filter((r) => !r.private && !r.closed && /\/(issues|pull)\/\d+$/.test(r.url)),
    ...status.values(),
  ];
  const scanWarning = !checked ? "Open work has not been verified yet."
    : failed ? "GitHub search was incomplete. Showing the previous inventory."
    : now - checked > 900 ? "Open work was last checked over 15 minutes ago." : null;
  // A PR can appear in both lists. Only GitHub's creation time proves it is new.
  const absent = new Map();
  for (const item of known) {
    const name = item.name.toLowerCase();
    if (!owner || !name.startsWith(owner + "/") || rows[name]) continue;
    const created = Number.isSafeInteger(item.created_at) ? item.created_at : Infinity;
    absent.set(name, Math.min(absent.get(name) ?? Infinity, created));
  }
  const missing = [...absent.keys()];
  const pending = scanWarning ? [] : missing.filter((name) => absent.get(name) > checked && absent.get(name) <= now);
  // New items are expected between scans, so they leave the total incomplete without a warning.
  const unexplained = missing.length - pending.length;
  const publicWarning = scanWarning ?? (unexplained ? missingWarning(unexplained, checked) : null);
  const warning = [publicWarning, privateWarning].filter(Boolean).join(" ") || null;
  const complete = !warning && !pending.length;
  const total = issues + pulls;
  const found = scan?.rows.length ?? 0;
  const privateCount = privateWarning ? null : found;
  return {
    owner, checked, attempted, missing, pending, scope: "unarchived-issues-and-public-prs", complete, warning, total, issues, pulls,
    private_issues: { count: privateCount, found, checked: private_checked ?? null, repositories: scan?.checked ?? null, failed: scan?.failed ?? null, warning: privateWarning || null },
    text: `${total} open${complete ? "" : " found"} · ${issues} issues · ${pulls} public PRs · private issues ${privateCount ?? "unknown"}`,
    groups: Object.values(groups).map((group) => ({
      ...group, count: group.rows.length, text: `${group.label} (${group.rows.length})`,
    })),
  };
}

function missingWarning(count, checked) {
  const time = new Date(checked * 1000).toISOString().slice(0, 19).replace("T", " ");
  const subject = count === 1 ? "1 open item seen elsewhere is" : `${count} open items seen elsewhere are`;
  return `${subject} missing from the last inventory snapshot (${time} UTC).`;
}
