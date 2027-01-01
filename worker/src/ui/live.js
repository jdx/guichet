// Shared WebSocket client for pushing view invalidations from the Worker's LiveHub.
// Falls back cleanly to periodic polling whenever the socket is unavailable.

export const FALLBACK_EVERY = 5 * 60_000;

const PING_EVERY = 30_000;
const PONG_TIMEOUT = 10_000;
const REFRESH_SESSION_DELAY = 1_000;
const RECONNECT_DELAYS = [2_000, 4_000, 8_000, 16_000, 30_000];
const INITIAL_RETRY_DELAYS = [5_000, 15_000, 60_000, 300_000];

export const TAB_ID =
  typeof crypto !== "undefined" && typeof crypto.randomUUID === "function"
    ? crypto.randomUUID()
    : `tab_${Math.random().toString(36).slice(2)}_${Date.now().toString(36)}`;

const topicListeners = new Set();
const statusListeners = new Set();

let socket = null;
let connected = false;
let everOpened = false;
let reconnectNeeded = false;
let failures = 0;
let retryTimer = null;
let pingTimer = null;
let pongTimer = null;
let listening = false;

function hasSubscribers() {
  return topicListeners.size > 0 || statusListeners.size > 0;
}

function setConnected(next) {
  if (connected === next) return;
  connected = next;
  for (const listener of [...statusListeners]) {
    try {
      listener(connected);
    } catch {}
  }
}

function clearTimers() {
  clearTimeout(retryTimer);
  clearTimeout(pingTimer);
  clearTimeout(pongTimer);
  retryTimer = null;
  pingTimer = null;
  pongTimer = null;
}

function schedulePing(ws) {
  clearTimeout(pingTimer);
  clearTimeout(pongTimer);
  pingTimer = setTimeout(() => {
    if (socket !== ws || ws.readyState !== WebSocket.OPEN) return;
    try {
      ws.send("ping");
    } catch {
      ws.close();
      return;
    }
    pongTimer = setTimeout(() => {
      if (socket === ws) ws.close();
    }, PONG_TIMEOUT);
  }, PING_EVERY);
}

function emit(event) {
  for (const sub of [...topicListeners]) {
    if (event.type === "reconnect" || event.topics.some((topic) => sub.topics.has(topic))) {
      try {
        sub.handler(event);
      } catch {}
    }
  }
}

function scheduleReconnect(delay) {
  clearTimeout(retryTimer);
  if (!hasSubscribers()) return;
  retryTimer = setTimeout(() => {
    retryTimer = null;
    connect();
  }, delay);
}

function disconnect(reason = "closed") {
  clearTimers();
  const active = socket;
  socket = null;
  setConnected(false);
  if (active) {
    try {
      active.close(1000, reason);
    } catch {}
  }
}

function connect() {
  if (!hasSubscribers() || socket) return;
  if (typeof WebSocket !== "function") return;
  if (location.protocol !== "http:" && location.protocol !== "https:") return;
  clearTimeout(retryTimer);
  retryTimer = null;
  const scheme = location.protocol === "https:" ? "wss:" : "ws:";
  let ws;
  try {
    ws = new WebSocket(`${scheme}//${location.host}/ui/ws`);
  } catch {
    return;
  }
  socket = ws;

  ws.addEventListener("open", () => {
    if (socket !== ws) return;
    const recovered = reconnectNeeded;
    everOpened = true;
    reconnectNeeded = false;
    failures = 0;
    setConnected(true);
    schedulePing(ws);
    if (recovered) emit({ type: "reconnect" });
  });

  ws.addEventListener("message", (event) => {
    if (socket !== ws) return;
    clearTimeout(pongTimer);
    pongTimer = null;
    schedulePing(ws);
    if (event.data === "pong") return;
    let parsed;
    try {
      parsed = JSON.parse(event.data);
    } catch {
      return;
    }
    if (parsed?.type !== "changed" || !Array.isArray(parsed.topics)) return;
    if (parsed.source && parsed.source === TAB_ID) return;
    emit({ type: "changed", topics: parsed.topics, at: parsed.at ?? Date.now() });
  });

  ws.addEventListener("close", (event) => {
    if (socket !== ws) return;
    socket = null;
    clearTimers();
    const wasConnected = connected;
    setConnected(false);
    if (!hasSubscribers()) return;
    if (wasConnected) reconnectNeeded = true;
    if (event.code === 4001) {
      scheduleReconnect(REFRESH_SESSION_DELAY);
      return;
    }
    // Evicted because too many tabs were connected: stay on polling fallback
    // until this tab becomes visible again, avoiding reconnect eviction loops.
    if (event.code === 4002) {
      return;
    }
    const table = everOpened ? RECONNECT_DELAYS : INITIAL_RETRY_DELAYS;
    const base = table[Math.min(failures++, table.length - 1)];
    const jitter = Math.floor(Math.random() * Math.min(1_000, base / 4));
    scheduleReconnect(base + jitter);
  });

  ws.addEventListener("error", () => {
    // Close event follows and handles backoff.
  });
}

function onVisibilityChange() {
  if (!document.hidden && hasSubscribers() && !connected) {
    failures = 0;
    connect();
  }
}

function onOnline() {
  if (hasSubscribers() && !connected) {
    failures = 0;
    connect();
  }
}

function ensureLifecycle() {
  if (listening) return;
  listening = true;
  document.addEventListener("visibilitychange", onVisibilityChange);
  addEventListener("online", onOnline);
  connect();
}

function maybeStopLifecycle() {
  if (hasSubscribers() || !listening) return;
  listening = false;
  document.removeEventListener("visibilitychange", onVisibilityChange);
  removeEventListener("online", onOnline);
  disconnect("idle");
}

export function isLiveConnected() {
  return connected;
}

export function subscribeLive(topics, handler) {
  const entry = { topics: new Set(topics), handler };
  topicListeners.add(entry);
  ensureLifecycle();
  return () => {
    topicListeners.delete(entry);
    maybeStopLifecycle();
  };
}

export function onLiveStatus(handler) {
  statusListeners.add(handler);
  ensureLifecycle();
  return () => {
    statusListeners.delete(handler);
    maybeStopLifecycle();
  };
}
