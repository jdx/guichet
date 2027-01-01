// Runs in the browser. It keeps the page up to date without loading it again, so that what
// the user has open stays open and nothing moves under their finger. It only talks to the
// Worker, and only puts in what the Worker rendered. Without it, the buttons work too.

const EVERY = 60_000;
// Switching views or returning to the dashboard can bring a refresh forward.
const ON_RETURN = 10_000;
/** An update waits until the user hasn't touched the page for this long. */
const UNTOUCHED = 4_000;
const TIMEOUT = 20_000;

const root = () => document.getElementById("page");
let updated = Date.now();
let requested = updated;
let refreshing = false;
let pendingReturn = false;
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
  const filtering = Boolean(get("filter")?.value.trim());
  for (let fold = control?.closest("details"); fold; fold = fold.parentElement.closest("details")) {
    if (!fold.open && filtering) filterOpened.add(fold);
    fold.open = true;
  }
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
let preferred;
let pendingFold;
let choices = [];
const filterOpened = new WeakSet();
// Keep the original searchable text only while the server lists a restore
// action. Requests may fail or overlap, so use the rendered result.
let restoreText = new Map();
function restoreKey(input) {
  return input && input.name + ":" + input.value;
}

function rememberRemoved(page) {
  const next = new Map();
  const removed = new Map();
  for (const input of root().querySelectorAll("#inbox input, #unseen input, #ship input, #rest input")) {
    const row = input.closest(".row, li");
    if (!row || input.name === "until") continue;
    const key = restoreKey(input);
    if (!removed.has(key)) removed.set(key, []);
    removed.get(key).push(row.textContent);
  }
  for (const input of page.querySelectorAll("#done input, #ignored input, #ignored-repositories input, #hidden input")) {
    const key = restoreKey(input);
    const text = removed.get(key)?.join(" ") ?? restoreText.get(key);
    if (text) next.set(key, text);
  }
  restoreText = next;
}

function select(row, remember = true) {
  get("lists").querySelector(".selected")?.classList.remove("selected");
  row?.classList.add("selected");
  if (remember) preferred = row ? { id: row.id || undefined, url: row.querySelector("a")?.href } : undefined;
}

function fragmentId() {
  const raw = location.hash.slice(1);
  try {
    return decodeURIComponent(raw);
  } catch {
    return raw;
  }
}

function openAncestors(element) {
  for (let fold = element?.closest("details"); fold; fold = fold.parentElement?.closest("details")) fold.open = true;
}

function collectChoices() {
  const lists = get("lists");
  if (!lists) return [];
  const visible = [];
  for (const group of lists.children) {
    if (group.hidden || group.id === "no-results") continue;
    for (const row of group.querySelectorAll(".row, li")) {
      if (row.hidden || row.closest("details:not([open])") || !row.querySelector("a")) continue;
      visible.push(row);
    }
  }
  return visible;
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
    if (tab.pathname === location.pathname && tab.hash === "#" + view) tab.setAttribute("aria-current", "page");
    else tab.removeAttribute("aria-current");
  }
  const query = filter.value.trim().toLowerCase();
  const lists = get("lists");
  lists.classList.toggle("filtering", !!query);
  let matches = 0;
  const allRows = [];
  for (const group of lists.children) {
    if (group.id === "no-results") continue;
    const secondary = ["done", "ignored", "ignored-repositories", "unseen", "hidden"].includes(group.id);
    const owner = ["rest", "hidden"].includes(group.id) ? "ship" : secondary ? "inbox" : group.id;
    group.hidden = owner !== view;
    if (group.hidden) continue;
    for (const fold of [group, ...group.querySelectorAll("details")]) {
      if (!fold.matches("details")) continue;
      if (fold.id === "work") {
        fold.open = true;
      } else if (query) {
        if (!fold.open) {
          fold.open = true;
          filterOpened.add(fold);
        }
      } else if (filterOpened.has(fold)) {
        fold.open = false;
        filterOpened.delete(fold);
      }
    }
    for (const row of group.querySelectorAll(".row, li")) {
      const original = query && secondary ? restoreText.get(restoreKey(row.querySelector("input"))) : undefined;
      row.hidden = !!query && !row.textContent.toLowerCase().includes(query) && !original?.toLowerCase().includes(query);
      if (row.hidden) continue;
      matches++;
      if (row.querySelector("a")) allRows.push(row);
    }
  }
  get("no-results").hidden = !query || matches > 0;
  if (bookmarked) {
    preferred = /^(pr-|run-|failure-|claim-|w[0-9]|report-)/.test(fragment) ? { id: fragment, bookmark: true } : undefined;
    pendingFold = fragment || undefined;
  }
  if (pendingFold) {
    const target = get(pendingFold);
    if (target) {
      if (target.matches("details")) target.open = true;
      pendingFold = undefined;
    }
  }
  // A move can replace the local item or change the GitHub link. Refresh
  // both identifiers on a match so subsequent moves keep following it.
  const wanted = preferred && (
    (preferred.id && allRows.find((row) => row.id === preferred.id)) ||
    (preferred.url && allRows.find((row) => row.querySelector("a")?.href === preferred.url))
  );
  if (wanted && preferred.bookmark) openAncestors(wanted);
  choices = collectChoices();
  if (wanted && !wanted.closest("details:not([open])")) select(wanted, true);
  else select(null, false);
}

function navigate() {
  if (!get("filter")) return;
  get("filter").value = "";
  workspace(true);
  const target = get(fragmentId());
  if (target && !target.matches("#inbox, #ship, #agents")) {
    openAncestors(target);
    target.scrollIntoView();
  } else scrollTo(0, 0);
  resume();
}

addEventListener("hashchange", navigate);
document.addEventListener("input", (event) => {
  if (event.target.id === "filter") workspace();
});
document.addEventListener("click", (event) => {
  const summary = event.target.closest("summary");
  if (summary) filterOpened.delete(summary.parentElement);
  const tab = event.target.closest("nav a, h1 a");
  if (tab && tab.pathname === location.pathname && tab.hash && tab.hash === location.hash) {
    event.preventDefault();
    navigate();
    return;
  }
  if (event.target.closest("a, button, form, summary")) return;
  const shipRow = event.target.closest("#ship .row, #rest li, #hidden li");
  if (shipRow) shipRow.querySelector(".title")?.click();
});
document.addEventListener("toggle", (event) => {
  if (event.target.nodeName !== "DETAILS") return;
  choices = collectChoices();
  if (!event.target.open && event.target.querySelector(".selected")) select(null, false);
}, true);
document.addEventListener("keydown", (event) => {
  const filter = get("filter");
  if (!filter || event.ctrlKey || event.metaKey || event.altKey || event.isComposing) return;
  if (event.key === "Escape") {
    filter.value = "";
    filter.blur();
    select(null);
    workspace();
    return;
  }
  if (event.target === filter) {
    if (event.key === "Enter") (get("lists").querySelector(".selected a") ?? choices[0]?.querySelector("a"))?.focus();
    return;
  }
  if (event.key === "/") {
    event.preventDefault();
    filter.focus();
  }
  choices = collectChoices();
  if (!choices.length) return;
  const current = choices.findIndex((row) => row.classList.contains("selected"));
  const key = event.key.toLowerCase();
  if (key === "j" || key === "k") {
    event.preventDefault();
    const index = current < 0 ? 0 : Math.max(0, Math.min(choices.length - 1, current + (key === "j" ? 1 : -1)));
    const next = choices[index];
    select(next);
    next.querySelector("a")?.focus({ preventScroll: true });
    next.scrollIntoView({ block: "nearest" });
  } else if (event.key === "Enter" && event.target === document.body) {
    choices[current]?.querySelector("a")?.click();
  }
});
// Module scripts run after parsing. Position the fragment as soon as the
// correct view is visible, before layout-induced scroll events can run.
if (location.hash) navigate();
else workspace(true);

function show({ page, title, at }) {
  inPlace(() => {
    inFocus(() => {
      rememberRemoved(page);
      match(root(), page);
    });
    workspace();
  });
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
  if (document.hidden || tapping || refreshing) return;
  const wait = touched + UNTOUCHED - Date.now();
  if (wait > 0) return later(wait);
  refreshing = true;
  requested = Date.now();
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
  } finally {
    refreshing = false;
    if (pendingReturn && !tapping) resume();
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
  const isPull = !!form.closest("#ship, #rest, #hidden");
  const rows = [...root().querySelectorAll(isPull ? "#ship .row, #rest li[id]" : "#inbox .row")];
  const at = rows.indexOf(form.closest(".row, #rest li[id]"));
  const folds = [...root().querySelectorAll(isPull ? "#hidden, #proof" : "#done, #unseen, #ignored, #ignored-repositories, #proof")].map(({ id }) => id);
  const action = form.getAttribute("action");
  const taken = isPull ? "hidden" : action === "/ignore-repository" ? "ignored-repositories" : action === "/ignore" ? "ignored" : "done";
  if (at < 0) {
    const fold = form.closest(".fold").id;
    const remaining = folds.slice(folds.indexOf(fold));
    return fold === "unseen" ? [taken, ...remaining] : remaining;
  }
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
        const element = document.getElementById(id);
        const control = element?.querySelector("summary, button") ?? element?.querySelector("a.button, a.title");
        control?.focus({ preventScroll: true });
        // What is behind a closed line can't have it.
        if (control && document.activeElement === control) break;
      }
      wait += next.at - Date.now();
    }
  } finally {
    if (!--tapping) {
      later(Math.max(0, wait));
      if (pendingReturn && !refreshing) resume();
    }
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
  resume();
}

// The timer may have expired while the tab was hidden. Keep the normal
// schedule for fresh pages and avoid repeated requests during an outage.
function resume() {
  // A tap supersedes any read in progress. Its answer may fail or wait
  // for the user to stop scrolling. Check its age once it is on screen.
  if (tapping) pendingReturn = true;
  if (document.hidden || tapping || refreshing) return;
  pendingReturn = false;
  const now = Date.now();
  const old = now - updated;
  if (old < ON_RETURN) later(EVERY - old);
  else later(Math.max(0, requested + ON_RETURN - now));
}
age();
document.addEventListener("visibilitychange", back);
addEventListener("pageshow", back);
addEventListener("focus", resume);
later(EVERY);
