// A snapshot of background work. Loading it never contacts GitHub.
import { spaResponse } from "./page.js";

const count = (n) => n.toLocaleString("en-US");
const minute = 60000;

export function syncData({ configured, progress: p, hours, recent }, now = Date.now()) {
  if (!configured) {
    return {
      view: "sync",
      configured: false,
      progress: { backfilled: p.backfilled ?? 0, repositories: p.repositories ?? 0, failed: p.failed ?? 0 },
      warnings: [],
      coverage: null,
      panels: [],
    };
  }

  const when = (value) => (value ? new Date(value).toISOString().slice(0, 19).replace("T", " ") + " UTC" : "Not recorded");
  const sum = (field) => hours.reduce((total, row) => total + row[field], 0);
  const last = (field) => Math.max(0, ...hours.map((row) => row[field] ?? 0));
  const warnings = [];
  if (p.login_failed_since) warnings.push("GitHub App login has failed since " + when(p.login_failed_since) + ".");
  if (p.catalog_overdue) warnings.push("Repository discovery is overdue or has never finished.");
  if (p.failed) warnings.push("Checks failed for " + count(p.failed) + (p.failed === 1 ? " repository." : " repositories."));
  const scheduled = last("last_scheduled");
  if (!scheduled || now - scheduled > 5 * minute) warnings.push("No scheduled run recorded in the last five minutes.");

  const missing = p.repositories - p.backfilled;
  const elapsed = hours.length ? Math.min(60, (now - hours[0].first) / minute) : 0;
  const pace = elapsed >= 5 && recent ? Math.round((recent * 60) / elapsed) : 0;
  const estimate = !p.repositories || warnings.length
    ? "Unavailable"
    : !missing
      ? "Complete"
      : pace
        ? when(now + Math.ceil((missing * elapsed) / recent) * minute)
        : "Waiting for progress";
  const refresh = p.webhook_refresh;
  const budget = hours.find((hour) => hour.observed && hour.observed === last("observed"));
  const quota = budget && budget.resets > now;
  const usage = hours.length && !sum("unavailable");

  return {
    view: "sync",
    configured: true,
    progress: { backfilled: p.backfilled, repositories: p.repositories, failed: p.failed },
    warnings,
    coverage: {
      backfilled: p.backfilled,
      repositories: p.repositories,
      missing,
      failed: p.failed,
      snapshotAt: when(now),
    },
    panels: [
      {
        id: "indexing",
        title: "Initial indexing",
        facts: [
          ["Estimated finish", estimate],
          ["Recent pace", pace ? "≈ " + count(pace) + " repos/hour" : "Measuring"],
          ["Last catalog", when(p.catalog_checked)],
          ["Last check", when(p.last_checked)],
        ],
        note: "Extrapolated from first scans completed in the last hour.",
      },
      {
        id: "queue",
        title: "Webhooks and queue",
        facts: [
          ["Queue binding", p.queue_bound ? "Connected" : "Scheduled scans only"],
          ["Last queue batch", when(last("last_batch"))],
          ["Last scheduled run", when(scheduled)],
          ["Latest refresh", when(refresh?.refreshed)],
          ["Delivery to refresh", refresh ? (refresh.latency_ms / 1000).toFixed(1) + " s" : "Not recorded"],
        ],
        note: "Measured from webhook delivery to refresh via queue or scheduled scan.",
      },
      {
        id: "graphql",
        title: "GitHub App · GraphQL",
        facts: [
          ["Points remaining", quota ? count(budget.remaining) + " of " + count(budget.quota) : budget ? "Sample expired" : "Not recorded"],
          ["Observed", when(budget?.observed)],
          ["Reset", when(budget?.resets)],
        ],
        note: "Last observed on a background GraphQL response; expires at reset.",
      },
      {
        id: "d1",
        title: "D1 · background sync",
        facts: [
          ["Rows read", usage ? count(sum("rows_read")) : "Unavailable"],
          ["Rows written", usage ? count(sum("rows_written")) : "Unavailable"],
          ["Runs / queue batches", count(sum("scheduled")) + " / " + count(sum("batches"))],
          ["First sample", when(hours[0]?.first)],
        ],
        note: "Last 24 UTC hours of scheduled runs and queue batches (excludes HTTP requests).",
      },
    ],
  };
}

export function syncPage(snapshot, now = Date.now()) {
  return spaResponse("Feed sync", syncData(snapshot, now), 200);
}
