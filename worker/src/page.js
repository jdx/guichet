// The status page. guichet writes a report after every complete read of the
// list; the page adds what only the time of reading can tell.

const QUERY = `SELECT
  (SELECT report FROM reports) AS report,
  (SELECT check_id FROM reports) = (SELECT max(check_id) FROM lists) AS current,
  (SELECT max(finished_at) FROM checks WHERE result = 'ok') AS last_check,
  (SELECT error FROM checks WHERE finished_at IS NOT NULL ORDER BY id DESC LIMIT 1) AS error`;

export async function page(env, timeZone) {
  let row;
  try {
    row = await env.DB.prepare(QUERY).first();
  } catch (error) {
    // guichet creates its tables when it first runs.
    if (!String(error?.message).includes("no such table")) throw error;
    row = {};
  }
  const nonce = crypto.randomUUID();
  return new Response(render(row, Date.now() / 1000, timeZone, nonce), {
    headers: {
      "content-type": "text/html; charset=utf-8",
      "cache-control": "no-store",
      "content-security-policy": `default-src 'none'; style-src 'nonce-${nonce}'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`,
      "referrer-policy": "no-referrer",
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

export function render(row, now, timeZone, nonce) {
  const why = doubts(row, now);
  const status = row.report && JSON.parse(row.report).status;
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
  }
  const gaps = (status?.gaps ?? []).map((gap) => {
    const note = !gap.covered
      ? "not covered"
      : gap.removed
        ? "covered, but threads left the list in it"
        : "covered; a thread marked done in it may not show";
    return `${time(gap.from)} to ${time(gap.to)}: ${note}`;
  });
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
  dl { display: grid; grid-template-columns: 1fr auto; margin: 2rem 0; }
  dt, dd { margin: 0; padding: .4rem 0; border-bottom: 1px solid color-mix(in srgb, currentcolor 15%, transparent); }
  dd { text-align: right; font-variant-numeric: tabular-nums; }
  li { overflow-wrap: anywhere; }
</style>
<h1>${why.length ? `<span class="no">Not sure</span>` : "<span>Sure</span>"}</h1>
<p>${why.length ? "guichet may have missed something:" : "guichet has every notification that GitHub lists."}</p>
${why.length ? items(why) : ""}
${row.error ? `<p>The latest check failed: ${escape(row.error)}</p>` : ""}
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
  return `${n} ${unit}${n === 1 ? "" : "s"} ago`;
}

function escape(text) {
  return String(text).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}
