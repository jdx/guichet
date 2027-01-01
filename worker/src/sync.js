// A snapshot of background work. Loading it never contacts GitHub.
import { BRAND_MARK } from "./brand.js";
import { escape, respond, whole } from "./page.js";

const count = (n) => n.toLocaleString("en-US");
const minute = 60000;

export function syncPage({ configured, progress: p, hours, recent }, now = Date.now()) {
  const nonce = crypto.randomUUID();
  const page = (content) => respond(200, nonce, whole("Feed sync", nonce, `
    <header class="top"><a class="brand" href="/">${BRAND_MARK}<b>guichet</b></a><nav aria-label="Work">
      <a href="/">Inbox</a><a href="/ship">Ship</a><a href="/agents">Agents</a><a href="/activity">Activity</a><a href="/sync" aria-current="page">Sync</a><a href="/settings">Settings</a>
    </nav></header>
    <div class="sync"><div class="bar"><h1>Feed sync</h1><a class="button" href="/sync">Refresh</a></div>
      <div class="buttons sync-actions"><button id="sync-pause" hidden>Pause</button>
        <span id="sync-status" class="note" role="status"></span></div>
      <div id="sync-snapshot" data-indexed="${p.backfilled}" data-total="${p.repositories}">${content}</div>
      <script type="module" src="/sync-live.js"></script>
    </div>`, false));
  if (!configured) return page('<p class="doubt">Configure the GitHub App to collect repository activity.</p>');

  const when = (value) => value ? escape(new Date(value).toISOString().slice(0, 19).replace("T", " ") + " UTC") : "Not recorded";
  const sum = (field) => hours.reduce((total, row) => total + row[field], 0);
  const last = (field) => Math.max(0, ...hours.map((row) => row[field] ?? 0));
  const row = (label, value) => `<dt>${label}</dt><dd>${value}</dd>`;
  const panel = (title, facts, note) => `<section><h2>${title}</h2><dl>${facts}</dl><p class="note">${note}</p></section>`;
  const warning = [];
  if (p.login_failed_since) warning.push("GitHub App login has failed since " + when(p.login_failed_since) + ".");
  if (p.catalog_overdue) warning.push("Repository discovery is overdue or has never finished.");
  if (p.failed) warning.push("Checks failed for " + count(p.failed) + (p.failed === 1 ? " repository." : " repositories."));
  const scheduled = last("last_scheduled");
  if (!scheduled || now - scheduled > 5 * minute) warning.push("No scheduled run recorded in the last five minutes.");
  const missing = p.repositories - p.backfilled;
  const elapsed = hours.length ? Math.min(60, (now - hours[0].first) / minute) : 0;
  const pace = elapsed >= 5 && recent ? Math.round(recent * 60 / elapsed) : 0;
  const estimate = !p.repositories || warning.length ? "Unavailable" : !missing ? "Complete" :
    pace ? when(now + Math.ceil(missing * elapsed / recent) * minute) : "Waiting for progress";
  const refresh = p.webhook_refresh;
  const budget = hours.find((hour) => hour.observed && hour.observed === last("observed"));
  const quota = budget && budget.resets > now;
  const usage = hours.length && !sum("unavailable");
  return page(`
    ${warning.map((text) => `<p class="doubt">${text}</p>`).join("")}
    <div class="coverage">
      <strong>${count(p.backfilled)} of ${count(p.repositories)}</strong> public repositories indexed
      ${p.repositories ? `<progress aria-label="Repositories indexed" value="${p.backfilled}" max="${p.repositories}"></progress>` : ""}
      <p class="note">${count(missing)} awaiting a complete first scan · ${count(p.failed)} failed checks · Snapshot at ${when(now)}</p>
    </div>
    <div class="panels">
      ${panel("Initial indexing",
        row("Estimated finish", estimate) +
        row("Recent pace", pace ? "≈ " + count(pace) + " repos/hour" : "Measuring") +
        row("Last catalog", when(p.catalog_checked)) +
        row("Last check", when(p.last_checked)),
        "Based on first scans completed in up to the last hour. Large repositories, retries and API limits can change the estimate.")}
      ${panel("Webhooks and queue",
        row("Queue binding", p.queue_bound ? "Connected" : "Scheduled scans only") +
        row("Last queue batch", when(last("last_batch"))) +
        row("Last scheduled run", when(scheduled)) +
        row("Latest refresh", when(refresh?.refreshed)) +
        row("Delivery to refresh", refresh ? (refresh.latency_ms / 1000).toFixed(1) + " s" : "Not recorded"),
        "The latest measured webhook can be processed by either a queue batch or a scheduled scan. Queue depth is unavailable.")}
      ${panel("GitHub App · GraphQL",
        row("Points remaining", quota ? count(budget.remaining) + " of " + count(budget.quota) : budget ? "Sample expired" : "Not recorded") +
        row("Observed", when(budget?.observed)) +
        row("Reset", when(budget?.resets)),
        "Last observed on a background GraphQL response. Other requests may have spent points since then.")}
      ${panel("D1 · background sync",
        row("Rows read", usage ? count(sum("rows_read")) : "Unavailable") +
        row("Rows written", usage ? count(sum("rows_written")) : "Unavailable") +
        row("Runs / queue batches", count(sum("scheduled")) + " / " + count(sum("batches"))) +
        row("First sample", when(hours[0]?.first)),
        "Current UTC hour and 23 prior hours. Counts reported statements in scheduled runs and queue batches. Excludes requests, telemetry writes and unreported work.")}
    </div>`);
}
