import { escape, githubIcon, respond, whole } from "./page.js";

function walkthrough(steps, stale) {
  if (!steps?.length) return "";
  const stops = steps.map(({ file, symbol, line, side, why, test }, i) => {
    const path = escape(file);
    const excerpt = stale ? "" : `<div class="excerpt" data-file="${path}" data-line="${line}" data-side="${side}">Excerpt unavailable until the file loads.</div>`;
    return `<li><small>Step ${i + 1} of ${steps.length}</small><h3>${escape(symbol)}</h3>
      <p>${escape(why)}</p><code>${path} · ${side} line ${line}</code>${excerpt}
      <p class="note">Verification · ${escape(test)}</p></li>`;
  });
  return `<section class="tour"><h3>Code tour</h3><ol>${stops.join("")}</ol></section>`;
}

function account(saved, head, base) {
  if (!saved) return '<p class="note">No agent report yet.</p>';
  const stale = saved.head !== head || saved.base !== base;
  const fields = [
    ["decision", "Decision needed"], ["overview", "Overview"], ["behavior", "Behavior changes"], ["walkthrough"],
    ["risks", "Risks and tradeoffs"], ["findings", "Review findings"], ["tests", "Test evidence"], ["rollout", "Rollout and recovery"],
  ];
  const sections = fields.filter(([key]) => saved.report[key]).map(([key, label]) =>
    key === "walkthrough" ? walkthrough(saved.report.walkthrough, stale) : `<section class="${key}"><h3>${label}</h3><p>${escape(saved.report[key])}</p></section>`
  ).join("");
  const stamp = `<p class="note">Submitted ${escape(saved.submitted.replace("T", " ").replace(/(:\d\d)(?:\.\d+)?Z$/, "$1 UTC"))} · Base ${escape(saved.base.slice(0, 8))} · Head ${escape(saved.head.slice(0, 8))}</p>`;
  return stale
    ? `<details class="doubt"><summary>Outdated report · The head or base changed</summary>${stamp}${sections}</details>`
    : `<div id="current-report">${stamp}${sections}</div>`;
}

export async function shipPage(repo, number, read) {
  const name = repo + "#" + number;
  const url = "https://github.com/" + repo + "/pull/" + number;
  const nonce = crypto.randomUUID();
  const top = `<header class="top"><a href="/#ship">← Ship</a><strong>${escape(name)}</strong>${githubIcon(url, name)}</header>`;
  let detail;
  try {
    detail = await read(name);
  } catch (error) {
    return respond(502, nonce, whole(escape(name), nonce, top + `<p class="doubt">Couldn't read this pull request. ${escape(error.message)}</p>`, false));
  }
  const { pull, saved } = detail;
  const head = pull.head.sha;
  const base = pull.base.sha;
  const title = escape(pull.title);
  return respond(200, nonce, whole(title, nonce, top + `
    <div class="change">
      <h1>${title}</h1>
      <div class="links"><a href="#report">Agent report</a><a href="#files">Files changed (${pull.changed_files})</a>
        <b class="plus">+${pull.additions}</b><b class="bad">−${pull.deletions}</b>
        <span class="meta" title="${escape(base)} → ${escape(head)}">Base ${escape(base.slice(0, 8))} · Head ${escape(head.slice(0, 8))}</span>
      </div>
      <div id="merge" data-id="${escape(pull.node_id)}">
        <div id="layers"></div>
        <div class="merge-actions"></div>
        <p class="note" role="status"></p>
      </div>
      <p id="checks" class="note" role="status"></p>
      <article id="report"><h2>Local agent report</h2>${account(saved, head, base)}</article>
      <div class="diff" id="files" data-pull="${escape(name)}" data-head="${escape(head)}" data-base="${escape(base)}" data-total="${pull.changed_files}">
        <h2>Files changed <a href="${escape(url)}/files" target="_blank" rel="noopener noreferrer">Files on GitHub ↗</a></h2>
        <div id="patches"></div><p role="status">Loading changes…</p><button hidden>Load more files</button>
        <noscript>Enable JavaScript to see the diff here.</noscript>
      </div>
    </div><script type="module" src="/diff.js"></script>`, false));
}
