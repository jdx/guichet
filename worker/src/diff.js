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
// Checks come from guichet's shared PR copy. Its age and revision can differ
// from the diff, and a slow review lookup shouldn't hold up the files.
async function showChecks() {
  const checks = document.getElementById("checks");
  checks.textContent = "Reading checks and review threads…";
  try {
    const response = await fetch("/ship-status", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(pull),
      signal: AbortSignal.timeout(60000),
    });
    if (!response.ok) throw new Error();
    const result = await response.json();
    if (result.head !== head) {
      checks.textContent = "Checks are for another revision. Reload to check again.";
      return;
    }
    const { total, failed, running, open } = result;
    const summary = total ? total + " checks · " + failed + " failed · " + running + " pending" : "No checks reported";
    checks.textContent = summary + " · " + open + " open review threads · Read " + new Date(result.read).toLocaleString();
    if (failed || open) checks.className = "doubt";
  } catch {
    checks.textContent = "Checks and review threads unavailable. Check GitHub.";
  }
}
showChecks();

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
      status.textContent = "The pull request changed. Reload the page to see the new revision.";
      status.className = "doubt";
      const report = document.getElementById("current-report");
      if (report) {
        const fold = document.createElement("details");
        fold.className = "doubt";
        add(fold, "summary", "Outdated report · The pull request changed");
        report.replaceWith(fold);
        fold.append(report);
      }
      return;
    }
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
