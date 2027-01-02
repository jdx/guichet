import { useCallback, useEffect, useMemo, useRef, useState } from "preact/hooks";
import { fetchActivity, markActivityRead } from "./api.js";
import { FALLBACK_EVERY, isLiveConnected, onLiveStatus, subscribeLive } from "./live.js";
import {
  IconAlertTriangle,
  IconBookmark,
  IconCheck,
  IconCheckSquare,
  IconChevronDown,
  IconChevronRight,
  IconExternal,
  IconEye,
  IconFilter,
  IconPause,
  IconPlay,
  IconSearch,
  IconX,
} from "./icons.jsx";

const SAVED_PREFIX = "guichet.activity.v1.";
const INTERVAL = 60_000;
const FILTER_FIELDS = ["owner", "search", "unread", "kind", "state", "since", "repository", "author", "label", "assignee", "bot"];

const KINDS = [
  ["all", "All activity"],
  ["issue", "Issues"],
  ["discussion", "Discussions"],
  ["pull_request", "Pull requests"],
  ["workflow", "Failed workflows"],
];
const STATES = [
  ["all", "All states"],
  ["open", "Open"],
  ["unanswered", "Open without comments"],
];

function emptyFilters() {
  return {
    search: "",
    owner: "",
    since: "",
    kind: "all",
    state: "all",
    unread: false,
    bot: "all",
    repository: "",
    author: "",
    label: "",
    assignee: "",
    after: "",
  };
}

function filtersFromSearch(search = "") {
  const params = new URLSearchParams(search);
  const f = emptyFilters();
  for (const field of ["search", "owner", "since", "repository", "author", "label", "assignee", "after"]) {
    const val = params.get(field);
    if (val) f[field] = val;
  }
  const kind = params.get("kind");
  if (kind && KINDS.some(([v]) => v === kind)) f.kind = kind;
  const state = params.get("state");
  if (state && STATES.some(([v]) => v === state)) f.state = state;
  const bot = params.get("bot");
  if (bot && ["all", "only", "exclude"].includes(bot)) f.bot = bot;
  const unread = params.get("unread");
  f.unread = unread === "1" || unread === "true";
  return f;
}

function filtersToQuery(draft, includeAfter = false) {
  const params = new URLSearchParams();
  const map = {
    owner: draft.owner?.trim(),
    search: draft.search?.trim(),
    unread: draft.unread ? "1" : "",
    kind: draft.kind && draft.kind !== "all" ? draft.kind : "",
    state: draft.state && draft.state !== "all" ? draft.state : "",
    since: draft.since?.trim(),
    repository: draft.repository?.trim(),
    author: draft.author?.trim(),
    label: draft.label?.trim(),
    assignee: draft.assignee?.trim(),
    bot: draft.bot && draft.bot !== "all" ? draft.bot : "",
  };
  for (const field of FILTER_FIELDS) {
    if (map[field]) params.set(field, map[field]);
  }
  if (includeAfter && draft.after) params.set("after", draft.after);
  return params.toString();
}

function normalizeSavedQuery(raw) {
  const values = new URLSearchParams(raw ?? "");
  const result = new URLSearchParams();
  for (const field of FILTER_FIELDS) {
    const value = values.get(field)?.trim();
    if (value && !(value === "all" && (field === "kind" || field === "state" || field === "bot"))) {
      result.set(field, value);
    }
  }
  return result.toString();
}

function loadSavedViews() {
  try {
    return Object.keys(localStorage)
      .filter((k) => k.startsWith(SAVED_PREFIX))
      .sort()
      .map((key) => ({
        key,
        name: key.slice(SAVED_PREFIX.length),
        query: normalizeSavedQuery(localStorage.getItem(key)),
      }));
  } catch {
    return null;
  }
}

function fingerprint(payload) {
  if (!payload) return "";
  return JSON.stringify([
    payload.error ?? null,
    payload.coverage ?? null,
    payload.checked ?? null,
    payload.warnings ?? [],
    payload.next ?? null,
    (payload.entries ?? []).map((e) => [e.repo, e.kind, e.number, e.title, e.closed, e.updated, e.comments, e.receipt?.read ?? null]),
  ]);
}

function countAdvanced(f) {
  let n = 0;
  if (f.owner?.trim()) n++;
  if (f.since?.trim()) n++;
  if (f.repository?.trim()) n++;
  if (f.author?.trim()) n++;
  if (f.label?.trim()) n++;
  if (f.assignee?.trim()) n++;
  if (f.bot && f.bot !== "all") n++;
  return n;
}

export function ActivityView({ initial, search, onNavigateQuery }) {
  const [data, setData] = useState(() => (initial?.view === "activity" ? initial : null));
  const [loading, setLoading] = useState(() => initial?.view !== "activity");
  const [draft, setDraft] = useState(() =>
    initial?.view === "activity" ? { ...emptyFilters(), ...initial.filters } : filtersFromSearch(search),
  );
  const [moreOpen, setMoreOpen] = useState(() =>
    countAdvanced(initial?.view === "activity" ? initial.filters : filtersFromSearch(search)) > 0,
  );
  const [paused, setPaused] = useState(false);
  const [liveStatus, setLiveStatus] = useState(() => (isLiveConnected() ? "Live updates" : "Updates every minute"));
  const [pending, setPending] = useState(null);
  const [savedViews, setSavedViews] = useState(loadSavedViews);
  const [viewName, setViewName] = useState("");
  const [viewFeedback, setViewFeedback] = useState("");
  const [marking, setMarking] = useState(false);
  const [markError, setMarkError] = useState(null);
  const [reloadKey, setReloadKey] = useState(0);
  const [previewState, setPreviewState] = useState({ open: false, title: "", label: "", text: "" });

  const resultsRef = useRef(null);
  const controlsRef = useRef(null);
  const toggleRef = useRef(null);
  const showRef = useRef(null);
  const formRef = useRef(null);
  const viewNameRef = useRef(null);
  const dialogRef = useRef(null);
  const previewAbortRef = useRef(null);
  const mountedRef = useRef(true);
  const prevSearchRef = useRef(initial?.view === "activity" ? search : null);
  const dataSearchRef = useRef(initial?.view === "activity" && !initial.error ? search : null);
  const reloadKindRef = useRef("query");
  const initialConsumedRef = useRef(initial?.view === "activity");
  const dataRef = useRef(data);
  dataRef.current = data;

  useEffect(() => () => {
    mountedRef.current = false;
    previewAbortRef.current?.abort();
  }, []);

  const liveRef = useRef({
    paused: false,
    pending: null,
    pendingPush: false,
    missedWhileHidden: false,
    queryLoading: false,
    queryFailed: false,
    gen: 0,
    timer: null,
    request: null,
    delay: INTERVAL,
    last: Date.now(),
    pressed: new Set(),
    release: undefined,
    deferred: false,
    search,
  });
  liveRef.current.paused = paused;
  liveRef.current.search = search;

  const isHistorical = Boolean(new URLSearchParams(search).get("after"));

  // Fetch when URL search changes (or on explicit retry/mark-read refresh), unless already hydrated on first render.
  useEffect(() => {
    const searchChanged = prevSearchRef.current !== search;
    prevSearchRef.current = search;
    if (initialConsumedRef.current && reloadKey === 0) {
      initialConsumedRef.current = false;
      return;
    }
    initialConsumedRef.current = false;
    const isMarkReload = !searchChanged && reloadKindRef.current === "mark";
    reloadKindRef.current = "query";
    const controller = new AbortController();
    const s = liveRef.current;
    const myGen = ++s.gen;
    s.queryLoading = true;
    s.request?.abort();
    s.request = null;
    const requestedFilters = filtersFromSearch(search);
    if (searchChanged) setDraft(requestedFilters);
    setLoading(true);
    setPending(null);
    setMarkError(null);
    s.pending = null;
    const settleQuery = (failed = false) => {
      s.queryLoading = false;
      s.queryFailed = failed;
      if (s.paused || document.hidden) return;
      if (s.pendingPush) {
        s.pendingPush = false;
        s.refresh?.();
      } else {
        s.schedule?.(failed ? INTERVAL : undefined);
      }
    };
    fetchActivity(search, controller.signal)
      .then(({ ok, data: next }) => {
        if (controller.signal.aborted || myGen !== s.gen) return;
        const failed = !ok || Boolean(next?.error);
        const canPreserve = isMarkReload && dataRef.current && !dataRef.current.error && dataSearchRef.current === search;
        if (canPreserve && failed) {
          setMarkError({ message: "Marked as read, but could not refresh the list — try again.", staleRefresh: true });
          setLoading(false);
          settleQuery(true);
          return;
        }
        dataSearchRef.current = !failed ? search : null;
        setData(next);
        if (searchChanged && next.filters) setDraft({ ...emptyFilters(), ...next.filters });
        setLoading(false);
        setLiveStatus(s.paused ? "Updates paused" : isLiveConnected() ? "Live updates" : "Updates every minute");
        s.delay = INTERVAL;
        s.last = Date.now();
        settleQuery(failed);
      })
      .catch(() => {
        if (controller.signal.aborted || myGen !== s.gen) return;
        if (isMarkReload && dataRef.current && !dataRef.current.error && dataSearchRef.current === search) {
          setMarkError({ message: "Marked as read, but could not refresh the list — try again.", staleRefresh: true });
          setLoading(false);
          settleQuery(true);
          return;
        }
        dataSearchRef.current = null;
        setData({ view: "activity", filters: requestedFilters, error: "Unable to load activity." });
        setLoading(false);
        settleQuery(true);
      });
    return () => {
      controller.abort();
      if (myGen === s.gen) s.queryLoading = false;
    };
  }, [reloadKey, search]);

  // Keep saved views synced across browser tabs.
  useEffect(() => {
    const onStorage = () => {
      const loaded = loadSavedViews();
      if (loaded === null) setViewFeedback("Cannot read saved views.");
      else setSavedViews(loaded);
    };
    addEventListener("storage", onStorage);
    return () => removeEventListener("storage", onStorage);
  }, []);

  // Touch/focus/scroll-safe live refresh on page 1.
  useEffect(() => {
    if (isHistorical) return;
    const s = liveRef.current;
    const busyEl = (el) => Boolean(el && (el.contains(document.activeElement) || el.matches(":hover")));
    const pointer = (e) => `${e.pointerType}:${e.pointerId}`;

    const applyPending = () => {
      if (!s.pending) return;
      dataSearchRef.current = s.search;
      setData(s.pending);
      setMarkError((prev) => (prev?.staleRefresh ? null : prev));
      s.pending = null;
      setPending(null);
      if (s.delay === INTERVAL) setLiveStatus("Updated just now");
    };

    const reconcile = () => {
      s.deferred = document.hidden || s.pressed.size > 0 || s.release !== undefined;
      if (s.deferred) return;
      const interacting = busyEl(controlsRef.current);
      if (s.pending && fingerprint(s.pending) === fingerprint(dataRef.current)) {
        s.pending = null;
        setPending(null);
        setMarkError((prev) => (prev?.staleRefresh ? null : prev));
      }
      if (!s.pending && document.activeElement === showRef.current) {
        toggleRef.current?.focus({ preventScroll: true });
      }
      setPending(s.pending);
      if (s.delay > INTERVAL) {
        setLiveStatus("Refresh failed. Showing the previous results. Retrying…");
        return;
      }
      setLiveStatus(s.pending ? "Activity changed" : "Up to date");
      if (
        s.pending &&
        !dialogRef.current?.open &&
        !scrollY &&
        !interacting &&
        !busyEl(resultsRef.current) &&
        !getSelection()?.toString()
      ) {
        applyPending();
      }
    };

    const nextInterval = () =>
      s.delay > INTERVAL ? s.delay : s.queryFailed ? INTERVAL : isLiveConnected() ? FALLBACK_EVERY : INTERVAL;

    const schedule = (ms = nextInterval()) => {
      clearTimeout(s.timer);
      if (!s.paused && !document.hidden) s.timer = setTimeout(refresh, ms);
    };

    const refresh = async () => {
      if (s.paused || document.hidden || s.request || s.queryLoading) return;
      s.missedWhileHidden = false;
      const myGen = ++s.gen;
      const controller = new AbortController();
      s.request = controller;
      const timeout = setTimeout(() => controller.abort(), 15_000);
      try {
        const { ok, data: incoming } = await fetchActivity(s.search, controller.signal);
        if (!ok || incoming?.error) throw new Error();
        if (s.request !== controller || myGen !== s.gen) return;
        s.last = Date.now();
        s.delay = INTERVAL;
        s.queryFailed = false;
        s.pending = incoming;
        reconcile();
      } catch {
        if (s.request !== controller || myGen !== s.gen) return;
        s.delay = Math.min(5 * INTERVAL, s.delay * 2);
        reconcile();
      } finally {
        clearTimeout(timeout);
        if (s.request === controller) {
          s.request = null;
          if (s.pendingPush && !s.paused && !document.hidden && !s.queryLoading) {
            s.pendingPush = false;
            refresh();
          } else {
            schedule(nextInterval());
          }
        }
      }
    };

    const stop = () => {
      s.pressed.clear();
      if (s.pendingPush || s.request) s.missedWhileHidden = true;
      s.pendingPush = false;
      clearTimeout(s.timer);
      s.request?.abort();
      s.request = null;
    };

    const onPointerDown = (e) => s.pressed.add(pointer(e));
    const released = (e) => {
      if (!s.pressed.delete(pointer(e))) return;
      clearTimeout(s.release);
      s.release = setTimeout(() => {
        s.release = undefined;
        if (s.deferred && !s.paused && !document.hidden) reconcile();
      }, 350);
    };
    const onPointerMove = (e) => {
      if (e.pointerType !== "touch" && e.buttons === 0) released(e);
    };
    const onVisibility = () => {
      if (document.hidden) stop();
      else if (!s.paused) {
        if (s.deferred) reconcile();
        if (s.missedWhileHidden) {
          s.missedWhileHidden = false;
          if (s.queryLoading) s.pendingPush = true;
          else refresh();
        } else {
          schedule(Math.max(0, s.last + nextInterval() - Date.now()));
        }
      }
    };
    const unsubLive = subscribeLive(["activity"], () => {
      if (s.paused) return;
      if (document.hidden) {
        s.missedWhileHidden = true;
        return;
      }
      if (s.request || s.queryLoading) {
        s.pendingPush = true;
        return;
      }
      refresh();
    });
    const unsubStatus = onLiveStatus((connected) => {
      if (s.paused || document.hidden || s.request) return;
      if (s.delay === INTERVAL) {
        setLiveStatus((prev) =>
          prev === "Updates every minute" || prev === "Live updates"
            ? connected
              ? "Live updates"
              : "Updates every minute"
            : prev,
        );
      }
      schedule(Math.max(0, s.last + nextInterval() - Date.now()));
    });

    s.refresh = refresh;
    s.schedule = schedule;
    s.stop = stop;
    s.applyPending = applyPending;

    document.addEventListener("pointerdown", onPointerDown, true);
    document.addEventListener("pointerup", released, true);
    document.addEventListener("pointercancel", released, true);
    document.addEventListener("pointermove", onPointerMove, true);
    document.addEventListener("visibilitychange", onVisibility);
    schedule(nextInterval());

    return () => {
      stop();
      unsubLive();
      unsubStatus();
      clearTimeout(s.release);
      s.release = undefined;
      s.refresh = null;
      s.schedule = null;
      s.stop = null;
      s.applyPending = null;
      document.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("pointerup", released, true);
      document.removeEventListener("pointercancel", released, true);
      document.removeEventListener("pointermove", onPointerMove, true);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [isHistorical, reloadKey, search]);

  const togglePause = useCallback(() => {
    const s = liveRef.current;
    const nextPaused = !s.paused;
    s.paused = nextPaused;
    setPaused(nextPaused);
    if (nextPaused) {
      s.stop?.();
      s.deferred = false;
      s.missedWhileHidden = false;
      s.pending = null;
      setPending(null);
      setLiveStatus("Updates paused");
    } else {
      setLiveStatus("Checking…");
      s.refresh?.();
    }
  }, []);

  const showPending = useCallback(() => {
    const s = liveRef.current;
    if (!s.pending) return;
    s.applyPending?.();
    toggleRef.current?.focus({ preventScroll: true });
    resultsRef.current?.scrollIntoView();
  }, []);

  const openPreview = useCallback(async (entry) => {
    const dialog = dialogRef.current;
    if (!dialog || dialog.open) return;
    setPreviewState({ open: true, title: entry.title, label: "", text: "Loading conversation…" });
    dialog.showModal();
    previewAbortRef.current?.abort();
    const controller = new AbortController();
    previewAbortRef.current = controller;
    const busyUntil = Date.now() + 70_000;
    let timeout;
    try {
      let response;
      while (true) {
        timeout = setTimeout(() => controller.abort(), 60_000);
        response = await fetch("/activity/preview", {
          method: "POST",
          body: entry.url,
          signal: controller.signal,
          redirect: "error",
        });
        if (!response.ok) throw new Error();
        if (response.status !== 202) break;
        await response.text();
        clearTimeout(timeout);
        if (previewAbortRef.current !== controller || !dialog.open) return;
        if (Date.now() >= busyUntil) throw new Error();
        setPreviewState((prev) => ({ ...prev, text: "Waiting for the shared conversation…" }));
        await new Promise((done) => setTimeout(done, 1500));
        if (previewAbortRef.current !== controller || !dialog.open) return;
      }
      const payload = await response.json();
      if (previewAbortRef.current !== controller || !dialog.open) return;
      setPreviewState({ open: true, title: entry.title, label: payload.label ?? "", text: payload.text ?? "" });
    } catch {
      if (previewAbortRef.current === controller && dialog.open) {
        setPreviewState((prev) => ({ ...prev, text: "Preview unavailable. Select the title to read it on GitHub." }));
      }
    } finally {
      clearTimeout(timeout);
    }
  }, []);

  const markRead = useCallback(
    async (marks) => {
      if (!marks.length || marking || loading) return;
      const targetSearch = search;
      setMarkError(null);
      setMarking(true);
      try {
        await markActivityRead(marks, targetSearch);
        if (mountedRef.current) {
          reloadKindRef.current = "mark";
          setReloadKey((k) => k + 1);
        }
      } catch {
        if (mountedRef.current && liveRef.current.search === targetSearch) {
          setMarkError({ message: "Could not mark as read — try again.", staleRefresh: false });
        }
      } finally {
        if (mountedRef.current) setMarking(false);
      }
    },
    [loading, marking, search],
  );

  // Activity keyboard navigation: j/k move focus between .row .title; p preview; m mark read; o open.
  useEffect(() => {
    const onKey = (event) => {
      if (
        dialogRef.current?.open ||
        event.defaultPrevented ||
        event.isComposing ||
        event.altKey ||
        event.ctrlKey ||
        event.metaKey ||
        event.shiftKey ||
        (event.repeat && !["j", "k"].includes(event.key))
      ) {
        return;
      }
      const target = document.activeElement;
      if (target instanceof HTMLElement && (target.isContentEditable || target.closest("input,textarea,select,button,summary,form"))) {
        return;
      }
      const links = [...(resultsRef.current?.querySelectorAll(".row .title") ?? [])];
      if (!links.length) return;
      const index = links.indexOf(target);
      if (event.key === "j" || event.key === "k") {
        event.preventDefault();
        const step = event.key === "j" ? 1 : -1;
        const start = step > 0 ? 0 : links.length - 1;
        const link = links[index < 0 ? start : Math.max(0, Math.min(links.length - 1, index + step))];
        link.focus({ preventScroll: true });
        link.scrollIntoView({ block: "center" });
      } else if (index >= 0 && ["m", "o", "p"].includes(event.key)) {
        event.preventDefault();
        if (event.key === "o") target.click();
        else {
          const row = target.closest(".row");
          row?.querySelector(event.key === "m" ? ".mark-read-btn" : ".activity-preview-button")?.click();
        }
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);

  const applyFilters = (e) => {
    e?.preventDefault();
    const qs = filtersToQuery(draft, false);
    const nextSearch = qs ? `?${qs}` : "";
    if (nextSearch === search) {
      if (!marking) setReloadKey((k) => k + 1);
    } else {
      onNavigateQuery(qs ? `/activity?${qs}` : "/activity");
    }
  };

  const applyPreset = (qs) => (e) => {
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) return;
    e.preventDefault();
    onNavigateQuery(qs ? `/activity?${qs}` : "/activity");
  };

  const saveView = (e) => {
    e.preventDefault();
    const name = (viewNameRef.current?.value ?? viewName).trim();
    if (!name) {
      setViewFeedback("Enter a name for the view.");
      return;
    }
    if (formRef.current && !formRef.current.reportValidity()) return;
    if (new TextEncoder().encode(draft.search.trim()).length > 512) {
      setViewFeedback("Shorten the title search to 512 bytes or less.");
      return;
    }
    try {
      if (localStorage.getItem(SAVED_PREFIX + name) !== null) {
        setViewFeedback("That name is already saved. Choose another or remove the old view.");
        return;
      }
      localStorage.setItem(SAVED_PREFIX + name, filtersToQuery(draft, false));
      setSavedViews(loadSavedViews());
      setViewName("");
      if (viewNameRef.current) viewNameRef.current.value = "";
      setViewFeedback(`Saved “${name}” in this browser.`);
    } catch {
      setViewFeedback("Could not save filters in this browser.");
    }
  };

  const removeSavedView = (view) => {
    try {
      localStorage.removeItem(view.key);
      setSavedViews(loadSavedViews());
      setViewFeedback(`Removed “${view.name}”.`);
      viewNameRef.current?.focus();
    } catch {
      setViewFeedback("Could not remove this view.");
    }
  };

  const week = useMemo(() => new Date(Date.now() - 6 * 86400000).toISOString().slice(0, 10), []);
  const advancedCount = countAdvanced(draft);
  const hasAnyFilter = Boolean(filtersToQuery(draft, true));
  const unreadReceipts = useMemo(
    () => (data?.entries ?? []).map((e) => e.receipt).filter((r) => r && !r.read),
    [data?.entries],
  );

  return (
    <div class="activity" id="activity-view">
      <div class="activity-head">
        <h1>Repository activity</h1>
        <div class="views" aria-label="Activity views" role="group">
          <a class="pill" href="/activity?kind=issue&state=unanswered" onClick={applyPreset("kind=issue&state=unanswered")}>
            Unanswered issues
          </a>
          <a class="pill" href={`/activity?kind=discussion&since=${week}`} onClick={applyPreset(`kind=discussion&since=${week}`)}>
            Discussions · 7 days
          </a>
          <a class="pill" href="/activity?kind=workflow" onClick={applyPreset("kind=workflow")}>
            Failed workflows
          </a>
          <span id="saved-views" class="saved-views">
            {(savedViews ?? []).map((sv) => (
              <span key={sv.key} class="saved-chip">
                <a href={sv.query ? `/activity?${sv.query}` : "/activity"} onClick={applyPreset(sv.query)}>
                  <IconBookmark size={12} />
                  <span>{sv.name}</span>
                </a>
                <button
                  type="button"
                  class="saved-remove"
                  aria-label={`Remove view ${sv.name}`}
                  onClick={() => removeSavedView(sv)}
                >
                  ×
                </button>
              </span>
            ))}
          </span>
        </div>
      </div>

      <form ref={formRef} class="filters-bar" action="/activity" onSubmit={applyFilters}>
        <div class="filters-primary">
          <div class="search-box activity-search">
            <IconSearch size={15} />
            <input
              type="search"
              name="search"
              value={draft.search}
              onInput={(e) => setDraft((d) => ({ ...d, search: e.currentTarget.value }))}
              placeholder="Search activity titles"
              aria-label="Title"
            />
          </div>
          <select
            name="kind"
            aria-label="Kind"
            value={draft.kind}
            onChange={(e) => setDraft((d) => ({ ...d, kind: e.currentTarget.value }))}
          >
            {KINDS.map(([value, label]) => (
              <option key={value} value={value}>{label}</option>
            ))}
          </select>
          <select
            name="state"
            aria-label="State"
            value={draft.state}
            onChange={(e) => setDraft((d) => ({ ...d, state: e.currentTarget.value }))}
          >
            {STATES.map(([value, label]) => (
              <option key={value} value={value}>{label}</option>
            ))}
          </select>
          <label class={`unread-toggle${draft.unread ? " active" : ""}`}>
            <input
              type="checkbox"
              name="unread"
              value="1"
              checked={draft.unread}
              onChange={(e) => setDraft((d) => ({ ...d, unread: e.currentTarget.checked }))}
            />
            <span>Unread</span>
          </label>
          <button
            type="button"
            class={`btn ghost filters-more-btn${moreOpen || advancedCount > 0 ? " active" : ""}`}
            aria-expanded={moreOpen}
            onClick={() => setMoreOpen((v) => !v)}
          >
            <IconFilter size={14} />
            <span>Filters</span>
            {advancedCount > 0 && <span class="badge-mini">{advancedCount}</span>}
            {moreOpen ? <IconChevronDown size={14} /> : <IconChevronRight size={14} />}
          </button>
          <button type="submit" class="btn primary">Apply</button>
          {hasAnyFilter && (
            <a
              class="btn ghost"
              href="/activity"
              onClick={(e) => {
                if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) return;
                e.preventDefault();
                setDraft(emptyFilters());
                onNavigateQuery("/activity");
              }}
              aria-label="Clear filters"
            >
              <IconX size={14} />
              <span>Clear</span>
            </a>
          )}
        </div>

        {moreOpen && (
          <div class="filters-drawer">
            <div class="filters-grid">
              <label>
                <span>Owner</span>
                <input
                  name="owner"
                  pattern="\s*[A-Za-z0-9\-]*\s*"
                  value={draft.owner}
                  onInput={(e) => setDraft((d) => ({ ...d, owner: e.currentTarget.value }))}
                  placeholder="All owners"
                />
              </label>
              <label>
                <span>Updated since (UTC)</span>
                <input
                  name="since"
                  type="date"
                  value={draft.since}
                  onInput={(e) => setDraft((d) => ({ ...d, since: e.currentTarget.value }))}
                />
              </label>
              <label>
                <span>Repository</span>
                <input
                  name="repository"
                  value={draft.repository}
                  onInput={(e) => setDraft((d) => ({ ...d, repository: e.currentTarget.value }))}
                  placeholder="owner/repo or !owner/repo"
                  maxLength={512}
                />
              </label>
              <label>
                <span>Author</span>
                <input
                  name="author"
                  value={draft.author}
                  onInput={(e) => setDraft((d) => ({ ...d, author: e.currentTarget.value }))}
                  placeholder="Login or !login"
                  maxLength={512}
                />
              </label>
              <label>
                <span>Label</span>
                <input
                  name="label"
                  value={draft.label}
                  onInput={(e) => setDraft((d) => ({ ...d, label: e.currentTarget.value }))}
                  placeholder="Exact name or !name"
                  maxLength={512}
                />
              </label>
              <label>
                <span>Assignee</span>
                <input
                  name="assignee"
                  value={draft.assignee}
                  onInput={(e) => setDraft((d) => ({ ...d, assignee: e.currentTarget.value }))}
                  placeholder="Login or !login"
                  maxLength={512}
                />
              </label>
              <label>
                <span>Bot authors</span>
                <select
                  name="bot"
                  value={draft.bot}
                  onChange={(e) => setDraft((d) => ({ ...d, bot: e.currentTarget.value }))}
                >
                  <option value="all">All authors</option>
                  <option value="only">Only bots</option>
                  <option value="exclude">Exclude bots</option>
                </select>
              </label>
            </div>
            <div class="save-view-row">
              {savedViews !== null ? (
                <div id="save-view" class="save-view-form">
                  <label for="view-name">Save current filters</label>
                  <input
                    ref={viewNameRef}
                    id="view-name"
                    value={viewName}
                    onInput={(e) => setViewName(e.currentTarget.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        saveView(e);
                      }
                    }}
                    placeholder="View name"
                    maxLength={60}
                  />
                  <button type="button" class="btn" onClick={saveView}>
                    <IconBookmark size={14} />
                    <span>Save view</span>
                  </button>
                </div>
              ) : (
                <p class="note">Enable local storage to save your own filters.</p>
              )}
              <span class="note">Prefix any value with <code>!</code> to exclude it.</span>
            </div>
            {viewFeedback && (
              <p id="view-feedback" class="note" role="status">{viewFeedback}</p>
            )}
          </div>
        )}
      </form>

      {!moreOpen && viewFeedback && (
        <p id="view-feedback" class="note" role="status">{viewFeedback}</p>
      )}

      <div id="activity-results" ref={resultsRef}>
        {loading && !data ? (
          <p class="empty">Loading activity…</p>
        ) : data?.error ? (
          <div class="doubt" role="alert">
            <div class="doubt-head">
              <IconAlertTriangle size={16} />
              <b>Could not load activity</b>
            </div>
            <p>{data.error}</p>
            <p>
              <button type="button" class="btn" disabled={loading} onClick={() => setReloadKey((k) => k + 1)}>
                Try again
              </button>
            </p>
          </div>
        ) : (
          <>
            {data?.warnings?.length > 0 && (
              <div class="doubt" role="status">
                <div class="doubt-head">
                  <IconAlertTriangle size={16} />
                  <b>Coverage notice</b>
                </div>
                <p>{data.warnings.join(" ")}</p>
              </div>
            )}

            {markError && (
              <div class="doubt" role="alert">
                <div class="doubt-head">
                  <IconAlertTriangle size={16} />
                  <span>{markError.message}</span>
                </div>
              </div>
            )}

            <div class="activity-results-head">
              <h2>Last updated</h2>
              <div class="activity-toolbar-right">
                {unreadReceipts.length > 0 && (
                  <button
                    type="button"
                    class="btn"
                    disabled={marking || loading}
                    aria-label="Mark this page read in guichet"
                    onClick={() => markRead(unreadReceipts)}
                  >
                    <IconCheckSquare size={14} />
                    <span>Mark page read</span>
                  </button>
                )}
                {!isHistorical && (
                  <div class="live-controls" ref={controlsRef}>
                    <button
                      ref={showRef}
                      id="activity-show"
                      type="button"
                      class="btn primary"
                      hidden={!pending}
                      onClick={showPending}
                    >
                      Show updates
                    </button>
                    <button
                      ref={toggleRef}
                      id="activity-toggle"
                      type="button"
                      class="btn ghost"
                      onClick={togglePause}
                    >
                      {paused ? <IconPlay size={13} /> : <IconPause size={13} />}
                      <span>{paused ? "Resume" : "Pause"}</span>
                    </button>
                    <span id="activity-status" class="note" role="status">{liveStatus}</span>
                  </div>
                )}
              </div>
            </div>

            {data?.entries?.length ? (
              <ul class="activity-list">
                {data.entries.map((entry) => {
                  const key = `${entry.kind}:${entry.repo}#${entry.number}:${entry.updated}`;
                  const unread = Boolean(entry.receipt && !entry.receipt.read);
                  return (
                    <li key={key} class="row activity-row">
                      <a class="title" href={entry.url} target="_blank" rel="noopener noreferrer">
                        {unread && <span class="unread-dot" aria-label="Unread">●</span>}
                        <bdi>{entry.title}</bdi>
                      </a>
                      <span class="meta">
                        <span class={`kind${entry.closed ? " closed" : ""}`}>{entry.label}</span>
                        {" · "}
                        <span class="repo-id">{entry.repo}#{entry.number}</span>
                        {entry.comments != null && ` · ${entry.comments} comment${entry.comments === 1 ? "" : "s"}`}
                      </span>
                      <div class="activity-actions">
                        <time class="meta" dateTime={entry.updated}>{entry.updatedLabel}</time>
                        {entry.kind !== "workflow" && (
                          <button
                            type="button"
                            class="btn ghost activity-preview-button"
                            aria-label={`Preview ${entry.repo}#${entry.number}`}
                            onClick={() => openPreview(entry)}
                          >
                            <IconEye size={14} />
                            <span>Preview</span>
                          </button>
                        )}
                        {entry.receipt && (
                          entry.receipt.read ? (
                            <span class="meta read-pill">Read</span>
                          ) : (
                            <button
                              type="button"
                              class="btn ghost mark-read-btn"
                              disabled={marking || loading}
                              aria-label={`Mark ${entry.repo}#${entry.number} read in guichet`}
                              onClick={() => markRead([entry.receipt])}
                            >
                              <IconCheck size={14} />
                              <span>Mark read</span>
                            </button>
                          )
                        )}
                      </div>
                    </li>
                  );
                })}
              </ul>
            ) : (
              <p class="empty">No matching entries on this page.</p>
            )}

            {data?.moreQuery && (
              <div class="activity-more">
                <a
                  class="btn"
                  href={`/activity?${data.moreQuery}`}
                  onClick={applyPreset(data.moreQuery)}
                >
                  <span>Older activity</span>
                  <IconExternal size={14} />
                </a>
              </div>
            )}

            {data?.coverage && (
              <footer class="activity-footer">
                <p class="note">
                  {data.coverage.included} of {data.coverage.repositories} repositories included
                  {data.checkedLabel ? ` · Oldest check ${data.checkedLabel}` : ""}
                </p>
                {data.sourceNote && <p class="note">{data.sourceNote}</p>}
              </footer>
            )}
          </>
        )}
      </div>

      <footer class="keys-footer" id="activity-keys">
        <span><kbd>J</kbd> <kbd>K</kbd> Move</span>
        <span><kbd>P</kbd> Preview</span>
        <span><kbd>M</kbd> Mark read</span>
        <span><kbd>O</kbd> Open on GitHub</span>
        <span><kbd>1</kbd>–<kbd>6</kbd> Views</span>
      </footer>

      <dialog
        ref={dialogRef}
        id="activity-preview"
        aria-labelledby="preview-title"
        onClose={() => {
          previewAbortRef.current?.abort();
          previewAbortRef.current = null;
          setPreviewState((prev) => ({ ...prev, open: false }));
        }}
      >
        <div class="dialog-head">
          <div>
            <h2 id="preview-title">{previewState.title}</h2>
            {previewState.label && <h3>{previewState.label}</h3>}
          </div>
          <form method="dialog">
            <button type="submit" class="btn ghost" autoFocus>Close</button>
          </form>
        </div>
        <p role="status" dir="auto">{previewState.text}</p>
      </dialog>
    </div>
  );
}
