import { useState } from "preact/hooks";
import {
  IconAlertTriangle,
  IconBan,
  IconCheckCircle,
  IconClock,
  IconExternal,
  IconEyeOff,
  IconGitHub,
  IconParking,
  IconShieldAlert,
  IconUndo,
} from "./icons.jsx";
import { repoOf } from "./api.js";

const num = (n) => Number(n ?? 0).toLocaleString("en");

// History can include many short-lived incidents. Read it only on request.
function IncidentHistory() {
  const [events, setEvents] = useState([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState(false);
  const [more, setMore] = useState(false);

  async function load(before) {
    if (loading) return;
    setLoading(true);
    setError(false);
    try {
      const response = await fetch("/ui/incidents" + (before ? `?before=${before}` : ""), {
        signal: AbortSignal.timeout(10000),
      });
      if (!response.ok) throw Error();
      const page = await response.json();
      setEvents(before ? [...events, ...page] : page);
      setMore(page.length === 100);
    } catch {
      setError(true);
    } finally {
      setLoading(false);
    }
  }

  return (
    <section class="settings-card" id="incident-history">
      <div class="settings-head">
        <h2><IconClock size={15} /> Incident history</h2>
        <p class="note">Includes incidents that cleared before they reached Inbox.</p>
        <button type="button" class="btn" disabled={loading} onClick={() => load()}>
          {loading ? "Loading…" : events.length ? "Refresh" : "Show history"}
        </button>
        {error && <p role="alert">Couldn’t read incident history. Try again.</p>}
      </div>
      <ul class="settings-list">
        {events.map(event => (
          <li class="row settings-row" key={event.event}>
            <span class="title">{event.title}</span>
            <span class="meta">
              {event.state} · {event.provider} · {event.resource} · {event.kind} · {event.external_id} · {new Date(event.received * 1000).toLocaleString()}
            </span>
          </li>
        ))}
      </ul>
      {more && <button type="button" class="btn" disabled={loading} onClick={() => load(events.at(-1).event)}>Show older</button>}
    </section>
  );
}

export function SettingsView({ data, busy, onUndoDone, onUnignore, onUnignoreRepo, onUnpark, onIgnoreUnseen, onIgnoreRepo, onNavigate, onOpenPull }) {
  const doneRows = data.done?.rows ?? [];
  const ignoredRows = data.ignored?.rows ?? [];
  const ignoredRepos = data.ignored_repositories ?? [];
  const parkedRows = data.parked?.rows ?? [];
  const unseenRows = data.unseen?.rows ?? [];
  const facts = data.proof?.facts ?? [];
  const overdue = Boolean(data.proof?.overdue);

  return (
    <div id="settings-view" class="settings-view">
      {doneRows.length > 0 && (
        <section class="settings-card" id="done">
          <div class="settings-head">
            <h2>
              <IconClock size={15} />
              <span>Recently done</span>
              <span class="count">{num(doneRows.length)}</span>
            </h2>
            <p class="note">{data.done.note}</p>
          </div>
          <ul class="settings-list">
            {doneRows.map((item) => (
              <li key={item.failure ? `failure-${item.failure}` : item.id} class="row settings-row">
                <a class="title" href={item.url}>
                  {item.title}
                </a>
                <span class="meta">{item.meta}</span>
                <div class="row-actions always">
                  <button
                    type="button"
                    class="btn"
                    disabled={busy}
                    aria-label={`Undo: ${item.title}`}
                    onClick={() => onUndoDone(item)}
                  >
                    <IconUndo size={14} />
                    <span>Undo</span>
                  </button>
                </div>
              </li>
            ))}
          </ul>
        </section>
      )}

      {data.hasIncidents && <IncidentHistory />}
      <section class="settings-card" id="ignored">
        <div class="settings-head">
          <h2>
            <IconEyeOff size={15} />
            <span>Ignored items</span>
            {ignoredRows.length > 0 && <span class="count">{num(ignoredRows.length)}</span>}
          </h2>
          <p class="note">
            {data.ignored?.note ?? "Items you ignore stay off Waiting for you, whoever writes there."}
          </p>
        </div>
        {ignoredRows.length > 0 ? (
          <ul class="settings-list">
            {ignoredRows.map((item) => (
              <li key={item.id} class="row settings-row">
                <a class="title" href={item.url}>
                  {item.title}
                </a>
                <span class="meta">{item.meta}</span>
                <div class="row-actions always">
                  <button
                    type="button"
                    class="btn"
                    disabled={busy}
                    aria-label={`Stop ignoring: ${item.title}`}
                    onClick={() => onUnignore(item)}
                  >
                    <IconUndo size={14} />
                    <span>Stop ignoring</span>
                  </button>
                </div>
              </li>
            ))}
          </ul>
        ) : (
          <p class="settings-empty">No ignored items.</p>
        )}
      </section>

      <section class="settings-card" id="ignored-repositories">
        <div class="settings-head">
          <h2>
            <IconBan size={15} />
            <span>Ignored repositories</span>
            {ignoredRepos.length > 0 && <span class="count">{num(ignoredRepos.length)}</span>}
          </h2>
          <p class="note">
            Current and future items in ignored repositories stay out of Waiting for you and Unseen items. Security reports and Ship are unaffected.
          </p>
        </div>
        {ignoredRepos.length > 0 ? (
          <ul class="settings-list">
            {ignoredRepos.map((entry) => (
              <li key={entry.repo_id} class="row settings-row">
                <a class="title" href={`https://github.com/${entry.repo}`}>
                  {entry.repo}
                </a>
                <span class="meta">Repository notifications muted</span>
                <div class="row-actions always">
                  <button
                    type="button"
                    class="btn"
                    disabled={busy}
                    aria-label={`Stop ignoring: ${entry.repo}`}
                    onClick={() => onUnignoreRepo(entry)}
                  >
                    <IconUndo size={14} />
                    <span>Stop ignoring</span>
                  </button>
                </div>
              </li>
            ))}
          </ul>
        ) : (
          <p class="settings-empty">No ignored repositories.</p>
        )}
      </section>

      <section class="settings-card" id="parked">
        <div class="settings-head">
          <h2>
            <IconParking size={15} />
            <span>Parked pull requests</span>
            {parkedRows.length > 0 && <span class="count">{num(parkedRows.length)}</span>}
          </h2>
          <p class="note">
            {data.parked?.note ?? "Parked pull requests stay off Ship until another person writes there."}
          </p>
        </div>
        {parkedRows.length > 0 ? (
          <ul class="settings-list">
            {parkedRows.map((pull) => (
              <li key={pull.name} class="row settings-row">
                <a
                  class="title"
                  href={`/ship/${pull.name.replace("#", "/")}`}
                  onClick={(e) => {
                    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0 || !onOpenPull) return;
                    e.preventDefault();
                    const [repo, numStr] = pull.name.split("#");
                    onOpenPull(repo, Number(numStr));
                  }}
                >
                  {pull.title}
                </a>
                <span class="meta">{pull.meta}</span>
                <div class="row-actions always">
                  <button
                    type="button"
                    class="btn"
                    disabled={busy}
                    aria-label={`Unpark: ${pull.title}`}
                    onClick={() => onUnpark(pull)}
                  >
                    <IconUndo size={14} />
                    <span>Unpark</span>
                  </button>
                  <a
                    class="icon-btn github"
                    href={pull.url}
                    target="_blank"
                    rel="noopener noreferrer"
                    aria-label={`Open ${pull.name} on GitHub`}
                  >
                    <IconGitHub size={16} />
                  </a>
                </div>
              </li>
            ))}
          </ul>
        ) : (
          <p class="settings-empty">No parked pull requests.</p>
        )}
      </section>

      <section class="settings-card" id="unseen">
        <div class="settings-head">
          <h2>
            <IconShieldAlert size={15} />
            <span>Unseen items</span>
            {unseenRows.length > 0 && <span class="count">{num(unseenRows.length)}</span>}
          </h2>
          <p class="note">
            {data.unseen?.note ?? "Private or inaccessible items that guichet can't look into appear here."}
          </p>
        </div>
        {unseenRows.length > 0 ? (
          <ul class="settings-list">
            {unseenRows.map((item, i) => {
              const repo = repoOf(item.name);
              return (
                <li key={item.id ?? `${item.name}-${i}`} class="row settings-row">
                  <a class="title" href={item.url}>
                    {item.title}
                  </a>
                  <span class="meta">{item.meta}</span>
                  <div class="row-actions always">
                    {item.id != null && (
                      <button
                        type="button"
                        class="btn ghost"
                        disabled={busy}
                        aria-label={`Hide: ${item.title}`}
                        onClick={() => onIgnoreUnseen(item)}
                      >
                        <IconEyeOff size={14} />
                        <span>Hide</span>
                      </button>
                    )}
                    {item.repo_id != null && (
                      <button
                        type="button"
                        class="btn ghost"
                        disabled={busy}
                        aria-label={`Ignore repository: ${repo}`}
                        onClick={() => onIgnoreRepo(item.repo_id, repo)}
                      >
                        <IconBan size={14} />
                        <span>Ignore repo</span>
                      </button>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        ) : (
          <p class="settings-empty">guichet can look into every notified item.</p>
        )}
      </section>

      <section class="settings-card" id="proof">
        <div class="settings-head">
          <h2>
            {overdue ? <IconAlertTriangle size={15} /> : <IconCheckCircle size={15} />}
            <span>Coverage &amp; health checks</span>
            {overdue && <span class="chip bad">Check overdue</span>}
          </h2>
          <p class="note">
            How guichet verifies that nothing is missing.{" "}
            <a
              href="/sync"
              onClick={(e) => {
                if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0 || !onNavigate) return;
                e.preventDefault();
                onNavigate("sync");
              }}
            >
              Open Feed sync <IconExternal size={13} />
            </a>
          </p>
        </div>
        <ul class="proof-list">
          {facts.map((fact, i) => (
            <li key={i} class={fact.bad ? "bad" : undefined}>
              {fact.bad ? <IconAlertTriangle size={14} /> : <IconCheckCircle size={14} />}
              <span>{fact.text}</span>
            </li>
          ))}
        </ul>
      </section>
    </div>
  );
}
