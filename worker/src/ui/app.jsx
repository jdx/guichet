import { render } from "preact";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { faviconHref } from "../brand.js";
import { ApprovalsView } from "./approvals.jsx";
import { BuildsView } from "./builds.jsx";
import { ActivityView } from "./activity.jsx";
import { EVERY, ON_RETURN, UNTOUCHED, fetchInbox, readInitialData, repoOf, seconds, sendTap } from "./api.js";
import { FALLBACK_EVERY, isLiveConnected, onLiveStatus, subscribeLive } from "./live.js";
import {
  AgentRow,
  Banners,
  DeploymentRow,
  FailureRow,
  NewerRun,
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
import { IconAlertTriangle, IconChevronDown, IconChevronRight } from "./icons.jsx";
import { SettingsView } from "./settings.jsx";
import { ShipDetailView } from "./ship-detail.jsx";
import { SyncView } from "./sync.jsx";

const VIEW_PATHS = {
  inbox: "/",
  ship: "/ship",
  agents: "/agents",
  activity: "/activity",
  approvals: "/approvals",
  builds: "/builds",
  sync: "/sync",
  settings: "/settings",
};
const DASHBOARD_VIEWS = new Set(["inbox", "ship", "agents", "settings"]);
const SHIP_DETAIL_PATH = /^\/ship\/([\w.-]+\/[\w.-]+)\/([1-9]\d*)$/;

function decodeHash() {
  const raw = location.hash.slice(1);
  try {
    return decodeURIComponent(raw);
  } catch {
    return raw;
  }
}

function routeFromLocation() {
  const path = location.pathname;
  const search = location.search;
  const shipMatch = SHIP_DETAIL_PATH.exec(path);
  if (shipMatch) {
    return { view: "ship-detail", repo: shipMatch[1], number: Number(shipMatch[2]), search: "" };
  }
  if (path === "/approvals") return { view: "approvals", search: "" };
  if (path === "/builds") return { view: "builds", search: "" };
  if (path === "/activity") return { view: "activity", search };
  if (path === "/sync") return { view: "sync", search: "" };

  const fragment = decodeHash();
  if (fragment) {
    if (/^(ship|rest|(?:more-|s-)?(?:ready|unreviewed|ci|stuck)|pr-.+)$/.test(fragment)) return { view: "ship", search: "" };
    if (/^(agents|work|claim-.+)$/.test(fragment)) return { view: "agents", search: "" };
    if (/^(settings|done|ignored|ignored-repositories|parked|hidden|unseen|proof)$/.test(fragment)) return { view: "settings", search: "" };
    if (/^(inbox|(?:more-|s-)?incidents|incident-\d+|inventory|deployments|failures|security|waiting|more-waiting|run-|failure-|report-|w\d+)/.test(fragment)) return { view: "inbox", search: "" };
  }
  if (path === "/ship") return { view: "ship", search: "" };
  if (path === "/agents") return { view: "agents", search: "" };
  if (path === "/settings") return { view: "settings", search: "" };
  return { view: "inbox", search: "" };
}

function rowText(item) {
  return [item.title, item.name, item.repo, item.why, item.meta, item.newer?.text, item.text, item.by?.agent, item.by?.session, item.by]
    .filter((v) => typeof v === "string")
    .join(" ")
    .toLowerCase();
}

function matchesFilter(item, query, selectedRepo) {
  if (selectedRepo) {
    const repo = (item.repo ?? repoOf(item.name)).toLowerCase();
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
    const repo = (item.repo ?? repoOf(item.name)).toLowerCase();
    if (!repo) continue;
    map.set(repo, (map.get(repo) ?? 0) + 1);
  }
  return [...map.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
}

const inventoryFold = (label) => `inventory-${label.replaceAll(" ", "-")}`;

function findFoldForKey(data, key) {
  if (!data || !key) return null;
  if (key.startsWith("inventory-")) {
    const group = data.inventory?.groups.find((g) => g.rows.some((r) => `inventory-${r.name}` === key));
    return group ? inventoryFold(group.label) : null;
  }
  const check = (id, rows, initialCount, keyOf) => {
    const idx = (rows ?? []).findIndex((r) => keyOf(r) === key);
    if (idx < 0) return null;
    return rows.length > initialCount + 2 && idx >= initialCount ? id : "visible";
  };
  return (
    check("incidents", data.incidents?.rows, 6, (it) => `incident-${it.item}`) ??
    check("deployments", data.deployments?.rows, 6, (it) => `run-${it.run.split("/").pop()}-${encodeURIComponent(it.environment)}`) ??
    ((data.handling?.rows ?? []).some(it => `failure-${it.runId}` === key) ? "handling" : null) ??
    check("failures", data.failures?.rows, 6, (it) => `failure-${it.runId}`) ??
    check("security", data.security?.rows, 6, (it) => `report-${it.url.split("/").pop()}`) ??
    check("waiting", data.waiting?.rows, 6, (it) => `w${it.id}`) ??
    check("ready", data.ready?.rows, 7, (it) => `pr-${it.name}`) ??
    check("unreviewed", data.unreviewed?.rows, 7, (it) => `pr-${it.name}`) ??
    check("ci", data.ci?.rows, 7, (it) => `pr-${it.name}`) ??
    check("stuck", data.stuck?.rows, 6, (it) => `pr-${it.name}`) ??
    ((data.work?.rows ?? []).some((it) => `claim-${it.name}` === key) ? "visible" : null) ??
    ((data.rest?.rows ?? []).some((it) => `pr-${it.name}` === key) ? "rest" : null)
  );
}

function sameRoute(a, b) {
  return a.view === b.view && a.search === b.search && a.repo === b.repo && a.number === b.number;
}

function App({ initial }) {
  const isInboxInitial = Boolean(initial && !initial.view);
  const [bootstrap, setBootstrap] = useState(initial);
  const [data, setData] = useState(isInboxInitial ? initial : null);
  const dataRef = useRef(data);
  dataRef.current = data;
  const [route, setRoute] = useState(routeFromLocation);
  const routeRef = useRef(route);
  routeRef.current = route;
  const view = route.view;
  const isDashboard = DASHBOARD_VIEWS.has(view);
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
  const [liveConnected, setLiveConnected] = useState(isLiveConnected);
  const [pendingKeys, setPendingKeys] = useState(() => new Set());
  const [toast, setToast] = useState(null);

  const filterRef = useRef(null);
  const filteringRef = useRef(false);
  const toastTimerRef = useRef(null);
  const anchorRef = useRef(null);
  const focusAfterRef = useRef(null);
  const syncRef = useRef({
    dashboardActive: isDashboard,
    controller: null,
    updated: Date.now(),
    requested: Date.now(),
    refreshing: false,
    pendingReturn: false,
    pendingForce: false,
    pendingPush: false,
    dirtyDashboard: false,
    dirtyEpoch: 0,
    touched: 0,
    started: 0,
    tapping: 0,
    taps: Promise.resolve(),
    timer: null,
    aging: null,
  });
  syncRef.current.dashboardActive = isDashboard;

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
    for (const el of document.querySelectorAll(".row[id], #handling-summary")) {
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
  const keepFocusedRowVisible = useCallback((nextData, dismissedKey, fallbackKey) => {
    const active = document.activeElement instanceof HTMLElement ? document.activeElement.closest(".row[id]") : null;
    const selected = selectedKeyRef.current;
    const moved = selected?.startsWith("failure-") &&
      findFoldForKey(dataRef.current, selected) !== findFoldForKey(nextData, selected);
    const key = active?.id ?? (moved ? selected : null);
    if (!key) return;
    const target = key === dismissedKey && fallbackKey ? fallbackKey : key;
    const fold = findFoldForKey(nextData, target);
    if (active && active.id !== dismissedKey && (active.id.startsWith("inventory-") || active.id.startsWith("failure-"))) {
      focusAfterRef.current = { key: active.id, inventory: true };
    }
    if (filteringRef.current && fold !== "handling") return;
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
        const focusable = target?.querySelector("button, a.title") ??
          (nextFocus.inventory ? filterRef.current : document.querySelector(".toast-undo") ?? document.querySelector("a.title"));
        focusable?.focus({ preventScroll: true });
      }
    }
  }, [data, outdated]);

  // Keep document title in sync with the active view.
  useEffect(() => {
    if (view === "approvals") document.title = "Approvals · guichet";
    else if (view === "builds") document.title = "Builds · guichet";
    else if (view === "activity") document.title = "Repository activity · guichet";
    else if (view === "sync") document.title = "Feed sync · guichet";
    else if (view === "ship-detail") document.title = `${route.repo}#${route.number} · guichet`;
    else if (data?.headline) document.title = `${data.headline} · guichet`;
  }, [data?.headline, route.number, route.repo, view]);

  // Keep favicon notification indicators in sync with inbox and ready-to-ship state.
  const iconHref = data ? faviconHref(data) : null;
  useEffect(() => {
    if (!iconHref) return;
    const existing = document.querySelector('link[rel="icon"]');
    if (existing?.getAttribute("href") === iconHref) return;
    const link = document.createElement("link");
    link.rel = "icon";
    link.type = "image/svg+xml";
    link.href = iconHref;
    if (existing) existing.replaceWith(link);
    else document.head.append(link);
  }, [iconHref]);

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
    if (!s.dashboardActive) return;
    if (s.tapping) {
      if (force) s.pendingForce = true;
      return;
    }
    if (s.refreshing) return;
    if (!force) {
      const wait = s.touched + UNTOUCHED - Date.now();
      if (wait > 0) {
        scheduleUpdate(wait, () => runUpdate(false));
        return;
      }
    }
    const controller = new AbortController();
    s.controller = controller;
    s.refreshing = true;
    setRefreshing(true);
    s.requested = Date.now();
    const mine = ++s.started;
    const dirtyAtStart = s.dirtyEpoch;
    let nextDelay = null;
    let failed = false;
    try {
      const next = await fetchInbox(controller.signal);
      if (s.controller !== controller || !s.dashboardActive || mine !== s.started) return;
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
      if (s.dirtyEpoch === dirtyAtStart) s.dirtyDashboard = false;
      s.updated = Date.now();
      resetAging();
    } catch {
      failed = true;
      if (s.controller !== controller || !s.dashboardActive || mine !== s.started) return;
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
      if (s.controller === controller) {
        s.controller = null;
        s.refreshing = false;
        setRefreshing(false);
        if (s.dashboardActive) {
          const pollDelay = !failed && isLiveConnected() ? FALLBACK_EVERY : EVERY;
          if (nextDelay !== null) {
            scheduleUpdate(nextDelay, () => runUpdate(false));
          } else if (s.pendingForce && !s.tapping) {
            s.pendingForce = false;
            runUpdate(true);
          } else if (s.pendingPush && !s.tapping) {
            s.pendingPush = false;
            runUpdate(false);
          } else if (s.pendingReturn && !s.tapping) {
            s.pendingReturn = false;
            const old = Date.now() - s.updated;
            scheduleUpdate(old < ON_RETURN ? pollDelay - old : Math.max(0, s.requested + ON_RETURN - Date.now()), () => runUpdate(false));
          } else {
            scheduleUpdate(pollDelay, () => runUpdate(false));
          }
        }
      }
    }
  }, [captureAnchor, keepFocusedRowVisible, resetAging, scheduleUpdate]);

  const resume = useCallback(() => {
    const s = syncRef.current;
    if (!s.dashboardActive) return;
    if (s.tapping || s.refreshing) s.pendingReturn = true;
    if (document.hidden || s.tapping || s.refreshing) return;
    s.pendingReturn = false;
    const now = Date.now();
    const old = now - s.updated;
    const interval = isLiveConnected() ? FALLBACK_EVERY : EVERY;
    if (old < ON_RETURN) scheduleUpdate(interval - old, () => runUpdate(false));
    else scheduleUpdate(Math.max(0, s.requested + ON_RETURN - now), () => runUpdate(false));
  }, [runUpdate, scheduleUpdate]);

  // Keep live connection status synced for the header indicator.
  useEffect(() => onLiveStatus(setLiveConnected), []);

  // Dashboard push updates, fallback polling & visibility listeners: only active on dashboard views.
  useEffect(() => {
    if (!isDashboard) return;
    const s = syncRef.current;
    s.dashboardActive = true;
    resetAging();
    if (!dataRef.current || s.dirtyDashboard) {
      runUpdate(true);
    } else if (document.hidden) {
      if (Date.now() - s.updated > 2 * EVERY) setStale(true);
      const interval = isLiveConnected() ? FALLBACK_EVERY : EVERY;
      scheduleUpdate(Math.max(0, interval - (Date.now() - s.updated)), () => runUpdate(false));
    } else {
      if (Date.now() - s.updated > 2 * EVERY) setStale(true);
      resume();
    }

    const onTouch = () => {
      s.touched = Date.now();
    };
    const onVisibility = () => {
      if (document.hidden) return;
      if (Date.now() - s.updated > 2 * EVERY) setStale(true);
      s.touched = 0;
      resume();
    };
    const unsubLive = subscribeLive(["inbox"], () => {
      if (!s.dashboardActive) return;
      if (s.tapping || s.refreshing) {
        s.pendingPush = true;
        return;
      }
      runUpdate(false);
    });
    const unsubStatus = onLiveStatus((connected) => {
      if (!s.dashboardActive || s.tapping || s.refreshing) return;
      const interval = connected ? FALLBACK_EVERY : EVERY;
      const remaining = Math.max(0, s.updated + interval - Date.now());
      scheduleUpdate(remaining, () => runUpdate(false));
    });
    for (const ev of ["pointerdown", "touchmove", "wheel", "scroll", "keydown"]) {
      addEventListener(ev, onTouch, { capture: true, passive: true });
    }
    document.addEventListener("visibilitychange", onVisibility);
    addEventListener("pageshow", onVisibility);
    addEventListener("focus", resume);
    return () => {
      s.dashboardActive = false;
      unsubLive();
      unsubStatus();
      const active = s.controller;
      s.controller = null;
      active?.abort();
      s.refreshing = false;
      s.pendingPush = false;
      setRefreshing(false);
      clearTimeout(s.timer);
      clearTimeout(s.aging);
      for (const ev of ["pointerdown", "touchmove", "wheel", "scroll", "keydown"]) {
        removeEventListener(ev, onTouch, true);
      }
      document.removeEventListener("visibilitychange", onVisibility);
      removeEventListener("pageshow", onVisibility);
      removeEventListener("focus", resume);
    };
  }, [isDashboard, resetAging, resume, runUpdate, scheduleUpdate]);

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
    if (/^(inventory-.+#|incident-\d+|pr-|run-|failure-|claim-|w\d+|report-)/.test(fragment)) {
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
      const next = routeFromLocation();
      const changed = !sameRoute(routeRef.current, next);
      if (changed) {
        setBootstrap(null);
        setRoute(next);
        setQuery("");
        setSelectedRepo("");
      }
      const fragment = decodeHash();
      if (fragment) applyFragmentTarget(fragment);
      else if (changed) scrollTo(0, 0);
      if (DASHBOARD_VIEWS.has(next.view)) resume();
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
    setBootstrap(null);
    const path = VIEW_PATHS[nextView] ?? "/";
    if (location.pathname !== path || location.hash || location.search) {
      history.pushState(null, "", path);
    }
    setRoute({ view: nextView, search: "" });
    setQuery("");
    setSelectedRepo("");
    setSelectedKey(null, null);
    scrollTo(0, 0);
    if (DASHBOARD_VIEWS.has(nextView)) resume();
  }, [resume, setSelectedKey]);

  const navigateUrl = useCallback((url) => {
    pendingBookmarkRef.current = null;
    setBootstrap(null);
    const target = new URL(url, location.origin);
    if (location.pathname + location.search + location.hash !== target.pathname + target.search + target.hash) {
      history.pushState(null, "", target.pathname + target.search + target.hash);
    }
    const next = routeFromLocation();
    setRoute(next);
    scrollTo(0, 0);
    if (DASHBOARD_VIEWS.has(next.view)) resume();
  }, [resume]);

  const openPull = useCallback((repo, number) => {
    pendingBookmarkRef.current = null;
    setBootstrap(null);
    const path = `/ship/${repo}/${number}`;
    if (location.pathname !== path) {
      history.pushState(null, "", path);
    }
    setRoute({ view: "ship-detail", repo, number, search: "" });
    scrollTo(0, 0);
  }, []);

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
      const dirtyAtStart = s.dirtyEpoch;
      try {
        const next = await sendTap(path, fields);
        await waitUntilUntouched();
        if (mine === s.started) {
          if (s.dashboardActive) {
            captureAnchor(false);
            focusAfterRef.current = dismissedKey ? { key: fallbackKey } : null;
            keepFocusedRowVisible(next, dismissedKey, fallbackKey);
          }
          setData(next);
          setStale(false);
          setOutdated(false);
          if (s.dirtyEpoch === dirtyAtStart) s.dirtyDashboard = false;
          s.updated = Date.now();
          if (s.dashboardActive) resetAging();
        }
        const resolvedToast = typeof toastSpec === "function" ? toastSpec(next) : toastSpec;
        if (resolvedToast) showToast(resolvedToast);
      } catch {
        await waitUntilUntouched();
        if (mine === s.started) {
          if (s.dashboardActive) captureAnchor(false);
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
        if (!--s.tapping && s.dashboardActive) {
          scheduleUpdate(isLiveConnected() ? FALLBACK_EVERY : EVERY, () => runUpdate(false));
          if (s.pendingForce && !s.refreshing) {
            s.pendingForce = false;
            runUpdate(true);
          } else if (s.pendingPush && !s.refreshing) {
            s.pendingPush = false;
            runUpdate(false);
          } else if (s.pendingReturn && !s.refreshing) {
            resume();
          }
        }
      }
    });
  }, [captureAnchor, keepFocusedRowVisible, resetAging, resume, runUpdate, scheduleUpdate, showToast]);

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

  const onUndoFailure = useCallback((item) => {
    mutate("/undo-failure", { link: item.url }, (next) => {
      // A success or a newer failure can have replaced it since.
      const rows = [...(next?.failures?.rows ?? []), ...(next?.handling?.rows ?? [])];
      return { message: `${rows.some((r) => r.url === item.url) ? "Restored" : "Already changed"} — ${item.title}` };
    });
  }, [mutate]);

  const onFailureDone = useCallback((item) => {
    mutate(
      "/failure-done",
      { link: item.url },
      (next) => {
        // A newer failure or a success can have replaced it since the page was loaded.
        if (!next?.done?.rows?.some((r) => r.failure && r.url === item.url)) {
          return { message: `Already changed — ${item.title}` };
        }
        return {
          message: `Done — ${item.title}`,
          undo: () => onUndoFailure(item),
        };
      },
      `failure-${item.runId}`,
    );
  }, [mutate, onUndoFailure]);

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
    if (item.failure) onUndoFailure(item);
    else mutate("/undo", { item: item.id }, { message: `Restored — ${item.title}` });
  }, [mutate, onUndoFailure]);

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
        ...(data.handling?.rows ?? []),
        ...(data.security?.rows ?? []),
        ...(data.waiting?.rows ?? []),
        ...(data.inventory?.groups.flatMap((g) => g.rows) ?? []),
      ]);
    }
    if (view === "ship") {
      return countRepos([
        ...(data.ready?.rows ?? []),
        ...(data.unreviewed?.rows ?? []),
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
      // Standalone incidents belong to a resource, independent of the selected repository.
      incidents: (data.incidents?.rows ?? []).filter((item) => matchesFilter(item, q, "")),
      deployments: f(data.deployments?.rows),
      failures: f(data.failures?.rows),
      handling: f(data.handling?.rows),
      security: f(data.security?.rows),
      inventory: data.inventory?.groups.map((group) => ({ ...group, rows: f(group.rows) })),
      waiting: f(data.waiting?.rows),
      ready: f(data.ready?.rows),
      unreviewed: f(data.unreviewed?.rows),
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
      for (const group of filtered.inventory ?? []) {
        if (!filtering && !expandedFolds[inventoryFold(group.label)]) continue;
        for (const it of group.rows) {
          items.push({ key: `inventory-${it.name}`, url: it.url, type: "inventory", item: it });
        }
      }
      if (expandedFolds.handling) {
        for (const it of filtered.handling) {
          items.push({ key: `failure-${it.runId}`, url: it.url, type: "failure", item: it });
        }
      }
    } else if (view === "ship") {
      for (const it of slice("ready", filtered.ready, 7)) {
        items.push({ key: `pr-${it.name}`, url: `/ship/${it.name.replace("#", "/")}`, type: "ship", item: it });
      }
      for (const it of slice("unreviewed", filtered.unreviewed, 7)) {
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

  // Global keyboard shortcuts (ref-backed so view/filter updates take effect before paint).
  const onKeyRef = useRef(null);
  onKeyRef.current = (event) => {
    if (event.ctrlKey || event.metaKey || event.altKey || event.isComposing) return;
    const inInput = event.target instanceof HTMLElement && event.target.matches("input, textarea, select");
    if (event.key === "Escape") {
      if (filtering && event.target instanceof HTMLElement && event.target.closest(".row[id^=inventory-]")) filterRef.current?.focus();
      if (query) {
        setQuery("");
        if (inInput) filterRef.current?.blur();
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
    if (document.querySelector("dialog[open]")) return;
    if (key === "1") { navigate("inbox"); return; }
    if (key === "2") { navigate("ship"); return; }
    if (key === "3") { navigate("agents"); return; }
    if (key === "4") { navigate("activity"); return; }
    if (key === "5") { navigate("sync"); return; }
    if (key === "6") { navigate("settings"); return; }

    if (!isDashboard) return;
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
    } else if (key === "d" && !event.repeat && (current?.type === "waiting" || (current?.type === "failure" && !current.item.quiet)) && !pendingKeys.has(current.key)) {
      event.preventDefault();
      const next = visibleItems[currentIdx + 1] ?? visibleItems[currentIdx - 1] ?? null;
      setSelectedKey(next?.key ?? null, next?.url ?? null);
      (current.type === "failure" ? onFailureDone : onDone)(current.item);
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

  useEffect(() => {
    const handler = (event) => onKeyRef.current?.(event);
    document.addEventListener("keydown", handler);
    return () => document.removeEventListener("keydown", handler);
  }, []);

  const jumpToSection = useCallback((id) => {
    if (id === "rest") setRestOpen(true);
    requestAnimationFrame(() => {
      document.getElementById(id)?.scrollIntoView({ behavior: "smooth", block: "start" });
    });
  }, []);

  const toggleFold = useCallback((id) => {
    setExpandedFolds((prev) => ({ ...prev, [id]: !prev[id] }));
  }, []);

  const toastNode = (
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
  );

  if (view === "approvals" || view === "builds" || view === "activity" || view === "sync" || view === "ship-detail") {
    return (
      <main class="wrap" id="page">
        <Header
          view={view}
          onNavigate={navigate}
          data={data}
          stale={stale}
          refreshing={false}
          live={liveConnected}
          onRefresh={null}
        />
        {view === "approvals" && <ApprovalsView />}
        {view === "builds" && <BuildsView initial={bootstrap} />}
        {view === "activity" && (
          <ActivityView initial={bootstrap} search={route.search} onNavigateQuery={navigateUrl} />
        )}
        {view === "sync" && <SyncView initial={bootstrap} />}
        {view === "ship-detail" && (
          <ShipDetailView
            key={`${route.repo}#${route.number}`}
            initial={bootstrap}
            repo={route.repo}
            number={route.number}
            onBack={() => navigate("ship")}
            onOpenPull={openPull}
            onPullClosed={() => {
              const s = syncRef.current;
              s.dirtyEpoch++;
              s.dirtyDashboard = true;
              if (s.dashboardActive) {
                if (s.tapping || s.refreshing) s.pendingForce = true;
                else runUpdate(true);
              }
            }}
          />
        )}
        {toastNode}
      </main>
    );
  }

  if (!data) {
    return (
      <main class="wrap" id="page">
        <Header
          view={view}
          onNavigate={navigate}
          data={null}
          stale={stale}
          refreshing={refreshing}
          live={liveConnected}
          onRefresh={() => runUpdate(true)}
        />
        {outdated ? (
          <div class="doubt" id="old" role="alert">
            <div class="doubt-head">
              <IconAlertTriangle size={16} />
              <b>Could not load your lists</b>
            </div>
            <p>The Worker did not answer. Check your connection and try again.</p>
            <p>
              <button type="button" class="btn" onClick={() => runUpdate(true)} disabled={refreshing}>
                Try again
              </button>
            </p>
          </div>
        ) : (
          <p class="empty">Loading…</p>
        )}
        {toastNode}
      </main>
    );
  }

  const hasInboxItems =
    filtered.incidents.length + filtered.deployments.length + filtered.failures.length + filtered.security.length + filtered.waiting.length > 0 ||
    (!filtering && Boolean(data.waiting?.reports));
  const hasShipItems =
    filtered.ready.length + filtered.unreviewed.length + filtered.ci.length + filtered.stuck.length + filtered.rest.length > 0;
  const readyStacks = stackPositions(filtered.ready);
  const unreviewedStacks = stackPositions(filtered.unreviewed);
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
        live={liveConnected}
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
            {filtered.incidents.length > 0 && (
              <Section id="incidents" title="Open incidents" count={filtered.incidents.length}>
                <FoldableRows
                  id="incidents"
                  rows={filtered.incidents}
                  initialCount={6}
                  expanded={Boolean(expandedFolds.incidents)}
                  onToggle={() => toggleFold("incidents")}
                  filtering={Boolean(q)}
                  renderRow={(item) => (
                    <div class="row" id={`incident-${item.item}`} key={item.item}>
                      <span class="title">{item.title}</span>
                      <span class="meta">{item.meta}</span>
                    </div>
                  )}
                />
              </Section>
            )}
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
                    return <FailureRow key={key} item={item} selected={selectedKey === key} busy={pendingKeys.has(key)} onDone={onFailureDone} />;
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
            {data.inventory_unavailable && <p class="meta">{data.inventory_unavailable}</p>}
            {data.inventory && (
              <section id="inventory">
                <h2>{data.inventory.text}</h2>
                {data.inventory.pending?.length > 0 && (
                  <p class="meta">Awaiting the next scan · {data.inventory.pending.join(", ")}</p>
                )}
                <p class="meta"><a href="/ship">{data.ready.count} ready · {data.unreviewed?.count ? `${data.unreviewed.count} missing a review · ` : ""}{data.ci.count} only CI left · {data.stuck.count} stuck</a></p>
                {filtered.inventory.map(({ label, rows }) => {
                  const id = inventoryFold(label);
                  const open = filtering ? rows.length > 0 : Boolean(expandedFolds[id]);
                  return (
                    <div key={id} id={id}>
                      <button class="fold-btn" type="button" disabled={filtering || !rows.length}
                        aria-expanded={open} onClick={() => toggleFold(id)}>
                        {open ? <IconChevronDown size={15} /> : <IconChevronRight size={15} />}
                        <span>{label} ({rows.length})</span>
                      </button>
                      {open && rows.map((item) => {
                        const key = `inventory-${item.name}`;
                        return (
                          <div class={selectedKey === key ? "row selected" : "row"} key={key} id={key}>
                            <a class="title" href={item.url}>{item.title}</a>
                            <span class="meta">{item.meta}
                              {item.merged_fix && <> · <a href={item.merged_fix.url}>View merged PR</a></>}
                            </span>
                          </div>
                        );
                      })}
                    </div>
                  );
                })}
              </section>
            )}
            {filtered.handling.length > 0 && (
              <details class="fold" id="handling" open={Boolean(expandedFolds.handling)}
                onToggle={event => {
                  const open = event.currentTarget.open;
                  setExpandedFolds(prev => ({ ...prev, handling: open }));
                }}>
                <summary id="handling-summary">Workflows being handled ({filtered.handling.length})</summary>
                {filtered.handling.map(item => (
                  <div class={selectedKey === `failure-${item.runId}` ? "row selected" : "row"} id={`failure-${item.runId}`} key={item.runId}>
                    <a class="title" href={item.url}>{item.title}</a>
                    <span class="meta">{item.meta}<NewerRun run={item.newer} /></span>
                  </div>
                ))}
              </details>
            )}
            {!hasInboxItems && !filtered.handling.length && !filtered.inventory?.some((group) => group.rows.length) && (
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
                        onOpenPull={openPull}
                      />
                    );
                  }}
                />
              </Section>
            )}
            {filtered.unreviewed.length > 0 && (
              <Section id="unreviewed" title="Only a review is missing" count={filtered.unreviewed.length} icon={SECTION_ICONS.unreviewed}>
                <FoldableRows
                  id="unreviewed"
                  rows={filtered.unreviewed}
                  initialCount={7}
                  expanded={Boolean(expandedFolds.unreviewed)}
                  onToggle={() => toggleFold("unreviewed")}
                  filtering={filtering}
                  renderRow={(pull, i) => {
                    const key = `pr-${pull.name}`;
                    return (
                      <ShipRow
                        key={key}
                        pull={pull}
                        selected={selectedKey === key}
                        stackPos={unreviewedStacks[i]}
                        busy={pendingKeys.has(key)}
                        onPark={onPark}
                        onOpenPull={openPull}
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
                        onOpenPull={openPull}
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
                        onOpenPull={openPull}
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
                          onOpenPull={openPull}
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
            onNavigate={navigate}
            onOpenPull={openPull}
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

      {toastNode}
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
