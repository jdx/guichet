const add = (parent, tag, text = "") => {
  const element = document.createElement(tag);
  element.textContent = text;
  parent.append(element);
  return element;
};

const diff = document.getElementById("files");
const { pull, head, base, total: count } = diff.dataset;
const files = document.getElementById("patches");
const status = diff.querySelector("[role=status]");
const next = diff.querySelector("button");
const snapshot = JSON.stringify([head, base, Number(count)]);
const merge = document.getElementById("merge");
const actions = merge.querySelector(".merge-actions");
const message = merge.querySelector("[role=status]");
let stale = false;
let submitted = false;
function outdated() {
  if (stale) return;
  stale = true;
  actions.replaceChildren();
  if (!submitted) message.textContent = "Reload to review the current revision before merging.";
  const report = document.getElementById("current-report");
  if (report) {
    const fold = document.createElement("details");
    fold.className = "doubt";
    add(fold, "summary", "Outdated report · The pull request changed");
    report.replaceWith(fold);
    fold.append(report);
  }
}

async function requestMerge(action, revision) {
  const response = await fetch("/merge/" + action, {
    method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ pull, id: merge.dataset.id, head, base, revision }),
    redirect: "error", signal: AbortSignal.timeout(50000),
  });
  const result = await response.json();
  if (!response.ok) throw new Error(result.error || "Merging is unavailable.");
  return result;
}

async function showMerge() {
  let plan;
  try {
    plan = await requestMerge("plan");
  } catch (error) {
    if (!stale) message.textContent = error.message;
    return;
  }
  if (stale) return;
  const { members, branch, stack, blocked, automatic, canEnable, revision } = plan;
  const scope = stack ? "stack (" + members.length + ")" : "";
  if (stack) {
    const layers = document.getElementById("layers");
    add(layers, "small", "Stack #" + stack);
    const [repo, selected] = pull.split("#");
    for (const member of members) {
      const link = add(layers, "a", "#" + member.number + " · " + member.head.slice(0, 8));
      link.href = "/ship/" + repo + "/" + member.number;
      if (member.number === Number(selected)) link.setAttribute("aria-current", "page");
      if (member !== members.at(-1)) add(layers, "span", "→").className = "meta";
    }
  }
  if (blocked) {
    message.textContent = blocked;
    return;
  }
  const button = (label, click, primary = false) => {
    const control = add(actions, "button", label);
    control.onclick = click;
    if (primary) control.className = "main";
    return control;
  };
  function choose(focus) {
    actions.replaceChildren();
    const target = stack ? " " + scope : "";
    const now = button("Merge" + target + "…", () => confirmMerge("now"), true);
    if (automatic) add(actions, "span", "Auto-merge on").className = "meta";
    else if (canEnable) button("Auto-merge" + target + "…", () => confirmMerge("auto"));
    else add(actions, "span", "Auto-merge unavailable").className = "meta";
    add(actions, "span", (stack ? "One squash per PR" : "Squash") + " into " + branch).className = "meta";
    if (focus) now.focus();
  }
  function confirmMerge(action) {
    actions.replaceChildren();
    const list = members.map((p) => "#" + p.number + " at " + p.head.slice(0, 8)).join(", ");
    const auto = action === "auto";
    add(actions, "p", (auto ? "Enable auto-merge for " : "Squash and merge ") + list + " into " + branch + "?");
    if (auto) add(actions, "div", "GitHub waits for its merge rules. Later pushes can still merge automatically.").className = "note";
    button(auto ? "Enable auto-merge" : "Confirm merge", async () => {
      if (stale) return;
      actions.replaceChildren();
      submitted = true;
      message.textContent = "Sending request to GitHub…";
      try {
        message.textContent = (await requestMerge(action, revision)).message;
      } catch (error) {
        message.textContent = "Result unconfirmed. " + error.message + " Reload to check.";
        message.className = "doubt";
      }
    }, true);
    button("Cancel", () => choose(true)).focus({ preventScroll: true });
  }
  choose(false);
}
showMerge();

// Checks come from guichet's shared PR copy. Its age and revision can differ
// from the diff, and a slow review lookup shouldn't hold up the files.
const CHECK_INTERVAL = 60_000;
const checks = document.getElementById("checks");
checks.textContent = "Reading checks and review threads…";
let nextRead = 0;
let reading = false;
let timerForChecks;
let busyReads = 0;
let lastCounts = "";

async function showChecks() {
  clearTimeout(timerForChecks);
  if (stale || document.hidden || reading) return;
  const wait = nextRead - Date.now();
  if (wait > 0) {
    timerForChecks = setTimeout(showChecks, wait);
    return;
  }
  reading = true;
  let delay = CHECK_INTERVAL;
  try {
    const response = await fetch("/ship-status", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(pull),
      signal: AbortSignal.timeout(60000),
    });
    if (!response.ok) throw new Error();
    const result = await response.json();
    if (stale) return;
    // Another tab or the CLI is filling the shared copy. Keep the last
    // timestamped result while we wait, then back off if it stays busy.
    if (result.busy) {
      if (++busyReads <= 3) delay = 3000;
      else {
        checks.className = "doubt";
        checks.textContent = lastCounts + "Still waiting for updated checks and review threads…";
      }
      return;
    }
    if (result.head !== head) {
      checks.className = "doubt";
      outdated();
      checks.textContent = "Checks are for another revision. Reload to check again.";
      return;
    }
    const { total, failed, running, open } = result;
    const summary = total ? (total - running) + " of " + total + " checks finished · " + failed + " failed · " + running + " pending" : "No checks reported";
    checks.textContent = summary + " · " + open + " open review threads · Read " + new Date(result.read).toLocaleString();
    lastCounts = checks.textContent + " · ";
    if (total) {
      const bar = add(checks, "progress");
      bar.max = total;
      bar.value = total - running;
      bar.className = failed ? "failed" : running ? "pending" : "passed";
      bar.setAttribute("aria-label", "Checks finished");
    }
    checks.className = failed || open ? "doubt" : "note";
  } catch {
    checks.className = "doubt";
    lastCounts = "";
    checks.textContent = "Checks and review threads unavailable. Check GitHub.";
  } finally {
    reading = false;
    if (delay === CHECK_INTERVAL) busyReads = 0;
    nextRead = Date.now() + delay;
    if (!stale && !document.hidden) timerForChecks = setTimeout(showChecks, delay);
  }
}
document.addEventListener("visibilitychange", showChecks);
addEventListener("pageshow", showChecks);
showChecks();

// Keep untrusted SVG out of the document. An image can't run scripts or
// fetch external resources. Leave the source visible on errors or timeout.
async function diagrams() {
  const blocks = document.querySelectorAll("#current-report .prose pre > code.language-mermaid");
  for (const code of [...blocks].slice(0, 6)) {
    const source = code.textContent.trim();
    if (source.length > 4096 || !/^(sequenceDiagram|graph|flowchart)\b/.test(source)) continue;
    let worker;
    try {
      worker = new Worker("/diagram.js");
    } catch {
      return;
    }
    const svg = await new Promise((resolve) => {
      const timer = setTimeout(() => resolve(null), 5000);
      worker.onerror = () => {
        clearTimeout(timer);
        resolve(null);
      };
      worker.onmessage = ({ data }) => {
        clearTimeout(timer);
        resolve(data);
      };
      worker.postMessage({ source, dark: matchMedia("(prefers-color-scheme: dark)").matches });
    });
    worker.terminate();
    if (!svg) continue;
    const image = new Image();
    image.alt = "Mermaid diagram. Expand the source below for text.";
    image.src = URL.createObjectURL(new Blob([svg], { type: "image/svg+xml" }));
    try {
      await image.decode();
      const pre = code.parentElement;
      const details = document.createElement("details");
      add(details, "summary", "Diagram source");
      pre.replaceWith(image, details);
      details.append(pre);
    } catch {
      // Invalid image. Keep the original fence.
    } finally {
      URL.revokeObjectURL(image.src);
    }
  }
}
if (window.Worker) diagrams();

// Show the plain patch first. Parse only expanded files and tour stops, one
// file at a time. A slow grammar must never stall navigation or later files.
let highlighter;
let jobs = Promise.resolve();
const excerpts = new WeakMap();
function tokenize(file) {
  return new Promise((resolve) => {
    highlighter ??= new Worker("/syntax.js");
    const stop = () => {
      clearTimeout(timer);
      highlighter.terminate();
      highlighter = null;
      resolve([]);
    };
    const timer = setTimeout(stop, 3000);
    highlighter.onerror = stop;
    highlighter.onmessage = ({ data }) => {
      clearTimeout(timer);
      resolve(data);
    };
    highlighter.postMessage({ filename: file.filename, previous: file.previous_filename, patch: file.patch });
  });
}

function paint(code, ranges) {
  const lines = [...code.children];
  let line, text, offset, fragment;
  function finish() {
    if (!line) return;
    fragment.append(text.slice(offset));
    for (const copy of excerpts.get(line) ?? []) copy.replaceChildren(fragment.cloneNode(true));
    line.replaceChildren(fragment);
  }
  for (const [index, start, end, type] of ranges) {
    if (line !== lines[index]) {
      finish();
      line = lines[index];
      text = line.textContent;
      offset = 0;
      fragment = document.createDocumentFragment();
    }
    if (start > offset) fragment.append(text.slice(offset, start));
    add(fragment, "span", text.slice(start, end)).className = "token " + type;
    offset = end;
  }
  finish();
}

function highlight(file, fold, code) {
  if (file.patch.length > 100_000 || !window.Worker) return;
  const schedule = () => {
    jobs = jobs.then(async () => paint(code, await tokenize(file))).catch(() => {
      // The patch and tour stay readable if the browser blocks workers.
    });
  };
  if (fold.open || [...code.children].some((line) => excerpts.has(line))) schedule();
  else fold.addEventListener("toggle", schedule, { once: true });
}

// Only the reviewed patch can supply code. Match changed lines on the indicated
// side of each hunk, so a deletion cannot point at an unrelated new line.
function illustrate(file, fold, code) {
  const steps = [...document.querySelectorAll("#current-report .excerpt")].filter((step) => step.dataset.file === file.filename);
  if (!steps.length) return;
  for (const step of steps) step.textContent = "No matching patch line available.";
  if (!code) return;
  const lines = [...code.children];
  const positions = [];
  const anchors = new Map();
  let hunk;
  let oldLine;
  let newLine;
  for (const [index, span] of lines.entries()) {
    const text = span.textContent;
    const header = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(text);
    if (header) {
      hunk = index;
      oldLine = Number(header[1]);
      newLine = Number(header[2]);
      continue;
    }
    if (oldLine === undefined) continue;
    // Git’s missing-newline marker belongs to the hunk but consumes no line.
    if (text.startsWith("\\ ")) positions[index] = { hunk };
    if (text.startsWith(" ")) {
      positions[index] = { hunk, old: oldLine++, new: newLine++ };
      continue;
    }
    const side = text.startsWith("+") ? "new" : text.startsWith("-") ? "old" : null;
    if (!side) continue;
    const number = side === "new" ? newLine++ : oldLine++;
    positions[index] = { hunk, [side]: number };
    anchors.set(side + number, index);
  }
  for (const step of steps) {
    const { side, line, end } = step.dataset;
    const index = anchors.get(side + line);
    if (index === undefined) continue;
    const span = lines[index];
    let first = index;
    let last = index;
    if (end) {
      while (positions[last]?.hunk === positions[index].hunk && positions[last][side] !== Number(end)) last++;
      if (positions[last]?.hunk !== positions[index].hunk) continue;
    } else {
      while (first > 0 && first > index - 5 && !lines[first - 1].classList.contains("hunk")) first--;
      while (last + 1 < lines.length && last < index + 5 && !lines[last + 1].classList.contains("hunk")) last++;
    }
    step.replaceChildren();
    const excerpt = add(step, "pre");
    for (let i = first; i <= last; i++) {
      const number = positions[i]?.[side];
      if (end && number === undefined) continue;
      const copy = lines[i].cloneNode(true);
      if (number !== undefined) copy.dataset.number = number;
      if (!excerpts.has(lines[i])) excerpts.set(lines[i], []);
      excerpts.get(lines[i]).push(copy);
      if (i === index) copy.classList.add("focus-line");
      excerpt.append(copy);
    }
    const notes = step.parentElement.querySelectorAll(".tour-note");
    notes.forEach((note, n) => {
      const button = note.querySelector("button");
      const { start, end } = note.dataset;
      const marked = [...excerpt.children].filter((row) => {
        const at = Number(row.dataset.number);
        return at >= Number(start) && at <= Number(end);
      });
      if (!marked.length) return;
      const row = marked[0];
      row.dataset.notes = [row.dataset.notes, n + 1].filter(Boolean).join(",");
      button.disabled = false;
      const focus = () => {
        for (const line of excerpt.children) line.classList.toggle("annotated", marked.includes(line));
      };
      button.onfocus = button.onmouseenter = focus;
      button.onclick = () => {
        focus();
        row.scrollIntoView({ block: "nearest" });
      };
    });
    add(step, "button", "See in full diff").onclick = () => {
      fold.open = true;
      fold.querySelector("summary").focus({ preventScroll: true });
      span.scrollIntoView({ block: "center" });
    };
  }
}

let page = 1;
async function load() {
  next.hidden = true;
  status.textContent = "Loading changes…";
  try {
    const response = await fetch("/diff", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ pull, page }),
      signal: AbortSignal.timeout(60000),
    });
    const data = await response.json();
    if (!response.ok) throw new Error(data.error);
    const { head, base, total } = data;
    const key = JSON.stringify([head, base, total]);
    if (snapshot !== key) {
      outdated();
      status.textContent = "The pull request changed. Reload the page to see the new revision.";
      status.className = "doubt";
      return;
    }
    for (const file of data.files) {
      const fold = add(files, "details");
      const path = file.previous_filename ? file.previous_filename + " → " + file.filename : file.filename;
      const summary = add(fold, "summary", path);
      add(summary, "span", " · " + file.status + "  +" + file.additions + " −" + file.deletions).className = "meta";
      fold.open = files.childElementCount === 1 && !/(?:^|\/)(?:[^/]+\.lock|(?:pnpm|aube)-lock\.yaml|package-lock\.json)$/.test(file.filename);
      if (!file.patch) {
        illustrate(file, fold);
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
      illustrate(file, fold, code);
      highlight(file, fold, code);
      if (plus !== file.additions || minus !== file.deletions) add(fold, "p", "The patch looks incomplete. Check Files on GitHub.");
    }
    if (!data.more) {
      for (const step of document.querySelectorAll("#current-report .excerpt")) {
        if (!step.childElementCount) step.textContent = "No matching patch line available.";
      }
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
