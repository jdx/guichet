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
  const controls = toggle.parentElement;
  const pressed = new Set();
  let release;
  let deferred = false;
  const busy = (element) => element.contains(document.activeElement) || element.matches(":hover");

  // Even a wrapping status message can move a link during a touch. Wait
  // through pointerup and the ensuing click before changing the layout.
  const pointer = e => e.pointerType + ":" + e.pointerId;
  document.addEventListener("pointerdown", e => pressed.add(pointer(e)), true);
  function released(e) {
    if (!pressed.delete(pointer(e))) return;
    clearTimeout(release);
    release = setTimeout(() => {
      release = undefined;
      if (deferred && !paused && !document.hidden) render();
    }, 350);
  }
  document.addEventListener("pointerup", released, true);
  document.addEventListener("pointercancel", released, true);
  // Losing window focus doesn't end a press. If the button was released
  // outside the window, the next move back without buttons confirms it.
  document.addEventListener("pointermove", e => {
    if (e.pointerType !== "touch" && e.buttons === 0) released(e);
  }, true);

  function schedule(ms) {
    clearTimeout(timer);
    if (!paused && !document.hidden) timer = setTimeout(refresh, ms);
  }

  function apply() {
    if (!pending) return;
    rows.replaceChildren(...pending.childNodes);
    pending = undefined;
    show.hidden = true;
    if (delay === interval) status.textContent = "Updated just now";
  }

  function render() {
    deferred = document.hidden || pressed.size > 0 || release !== undefined;
    if (deferred) return;
    const interacting = busy(controls);
    if (pending?.isEqualNode(rows)) pending = undefined;
    if (!pending && document.activeElement === show) toggle.focus({ preventScroll: true });
    show.hidden = !pending;
    if (delay > interval) {
      status.textContent = "Refresh failed. Showing the previous results. Retrying…";
      return;
    }
    status.textContent = pending ? "Activity changed" : "Up to date";
    if (!scrollY && !interacting && !busy(rows) && !getSelection()?.toString()) apply();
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
      pending = incoming;
      render();
    } catch {
      if (request !== controller) return;
      delay = Math.min(5 * interval, delay * 2);
      render();
    } finally {
      clearTimeout(timeout);
      if (request === controller) {
        request = undefined;
        schedule(delay);
      }
    }
  }

  function stop() {
    pressed.clear();
    clearTimeout(timer);
    request?.abort();
    request = undefined;
  }

  show.onclick = () => {
    if (!pending || pending.isEqualNode(rows)) return;
    apply();
    toggle.focus({ preventScroll: true });
    rows.scrollIntoView();
  };
  toggle.onclick = () => {
    paused = !paused;
    toggle.textContent = paused ? "Resume" : "Pause";
    if (paused) {
      stop();
      deferred = false;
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
    else if (!paused) {
      if (deferred) render();
      schedule(Math.max(0, last + delay - Date.now()));
    }
  });
  controls.hidden = false;
  schedule(interval);
}
