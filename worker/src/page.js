// The status page. guichet writes a report after every complete read of the
// list; the page adds what only the time of reading can tell.

/**
 * `row` is what `Store::page` in `guichet-store` returns, and `settings` has the ones
 * that `approvalPage` and `stuckHours` read.
 */
export function page(row, timeZone, settings) {
  const nonce = crypto.randomUUID();
  return new Response(render(row, Date.now() / 1000, timeZone, nonce, settings), {
    headers: {
      "content-type": "text/html; charset=utf-8",
      "cache-control": "no-store",
      "content-security-policy": `default-src 'none'; style-src 'nonce-${nonce}'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'`,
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
    found.unshift(`The last successful check was ${ago(row.last_check, now)}.`);
  }
  const listed = status.list ? Date.parse(status.list.at) / 1000 : 0;
  if (now - listed > longest_without_list) {
    found.push(`The last complete read of the list was ${ago(listed, now)}.`);
  } else if (!row.current) {
    found.push("The list was read again, but this page didn't get the result.");
  }
  return found;
}

/**
 * Where pull requests are approved, from a setting such as
 * `https://machine.example.ts.net example/widget example/gadget`: the address of
 * `guichet-approve`, and the repositories it is for. guichet only links there.
 */
export function approvalPage(setting) {
  const [address, ...names] = (setting ?? "").split(/[\s,]+/).filter(Boolean);
  if (!address) return { link: () => undefined };
  const url = URL.parse(address);
  if (url?.protocol !== "https:") {
    return { problem: "The setting APPROVALS doesn't start with an https address.", link: () => undefined };
  }
  const repos = new Set(names.map((name) => name.toLowerCase()));
  return {
    list: `${url.origin}/`,
    /** Undefined if it isn't a pull request in one of the repositories. */
    link(item) {
      const [, repo] = /^https:\/\/github\.com\/([^/]+\/[^/]+)\/pull\/\d+$/.exec(item) ?? [];
      if (!repos.has(repo?.toLowerCase())) return;
      return `${url.origin}/confirm?pr=${encodeURIComponent(item)}`;
    },
  };
}

/** After how many hours a pull request that needs work is stuck, from a setting. */
export function stuckHours(setting) {
  const hours = Number(setting?.trim() || 4);
  if (Number.isInteger(hours) && hours >= 0 && hours <= 8760) return { hours };
  return { hours: 4, problem: "The setting STUCK_HOURS isn't a whole number of hours, so it is 4." };
}

/** What the independent check found, in a few words. */
function found({ missing, late, unread }) {
  const parts = [`${missing || "nothing"} missing`];
  if (late) parts.push(`${late} late`);
  if (unread) parts.push(`${unread} not checked`);
  return parts.join(", ");
}

export function render(row, now, timeZone, nonce, settings = {}) {
  const approvals = approvalPage(settings.APPROVALS);
  const stuckAfter = stuckHours(settings.STUCK_HOURS);
  const approve = (url) => {
    const link = approvals.link(url);
    return link ? ` · <a href="${escape(link)}">Approve</a>` : "";
  };
  const why = doubts(row, now);
  const report = row.report && JSON.parse(row.report);
  const status = report?.status;
  // A report from before there was one doesn't have it.
  const comparison = status?.comparison;
  const compared = comparison ? Date.parse(comparison.at) / 1000 : now;
  const overdue = now - compared > report?.longest_without_comparison;
  const time = (text) =>
    new Date(text).toLocaleString("en", { timeZone, dateStyle: "medium", timeStyle: "short" });
  const facts = [];
  if (status) {
    const { list, saved } = status;
    facts.push(
      ["GitHub lists", list.counted],
      ["Saved", list.saved],
      ["Missing", list.counted - list.saved],
      ["Arrivals", saved.arrivals],
      ["Threads", saved.threads],
      ["Unrecognized", saved.unrecognized],
      ["Not listed anymore", saved.unlisted],
      ["Gaps", status.gaps.length],
      ["Last check", ago(row.last_check, now)],
      ["Last complete read", ago(Date.parse(list.at) / 1000, now)],
      ["Since", time(status.first_check)],
    );
    if (comparison) {
      facts.push(["Independent check", `${found(comparison)}, ${ago(compared, now)}`]);
    }
  }
  const gaps = (status?.gaps ?? []).map((gap) => {
    const note = !gap.covered
      ? "not covered"
      : gap.removed
        ? "covered, but threads left the list in it"
        : "covered; a thread marked done in it may not show";
    return `${time(gap.from)} to ${time(gap.to)}: ${note}`;
  });
  // Nothing here says whether claimed work was closed since. The approval page asks
  // GitHub, and refuses a pull request that isn't open.
  const work = (row.work ?? []).map(({ name, url, by, since }) => {
    const link = `<a href="${escape(url)}">${escape(name)}</a>`;
    const who = `${escape(by.agent)}, started ${ago(Date.parse(since) / 1000, now)}`;
    return `<li>${link}${approve(url)}<br>${who}${by.session && `<br><small>${escape(by.session)}</small>`}</li>`;
  });
  const { items: waiting = [], behind = 0, unknown = 0 } = row.waiting ?? {};
  const button = (path, id, since, label) =>
    `<form method="post" action="${path}"><input type="hidden" name="item" value="${escape(id)}"><input type="hidden" name="until" value="${Date.parse(since) / 1000}"><button>${label}</button></form>`;
  const waits = waiting.map(({ id, done, name, url, title, by, since, closed, answered }) => {
    if (done) return `<li>Taken off the list: ${escape(title ?? name)}${button("/undo", id, since, "Undo")}</li>`;
    const reply = { true: "answered before", false: "never answered" }[answered];
    const state = closed ? "it was closed" : reply;
    const link = `<a href="${escape(url)}">${escape(title ?? name)}</a>`;
    const when = ago(Date.parse(since) / 1000, now);
    return `<li>${link}${closed ? "" : approve(url)}<br><small>${escape(name)} · ${escape(by)} wrote ${when}${state ? ` · ${state}` : ""}</small>${button("/nothing-to-do", id, since, "Nothing to do")}</li>`;
  });
  const left = waiting.filter(({ done }) => !done).length;
  const holes = [];
  if (behind) holes.push(`guichet still has to look at ${count(behind, "item")}.`);
  if (unknown) holes.push(`It can't see the state of ${count(unknown, "item")} on GitHub.`);
  // There is none before the first look.
  const { ready = [], stuck = [], rest = [], searched, partial = true, behind: late = 0 } = row.pulls ?? {};
  const pull = ({ name, url, title, state, why, updated, approved, onto }) => {
    const parts = [escape(name), `changed ${ago(Date.parse(updated) / 1000, now)}`];
    if (onto) parts.push(`goes into ${escape(onto)}`);
    if (approved) parts.push("approved");
    if (state !== "ready") parts.push(escape(state));
    const link = `<a href="${escape(url)}">${escape(title)}</a>`;
    const reasons = why.length ? `<br><small>${escape(why.join(" · "))}</small>` : "";
    return `<li>${link}${state === "ready" && !approved ? approve(url) : ""}<br><small>${parts.join(" · ")}</small>${reasons}</li>`;
  };
  const pulls = (list, none) =>
    list.length ? `<ul class="work">${list.map(pull).join("")}</ul>` : `<p>${none}</p>`;
  const missing = ["guichet can't see pull requests in private repositories."];
  if (!searched) missing.push("It hasn't searched for yours yet.");
  else if (partial) missing.push(`Some may be missing: the last search was ${ago(Date.parse(searched) / 1000, now)}.`);
  if (late) missing.push(`It still has to look at ${count(late, "pull request")}.`);
  const items = (list) => `<ul>${list.map((text) => `<li>${escape(text)}</li>`).join("")}</ul>`;
  return `<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<meta name="robots" content="noindex">
<meta http-equiv="refresh" content="60">
<title>${why.length ? "Not sure" : "Sure"} · guichet</title>
<style nonce="${nonce}">
  :root { color-scheme: light dark; font: 1rem/1.5 system-ui, sans-serif; }
  body { max-width: 34rem; margin: 3rem auto; padding: 0 1rem; }
  h1 { margin: 0; font-size: 2rem; }
  h1 span { color: light-dark(#15803d, #4ade80); }
  h1 .no { color: light-dark(#b91c1c, #f87171); }
  dl { display: grid; grid-template-columns: auto 1fr; margin: 0 0 2rem; }
  h2 { margin: 2rem 0 .5rem; font-size: 1.2rem; }
  dt, dd { margin: 0; padding: .4rem 0; border-bottom: 1px solid color-mix(in srgb, currentcolor 15%, transparent); }
  dd { text-align: right; font-variant-numeric: tabular-nums; }
  ul { padding-left: 1.2rem; }
  li { overflow-wrap: anywhere; }
  .work { list-style: none; padding: 0; }
  .work li { margin: .8rem 0; }
  small { opacity: .7; }
  summary { cursor: pointer; }
</style>
<h1>${why.length ? `<span class="no">Not sure</span>` : "<span>Sure</span>"}</h1>
<p>${why.length ? "guichet may have missed something:" : "guichet has every notification that GitHub lists."}</p>
${why.length ? items(why) : ""}
${row.error ? `<p>The latest check failed: ${escape(row.error)}</p>` : ""}
${overdue ? `<p>The independent check is overdue. It last ran ${ago(compared, now)}.</p>` : ""}
${approvals.list ? `<p><a href="${escape(approvals.list)}">Pull requests to approve</a></p>` : ""}
${approvals.problem ? `<p>${escape(approvals.problem)}</p>` : ""}
<h2>Waiting for you${left ? ` (${left})` : ""}</h2>
${holes.length ? `<p>This list may be incomplete. ${holes.join(" ")}</p>` : ""}
${waits.length ? `<ul class="work">${waits.join("")}</ul>` : "<p>Nobody.</p>"}
<h2>Ready to merge${ready.length ? ` (${ready.length})` : ""}</h2>
<p><small>${missing.join(" ")}</small></p>
${pulls(ready, "None.")}
<h2>Stuck${stuck.length ? ` (${stuck.length})` : ""}</h2>
<p><small>Yours that need work, that nobody has claimed and that haven't changed for ${count(stuckAfter.hours, "hour")}.</small></p>
${stuckAfter.problem ? `<p>${escape(stuckAfter.problem)}</p>` : ""}
${pulls(stuck, "None.")}
${rest.length ? `<details><summary>${count(rest.length, "other pull request")}</summary>${pulls(rest)}</details>` : ""}
<h2>In progress</h2>
${work.length ? `<ul class="work">${work.join("")}</ul>` : "<p>Nobody has claimed anything.</p>"}
<h2>Details</h2>
<dl>${facts.map(([name, value]) => `<dt>${escape(name)}</dt><dd>${escape(value)}</dd>`).join("")}</dl>
${gaps.length ? `<h2>Gaps</h2>${items(gaps)}` : ""}
</html>
`;
}

function ago(then, now) {
  const secs = Math.max(0, Math.floor(now - then));
  const [n, unit] =
    secs < 60
      ? [secs, "second"]
      : secs < 3600
        ? [Math.floor(secs / 60), "minute"]
        : secs < 86400
          ? [Math.floor(secs / 3600), "hour"]
          : [Math.floor(secs / 86400), "day"];
  return `${count(n, unit)} ago`;
}

function count(n, unit) {
  return `${n} ${unit}${n === 1 ? "" : "s"}`;
}

function escape(text) {
  return String(text).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}
