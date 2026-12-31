// Refresh only the snapshot, preserving navigation, scroll and pause state.
const panel = document.querySelector("#sync-snapshot");
const status = document.querySelector("#sync-status");
const pause = document.querySelector("#sync-pause");
const initial = Number(panel.dataset.indexed);
const total = panel.dataset.total;
let timer;
let active;
let paused = false;
let progress = "";

function schedule(delay) {
  clearTimeout(timer);
  active?.abort();
  active = undefined;
  if (!paused && !document.hidden) timer = setTimeout(refresh, delay);
}

async function refresh() {
  if (paused || document.hidden) return;
  const request = new AbortController();
  active = request;
  const timeout = setTimeout(() => request.abort(), 15000);
  try {
    const response = await fetch("/sync", { cache: "no-store", redirect: "error", signal: request.signal });
    if (!response.ok) throw new Error();
    const page = new DOMParser().parseFromString(await response.text(), "text/html");
    const next = page.querySelector("#sync-snapshot");
    if (!next) throw new Error();
    if (active !== request) return;
    const change = Number(next.dataset.indexed) - initial;
    progress = next.dataset.total === total && change > 0
      ? " · " + change + " more indexed since opening" : "";
    panel.replaceChildren(...next.childNodes);
    status.textContent = "Updates every minute" + progress;
  } catch {
    if (active === request) status.textContent = "Refresh failed. Retrying in a minute. Showing the previous snapshot.";
  } finally {
    clearTimeout(timeout);
    if (active === request) schedule(60000);
  }
}

pause.hidden = false;
pause.onclick = () => {
  paused = !paused;
  pause.textContent = paused ? "Resume" : "Pause";
  status.textContent = paused ? "Updates paused" + progress : "Checking…";
  schedule(0);
};
document.addEventListener("visibilitychange", () => schedule(0));
status.textContent = "Updates every minute";
schedule(60000);
