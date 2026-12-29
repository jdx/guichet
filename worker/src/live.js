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
/** Taps that the Worker hasn't answered yet. */
let tapping = 0;
let timer;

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

/** Do `change`, and keep what the user looks at in its place. */
function inPlace(change) {
  // At the top, the headline and the doubts are what they look at.
  const seen = scrollY > 0 ? [...root().querySelectorAll("[id]")] : [];
  const places = seen
    .map((element) => [element, element.getBoundingClientRect()])
    .filter(([, { top, height }]) => height > 0 && top >= 0 && top < innerHeight)
    .map(([element, { top }]) => [element, top]);
  change();
  const [kept, top] = places.find(([element]) => element.isConnected) ?? [];
  if (kept) scrollBy({ top: kept.getBoundingClientRect().top - top, behavior: "instant" });
}

/** Load the page, or send a form. Throws unless the Worker answers with the page. */
async function load(form) {
  const answer = await fetch(form?.getAttribute("action") ?? "/", {
    ...(form && { method: "POST", body: new URLSearchParams(new FormData(form)) }),
    signal: AbortSignal.timeout(TIMEOUT),
  });
  const html = new DOMParser().parseFromString(await answer.text(), "text/html");
  const page = html.getElementById("page");
  if (!answer.ok || !page) throw new Error("this isn't the page");
  return { page, title: html.title };
}

function show({ page, title }) {
  inPlace(() => match(root(), page));
  document.title = title;
  updated = Date.now();
}

/** Say that this page is old. It must not go on saying that nothing was missed. */
function outdated() {
  inPlace(() => {
    document.getElementById("state")?.classList.add("old");
    document.getElementById("old")?.removeAttribute("hidden");
  });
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
    if (mine === started) outdated();
  }
  later(EVERY);
}

/** One after the other, so that no answer is from before another tap. */
let taps = Promise.resolve();
async function tap(form) {
  const row = form.closest("[id]")?.id;
  const button = form.querySelector("button");
  const mine = ++started;
  try {
    const next = await load(form);
    if (mine !== started) return;
    show(next);
    document.getElementById(row)?.querySelector("button")?.focus({ preventScroll: true });
  } catch {
    button.disabled = false;
    button.textContent = "Didn't work. Try again";
    if (mine === started) outdated();
  } finally {
    tapping--;
    later(EVERY);
  }
}

document.addEventListener("submit", (event) => {
  event.preventDefault();
  const form = event.target;
  form.querySelector("button").disabled = true;
  started++;
  tapping++;
  taps = taps.then(() => tap(form));
});

for (const kind of ["pointerdown", "touchmove", "wheel", "scroll", "keydown"]) {
  addEventListener(kind, () => (touched = Date.now()), { passive: true });
}

// After a while in the background, "1 min ago" is wrong until the next update.
function back() {
  if (document.hidden) return;
  const old = Date.now() - updated;
  if (old > 2 * EVERY) document.getElementById("state")?.classList.add("old");
  touched = 0;
  later(Math.max(0, EVERY - old));
}
document.addEventListener("visibilitychange", back);
addEventListener("pageshow", back);
later(EVERY);
