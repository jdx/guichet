import { render } from "preact";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { EVERY, ON_RETURN, UNTOUCHED, fetchInbox, readInitialData, repoOf, seconds, sendTap } from "./api.js";
import {
  AgentRow,
  Banners,
  DeploymentRow,
  FailureRow,
  FoldableRows,
  Header,
  RepoPills,
  ReportsRow,
  SECTION_ICONS,
  Section,
  SecurityRow,
  ShipRow,
  Toast,
  Toolbar,
  WaitingRow,
} from "./components.jsx";
import { IconChevronDown, IconChevronRight } from "./icons.jsx";
import { SettingsView } from "./settings.jsx";

const VIEW_PATHS = { inbox: "/", ship: "/ship", agents: "/agents", settings: "/settings" };

function decodeHash() {
  const raw = location.hash.slice(1);
  try {
    return decodeURIComponent(raw);
  } catch {
    return raw;
  }
}

function viewFromLocation() {
  const path = location.pathname;
  const fragment = decodeHash();
  if (fragment) {
    if (/^(ship|rest|(?:more-|s-)?(?:ready|ci|stuck)|pr-.+)$/.test(fragment)) return "ship";
    if (/^(agents|work|claim-.+)$/.test(fragment)) return "agents";
    if (/^(settings|done|ignored|ignored-repositories|parked|hidden|unseen|proof)$/.test(fragment)) return "settings";
    if (/^(inbox|deployments|failures|security|waiting|more-waiting|run-|failure-|report-|w\d+)/.test(fragment)) return "inbox";
  }
  if (path === "/ship") return "ship";
  if (path === "/agents") return "agents";
  if (path === "/settings") return "settings";
  return "inbox";
}

function rowText(item) {
  return [item.title, item.name, item.repo, item.why, item.meta, item.text, item.by?.agent, item.by?.session, item.by]
    .filter((v) => typeof v === "string")
    .join(" ")
    .toLowerCase();
}

function matchesFilter(item, query, selectedRepo) {
  if (selectedRepo) {
    const repo = item.repo ?? repoOf(item.name);
    if (repo !== selectedRepo) return false;
  }
  if (!query) return true;
  return rowText(item).includes(query);
}

function stackPositions(rows) {
  const keyOf = (pull) => (pull.stack ? `${repoOf(pull.name).toLowerCase()}:${pull.stack.number}` : null);
  return rows.map((pull, i) => {
    const key = keyOf(pull);
    if (!key) return null;
    const prev = i > 0 && keyOf(rows[i - 1]) === key;
    const next = i + 1 < rows.length && keyOf(rows[i + 1]) === key;
    if (prev && next) return "mid";
    if (prev) return "last";
    if (next) return "first";
    return "only";
  });
}

function countRepos(items) {
  const map = new Map();
  for (const item of items) {
    const repo = item.repo ?? repoOf(item.name);
    if (!repo) continue;
    map.set(repo, (map.get(repo) ?? 0) + 1);
  }
  return [...map.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
}

function findFoldForKey(data, key) {
  if (!data || !key) return null;
  const check = (id, rows, initialCount, keyOf) => {
    const idx = (rows ?? []).findIndex((r) => keyOf(r) === key);
    if (idx < 0) return null;
    return rows.length > initialCount + 2 && idx >= initialCount ? id : "visible";
  };
  return (
    check("deployments", data.deployments?.rows, 6, (it) => `run-${it.run.split("/").pop()}-${encodeURIComponent(it.environment)}`) ??
    check("failures", data.failures?.rows, 6, (it) => `failure-${it.runId}`) ??
    check("security", data.security?.rows, 6, (it) => `report-${it.url.split("/").pop()}`) ??
    check("waiting", data.waiting?.rows, 6, (it) => `w${it.id}`) ??
    check("ready", data.ready?.rows, 7, (it) => `pr-${it.name}`) ??
    check("ci", data.ci?.rows, 7, (it) => `pr-${it.name}`) ??
    check("stuck", data.stuck?.rows, 6, (it) => `pr-${it.name}`) ??
    ((data.work?.rows ?? []).some((it) => `claim-${it.name}` === key) ? "visible" : null) ??
    ((data.rest?.rows ?? []).some((it) => `pr-${it.name}` === key) ? "rest" : null)
  );
}

function App({ initial }) {
  const [data, setData] = useState(initial);
  const dataRef = useRef(initial);
  dataRef.current = data;
  const [view, setView] = useState(viewFromLocation);
  const [query, setQuery] = useState("");
  const [selectedRepo, setSelectedRepo] = useState("");
  const [selectedKey, setSelectedKeyState] = useState(null);
  const selectedKeyRef = useRef(null);
  const selectedUrlRef = useRef(null);
  const setSelectedKey = useCallback((next, url = null) => {
    selectedKeyRef.current = next;
    if (url !== undefined) selectedUrlRef.current = url;
    setSelectedKeyState(next);
  }, []);
  const pendingBookmarkRef = useRef(null);
  const [expandedFolds, setExpandedFolds] = useState(() => ({}));
  const [restOpen, setRestOpen] = useState(false);
  const [stale, setStale] = useState(false);
  const [outdated, setOutdated] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [pendingKeys, setPendingKeys] = useState(() => new Set());
  const [toast, setToast] = useState(null);

  const filterRef = useRef(null);
  const filteringRef = useRef(false);
  const toastTimerRef = useRef(null);
  const anchorRef = useRef(null);
  const focusAfterRef = useRef(null);
  const syncRef = useRef({
    updated: Date.now(),
    requested: Date.now(),
    refreshing: false,
    pendingReturn: false,
    pendingForce: false,
    touched: 0,
    started: 0,
    tapping: 0,
    taps: Promise.resolve(),
    timer: null,
    aging: null,
  });

  /**
   * Capture visible rows (preferring hovered or focused row, then visible rows, then #headline)
   * with fallbacks in case the primary anchored row disappears on refresh.
   * When `allowAtTop` is false and the user is at scrollY === 0, skip anchoring so a newly
   * appearing banner like #old isn't pushed above the viewport.
   */
  const captureAnchor = useCallback((allowAtTop = true) => {
    if (!allowAtTop && scrollY === 0) {
      anchorRef.current = null;
      return;
    }
    const candidates = [];
    const push = (el) => {
      if (!el?.id || candidates.some((c) => c.id === el.id)) return;
      const rect = el.getBoundingClientRect();
      if (rect.height > 0) candidates.push({ id: el.id, top: rect.top });
    };
    const hovered = document.querySelector(".row[id]:hover");
    const active = document.activeElement instanceof HTMLElement ? document.activeElement.closest(".row[id]") : null;
    if (hovered) push(hovered);
    if (active) push(active);
    for (const el of document.querySelectorAll(".row[id]")) {
      const rect = el.getBoundingClientRect();
      if (rect.bottom > 0 && rect.top < innerHeight) {
        push(el);
        if (candidates.length >= 6) break;
      }
    }
    const headline = document.getElementById("headline");
    if (headline) {
      const rect = headline.getBoundingClientRect();
      if (rect.bottom > 0 && rect.top < innerHeight) push(headline);
    }
    anchorRef.current = candidates.length ? candidates : null;
  }, []);

  /** Keep a focused row rendered if an incoming snapshot would push it behind a collapsed fold. */
  const keepFocusedRowVisible = useCallback((nextData) => {
    if (filteringRef.current) return;
    const active = document.activeElement instanceof HTMLElement ? document.activeElement.closest(".row[id]") : null;
    if (!active?.id) return;
    const fold = findFoldForKey(nextData, active.id);
    if (fold === "rest") setRestOpen(true);
    else if (fold && fold !== "visible") setExpandedFolds((prev) => (prev[fold] ? prev : { ...prev, [fold]: true }));
  }, []);

  useLayoutEffect(() => {
    const candidates = anchorRef.current;
    if (candidates) {
      anchorRef.current = null;
      for (const candidate of candidates) {
        const el = document.getElementById(candidate.id);
        if (el) {
          const rect = el.getBoundingClientRect();
          if (rect.height > 0) {
            const delta = rect.top - candidate.top;
            if (Math.abs(delta) >= 0.5) scrollBy(0, delta);
            break;
          }
        }
      }
    }
    const nextFocus = focusAfterRef.current;
    if (nextFocus) {
      focusAfterRef.current = null;
      const active = document.activeElement;
      if (!active || active === document.body) {
        const target = nextFocus.key ? document.getElementById(nextFocus.key) : null;
        const focusable = target?.querySelector("button, a.title") ?? document.querySelector(".toast-undo") ?? document.querySelector("a.title");
        focusable?.focus({ preventScroll: true });
      }
    }
  }, [data, outdated]);

  // Keep document title in sync with the latest data.
  useEffect(() => {
    if (data?.headline) document.title = `${data.headline} · guichet`;
  }, [data?.headline]);

  // Show a temporary floating Undo toast.
  const showToast = useCallback((next) => {
    clearTimeout(toastTimerRef.current);
    setToast(next);
    if (next) {
      toastTimerRef.current = setTimeout(() => setToast(null), 12_000);
    }
  }, []);

  const resetAging = useCallback(() => {
    const s = syncRef.current;
    clearTimeout(s.aging);
    s.aging = setTimeout(() => setStale(true), Math.max(0, s.updated + 2 * EVERY - Date.now()));
  }, []);

  const scheduleUpdate = useCallback((after, runUpdate) => {
    const s = syncRef.current;
    clearTimeout(s.timer);
    s.timer = setTimeout(runUpdate, Math.max(0, after));
  }, []);

  const runUpdate = useCallback(async (force = false) => {
    const s = syncRef.current;
    if (s.tapping) {
      if (force) s.pendingForce = true;
      return;
    }
    if (!force && (document.hidden || s.refreshing)) return;
    if (force && s.refreshing) return;
    if (!force) {
      const wait = s.touched + UNTOUCHED - Date.now();
      if (wait > 0) {
        scheduleUpdate(wait, () => runUpdate(false));
        return;
      }
    }
    s.refreshing = true;
    setRefreshing(true);
    s.requested = Date.now();
    const mine = ++s.started;
    let nextDelay = EVERY;
    try {
      const next = await fetchInbox();
      if (mine !== s.started) return;
      if (!force) {
        const wait = s.touched + UNTOUCHED - Date.now();
        if (wait > 0) {
          nextDelay = wait;
          return;
        }
      }
      captureAnchor(true);
      keepFocusedRowVisible(next);
      setData(next);
      setStale(false);
      setOutdated(false);
      s.updated = Date.now();
      resetAging();
    } catch {
      if (mine !== s.started) return;
      setStale(true);
      if (!force) {
        const wait = s.touched + UNTOUCHED - Date.now();
        if (wait > 0) {
          nextDelay = wait;
          return;
        }
      }
      captureAnchor(false);
      setOutdated(true);
    } finally {
      s.refreshing = false;
      setRefreshing(false);
      if (nextDelay !== EVERY) {
        scheduleUpdate(nextDelay, () => runUpdate(false));
      } else if (s.pendingForce && !s.tapping) {
        s.pendingForce = false;
        runUpdate(true);
      } else if (s.pendingReturn && !s.tapping) {
        s.pendingReturn = false;
        const old = Date.now() - s.updated;
        scheduleUpdate(old < ON_RETURN ? EVERY - old : Math.max(0, s.requested + ON_RETURN - Date.now()), () => runUpdate(false));
      } else {
        scheduleUpdate(EVERY, () => runUpdate(false));
      }
    }
  }, [captureAnchor, keepFocusedRowVisible, resetAging, scheduleUpdate]);

  const resume = useCallback(() => {
    const s = syncRef.current;
    if (s.tapping || s.refreshing) s.pendingReturn = true;
    if (document.hidden || s.tapping || s.refreshing) return;
    s.pendingReturn = false;
    const now = Date.now();
    const old = now - s.updated;
    if (old < ON_RETURN) scheduleUpdate(EVERY - old, () => runUpdate(false));
    else scheduleUpdate(Math.max(0, s.requested + ON_RETURN - now), () => runUpdate(false));
  }, [runUpdate, scheduleUpdate]);

  // Initial fetch if no embedded snapshot, plus periodic refresh & visibility listeners.
  useEffect(() => {
    const s = syncRef.current;
    resetAging();
    if (!initial) runUpdate(true);
    else scheduleUpdate(EVERY, () => runUpdate(false));

    const onTouch = () => {
      s.touched = Date.now();
    };
    const onVisibility = () => {
      if (document.hidden) return;
      if (Date.now() - s.updated > 2 * EVERY) setStale(true);
      s.touched = 0;
      resume();
    };
    for (const ev of ["pointerdown", "touchmove", "wheel", "scroll", "keydown"]) {
      addEventListener(ev, onTouch, { capture: true, passive: true });
    }
    document.addEventListener("visibilitychange", onVisibility);
    addEventListener("pageshow", onVisibility);
    addEventListener("focus", resume);
    return () => {
      clearTimeout(s.timer);
      clearTimeout(s.aging);
      for (const ev of ["pointerdown", "touchmove", "wheel", "scroll", "keydown"]) {
        removeEventListener(ev, onTouch, true);
      }
      document.removeEventListener("visibilitychange", onVisibility);
      removeEventListener("pageshow", onVisibility);
      removeEventListener("focus", resume);
    };
  }, [initial, resetAging, resume, runUpdate, scheduleUpdate]);

  // Handle popstate / hashchange navigation and deep-linked bookmarks.
  const expandBookmarkFold = useCallback((fragment, currentData) => {
    const fold = findFoldForKey(currentData, fragment);
    if (!fold) return false;
    if (fold === "rest") setRestOpen(true);
    else if (fold !== "visible") setExpandedFolds((prev) => (prev[fold] ? prev : { ...prev, [fold]: true }));
    requestAnimationFrame(() => {
      document.getElementById(fragment)?.scrollIntoView({ block: "nearest" });
    });
    return true;
  }, []);

  const applyFragmentTarget = useCallback((fragment) => {
    if (!fragment) return;
    if (fragment === "rest") setRestOpen(true);
    const moreMatch = /^more-(.+)$/.exec(fragment);
    if (moreMatch) setExpandedFolds((prev) => ({ ...prev, [moreMatch[1]]: true }));
    if (/^(pr-|run-|failure-|claim-|w\d+|report-)/.test(fragment)) {
      setSelectedKey(fragment, null);
      if (expandBookmarkFold(fragment, dataRef.current)) {
        pendingBookmarkRef.current = null;
      } else {
        pendingBookmarkRef.current = fragment;
      }
    } else if (!["inbox", "ship", "agents", "settings"].includes(fragment)) {
      requestAnimationFrame(() => {
        document.getElementById(fragment)?.scrollIntoView();
      });
    }
  }, [expandBookmarkFold, setSelectedKey]);

  // If a bookmarked row arrives on a later refresh, expand only its fold and scroll to it.
  useEffect(() => {
    const pending = pendingBookmarkRef.current;
    if (pending && expandBookmarkFold(pending, data)) {
      pendingBookmarkRef.current = null;
    }
  }, [data, expandBookmarkFold]);

  useEffect(() => {
    applyFragmentTarget(decodeHash());
    const onRoute = () => {
      pendingBookmarkRef.current = null;
      setView(viewFromLocation());
      setQuery("");
      setSelectedRepo("");
      const fragment = decodeHash();
      if (fragment) applyFragmentTarget(fragment);
      else scrollTo(0, 0);
      resume();
    };
    addEventListener("popstate", onRoute);
    addEventListener("hashchange", onRoute);
    return () => {
      removeEventListener("popstate", onRoute);
      removeEventListener("hashchange", onRoute);
    };
  }, [applyFragmentTarget, resume]);

  const navigate = useCallback((nextView) => {
    pendingBookmarkRef.current = null;
    const path = VIEW_PATHS[nextView] ?? "/";
    if (location.pathname !== path || location.hash) {
      history.pushState(null, "", path);
    }
    setView(nextView);
    setQuery("");
    setSelectedRepo("");
    setSelectedKey(null, null);
    scrollTo(0, 0);
    resume();
  }, [resume, setSelectedKey]);

  // Serialized mutation helper with Undo toast, scroll anchoring, touch deferral, and focus recovery.
  const mutate = useCallback((path, fields, toastSpec, dismissedKey = null) => {
    const s = syncRef.current;
    const mine = ++s.started;
    const tapAt = Math.max(Date.now(), s.touched);
    let fallbackKey = null;
    if (dismissedKey) {
      const rows = [...document.querySelectorAll(".row[id]")];
      const idx = rows.findIndex((el) => el.id === dismissedKey);
      if (idx >= 0) {
        fallbackKey = rows[idx + 1]?.id ?? rows[idx - 1]?.id ?? null;
      }
    }
    s.tapping++;
    if (dismissedKey) {
      setPendingKeys((prev) => new Set(prev).add(dismissedKey));
    }
    const waitUntilUntouched = async () => {
      while (s.touched > tapAt && s.touched + UNTOUCHED > Date.now() && mine === s.started) {
        await new Promise((r) => setTimeout(r, Math.max(10, s.touched + UNTOUCHED - Date.now())));
      }
    };
    s.taps = s.taps.then(async () => {
      try {
        const next = await sendTap(path, fields);
        await waitUntilUntouched();
        if (mine === s.started) {
          captureAnchor(false);
          focusAfterRef.current = dismissedKey ? { key: fallbackKey } : null;
          setData(next);
          setStale(false);
          setOutdated(false);
          s.updated = Date.now();
          resetAging();
        }
        const resolvedToast = typeof toastSpec === "function" ? toastSpec(next) : toastSpec;
        if (resolvedToast) showToast(resolvedToast);
      } catch {
        await waitUntilUntouched();
        if (mine === s.started) {
          captureAnchor(false);
          setStale(true);
          setOutdated(true);
        }
        showToast({ message: "Action failed — try again.", error: true });
      } finally {
        if (dismissedKey) {
          setPendingKeys((prev) => {
            const copy = new Set(prev);
            copy.delete(dismissedKey);
            return copy;
          });
        }
        if (!--s.tapping) {
          scheduleUpdate(EVERY, () => runUpdate(false));
          if (s.pendingForce && !s.refreshing) {
            s.pendingForce = false;
            runUpdate(true);
          } else if (s.pendingReturn && !s.refreshing) {
            resume();
          }
        }
      }
    });
  }, [captureAnchor, resetAging, resume, runUpdate, scheduleUpdate, showToast]);

  const onDone = useCallback((item) => {
    mutate(
      "/nothing-to-do",
      { item: item.id, until: seconds(item.since) },
      (next) => {
        if (next?.waiting?.rows?.some((r) => r.id === item.id || r.url === item.url)) {
          return { message: `Newer reply arrived — ${item.title} stays on the list.` };
        }
        return {
          message: `Done — ${item.title}`,
          undo: () => mutate("/undo", { item: item.id }, { message: `Restored — ${item.title}` }),
        };
      },
      `w${item.id}`,
    );
  }, [mutate]);

  const onIgnore = useCallback((item) => {
    mutate(
      "/ignore",
      { item: item.id },
      {
        message: `Ignored — ${item.title}`,
        undo: () => mutate("/unignore", { item: item.id }, { message: `Stopped ignoring — ${item.title}` }),
      },
      `w${item.id}`,
    );
  }, [mutate]);

  const onIgnoreRepo = useCallback((repoId, repo) => {
    const activeRow = document.activeElement instanceof HTMLElement ? document.activeElement.closest(".row[id]")?.id ?? null : null;
    mutate(
      "/ignore-repository",
      { repo: repoId },
      {
        message: `Ignored repository — ${repo}`,
        undo: () => mutate("/unignore-repository", { repo: repoId }, { message: `Stopped ignoring — ${repo}` }),
      },
      activeRow,
    );
  }, [mutate]);

  const onPark = useCallback((pull) => {
    mutate(
      "/park",
      { pull: pull.name },
      {
        message: `Parked — ${pull.title}`,
        undo: () => mutate("/unpark", { pull: pull.name }, { message: `Unparked — ${pull.title}` }),
      },
      `pr-${pull.name}`,
    );
  }, [mutate]);

  const onUndoDone = useCallback((item) => {
    mutate("/undo", { item: item.id }, { message: `Restored — ${item.title}` });
  }, [mutate]);

  const onUnignore = useCallback((item) => {
    mutate("/unignore", { item: item.id }, { message: `Stopped ignoring — ${item.title}` });
  }, [mutate]);

  const onUnignoreRepo = useCallback((entry) => {
    mutate("/unignore-repository", { repo: entry.repo_id }, { message: `Stopped ignoring — ${entry.repo}` });
  }, [mutate]);

  const onUnpark = useCallback((pull) => {
    mutate("/unpark", { pull: pull.name }, { message: `Unparked — ${pull.title}` });
  }, [mutate]);

  const q = query.trim().toLowerCase();
  const filtering = Boolean(q || selectedRepo);
  filteringRef.current = filtering;

  // Compute repo pills for the active view (before repo filtering, so all repos remain clickable).
  const activeRepos = useMemo(() => {
    if (!data) return [];
    if (view === "inbox") {
      return countRepos([
        ...(data.deployments?.rows ?? []),
        ...(data.failures?.rows ?? []),
        ...(data.security?.rows ?? []),
        ...(data.waiting?.rows ?? []),
      ]);
    }
    if (view === "ship") {
      return countRepos([
        ...(data.ready?.rows ?? []),
        ...(data.ci?.rows ?? []),
        ...(data.stuck?.rows ?? []),
        ...(data.rest?.rows ?? []),
      ]);
    }
    if (view === "agents") {
      return countRepos(data.work?.rows ?? []);
    }
    return [];
  }, [data, view]);

  // Clear selectedRepo if that repo no longer has items in the active view.
  useEffect(() => {
    if (selectedRepo && !activeRepos.some(([repo]) => repo === selectedRepo)) {
      setSelectedRepo("");
    }
  }, [activeRepos, selectedRepo]);

  // Filtered lists for the active view.
  const filtered = useMemo(() => {
    if (!data) return null;
    const f = (rows) => (rows ?? []).filter((item) => matchesFilter(item, q, selectedRepo));
    return {
      deployments: f(data.deployments?.rows),
      failures: f(data.failures?.rows),
      security: f(data.security?.rows),
      waiting: f(data.waiting?.rows),
      ready: f(data.ready?.rows),
      ci: f(data.ci?.rows),
      stuck: f(data.stuck?.rows),
      rest: f(data.rest?.rows),
      work: f(data.work?.rows),
    };
  }, [data, q, selectedRepo]);

  // Ordered list of currently visible navigable items for keyboard shortcuts.
  const visibleItems = useMemo(() => {
    if (!data || !filtered) return [];
    const slice = (id, rows, initialCount) => {
      const fold = !filtering && initialCount != null && rows.length > initialCount + 2 && !expandedFolds[id];
      return fold ? rows.slice(0, initialCount) : rows;
    };
    const items = [];
    if (view === "inbox") {
      for (const it of slice("deployments", filtered.deployments, 6)) {
        items.push({ key: `run-${it.run.split("/").pop()}-${encodeURIComponent(it.environment)}`, url: it.run, type: "deployment", item: it });
      }
      for (const it of slice("failures", filtered.failures, 6)) {
        items.push({ key: `failure-${it.runId}`, url: it.url, type: "failure", item: it });
      }
      for (const it of slice("security", filtered.security, 6)) {
        items.push({ key: `report-${it.url.split("/").pop()}`, url: it.url, type: "security", item: it });
      }
      for (const it of slice("waiting", filtered.waiting, 6)) {
        items.push({ key: `w${it.id}`, url: it.url, type: "waiting", item: it });
      }
    } else if (view === "ship") {
      for (const it of slice("ready", filtered.ready, 7)) {
        items.push({ key: `pr-${it.name}`, url: `/ship/${it.name.replace("#", "/")}`, type: "ship", item: it });
      }
      for (const it of slice("ci", filtered.ci, 7)) {
        items.push({ key: `pr-${it.name}`, url: `/ship/${it.name.replace("#", "/")}`, type: "ship", item: it });
      }
      for (const it of slice("stuck", filtered.stuck, 6)) {
        items.push({ key: `pr-${it.name}`, url: `/ship/${it.name.replace("#", "/")}`, type: "ship", item: it });
      }
      if (restOpen || filtering) {
        for (const it of filtered.rest) {
          items.push({ key: `pr-${it.name}`, url: `/ship/${it.name.replace("#", "/")}`, type: "ship", item: it });
        }
      }
    } else if (view === "agents") {
      for (const it of filtered.work) {
        items.push({ key: `claim-${it.name}`, url: it.url, type: "agent", item: it });
      }
    }
    return items;
  }, [data, expandedFolds, filtered, filtering, restOpen, view]);

  // Follow the selected waiting item across refreshes even if its row id changed (matching by URL).
  useEffect(() => {
    if (!selectedKeyRef.current) return;
    const byKey = visibleItems.find((x) => x.key === selectedKeyRef.current);
    if (byKey) {
      selectedUrlRef.current = byKey.url;
      return;
    }
    if (selectedUrlRef.current && selectedKeyRef.current.startsWith("w")) {
      const byUrl = visibleItems.find((x) => x.type === "waiting" && x.url === selectedUrlRef.current);
      if (byUrl) setSelectedKey(byUrl.key, byUrl.url);
    }
  }, [selectedKey, setSelectedKey, visibleItems]);

  // Global keyboard shortcuts.
  useEffect(() => {
    const onKey = (event) => {
      if (event.ctrlKey || event.metaKey || event.altKey || event.isComposing) return;
      const inInput = event.target instanceof HTMLElement && event.target.matches("input, textarea, select");
      if (event.key === "Escape") {
        if (query) {
          setQuery("");
          filterRef.current?.blur();
        } else if (selectedRepo) {
          setSelectedRepo("");
        } else if (inInput) {
          event.target.blur();
        } else {
          setSelectedKey(null);
        }
        return;
      }
      if (event.target === filterRef.current) {
        if (event.key === "Enter" && visibleItems.length > 0) {
          const target = visibleItems.find((x) => x.key === selectedKeyRef.current) ?? visibleItems[0];
          setSelectedKey(target.key, target.url);
          document.getElementById(target.key)?.querySelector("a.title")?.focus();
        }
        return;
      }
      if (inInput) return;

      const key = event.key.toLowerCase();
      if (event.key === "/" && view !== "settings") {
        event.preventDefault();
        filterRef.current?.focus();
        return;
      }
      if (key === "r") {
        event.preventDefault();
        runUpdate(true);
        return;
      }
      if (key === "1") { navigate("inbox"); return; }
      if (key === "2") { navigate("ship"); return; }
      if (key === "3") { navigate("agents"); return; }
      if (key === "4") { location.assign("/activity"); return; }
      if (key === "5") { location.assign("/sync"); return; }
      if (key === "6") { navigate("settings"); return; }

      if (!visibleItems.length) return;
      const currentIdx = visibleItems.findIndex((x) => x.key === selectedKeyRef.current);
      const current = currentIdx >= 0 ? visibleItems[currentIdx] : null;

      if (key === "j" || key === "k") {
        event.preventDefault();
        const nextIdx =
          currentIdx < 0
            ? 0
            : Math.max(0, Math.min(visibleItems.length - 1, currentIdx + (key === "j" ? 1 : -1)));
        const next = visibleItems[nextIdx];
        setSelectedKey(next.key, next.url);
        const el = document.getElementById(next.key);
        el?.querySelector("a.title")?.focus({ preventScroll: true });
        el?.scrollIntoView({ block: "nearest" });
      } else if (event.key === "Enter" && current && event.target === document.body) {
        document.getElementById(current.key)?.querySelector("a.title")?.click();
      } else if (key === "d" && !event.repeat && current?.type === "waiting" && !pendingKeys.has(current.key)) {
        event.preventDefault();
        const next = visibleItems[currentIdx + 1] ?? visibleItems[currentIdx - 1] ?? null;
        setSelectedKey(next?.key ?? null, next?.url ?? null);
        onDone(current.item);
      } else if (key === "i" && !event.repeat && current?.type === "waiting" && !pendingKeys.has(current.key)) {
        event.preventDefault();
        const next = visibleItems[currentIdx + 1] ?? visibleItems[currentIdx - 1] ?? null;
        setSelectedKey(next?.key ?? null, next?.url ?? null);
        onIgnore(current.item);
      } else if (key === "p" && !event.repeat && current?.type === "ship" && !pendingKeys.has(current.key)) {
        event.preventDefault();
        const next = visibleItems[currentIdx + 1] ?? visibleItems[currentIdx - 1] ?? null;
        setSelectedKey(next?.key ?? null, next?.url ?? null);
        onPark(current.item);
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [navigate, onDone, onIgnore, onPark, pendingKeys, query, runUpdate, selectedKey, selectedRepo, view, visibleItems]);

  const jumpToSection = useCallback((id) => {
    if (id === "rest") setRestOpen(true);
    requestAnimationFrame(() => {
      document.getElementById(id)?.scrollIntoView({ behavior: "smooth", block: "start" });
    });
  }, []);

  const toggleFold = useCallback((id) => {
    setExpandedFolds((prev) => ({ ...prev, [id]: !prev[id] }));
  }, []);

  if (!data) {
    return (
      <main class="wrap" id="page">
        <p class="empty">Loading…</p>
      </main>
    );
  }

  const hasInboxItems =
    filtered.deployments.length + filtered.failures.length + filtered.security.length + filtered.waiting.length > 0 ||
    (!filtering && Boolean(data.waiting?.reports));
  const hasShipItems =
    filtered.ready.length + filtered.ci.length + filtered.stuck.length + filtered.rest.length > 0;
  const readyStacks = stackPositions(filtered.ready);
  const ciStacks = stackPositions(filtered.ci);
  const stuckStacks = stackPositions(filtered.stuck);
  const restStacks = stackPositions(filtered.rest);

  return (
    <main class="wrap" id="page">
      <Header
        view={view}
        onNavigate={navigate}
        data={data}
        stale={stale}
        refreshing={refreshing}
        onRefresh={() => runUpdate(true)}
      />
      <Banners data={data} outdated={outdated} onReload={() => runUpdate(true)} />
      <Toolbar
        view={view}
        data={data}
        query={query}
        onQuery={setQuery}
        filterRef={filterRef}
        onJump={jumpToSection}
      />
      {view !== "settings" && (
        <RepoPills repos={activeRepos} selectedRepo={selectedRepo} onSelectRepo={setSelectedRepo} />
      )}

      <div id="lists">
        {view === "inbox" && (
          <div id="inbox">
            {filtered.deployments.length > 0 && (
              <Section id="deployments" title="Deployments to approve" count={filtered.deployments.length} icon={SECTION_ICONS.deployments}>
                <FoldableRows
                  id="deployments"
                  rows={filtered.deployments}
                  initialCount={6}
                  expanded={Boolean(expandedFolds.deployments)}
                  onToggle={() => toggleFold("deployments")}
                  filtering={filtering}
                  renderRow={(item) => {
                    const key = `run-${item.run.split("/").pop()}-${encodeURIComponent(item.environment)}`;
                    return <DeploymentRow key={key} item={item} selected={selectedKey === key} />;
                  }}
                />
              </Section>
            )}
            {filtered.failures.length > 0 && (
              <Section id="failures" title="Failed workflows on main" count={filtered.failures.length} icon={SECTION_ICONS.failures} tone="bad">
                <FoldableRows
                  id="failures"
                  rows={filtered.failures}
                  initialCount={6}
                  expanded={Boolean(expandedFolds.failures)}
                  onToggle={() => toggleFold("failures")}
                  filtering={filtering}
                  renderRow={(item) => {
                    const key = `failure-${item.runId}`;
                    return <FailureRow key={key} item={item} selected={selectedKey === key} />;
                  }}
                />
              </Section>
            )}
            {filtered.security.length > 0 && (
              <Section id="security" title="Open security reports" count={filtered.security.length} icon={SECTION_ICONS.security} tone="bad">
                <FoldableRows
                  id="security"
                  rows={filtered.security}
                  initialCount={6}
                  expanded={Boolean(expandedFolds.security)}
                  onToggle={() => toggleFold("security")}
                  filtering={filtering}
                  renderRow={(item) => {
                    const key = `report-${item.url.split("/").pop()}`;
                    return <SecurityRow key={key} item={item} selected={selectedKey === key} />;
                  }}
                />
              </Section>
            )}
            {(filtered.waiting.length > 0 || (!filtering && data.waiting?.reports)) && (
              <Section id="waiting" title="Waiting for you" count={filtered.waiting.length} icon={SECTION_ICONS.waiting}>
                {!filtering && data.waiting?.reports && <ReportsRow reports={data.waiting.reports} />}
                <FoldableRows
                  id="waiting"
                  rows={filtered.waiting}
                  initialCount={6}
                  moreLabel={data.waiting?.more?.text ? () => data.waiting.more.text : undefined}
                  expanded={Boolean(expandedFolds.waiting)}
                  onToggle={() => toggleFold("waiting")}
                  filtering={filtering}
                  renderRow={(item) => {
                    const key = `w${item.id}`;
                    return (
                      <WaitingRow
                        key={key}
                        item={item}
                        selected={selectedKey === key}
                        busy={pendingKeys.has(key)}
                        onDone={onDone}
                        onIgnore={onIgnore}
                        onIgnoreRepo={onIgnoreRepo}
                      />
                    );
                  }}
                />
              </Section>
            )}
            {!hasInboxItems && (
              <p class="empty" id={filtering ? "no-results" : undefined}>
                {filtering
                  ? "No matches in this view."
                  : !data.sure
                    ? "No results yet. Coverage is incomplete."
                    : data.blind
                      ? "Nothing needs you that guichet can see."
                      : "All caught up — no visible items waiting for you."}
              </p>
            )}
          </div>
        )}

        {view === "ship" && (
          <div id="ship">
            {filtered.ready.length > 0 && (
              <Section id="ready" title="Ready to merge" count={filtered.ready.length} icon={SECTION_ICONS.ready} tone="good">
                <FoldableRows
                  id="ready"
                  rows={filtered.ready}
                  initialCount={7}
                  expanded={Boolean(expandedFolds.ready)}
                  onToggle={() => toggleFold("ready")}
                  filtering={filtering}
                  renderRow={(pull, i) => {
                    const key = `pr-${pull.name}`;
                    return (
                      <ShipRow
                        key={key}
                        pull={pull}
                        selected={selectedKey === key}
                        stackPos={readyStacks[i]}
                        busy={pendingKeys.has(key)}
                        onPark={onPark}
                      />
                    );
                  }}
                />
              </Section>
            )}
            {filtered.ci.length > 0 && (
              <Section id="ci" title="Only CI is left" count={filtered.ci.length} icon={SECTION_ICONS.ci}>
                <FoldableRows
                  id="ci"
                  rows={filtered.ci}
                  initialCount={7}
                  expanded={Boolean(expandedFolds.ci)}
                  onToggle={() => toggleFold("ci")}
                  filtering={filtering}
                  renderRow={(pull, i) => {
                    const key = `pr-${pull.name}`;
                    return (
                      <ShipRow
                        key={key}
                        pull={pull}
                        selected={selectedKey === key}
                        stackPos={ciStacks[i]}
                        busy={pendingKeys.has(key)}
                        onPark={onPark}
                      />
                    );
                  }}
                />
              </Section>
            )}
            {filtered.stuck.length > 0 && (
              <Section id="stuck" title="Stuck" count={filtered.stuck.length} icon={SECTION_ICONS.stuck} tone="bad">
                <FoldableRows
                  id="stuck"
                  rows={filtered.stuck}
                  initialCount={6}
                  expanded={Boolean(expandedFolds.stuck)}
                  onToggle={() => toggleFold("stuck")}
                  filtering={filtering}
                  renderRow={(pull, i) => {
                    const key = `pr-${pull.name}`;
                    return (
                      <ShipRow
                        key={key}
                        pull={pull}
                        stuck
                        selected={selectedKey === key}
                        stackPos={stuckStacks[i]}
                        busy={pendingKeys.has(key)}
                        onPark={onPark}
                      />
                    );
                  }}
                />
              </Section>
            )}
            {filtered.rest.length > 0 && (
              <div id="rest" class="rest-block">
                <button
                  type="button"
                  class="fold-btn rest-toggle"
                  aria-expanded={restOpen || filtering}
                  onClick={() => setRestOpen((v) => !v)}
                >
                  {restOpen || filtering ? <IconChevronDown size={15} /> : <IconChevronRight size={15} />}
                  <span>{filtering ? `${filtered.rest.length} other matching pull ${filtered.rest.length === 1 ? "request" : "requests"}` : data.rest.text}</span>
                </button>
                {(restOpen || filtering) && (
                  <div class="section-rows">
                    {filtered.rest.map((pull, i) => {
                      const key = `pr-${pull.name}`;
                      return (
                        <ShipRow
                          key={key}
                          pull={pull}
                          selected={selectedKey === key}
                          stackPos={restStacks[i]}
                          busy={pendingKeys.has(key)}
                          onPark={onPark}
                        />
                      );
                    })}
                  </div>
                )}
              </div>
            )}
            {!hasShipItems && (
              <p class="empty" id={filtering ? "no-results" : undefined}>
                {filtering
                  ? "No matches in this view."
                  : !data.sure
                    ? "No results yet. Coverage is incomplete."
                    : "No visible pull requests."}
              </p>
            )}
          </div>
        )}

        {view === "agents" && (
          <div id="agents">
            <Section id="work" title="Agent claims" count={filtered.work.length} icon={SECTION_ICONS.agents}>
              {filtered.work.length > 0 ? (
                filtered.work.map((claim) => {
                  const key = `claim-${claim.name}`;
                  return <AgentRow key={key} claim={claim} selected={selectedKey === key} />;
                })
              ) : (
                <p class="empty" id={filtering ? "no-results" : undefined}>
                  {filtering ? "No matches in this view." : "Nothing is being worked on."}
                </p>
              )}
            </Section>
            <p class="note agents-note">
              guichet can&apos;t see whether a session still runs. If you have answered and no pull request linked there is open, a claim ends after a quiet day. An agent that goes on can start again.
            </p>
          </div>
        )}

        {view === "settings" && (
          <SettingsView
            data={data}
            busy={pendingKeys.size > 0}
            onUndoDone={onUndoDone}
            onUnignore={onUnignore}
            onUnignoreRepo={onUnignoreRepo}
            onUnpark={onUnpark}
            onIgnoreUnseen={onIgnore}
            onIgnoreRepo={onIgnoreRepo}
          />
        )}
      </div>

      {view !== "settings" && (
        <footer class="keys-footer">
          <span><kbd>J</kbd> <kbd>K</kbd> Navigate</span>
          <span><kbd>Enter</kbd> Open</span>
          {view === "inbox" && (
            <>
              <span><kbd>D</kbd> Done</span>
              <span><kbd>I</kbd> Ignore</span>
            </>
          )}
          {view === "ship" && <span><kbd>P</kbd> Park</span>}
          <span><kbd>/</kbd> Filter</span>
          <span><kbd>R</kbd> Refresh</span>
          <span><kbd>1</kbd>–<kbd>6</kbd> Views</span>
        </footer>
      )}

      <Toast
        toast={toast}
        onUndo={() => {
          const fn = toast?.undo;
          setToast(null);
          clearTimeout(toastTimerRef.current);
          fn?.();
        }}
        onDismiss={() => {
          setToast(null);
          clearTimeout(toastTimerRef.current);
        }}
      />
    </main>
  );
}

const mount = document.getElementById("app");
if (mount) {
  render(<App initial={readInitialData()} />, mount);
} else {
  // Server-rendered error page: poll periodically until the Worker recovers, then mount the SPA.
  const retry = async () => {
    if (document.hidden) {
      setTimeout(retry, EVERY);
      return;
    }
    try {
      const next = await fetchInbox();
      const root = document.createElement("div");
      root.id = "app";
      document.body.replaceChildren(root);
      render(<App initial={next} />, root);
    } catch {
      setTimeout(retry, EVERY);
    }
  };
  setTimeout(retry, EVERY);
}
