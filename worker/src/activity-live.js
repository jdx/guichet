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
    if (!dialog?.open && !scrollY && !interacting && !busy(rows) && !getSelection()?.toString()) apply();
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

// Navigation and previews also work on historical pages. Focus is the
// selection, so replacing the results cannot retarget a keyboard action.
const dialog = document.querySelector("#activity-preview");
if (rows && dialog) {
  document.querySelector("#activity-keys").hidden = false;
  document.documentElement.classList.add("activity-ready");
  document.addEventListener("keydown", event => {
    if (dialog.open || event.defaultPrevented || event.isComposing || event.altKey ||
        event.ctrlKey || event.metaKey || event.shiftKey || event.repeat && !["j", "k"].includes(event.key)) return;
    const target = document.activeElement;
    if (target.isContentEditable || target.closest("input,textarea,select,button,summary,form")) return;
    const links = [...rows.querySelectorAll(".row .title")];
    const index = links.indexOf(target);
    if (!links.length) return;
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
      else target.closest(".row").querySelector(event.key === "m" ? ".read-activity button" : ".activity-preview-button")?.click();
    }
  });

  let loading;
  dialog.addEventListener("close", () => {
    if (dialog.open) return;
    loading?.abort();
    loading = undefined;
  });
  rows.addEventListener("click", async event => {
    const button = event.target.closest(".activity-preview-button");
    if (!button || dialog.open) return;
    const link = button.closest(".row").querySelector(".title");
    const label = dialog.querySelector("h3");
    const text = dialog.querySelector("p");
    dialog.querySelector("h2").textContent = link.querySelector("bdi").textContent;
    label.textContent = "";
    text.textContent = "Loading conversation…";
    dialog.showModal();
    const controller = new AbortController();
    loading?.abort();
    loading = controller;
    // Bound attempts to join an existing read separately from the time
    // allowed for an individual request to finish.
    const busyUntil = Date.now() + 70000;
    let timeout;
    try {
      let response;
      while (true) {
        timeout = setTimeout(() => controller.abort(), 60000);
        response = await fetch("/activity/preview", {
          method: "POST", body: link.href, signal: controller.signal, redirect: "error",
        });
        if (!response.ok) throw new Error();
        if (response.status !== 202) break;
        await response.text();
        clearTimeout(timeout);
        if (loading !== controller || !dialog.open) return;
        if (Date.now() >= busyUntil) throw new Error();
        text.textContent = "Waiting for the shared conversation…";
        await new Promise(resolve => setTimeout(resolve, 2000));
        if (loading !== controller || !dialog.open) return;
        controller.signal.throwIfAborted();
      }
      const data = await response.json();
      if (loading !== controller) return;
      label.textContent = data.label ?? "";
      text.textContent = data.text;
    } catch {
      if (loading === controller) text.textContent = "Preview unavailable. Try again or open the conversation on GitHub.";
    } finally {
      clearTimeout(timeout);
    }
  });
}
