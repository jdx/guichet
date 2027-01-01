// A standalone sample. No inbox data, GitHub requests, forms or live updates.
import { BRAND_MARK } from "./brand.js";
import { STYLE } from "./style.js";

export function reportPreview() {
  const nonce = crypto.randomUUID();
  return new Response(`<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex">
<link rel="icon" type="image/svg+xml" href="/favicon.svg">
<title>Sample change report · guichet</title>
<style nonce="${nonce}">${STYLE}
main { min-height: 100dvh; padding: 0 3vw 4rem; }
header, .group { display: flex; flex-wrap: wrap; align-items: center; gap: .75rem; }
header { justify-content: space-between; border-bottom: 1px solid var(--line); padding: 1rem 0; position: sticky; top: 0; background: var(--page); z-index: 1; }
header b { font-size: 1.1rem; letter-spacing: -.03em; display: inline-flex; align-items: center; gap: .45rem; }
header button, header .button { background: var(--raised); }
.overview { display: grid; grid-template-columns: 11rem minmax(0, 1fr) 18rem; gap: 3.5vw; margin: 2rem 0; align-items: start; }
.toc, aside { position: sticky; top: 6rem; max-height: calc(100dvh - 7rem); overflow: auto; }
.toc a { display: block; text-decoration: none; padding: .65rem .5rem; color: var(--soft); font-weight: 550; font-size: .82rem; }
.toc a:hover, .toc a:focus-visible { background: var(--raised); color: var(--act); }
h1 { font-size: clamp(1.55rem, 2.3vw, 2.4rem); line-height: 1.15; letter-spacing: -.045em; margin: .75rem 0 1rem; }
article { font-size: 1rem; line-height: 1.6; }
article, h2 { scroll-margin-top: 6rem; }
h2 { font-size: 1.08rem; letter-spacing: -.02em; color: var(--ink); background: none; text-transform: none; border: 0; border-top: 1px solid var(--line); margin: 1.5rem 0 .45rem; padding: 1.2rem 0 0; }
p { margin: .7rem 0; }
.question { background: var(--doubt-bg); border-left: 3px solid var(--doubt); padding: .9rem 1rem; margin: 1.2rem 0; font-size: .94rem; color: var(--doubt); }
aside { background: var(--raised); padding: 1.25rem; border-radius: 10px; font-size: .84rem; }
dl { margin: 1rem 0; grid-template-columns: auto 1fr; gap: .75rem .5rem; font-variant-numeric: tabular-nums; }
dd { text-align: right; font-weight: 550; }
.actions { border-top: 1px solid var(--line); margin-top: 1rem; padding-top: .8rem; }
aside button { width: 100%; min-height: 2.2rem; margin: .2rem 0; }
.patch { margin: 1.25rem 0; background: var(--raised); border: 1px solid var(--line); border-radius: 7px; overflow: hidden; }
.patch b { display: block; padding: .6rem; font-size: .85rem; }
.patch code { display: block; line-height: 2; white-space: pre-wrap; font-size: .82rem; }
.patch i { display: inline-block; font-style: normal; width: 2.5rem; text-align: right; padding-right: .75rem; color: var(--soft); user-select: none; }
.plus { background: light-dark(#e4f8eb, #13372b); }
.minus { background: light-dark(#ffe8e8, #42232c); }
.good { color: light-dark(#08724c, #78e7b8); }
.signal { font-size: .8rem; color: var(--doubt); font-weight: 600; }
details { border: 1px solid var(--line); border-radius: 6px; padding: 0 .65rem; font-size: .85rem; }
table { border-collapse: collapse; width: 100%; text-align: left; }
th, td { padding: .35rem .55rem; border-bottom: 1px solid var(--line); }
@media (max-width: 1080px) {
  .overview { grid-template-columns: minmax(0, 1fr) 17rem; }
  .toc { display: none; }
  header { position: static; }
}
@media (max-width: 760px) {
  .overview { grid-template-columns: minmax(0, 1fr); margin: 1rem auto; }
  aside, header { position: static; max-height: none; }
  article { font-size: .94rem; }
  .patch code { font-size: .73rem; }
}
</style>
<body>
<main>
  <header>
    <div class="group"><b>${BRAND_MARK}guichet</b><a class="button" href="/">← Inbox</a> example/widget　/　#2236</div>
    <div class="group">
      <small>Interactive preview · Sample data</small>
      <button id="push" hidden>Simulate push</button>
      <button id="full" hidden>Full screen</button>
      <span id="error" role="status"></span>
    </div>
  </header>
  <div class="overview">
    <div class="toc" role="navigation" aria-label="Change report">
      <small>Change report</small>
      <a href="#start">01　Overview</a>
      <a href="#behavior">02　Behavior</a>
      <a href="#risks">03　Risk &amp; smells</a>
      <a href="#proofs">04　Test evidence</a>
      <a href="#roll">05　Rollout</a>
      <p class="note">Generated for <code>c9df001</code><br>Base <code>7fc4b03</code></p>
    </div>
    <article id="start">
      <div class="group"><small>Pull request · #2236</small><span class="signal">One decision needed</span></div>
      <h1>Keep cached entries when the clock moves backwards</h1>
      <div class="meta">main ← fix/cache-age　·　<code>c9df001</code>　·　Fixes #2217</div>
      <p class="note"><strong>Placeholder · Agent guidance</strong><br>We’ll add instructions to <code>AGENTS.md</code> so agents include behavior changes, tradeoffs, risks, and test results in PR descriptions. Issue and discussion templates will prompt contributors and their agents for the context this report needs.</p>
      <p>The cache should survive a clock correction. Today a timestamp in the future can cause a panic or make a fresh entry look old enough to discard.</p>
      <div class="question"><b>Is a future timestamp trustworthy?</b><br>With this change the entry stays fresh until the clock catches up. A machine set a year ahead could keep stale data around for a year.</div>
      <h2 id="behavior">Behavior change</h2><p>For a cache entry saved at 10:05, a clock reset to 10:00 now gives an age of zero. Normal timestamps keep the same age.</p>
      <div class="patch"><b>src/cache.rs　·　41–43　·　Full diff</b>
        <code><i>41</i>  fn age(now: u64, saved: u64) -&gt; u64 {</code>
        <code class="minus"><i>42</i>−     now - saved</code>
        <code class="plus"><i>42</i>+     now.saturating_sub(saved)</code>
        <code><i>43</i>  }</code>
      </div>
      <details><summary>Compare boundary cases</summary><table><tr><th>Now</th><th>Saved</th><th>New age</th></tr><tr><td>600</td><td>605</td><td>0</td></tr><tr><td>605</td><td>605</td><td>0</td></tr><tr><td>610</td><td>605</td><td>5</td></tr></table><p class="note">Derived from the code. These examples have not been run.</p></details>
      <h2 id="risks">Risk &amp; code smells</h2>
      <p><b>Freshness policy is implicit.</b> The arithmetic treats two situations identically: an entry written just now and one dated far into the future. If future dates indicate corruption, the caller loses that signal.</p>
      <p class="note">AI interpretation · Check the cache expiration policy before merging.</p>
      <h2 id="proofs">Test evidence</h2>
      <p><b>8 checks passed.</b> The diff adds no regression test. Existing coverage of clock rollback is unknown.</p>
      <p>Ask for a test that moves the clock backwards, advances it past the original timestamp, then verifies the entry expires normally.</p>
      <h2 id="roll">Rollout &amp; recovery</h2>
      <p>No schema, dependency or workflow files changed. Reverting the one-line patch restores the previous calculation. Whether affected cache entries need invalidation remains open.</p>
    </article>
    <aside><small>Evidence · Sample</small>
      <dl>
        <dt>Changed files</dt><dd>1</dd>
        <dt>Lines</dt><dd><span class="good">+1</span>　<span class="bad">−1</span></dd>
        <dt>Diff shown</dt><dd>1 / 1 hunk</dd>
        <dt>Test changes</dt><dd>None</dd>
        <dt>Patch coverage</dt><dd>Unknown</dd>
        <dt>Dependencies</dt><dd>Unchanged</dd>
        <dt>CI</dt><dd class="good">8 / 8 passed</dd>
        <dt>Open threads</dt><dd>0</dd>
      </dl>
      <div class="actions"><small>Merge into main</small>
        <p class="note">Only commit <code>c9df001</code>. Release confirmation stays in Communiqué.</p>
        <button class="main" data-merge disabled>Squash merge…</button>
        <button data-merge disabled>Auto-merge…</button>
        <p id="simulation" role="status"></p>
        <button id="confirm" disabled hidden>Confirm · Preview only</button>
        <p class="note">Preview only · No GitHub writes</p>
      </div>
    </aside>
  </div>
</main>
<script type="module" nonce="${nonce}">
const full = document.getElementById("full");
full.hidden = !document.fullscreenEnabled;
document.addEventListener("fullscreenchange", () => {
  full.textContent = document.fullscreenElement ? "Exit full screen" : "Full screen";
});
full.addEventListener("click", async () => {
  const error = document.getElementById("error");
  error.textContent = "";
  try {
    if (document.fullscreenElement) await document.exitFullscreen();
    else await document.documentElement.requestFullscreen();
  } catch {
    error.textContent = "The browser blocked full screen.";
  }
});

const simulation = document.getElementById("simulation");
const confirmButton = document.getElementById("confirm");
const actions = document.querySelectorAll("[data-merge]");
for (const button of actions) {
  button.disabled = false;
  button.addEventListener("click", () => {
    simulation.textContent = "Simulation · " + button.textContent.replace("…", "") + " #2236 at c9df001 into main. GitHub checks branch rules.";
    confirmButton.hidden = false;
  });
}
const push = document.getElementById("push");
push.hidden = false;
let stale = false;
push.addEventListener("click", () => {
  stale = !stale;
  push.textContent = stale ? "Reset demo" : "Simulate push";
  confirmButton.hidden = true;
  for (const button of actions) button.disabled = stale;
  simulation.textContent = stale ? "New head 5c2ba91 · This report is out of date. Merge is blocked." : "";
  document.querySelector(".signal").textContent = stale ? "Out of date · Merge blocked" : "One decision needed";
});
</script>
</body>
</html>`, {
    headers: {
      "content-type": "text/html; charset=utf-8",
      "cache-control": "no-store",
      "content-security-policy": `default-src 'none'; style-src 'nonce-${nonce}'; script-src 'nonce-${nonce}'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`,
      "x-content-type-options": "nosniff",
    },
  });
}
