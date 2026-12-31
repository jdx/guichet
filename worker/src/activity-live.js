// Refresh the newest page in place. Leave forms, saved views and older pages alone.
const rows = document.querySelector("#activity-results");
const status = document.querySelector("#activity-status");
const toggle = document.querySelector("#activity-toggle");
const show = document.querySelector("#activity-show");

if (rows && toggle) {
  const interval = 60_000;
  let paused = false;
  let pending;
  let timer;
  let request;
  let delay = interval;
  let last = Date.now();

  function schedule(ms) {
    clearTimeout(timer);
    if (!paused && !document.hidden) timer = setTimeout(refresh, ms);
  }

  function apply() {
    if (!pending) return;
    rows.replaceChildren(...pending.childNodes);
    pending = undefined;
    show.hidden = true;
    status.textContent = "Updated just now";
  }

  async function refresh() {
    if (paused || document.hidden || request) return;
    const controller = new AbortController();
    request = controller;
    const timeout = setTimeout(() => controller.abort(), 15_000);
    try {
      const response = await fetch(location.href, { signal: controller.signal, redirect: "error", cache: "no-store" });
      if (!response.ok) throw new Error();
      const page = new DOMParser().parseFromString(await response.text(), "text/html");
      const incoming = page.querySelector("#activity-results");
      if (!incoming) throw new Error();
      if (request !== controller) return;
      last = Date.now();
      delay = interval;
      pending = incoming.isEqualNode(rows) ? undefined : incoming;
      show.hidden = !pending;
      status.textContent = pending ? "Activity changed" : "Up to date";
      // Avoid moving a link out from under someone reading, selecting or clicking.
      if (!scrollY && !rows.contains(document.activeElement) && !rows.matches(":hover") && !getSelection()?.toString()) apply();
    } catch {
      if (request !== controller) return;
      pending = undefined;
      show.hidden = true;
      status.textContent = "Refresh failed. Showing the previous results. Retrying…";
      delay = Math.min(5 * interval, delay * 2);
    } finally {
      clearTimeout(timeout);
      if (request === controller) {
        request = undefined;
        schedule(delay);
      }
    }
  }

  function stop() {
    clearTimeout(timer);
    request?.abort();
    request = undefined;
  }

  show.onclick = () => {
    apply();
    toggle.focus({ preventScroll: true });
    rows.scrollIntoView();
  };
  toggle.onclick = () => {
    paused = !paused;
    toggle.textContent = paused ? "Resume" : "Pause";
    if (paused) {
      stop();
      pending = undefined;
      show.hidden = true;
      status.textContent = "Updates paused";
    } else {
      status.textContent = "Checking…";
      refresh();
    }
  };
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) stop();
    else schedule(Math.max(0, last + delay - Date.now()));
  });
  toggle.parentElement.hidden = false;
  schedule(interval);
}
