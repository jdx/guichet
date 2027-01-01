// Client-side state sync with the Worker: periodic polling, touch deferral,
// serialized taps, and staleness tracking.

export const EVERY = 60_000;
export const ON_RETURN = 10_000;
export const UNTOUCHED = 4_000;
const TIMEOUT = 20_000;

export function readInitialData() {
  const node = document.getElementById("initial-data");
  if (!node?.textContent) return null;
  try {
    return JSON.parse(node.textContent);
  } catch {
    return null;
  }
}

export async function fetchInbox() {
  const response = await fetch("/ui/inbox", {
    headers: { accept: "application/json" },
    signal: AbortSignal.timeout(TIMEOUT),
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
    headers: { accept: "application/json" },
    body,
    signal: AbortSignal.timeout(TIMEOUT),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return response.json();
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
