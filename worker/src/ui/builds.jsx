import { useEffect, useState } from "preact/hooks";
import { subscribeLive } from "./live.js";
import { IconSync } from "./icons.jsx";
import { Queues } from "./queues.jsx";

const active = state => state === "running" || state === "queued";

function BuildRow({ row }) {
  const { provider, updated, stale, build: b } = row;
  const tone = stale ? "stale" : b.state;
  const target = b.repo + (b.item ? "#" + b.item : "");
  return (
    <li class="build-row">
      <div>
        <div class="build-name">
          <strong>{target}</strong>
          <span>{b.task}</span>
          <span class={`build-state ${tone}`}>{b.state.replaceAll("_", " ")}{stale && " · stale"}</span>
        </div>
        {b.summary && <p>{b.summary}</p>}
        <div class="build-source">{provider} · {b.id} · {new Date(updated * 1000).toLocaleString()}</div>
      </div>
      <div class="build-links">
        {b.url && <a href={b.url} rel="noreferrer">Build</a>}
        {b.logs && <a href={b.logs} rel="noreferrer">Logs</a>}
        {b.artifacts?.map((a, i) => <a key={i} href={a.url} rel="noreferrer">{a.name}</a>)}
      </div>
    </li>
  );
}

export function BuildsView({ initial }) {
  const [data, setData] = useState(initial?.view === "builds" ? initial : null);
  const [query, setQuery] = useState("");
  const [error, setError] = useState(false);
  const [revision, setRevision] = useState(0);
  const [now, setNow] = useState(() => Date.now() / 1000);
  // The times go on between two refreshes.
  useEffect(() => {
    const clock = setInterval(() => setNow(Date.now() / 1000), 10000);
    return () => clearInterval(clock);
  }, []);
  useEffect(() => {
    const controller = new AbortController();
    let timer;
    let fetching = false;
    let pending = false;
    const changed = () => {
      if (pending || document.hidden) return;
      pending = true;
      if (!fetching) schedule();
    };
    async function refresh() {
      pending = false;
      fetching = true;
      try {
        const response = await fetch("/ui/builds", {
          redirect: "error", cache: "no-store",
          signal: AbortSignal.any([controller.signal, AbortSignal.timeout(15000)]),
        });
        if (!response.ok) throw Error();
        const next = await response.json();
        if (controller.signal.aborted) return;
        setData(next);
        setNow(Date.now() / 1000);
        setError(false);
      } catch {
        if (!controller.signal.aborted) setError(true);
      }
      fetching = false;
      if (!controller.signal.aborted) schedule();
    }
    function schedule() {
      clearTimeout(timer);
      timer = setTimeout(() => {
        if (document.hidden) {
          pending = false;
          schedule();
        } else refresh();
      }, pending ? 500 : 30000);
    }
    if (initial?.view === "builds" && !revision) schedule();
    else refresh();
    const unsubscribe = subscribeLive(["builds"], changed);
    document.addEventListener("visibilitychange", changed);
    return () => {
      unsubscribe();
      document.removeEventListener("visibilitychange", changed);
      controller.abort();
      clearTimeout(timer);
    };
  }, [revision, initial]);

  const q = query.trim().toLowerCase();
  const rows = (data?.rows ?? []).filter(({ provider, stale, build: b }) =>
    [provider, b.repo, b.task, b.id, b.state, b.state.replaceAll("_", " "), stale ? "stale" : ""].some(v => v.toLowerCase().includes(q)));
  return (
    <section class="builds">
      <div class="bar">
        <h1>Builds</h1>
        <button class="btn" type="button" onClick={() => setRevision(n => n + 1)}><IconSync /> Refresh</button>
      </div>
      <input type="search" aria-label="Filter builds" placeholder="Filter by repository, runner, workflow, provider, task or state"
        value={query} onInput={e => setQuery(e.currentTarget.value)} />
      {error && <p role="alert">Couldn’t refresh builds.{data && " Showing the last snapshot."}</p>}
      {!data && !error && <p>Loading builds…</p>}
      {data && <Queues queues={data.queues} query={q} now={now} />}
      {data && <h2>Reported builds</h2>}
      {data?.truncated && <p>Only the latest 100 builds are shown.</p>}
      {data && !rows.length && <p>{q ? "No matching builds." : "No builds reported."}</p>}
      {["In progress", "Finished"].map((label, index) => {
        const group = rows.filter(row => active(row.build.state) === (index === 0));
        return group.length > 0 && <section key={label}>
          <h3>{label} · {group.length}</h3>
          <ul>{group.map(row => <BuildRow key={row.provider + "/" + row.build.id} row={row} />)}</ul>
        </section>;
      })}
    </section>
  );
}
