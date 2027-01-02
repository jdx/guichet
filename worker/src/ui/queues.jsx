import { Trend, Waited } from "./queue-charts.jsx";

/** How long something has lasted, such as `1h 20m`. */
export function lasted(seconds) {
  const s = Math.max(0, Math.floor(seconds));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  return h < 24 ? `${h}h ${m % 60}m` : `${Math.floor(h / 24)}d ${h % 24}h`;
}

/** Many times longer than usual, and long enough to matter. */
const isLong = (wait, usual) => usual != null && wait > Math.max(300, usual * 5);

const text = job => [job.repo, job.workflow, job.job, job.branch].filter(Boolean);

function Jobs({ jobs, now }) {
  return (
    <ul>
      {jobs.map(job => (
        <li class="queue-job" key={job.url}>
          <a href={job.url} rel="noreferrer">{job.repo}</a>
          <span>{[job.workflow, job.job].filter(Boolean).join(" / ")}</span>
          {job.branch && <span class="queue-soft">{job.branch}</span>}
          <span class="queue-time">{lasted(now - job.since)}</span>
        </li>
      ))}
    </ul>
  );
}

function Runner({ row, now, filtered, charted, truncated }) {
  const { runner, usual, waiting, running, chart } = row;
  const wait = waiting.length ? now - waiting[0].since : 0;
  return (
    <li class="queue-runner">
      <div class="build-name">
        <strong>{runner}</strong>
        <span>{waiting.length} waiting · {running.length} running</span>
        {waiting.length > 0 && (
          <span class={`build-state ${isLong(wait, usual) ? "stale" : "cancelled"}`}>longest wait {lasted(wait)}</span>
        )}
        {usual != null && <span class="queue-soft">usually {lasted(usual)}</span>}
      </div>
      {charted && chart && <Trend chart={chart} name={runner} waiting={truncated ? null : waiting.length} running={truncated ? null : running.length} />}
      {charted && chart && <Waited days={chart.days} lasted={lasted} />}
      {waiting.length > 0 && <Jobs jobs={waiting} now={now} />}
      {running.length > 0 && (
        <details open={filtered}>
          <summary>{running.length} running</summary>
          <Jobs jobs={running} now={now} />
        </details>
      )}
    </li>
  );
}

/** Which jobs of GitHub Actions run, and which wait for a runner. */
export function Queues({ queues, query, now }) {
  if (!queues) return null;
  const matches = (job, ...more) => [...more, ...text(job)].some(v => v.toLowerCase().includes(query));
  const runners = queues.runners
    .map(row => ({
      ...row,
      waiting: row.waiting.filter(job => matches(job, row.runner, "waiting")),
      running: row.running.filter(job => matches(job, row.runner, "running")),
    }))
    .filter(row => row.waiting.length + row.running.length);
  // A chart is about all jobs of a runner, so it would mislead next to some of them.
  const isNamed = ({ runner }) => runner.toLowerCase().includes(query);
  const idle = (queues.idle ?? []).filter(isNamed);
  const charted = [...runners, ...idle].some(row => row.chart && isNamed(row));
  const held = queues.held.filter(job => matches(job, "waiting"));
  const unsure = queues.behind > 0 || queues.problems.length > 0;
  return (
    <section class="queues">
      <h2>CI queues</h2>
      {!queues.configured && <p>CI queues need a <a href="https://guichet.jdx.dev/start#a-limit-of-its-own">GitHub App</a>.</p>}
      {queues.configured && !queues.events && (
        <p>No job events arrived in the last day, so jobs can be missing. <a href="https://guichet.jdx.dev/builds#ci-queues">Turn them on</a></p>
      )}
      {queues.configured && unsure && (
        <div class="queue-doubt">
          {queues.behind > 0 && <p>{queues.behind} {queues.behind === 1 ? "repository wasn’t" : "repositories weren’t"} checked in time, so jobs can be missing or over.</p>}
          {queues.problems.map(({ repo, why }) => <p key={repo}>{repo} couldn’t be read completely: {why}</p>)}
        </div>
      )}
      {queues.truncated && <p>Only the first 500 jobs are shown.</p>}
      {queues.configured && !runners.length && !held.length && (
        <p>{query ? "No matching jobs." : unsure || !queues.events ? "No known jobs are waiting or running." : "No jobs are waiting or running."}</p>
      )}
      <ul>{runners.map(row => <Runner key={row.runner} row={row} now={now} filtered={Boolean(query)} charted={isNamed(row)} truncated={queues.truncated} />)}</ul>
      {held.length > 0 && (
        <div class="queue-runner">
          <div class="build-name"><strong>Waiting for another run or job</strong><span>{held.length}</span></div>
          <Jobs jobs={held} now={now} />
        </div>
      )}
      {idle.length > 0 && (
        <details class="queue-runner" open={Boolean(query)}>
          <summary>{idle.length} idle {idle.length === 1 ? "runner type" : "runner types"} with jobs in the last week</summary>
          <ul>{idle.map(row => <Runner key={row.runner} row={row} now={now} charted />)}</ul>
        </details>
      )}
      {charted && <p class="queue-note">Charts come from the jobs that GitHub reported. Where events are missing, they are too low.{queues.uncharted > 0 && ` Only the 100 busiest runner types have one. ${queues.uncharted} more had jobs in the last week.`}</p>}
    </section>
  );
}
