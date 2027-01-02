import { useCallback, useEffect, useRef, useState } from "preact/hooks";
import { fetchSync } from "./api.js";
import { FALLBACK_EVERY, isLiveConnected, onLiveStatus, subscribeLive } from "./live.js";
import {
  IconActivity,
  IconAlertTriangle,
  IconDatabase,
  IconPause,
  IconPlay,
  IconSync,
  IconZap,
} from "./icons.jsx";

const count = (n) => Number(n ?? 0).toLocaleString("en-US");
const INTERVAL = 60_000;

const PANEL_ICONS = {
  indexing: <IconSync size={15} />,
  queue: <IconActivity size={15} />,
  graphql: <IconZap size={15} />,
  d1: <IconDatabase size={15} />,
};

export function SyncView({ initial }) {
  const [data, setData] = useState(() => (initial?.view === "sync" ? initial : null));
  const [loading, setLoading] = useState(() => initial?.view !== "sync");
  const [paused, setPaused] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [status, setStatus] = useState(() => (isLiveConnected() ? "Live updates" : "Updates every minute"));

  const initialSyncRef = useRef(initial?.view === "sync" ? initial : null);
  const dataRef = useRef(data);
  dataRef.current = data;
  const baselineRef = useRef(
    initial?.view === "sync"
      ? { indexed: initial.progress?.backfilled ?? 0, total: initial.progress?.repositories ?? 0 }
      : null,
  );
  const stateRef = useRef({ paused: false, timer: null, active: null, pendingPush: false, progress: "" });
  stateRef.current.paused = paused;

  const schedule = useCallback((delay, fn) => {
    const s = stateRef.current;
    clearTimeout(s.timer);
    s.active?.abort();
    s.active = null;
    if (!s.paused && !document.hidden) s.timer = setTimeout(fn, delay);
  }, []);

  const refresh = useCallback(
    async (manual = false) => {
      const s = stateRef.current;
      if (!manual && (s.paused || document.hidden)) return;
      s.active?.abort();
      const controller = new AbortController();
      s.active = controller;
      if (!dataRef.current) setLoading(true);
      setRefreshing(true);
      const timeout = setTimeout(() => controller.abort(), 15_000);
      let failed = false;
      try {
        const next = await fetchSync(controller.signal);
        if (s.active !== controller) return;
        if (!baselineRef.current) {
          baselineRef.current = {
            indexed: next.progress?.backfilled ?? 0,
            total: next.progress?.repositories ?? 0,
          };
        }
        const change = (next.progress?.backfilled ?? 0) - baselineRef.current.indexed;
        s.progress =
          next.progress?.repositories === baselineRef.current.total && change > 0
            ? ` · ${change} more indexed since opening`
            : "";
        setData(next);
        setLoading(false);
        const label = s.paused ? "Updates paused" : isLiveConnected() ? "Live updates" : "Updates every minute";
        setStatus(label + s.progress);
      } catch {
        failed = true;
        if (s.active === controller) {
          setStatus(
            dataRef.current
              ? "Refresh failed. Retrying in a minute. Showing the previous snapshot."
              : "Refresh failed. Retrying in a minute.",
          );
          setLoading(false);
        }
      } finally {
        clearTimeout(timeout);
        if (s.active === controller) {
          s.active = null;
          setRefreshing(false);
          if (s.pendingPush && !s.paused && !document.hidden) {
            s.pendingPush = false;
            refresh(false);
          } else if (!s.paused) {
            schedule(!failed && isLiveConnected() ? FALLBACK_EVERY : INTERVAL, () => refresh(false));
          }
        }
      }
    },
    [schedule],
  );

  useEffect(() => {
    const s = stateRef.current;
    if (!initialSyncRef.current) {
      refresh(true);
    } else {
      schedule(isLiveConnected() ? FALLBACK_EVERY : INTERVAL, () => refresh(false));
    }
    const onVisibility = () => {
      if (!document.hidden && !stateRef.current.paused) schedule(0, () => refresh(false));
    };
    const unsubLive = subscribeLive(["sync"], () => {
      if (s.paused || document.hidden) return;
      if (s.active) {
        s.pendingPush = true;
        return;
      }
      refresh(false);
    });
    const unsubStatus = onLiveStatus((connected) => {
      if (s.paused || document.hidden) return;
      setStatus((prev) =>
        prev.startsWith("Updates every minute") || prev.startsWith("Live updates")
          ? (connected ? "Live updates" : "Updates every minute") + s.progress
          : prev,
      );
      if (!s.active) schedule(connected ? FALLBACK_EVERY : INTERVAL, () => refresh(false));
    });
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      unsubLive();
      unsubStatus();
      clearTimeout(s.timer);
      const active = s.active;
      s.active = null;
      s.pendingPush = false;
      active?.abort();
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [refresh, schedule]);

  const togglePause = () => {
    const s = stateRef.current;
    const nextPaused = !s.paused;
    s.paused = nextPaused;
    setPaused(nextPaused);
    if (nextPaused) {
      clearTimeout(s.timer);
      const active = s.active;
      s.active = null;
      active?.abort();
      setLoading(false);
      setRefreshing(false);
      setStatus("Updates paused" + s.progress);
    } else {
      setStatus("Checking…");
      refresh(true);
    }
  };

  return (
    <div class="sync" id="sync-view">
      <div class="sync-header">
        <h1>Feed sync</h1>
        <div class="sync-controls">
          <span id="sync-status" class="note" role="status">{status}</span>
          <button
            type="button"
            class="btn ghost"
            disabled={refreshing}
            onClick={() => refresh(true)}
          >
            <IconSync size={14} spin={refreshing} />
            <span>Refresh</span>
          </button>
          <button
            id="sync-pause"
            type="button"
            class="btn ghost"
            onClick={togglePause}
          >
            {paused ? <IconPlay size={13} /> : <IconPause size={13} />}
            <span>{paused ? "Resume" : "Pause"}</span>
          </button>
        </div>
      </div>

      <div
        id="sync-snapshot"
        data-indexed={data?.progress?.backfilled ?? 0}
        data-total={data?.progress?.repositories ?? 0}
      >
        {loading && !data ? (
          <p class="empty">Loading sync status…</p>
        ) : !data && paused ? (
          <p class="empty">Updates paused — select Resume or Refresh to load a snapshot.</p>
        ) : !data ? (
          <div class="doubt" role="alert">
            <div class="doubt-head">
              <IconAlertTriangle size={16} />
              <b>Could not load sync status</b>
            </div>
            <p>The Worker did not answer. Check your connection or try refreshing.</p>
            <p>
              <button type="button" class="btn" disabled={refreshing} onClick={() => refresh(true)}>
                Try again
              </button>
            </p>
          </div>
        ) : !data.configured ? (
          <div class="doubt">
            <div class="doubt-head">
              <IconAlertTriangle size={16} />
              <b>GitHub App required</b>
            </div>
            <p>Configure the GitHub App to collect repository activity.</p>
          </div>
        ) : (
          <>
            {data.warnings?.map((text, i) => (
              <div key={i} class="doubt" role="status">
                <div class="doubt-head">
                  <IconAlertTriangle size={16} />
                  <span>{text}</span>
                </div>
              </div>
            ))}

            {data.coverage && (
              <div class="coverage">
                <div class="coverage-top">
                  <strong>
                    {count(data.coverage.backfilled)} of {count(data.coverage.repositories)}
                  </strong>{" "}
                  <span>public repositories indexed</span>
                </div>
                {data.coverage.repositories > 0 && (
                  <progress
                    aria-label="Repositories indexed"
                    value={data.coverage.backfilled}
                    max={data.coverage.repositories}
                  />
                )}
                <p class="note">
                  {count(data.coverage.missing)} awaiting first scan · {count(data.coverage.failed)} failed checks · Snapshot {data.coverage.snapshotAt}
                </p>
              </div>
            )}

            <div class="panels">
              {data.panels?.map((panel) => (
                <section key={panel.id} class="sync-card">
                  <h2>
                    {PANEL_ICONS[panel.id]}
                    <span>{panel.title}</span>
                  </h2>
                  <dl>
                    {panel.facts.map(([label, value]) => (
                      <div key={label} class="dl-row">
                        <dt>{label}</dt>
                        <dd>{value}</dd>
                      </div>
                    ))}
                  </dl>
                  <p class="note">{panel.note}</p>
                </section>
              ))}
            </div>
          </>
        )}
      </div>
    </div>
  );
}
