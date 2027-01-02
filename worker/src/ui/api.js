// Client-side state sync with the Worker: WebSocket push notifications with
// periodic polling fallback, touch deferral, serialized taps, and staleness tracking.

import { TAB_ID } from "./live.js";

export const EVERY = 60_000;
export const ON_RETURN = 10_000;
export const UNTOUCHED = 4_000;
const TIMEOUT = 20_000;

function withTimeout(signal, ms = TIMEOUT) {
  const timeout = AbortSignal.timeout(ms);
  return signal ? AbortSignal.any([signal, timeout]) : timeout;
}

export function readInitialData() {
  const node = document.getElementById("initial-data");
  if (!node?.textContent) return null;
  try {
    return JSON.parse(node.textContent);
  } catch {
    return null;
  }
}

export async function fetchInbox(signal) {
  const response = await fetch("/ui/inbox", {
    headers: { accept: "application/json" },
    signal: withTimeout(signal),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return response.json();
}

export async function sendTap(path, fields) {
  const body = new URLSearchParams();
  for (const [key, value] of Object.entries(fields)) {
    if (value != null) body.set(key, String(value));
  }
  const response = await fetch(path, {
    method: "POST",
    headers: { accept: "application/json", "x-guichet-tab": TAB_ID },
    body,
    signal: AbortSignal.timeout(TIMEOUT),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return response.json();
}

export async function fetchActivity(search = "", signal) {
  const qs = search ? (search.startsWith("?") ? search : `?${search}`) : "";
  const response = await fetch(`/ui/activity${qs}`, {
    headers: { accept: "application/json" },
    cache: "no-store",
    redirect: "error",
    signal: withTimeout(signal),
  });
  const data = await response.json();
  if (!response.ok && !data?.error) throw new Error(`HTTP ${response.status}`);
  return { ok: response.ok, status: response.status, data };
}

export async function markActivityRead(marks, search = "") {
  const qs = search ? (search.startsWith("?") ? search : `?${search}`) : "";
  const body = new URLSearchParams({ marks: JSON.stringify(marks) });
  const response = await fetch(`/activity/read${qs}`, {
    method: "POST",
    headers: { accept: "application/json", "x-guichet-tab": TAB_ID },
    body,
    signal: AbortSignal.timeout(TIMEOUT),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return response.json();
}

export async function fetchSync(signal) {
  const response = await fetch("/ui/sync", {
    headers: { accept: "application/json" },
    cache: "no-store",
    redirect: "error",
    signal: withTimeout(signal, 15_000),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return response.json();
}

export async function fetchShipDetail(repo, number, signal) {
  const response = await fetch(`/ui/ship/${repo}/${number}`, {
    headers: { accept: "application/json" },
    cache: "no-store",
    redirect: "error",
    signal: withTimeout(signal),
  });
  const data = await response.json();
  if (!response.ok && !data?.error) throw new Error(`HTTP ${response.status}`);
  return data;
}

export function seconds(iso) {
  return Math.floor(Date.parse(iso) / 1000);
}

export function repoOf(name) {
  if (!name) return "";
  return name.split("#")[0];
}

export function shortRepo(repo) {
  if (!repo) return "";
  const parts = repo.split("/");
  return parts.length === 2 ? parts[1] : repo;
}
