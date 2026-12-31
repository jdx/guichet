// Runs in the browser. It keeps the page up to date without loading it again, so that what
// the user has open stays open and nothing moves under their finger. It only talks to the
// Worker, and only puts in what the Worker rendered. Without it, the buttons work too.

const EVERY = 60_000;
/** An update waits until the user hasn't touched the page for this long. */
const UNTOUCHED = 4_000;
const TIMEOUT = 20_000;

const root = () => document.getElementById("page");
let updated = Date.now();
let touched = 0;
let started = 0;
/** Taps whose answer isn't on the page yet. */
let tapping = 0;
let timer;
let aging;

/** Make `from` look like `to`, and touch only what is different. */
function match(from, to) {
  if (from.nodeType !== Node.ELEMENT_NODE) {
    if (from.data !== to.data) from.data = to.data;
    return;
  }
  // The detail pane belongs to the browser. workspace() updates it after matching.
  if (from.id === "detail") return;
  // Whether something is open is the user's.
  const isTheirs = (name) => name === "open" && from.nodeName === "DETAILS";
  for (const { name } of [...from.attributes]) {
    if (!to.hasAttribute(name) && !isTheirs(name)) from.removeAttribute(name);
  }
  for (const { name, value } of to.attributes) {
    if (from.getAttribute(name) !== value && !isTheirs(name)) from.setAttribute(name, value);
  }
  const wanted = new Set([...to.children].map(({ id }) => id));
  const known = new Map();
  for (const child of [...from.children]) {
    if (!child.id) continue;
    if (wanted.has(child.id)) known.set(child.id, child);
    else child.remove();
  }
  let at = from.firstChild;
  for (const next of [...to.childNodes]) {
    const isSame = (node) => node?.nodeName === next.nodeName && (node.id ?? "") === (next.id ?? "");
    const old = next.id ? known.get(next.id) : at;
    if (!isSame(old)) {
      from.insertBefore(document.importNode(next, true), at);
      continue;
    }
    if (old === at) at = at.nextSibling;
    else from.insertBefore(old, at);
    match(old, next);
  }
  while (at) {
    const rest = at.nextSibling;
    at.remove();
    at = rest;
  }
}

/** What is on the screen and where, starting with what the user most likely reads. */
function places() {
  const seen = [...root().querySelectorAll("[id]")]
    .map((element) => [element, element.getBoundingClientRect()])
    .filter(([, { top, bottom, height }]) => height > 0 && bottom > 0 && top < innerHeight);
  const outer = new Set(seen.map(([element]) => element.parentElement.closest("[id]")));
  // After a tap, a phone goes on saying that the finger is there.
  const points = matchMedia("(hover: hover)").matches;
  const rank = ([element, { top }]) => {
    // Something new can come between a heading or a list and the row that they read.
    if (outer.has(element)) return 4;
    if (!element.matches(".row, .fold, li[id]")) return 3;
    if (points && element.matches(":hover")) return 0;
    return top >= 0 ? 1 : 2;
  };
  const ranked = seen.map((place) => ({ element: place[0], top: place[1].top, rank: rank(place) }));
  return ranked.sort((a, b) => a.rank - b.rank || a.top - b.top);
}

/** Do `change`, and keep what the user looks at in its place. */
function inPlace(change) {
  // At the top, the headline and the doubts are what they look at.
  const seen = scrollY > 0 ? places() : [];
  change();
  // What is gone or hidden now has no height.
  const kept = seen.find(({ element }) => element.getBoundingClientRect().height > 0);
  if (kept) scrollBy({ top: kept.element.getBoundingClientRect().top - kept.top, behavior: "instant" });
}

/** Do `change`, and keep the focus where it is, also in a row that moves into a fold. */
function inFocus(change) {
  const focused = document.activeElement;
  const id = root().contains(focused) && focused.closest("[id]")?.id;
  const controls = () => [...(document.getElementById(id)?.querySelectorAll("a, button, summary") ?? [])];
  const nth = id ? controls().indexOf(focused) : -1;
  change();
  if (nth < 0 || document.activeElement === focused) return;
  const control = controls()[nth];
  // What is closed can't have the focus.
  for (let fold = control?.closest("details"); fold; fold = fold.parentElement.closest("details")) fold.open = true;
  control?.focus({ preventScroll: true });
}

/** Load the page, or send something. Throws unless the Worker answers with the page. */
async function load(path = "/", body) {
  const answer = await fetch(path, {
    ...(body && { method: "POST", body }),
    signal: AbortSignal.timeout(TIMEOUT),
  });
  const html = new DOMParser().parseFromString(await answer.text(), "text/html");
  const page = html.getElementById("page");
  if (!answer.ok || !page) throw new Error("this isn't the page");
  return { page, title: html.title, at: Date.now() };
}

// The same HTML works as one long list without JavaScript. With it, the
// fragment chooses a view and the subject URL keeps selection across refreshes.
const get = (id) => document.getElementById(id);
// A bookmark or explicit choice can be temporarily absent. Keep the visible
// fallback separately so inserts above it do not change the detail pane.
let preferred;
let displayed;
let choices = [];
// Keep the original searchable text only while the server lists a restore
// action. Requests may fail or overlap, so use the rendered result.
let restoreText = new Map();
function rememberRemoved(page) {
  const next = new Map();
  for (const { name, value } of page.querySelectorAll("#done input, #ignored input, #hidden input")) {
    const text = get((name === "pull" ? "pr-" : "w") + value)?.textContent ?? restoreText.get(value);
    if (text) next.set(value, text);
  }
  restoreText = next;
}

// Keep the snapshot outside #page so list refreshes can't swap the diff under the reader.
function showDiff(pull, url) {
  const dialog = document.createElement("dialog");
  dialog.className = "diff";
  dialog.setAttribute("aria-label", "Diff for " + pull);
  const add = (parent, tag, text = "") => {
    const element = document.createElement(tag);
    element.textContent = text;
    parent.append(element);
    return element;
  };
  const bar = add(dialog, "header");
  const heading = add(bar, "div");
  add(heading, "strong", pull);
  const revision = add(heading, "div");
  revision.className = "meta";
  add(bar, "a", "Files on GitHub ↗").href = url + "/files";
  add(bar, "button", "Close").onclick = () => dialog.close();
  const files = add(dialog, "div");
  const status = add(dialog, "p");
  status.setAttribute("role", "status");
  const next = add(dialog, "button");
  const controller = new AbortController();
  dialog.onclose = () => {
    controller.abort();
    dialog.remove();
  };
  document.body.append(dialog);
  dialog.showModal();

  let snapshot;
  let page = 1;
  async function load() {
    next.hidden = true;
    status.textContent = "Loading changes…";
    try {
      const response = await fetch("/diff", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ pull, page }),
        signal: controller.signal,
      });
      const data = await response.json();
      if (!response.ok) throw new Error(data.error);
      const { head, base, total } = data;
      const key = JSON.stringify([head, base, total]);
      if (snapshot && snapshot !== key) {
        status.textContent = "The pull request changed. Reopen the diff to see the new revision.";
        return;
      }
      snapshot = key;
      revision.textContent = "Base " + base.slice(0, 8) + " · Head " + head.slice(0, 8);
      revision.title = base + " → " + head;
      for (const file of data.files) {
        const fold = add(files, "details");
        const path = file.previous_filename ? file.previous_filename + " → " + file.filename : file.filename;
        const summary = add(fold, "summary", path);
        add(summary, "span", " · " + file.status + "  +" + file.additions + " −" + file.deletions).className = "meta";
        fold.open = files.childElementCount === 1;
        if (!file.patch) {
          add(fold, "p", "GitHub supplied no text patch for this file.");
          continue;
        }
        const code = add(fold, "pre");
        let plus = 0;
        let minus = 0;
        for (const line of file.patch.split("\n")) {
          const span = add(code, "span", line + "\n");
          if (line.startsWith("+")) {
            span.className = "addition";
            plus++;
          } else if (line.startsWith("-")) {
            span.className = "deletion";
            minus++;
          } else if (line.startsWith("@@")) span.className = "hunk";
        }
        if (plus !== file.additions || minus !== file.deletions) add(fold, "p", "The patch looks incomplete. Check Files on GitHub.");
      }
      page++;
      status.textContent = total ? files.childElementCount + " of " + total + " files" : "No changed files.";
      if (!data.more && files.childElementCount < total) status.textContent += " · GitHub limited the file list.";
      next.textContent = "Load more files";
      next.hidden = !data.more;
    } catch (error) {
      status.textContent = "Couldn't load changes. " + error.message;
      next.textContent = "Try again";
      next.hidden = false;
    }
  }
  next.onclick = load;
  load();
}

function describe(button) {
  const panel = get("detail");
  panel.hidden = !button;
  if (!button) {
    panel.replaceChildren();
    delete panel.dataset.key;
    return;
  }
  const row = button.parentElement;
  const link = row.querySelector("a");
  const excerpt = row.querySelector(".said")?.textContent;
  const key = JSON.stringify([excerpt, link.href, link.textContent, button.dataset.status, button.dataset.fields]);
  if (panel.dataset.key === key) return;
  panel.dataset.key = key;
  panel.replaceChildren();
  const add = (tag, text, parent = panel) => {
    const element = document.createElement(tag);
    element.textContent = text;
    parent.append(element);
    return element;
  };
  add("small", button.dataset.status);
  add("h3", link.textContent);
  const list = add("dl", "");
  for (const [label, value] of Object.entries(JSON.parse(button.dataset.fields))) {
    if (!value) continue;
    add("dt", label, list);
    const date = label === "Since" || label === "Updated";
    add("dd", date ? new Date(value).toLocaleString() : value, list);
  }
  if (excerpt) add("p", excerpt);
  const open = add("a", "Open on GitHub ↗");
  open.href = link.href;
  open.className = "button main";
  if (row.closest("#ship, #rest")) {
    const diff = add("button", "View diff");
    diff.className = "show-diff";
    diff.onclick = () => showDiff(JSON.parse(button.dataset.fields).Pull, link.href);
    return;
  }
  const preview = add("div", "");
  preview.className = "preview";
  add("small", "Placeholder", preview);
  if (row.closest("#agents")) {
    add("p", "Session activity and current task", preview);
    add("button", "Open session", preview).disabled = true;
  } else {
    add("p", "Full conversation history", preview);
    for (const label of ["Delegate", "Snooze"]) add("button", label, preview).disabled = true;
  }
}

function select(button, remember = true) {
  get("lists").querySelector(".selected")?.classList.remove("selected");
  button?.parentElement.classList.add("selected");
  const row = button?.parentElement;
  displayed = row && { id: row.id, url: row.querySelector("a").href };
  if (remember) preferred = displayed;
  describe(button);
}

function fragmentId() {
  const raw = location.hash.slice(1);
  try {
    return decodeURIComponent(raw);
  } catch {
    return raw;
  }
}

function workspace(bookmarked = false) {
  const filter = get("filter");
  if (!filter) return;
  document.documentElement.classList.add("enhanced");
  // Old bookmarks can name a list even while it is empty.
  const fragment = fragmentId();
  const shipping = /^(ship|rest|hidden|(?:more-|s-)?(?:ready|ci|stuck)|pr-.+)$/.test(fragment);
  const claims = /^(agents|work|claim-.+)$/.test(fragment);
  const view = shipping ? "ship" : claims ? "agents" : "inbox";
  for (const tab of root().querySelectorAll("nav a")) {
    if (tab.hash === "#" + view) tab.setAttribute("aria-current", "page");
    else tab.removeAttribute("aria-current");
  }
  const query = filter.value.trim().toLowerCase();
  const lists = get("lists");
  lists.classList.toggle("filtering", !!query);
  let matches = 0;
  choices = [];
  for (const group of lists.children) {
    if (group.id === "no-results") continue;
    const secondary = ["done", "ignored", "unseen", "hidden"].includes(group.id);
    const owner = ["rest", "hidden"].includes(group.id) ? "ship" : secondary ? "inbox" : group.id;
    group.hidden = owner !== view;
    if (group.hidden) continue;
    for (const fold of [group, ...group.querySelectorAll("details")]) {
      if (fold.matches("details") && (!secondary || query)) fold.open = true;
    }
    for (const row of group.querySelectorAll(".row, li")) {
      const original = query && secondary ? restoreText.get(row.querySelector('input[name="item"], input[name="pull"]')?.value) : undefined;
      row.hidden = !!query && !row.textContent.toLowerCase().includes(query) && !original?.toLowerCase().includes(query);
      if (row.hidden) continue;
      matches++;
      const button = row.querySelector(".inspect");
      if (button) choices.push(button);
    }
  }
  get("no-results").hidden = !query || matches > 0;
  if (bookmarked) preferred = /^(pr-|run-|failure-|claim-|w[0-9])/.test(fragment) ? { id: fragment } : undefined;
  // A move can replace the local item or change the GitHub link. Refresh
  // both identifiers on a match so subsequent moves keep following it.
  const find = (subject) => subject && (
    choices.find((button) => button.parentElement.id === subject.id) ??
    (subject.url && choices.find((button) => button.parentElement.querySelector("a").href === subject.url))
  );
  const wanted = find(preferred);
  select(wanted ?? find(displayed) ?? choices[0], !!wanted || (!preferred && !query));
}

function navigate() {
  if (!get("filter")) return;
  get("filter").value = "";
  displayed = undefined;
  workspace(true);
  const target = get(fragmentId());
  if (target && !target.matches("#inbox, #ship, #agents")) target.scrollIntoView();
  else scrollTo(0, 0);
}

addEventListener("hashchange", navigate);
document.addEventListener("input", (event) => {
  if (event.target.id === "filter") workspace();
});
document.addEventListener("click", (event) => {
  const tab = event.target.closest("nav a, h1 a");
  if (tab && tab.hash === location.hash) {
    event.preventDefault();
    navigate();
  }
  if (event.target.closest("a, form, summary")) return;
  const button = event.target.closest(".row, li")?.querySelector(".inspect");
  if (!button) return;
  select(button);
  if (matchMedia("(max-width: 800px)").matches) get("detail").scrollIntoView();
});
document.addEventListener("keydown", (event) => {
  const filter = get("filter");
  if (document.querySelector("dialog[open]")) return;
  if (!filter || event.ctrlKey || event.metaKey || event.altKey || event.isComposing) return;
  if (event.key === "Escape") {
    filter.value = "";
    filter.blur();
    workspace();
    return;
  }
  if (event.target === filter) {
    if (event.key === "Enter") get("lists").querySelector(".selected a")?.focus();
    return;
  }
  if (event.key === "/") {
    event.preventDefault();
    filter.focus();
  }
  if (!choices.length) return;
  const current = choices.findIndex((button) => button.parentElement.classList.contains("selected"));
  const key = event.key.toLowerCase();
  if (key === "j" || key === "k") {
    event.preventDefault();
    const next = choices[Math.max(0, Math.min(choices.length - 1, current + (key === "j" ? 1 : -1)))];
    select(next);
    next.parentElement.querySelector("a").focus({ preventScroll: true });
    next.parentElement.scrollIntoView({ block: "nearest" });
  } else if (event.key === "Enter" && event.target === document.body) {
    choices[current]?.parentElement.querySelector("a").click();
  }
});
// Module scripts run after parsing. Position the fragment as soon as the
// correct view is visible, before layout-induced scroll events can run.
if (location.hash) navigate();
else workspace(true);

function show({ page, title, at }) {
  inPlace(() => inFocus(() => {
    rememberRemoved(page);
    match(root(), page);
    workspace();
  }));
  document.title = title;
  updated = at;
  age();
}

/** Stop saying that nothing was missed. This moves nothing. */
const doubt = () => document.getElementById("state")?.classList.add("old");

/** Do that once the page is too old, whatever keeps it from being updated. */
function age() {
  clearTimeout(aging);
  aging = setTimeout(doubt, updated + 2 * EVERY - Date.now());
}

/** Say that this page is old. */
function outdated() {
  doubt();
  inPlace(() => document.getElementById("old")?.removeAttribute("hidden"));
}

function later(after) {
  clearTimeout(timer);
  timer = setTimeout(update, after);
}

async function update() {
  // It would be from before the tap. The next one is planned after the tap.
  if (document.hidden || tapping) return;
  const wait = touched + UNTOUCHED - Date.now();
  if (wait > 0) return later(wait);
  const mine = ++started;
  try {
    const next = await load();
    // The user tapped something meanwhile, so this may be from before that.
    if (mine !== started) return;
    if (touched + UNTOUCHED > Date.now()) return later(UNTOUCHED);
    show(next);
  } catch {
    if (mine !== started) return;
    doubt();
    // The rest would move the page under their finger. The next try is soon.
    if (touched + UNTOUCHED > Date.now()) return later(UNTOUCHED);
    outdated();
  }
  later(EVERY);
}

/** Wait while the user touches the page, unless they haven't since that time. */
async function calm(since) {
  for (let wait; touched > since && (wait = touched + UNTOUCHED - Date.now()) > 0; ) {
    await new Promise((done) => setTimeout(done, wait));
  }
}

/** One after the other. Only the answer to the last tap is from after all of them. */
let taps = Promise.resolve();
async function tap(form, path, body, mine, sent) {
  const next = await load(path, body).catch(() => null);
  if (!next && mine === started) doubt();
  // The next tap doesn't wait for this.
  calm(sent).then(() => answered(form, next, mine));
}

/**
 * Where the focus can go after a tap: the row itself, or the nearest one with a button if it is
 * gone. After the last one, it is the line where the tap can be taken back. After Undo, it is
 * the line that the button was behind, or the next one if that is gone. It is never another
 * Undo, because pressing the key again would take back something else.
 */
function near(form) {
  const isPull = !!form.closest("#ship, #hidden");
  const rows = [...root().querySelectorAll(isPull ? "#stuck ~ .row, #more-stuck .row" : "#inbox .row")];
  const at = rows.indexOf(form.closest(".row"));
  const folds = [...root().querySelectorAll(isPull ? "#hidden, #proof" : "#done, #unseen, #ignored, #proof")].map(({ id }) => id);
  if (at < 0) return folds.slice(folds.indexOf(form.closest(".fold").id));
  const taken = isPull ? "hidden" : form.getAttribute("action") === "/ignore" ? "ignored" : "done";
  return [...[...rows.slice(at), ...rows.slice(0, at).reverse()].map(({ id }) => id), taken, ...folds];
}

/** Show the answer to a tap. Without `next`, there was none. */
function answered(form, next, mine) {
  const button = form.querySelector("button");
  let wait = EVERY;
  try {
    if (!next) {
      button.disabled = false;
      button.textContent = "Didn't work. Try again";
      if (mine === started) outdated();
    } else if (mine === started) {
      const ids = near(form);
      show(next);
      // The button lost the focus when it was disabled, and what is gone lost it now. But the
      // user may have it elsewhere.
      const isLost = [document.body, button].includes(document.activeElement);
      for (const id of isLost ? ids : []) {
        const control = document.getElementById(id)?.querySelector("summary, button");
        control?.focus({ preventScroll: true });
        // What is behind a closed line can't have it.
        if (control && document.activeElement === control) break;
      }
      wait += next.at - Date.now();
    }
  } finally {
    if (!--tapping) later(Math.max(0, wait));
  }
}

document.addEventListener("submit", (event) => {
  event.preventDefault();
  const form = event.target;
  // It is about what the user sees now, whatever arrives before it is sent.
  const [path, body, mine, sent] = [form.getAttribute("action"), new URLSearchParams(new FormData(form)), ++started, Date.now()];
  form.querySelector("button").disabled = true;
  tapping++;
  taps = taps.then(() => tap(form, path, body, mine, sent));
});

for (const kind of ["pointerdown", "touchmove", "wheel", "scroll", "keydown"]) {
  addEventListener(kind, () => (touched = Date.now()), { passive: true });
}

// After a while in the background, "1 min ago" is wrong until the next update.
function back() {
  if (document.hidden) return;
  const old = Date.now() - updated;
  if (old > 2 * EVERY) doubt();
  touched = 0;
  later(Math.max(0, EVERY - old));
}
age();
document.addEventListener("visibilitychange", back);
addEventListener("pageshow", back);
later(EVERY);
