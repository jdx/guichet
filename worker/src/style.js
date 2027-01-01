export const STYLE = `
:root {
  color-scheme: light dark;
  --page: light-dark(#ffffff, #111418);
  --raised: light-dark(#f5f7fa, #191d23);
  --hover: light-dark(#f1f4f8, #1e232a);
  --ink: light-dark(#151c24, #e7ecf0);
  --soft: light-dark(#52606d, #98a6b2);
  --line: light-dark(#e5e8ee, #262d35);
  --act: light-dark(#4543b5, #b7b5ff);
  --act-ink: light-dark(#ffffff, #0d1626);
  --doubt: light-dark(#7a4b00, #f2c46d);
  --doubt-bg: light-dark(#fff5db, #2e2410);
  --good: light-dark(#156b38, #8ce3a2);
  --bad: light-dark(#b52424, #ff9187);
  font: 15px/1.5 system-ui, -apple-system, sans-serif;
  -webkit-text-size-adjust: 100%;
  overflow-anchor: none;
}
* { box-sizing: border-box; }
[hidden] { display: none !important; }
body { margin: 0; background: var(--page); color: var(--ink); overflow-wrap: anywhere; }
a { color: var(--act); text-underline-offset: .18em; }
:focus-visible { outline: 2px solid var(--act); outline-offset: 2px; border-radius: 6px; }
h1, h2, h3, p, ul { margin: 0; padding: 0; }
ul { list-style: none; }
.icon { flex: none; vertical-align: middle; }
@keyframes spin { to { transform: rotate(360deg); } }
.spin { animation: spin .8s linear infinite; }

.wrap { max-width: 68rem; margin: auto; padding: 0 clamp(1rem, 3vw, 2rem) 4rem; }
.wrap:has(.change) { max-width: 80rem; }
.wrap:has(.sync) { max-width: 74rem; }
.wrap:has(.activity) { max-width: 70rem; }

/* Header & Navigation */
.top, nav, nav a, .brand, .bar, .does, .buttons, .ship-end, .row-actions, .summary-chips, .all-clear, .doubt-head { display: flex; align-items: center; }
.top, .bar { justify-content: space-between; gap: .75rem; }
.top { border-bottom: 1px solid var(--line); padding-block: .1rem; }
.brand, .top b { color: var(--ink); text-decoration: none; font-size: 1.15rem; letter-spacing: -.035em; font-weight: 650; gap: .48rem; flex: none; white-space: nowrap; }
.brand:hover { color: var(--ink); text-decoration: none; }
.brand-mark { width: 1.4rem; height: 1.4rem; flex: none; fill: light-dark(#1b1158, #c3c0ff); }
.brand-mark rect { fill: light-dark(#ff4c0a, #ff7842); }
nav { gap: .15rem; margin: 0 auto 0 .85rem; }
nav a { position: relative; gap: .38rem; color: var(--soft); padding: .85rem .55rem; font-size: .9rem; font-weight: 550; text-decoration: none; border-bottom: 2px solid transparent; border-radius: 6px 6px 0 0; transition: color .12s ease, background .12s ease; white-space: nowrap; }
nav a:hover { color: var(--ink); background: var(--raised); }
nav a[aria-current] { color: var(--ink); border-bottom-color: var(--act); }
nav a[aria-current] .icon { color: var(--act); }
.nav-count, nav span:not(.alert-dot) { font-style: normal; }
.nav-count { font-size: .78rem; font-weight: 600; color: var(--soft); padding: .04rem .42rem; border-radius: 99px; background: var(--raised); font-variant-numeric: tabular-nums; }
nav a[aria-current] .nav-count { color: var(--act); background: color-mix(in srgb, var(--act) 11%, var(--page)); }
.alert-dot { width: 7px; height: 7px; border-radius: 50%; background: var(--bad); flex: none; }

.state-btn { display: inline-flex; align-items: center; gap: .4rem; font-size: .82rem; font-weight: 500; color: var(--soft); background: transparent; border: 1px solid transparent; border-radius: 99px; padding: .35rem .65rem; white-space: nowrap; font-variant-numeric: tabular-nums; transition: background .12s ease, color .12s ease, border-color .12s ease; }
.state-btn:hover:enabled { background: var(--raised); border-color: var(--line); color: var(--ink); }
.state-btn.unsure { color: var(--doubt); }
.state-btn.old { visibility: hidden; }

/* Toolbar, Summary & Search */
.bar { padding: 1.25rem 0 1rem; gap: 1rem; }
.summary { min-width: 0; }
.summary-chips { flex-wrap: wrap; gap: .45rem; }
.at-least { font-size: .85rem; font-weight: 600; color: var(--doubt); margin-right: .15rem; }
.summary-chip { font: inherit; font-size: .86rem; font-weight: 550; color: var(--ink); background: var(--raised); border: 1px solid var(--line); border-radius: 99px; padding: .28rem .72rem; cursor: pointer; transition: border-color .12s ease, background .12s ease; }
.summary-chip:hover { border-color: var(--act); color: var(--act); }
.summary-chip.good { color: var(--good); border-color: color-mix(in srgb, var(--good) 28%, var(--line)); background: color-mix(in srgb, var(--good) 7%, var(--page)); }
.summary-chip.bad { color: var(--bad); border-color: color-mix(in srgb, var(--bad) 28%, var(--line)); background: color-mix(in srgb, var(--bad) 7%, var(--page)); }
.all-clear { gap: .45rem; font-size: .95rem; font-weight: 500; color: var(--soft); }
.all-clear .icon { color: var(--good); }

.search-box { position: relative; display: flex; align-items: center; width: 17rem; max-width: 100%; flex-shrink: 0; }
.search-box > .icon { position: absolute; left: .7rem; color: var(--soft); pointer-events: none; }
.search-box input { width: 100%; padding: .46rem 2rem .46rem 2.15rem; font-size: .9rem; border-radius: 8px; border: 1px solid var(--line); background: var(--raised); color: var(--ink); transition: border-color .12s ease, background .12s ease; }
.search-box input:focus { background: var(--page); border-color: var(--act); outline: none; box-shadow: 0 0 0 3px color-mix(in srgb, var(--act) 16%, transparent); }
.search-box input::-webkit-search-cancel-button { display: none; }
.search-kbd { position: absolute; right: .55rem; pointer-events: none; opacity: .7; }
.search-clear { position: absolute; right: .35rem; padding: .2rem; border: 0; background: transparent; color: var(--soft); display: inline-flex; border-radius: 4px; cursor: pointer; }
.search-clear:hover { color: var(--ink); background: var(--line); }

/* Repo Filter Pills */
.repo-pills { display: flex; flex-wrap: wrap; gap: .4rem; margin: 0 0 1.25rem; }
.pill { display: inline-flex; align-items: center; gap: .38rem; font: inherit; font-size: .84rem; font-weight: 500; color: var(--soft); background: var(--page); border: 1px solid var(--line); border-radius: 99px; padding: .24rem .68rem; cursor: pointer; transition: all .12s ease; }
.pill span { font-size: .78rem; opacity: .75; font-variant-numeric: tabular-nums; }
.pill:hover, button.pill:hover:enabled { color: var(--ink); border-color: color-mix(in srgb, var(--act) 50%, var(--line)); background: var(--raised); }
.pill.active, button.pill.active:hover:enabled { color: var(--act-ink); background: var(--act); border-color: var(--act); font-weight: 560; }
.pill.active span { opacity: .9; }

/* Typography & Sections */
h1 { font-size: 1.35rem; line-height: 1.3; letter-spacing: -.025em; font-weight: 650; }
h3 { font-size: 1.15rem; line-height: 1.35; letter-spacing: -.02em; font-weight: 600; margin: .65rem 0 1rem; }
h2, small { font-size: .8rem; text-transform: uppercase; letter-spacing: .065em; color: var(--soft); font-weight: 650; }
h2 { display: flex; align-items: center; gap: .48rem; padding: 0 .6rem .55rem; border-bottom: 1px solid var(--line); }
h2 .count { font-size: .76rem; font-weight: 600; padding: .04rem .45rem; border-radius: 99px; background: var(--raised); color: var(--soft); font-variant-numeric: tabular-nums; letter-spacing: 0; }
.tone-bad h2 { color: var(--bad); }
.tone-good h2 .icon { color: var(--good); }
.bad { color: var(--bad); }
.meta, .note { color: var(--soft); font-size: .87rem; }
.note { margin: .65rem 0; }
section + section { margin-top: 2.2rem; }

/* Alerts & Banners */
.doubt { background: var(--doubt-bg); color: var(--doubt); padding: .95rem 1.1rem; margin-top: .9rem; border-radius: 8px; font-size: .92rem; border: 1px solid color-mix(in srgb, var(--doubt) 22%, transparent); }
.doubt-head { gap: .45rem; margin-bottom: .35rem; }
.doubt p + p { margin-top: .35rem; }
.doubt a { color: inherit; display: inline-flex; align-items: center; gap: .25rem; font-weight: 550; }

/* Buttons & Controls */
button, .button, .btn, input { font: inherit; font-size: .88rem; padding: .42rem .78rem; border-radius: 7px; border: 1px solid var(--line); background: var(--page); color: var(--ink); }
button, .button, .btn { cursor: pointer; text-decoration: none; font-weight: 550; display: inline-flex; justify-content: center; align-items: center; gap: .38rem; transition: background .12s ease, border-color .12s ease, color .12s ease; }
button:hover:enabled, .button:hover, .btn:hover { border-color: var(--act); background: var(--raised); }
button:disabled { opacity: .6; cursor: default; }
.main, .btn.primary { background: var(--act); border-color: var(--act); color: var(--act-ink); }
.main:hover:enabled, .btn.primary:hover { background: color-mix(in srgb, var(--act) 88%, var(--ink)); border-color: var(--act); color: var(--act-ink); }
.btn.ghost { background: transparent; border-color: transparent; color: var(--soft); }
.btn.ghost:hover:enabled { background: var(--raised); border-color: var(--line); color: var(--ink); }
.btn-inline { display: inline-flex; align-items: center; gap: .35rem; padding: .3rem .68rem; font-size: .85rem; margin-top: .25rem; }
.icon-btn { display: inline-flex; align-items: center; justify-content: center; width: 2.15rem; height: 2.15rem; padding: 0; border-radius: 7px; border: 1px solid transparent; background: transparent; color: var(--soft); text-decoration: none; cursor: pointer; transition: background .12s ease, color .12s ease, border-color .12s ease; }
.icon-btn:hover:enabled, a.icon-btn:hover { color: var(--ink); background: var(--raised); border-color: var(--line); }

/* Rows */
.row, .day li { padding: .78rem .65rem; border-bottom: 1px solid var(--line); transition: background .12s ease; }
.row { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; column-gap: 1.1rem; row-gap: .2rem; }
.row:hover { background: var(--hover); }
.row.selected { background: color-mix(in srgb, var(--act) 8%, var(--page)); box-shadow: inset 3px 0 var(--act); }
.title, .day a { font-size: .98rem; font-weight: 560; color: var(--ink); text-decoration: none; grid-area: 1 / 1; line-height: 1.38; }
.title:hover, .day a:hover { color: var(--act); text-decoration: underline; }
.row .meta { grid-area: 2 / 1; line-height: 1.65; }
.row-actions, .ship-end { grid-area: 1 / 2 / 3 / 3; gap: .4rem; flex-shrink: 0; }
.kind { color: var(--ink); font-weight: 550; }
.kind.bad, .reports .kind { color: var(--bad); font-weight: 600; }
.said { grid-column: 1 / 2; margin-top: .22rem; font-size: .88rem; color: var(--soft); quotes: none; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 1; overflow: hidden; }
.said.muted { font-style: italic; }

/* Ship rows & stack grouping */
.ship-row { position: relative; cursor: pointer; }
.ship-row .title::after { content: ""; position: absolute; inset: 0; }
.ship-row .ship-end { pointer-events: none; }
.ship-row .ship-end :is(button, a) { pointer-events: auto; position: relative; z-index: 1; }
.repo-id { font-weight: 520; color: color-mix(in srgb, var(--ink) 78%, var(--soft)); }
.diff-stat { font-variant-numeric: tabular-nums; font-weight: 550; }
.stat-add { color: var(--good); }
.stat-del { color: var(--bad); }
.chip { display: inline-flex; align-items: center; gap: .28rem; padding: .08rem .48rem; margin-left: .4rem; border-radius: 5px; font-size: .78rem; font-weight: 550; color: var(--soft); background: var(--raised); border: 1px solid var(--line); font-variant-numeric: tabular-nums; vertical-align: -.05em; }
.chip.report-tag.outdated, .chip.bad { color: var(--bad); border-color: color-mix(in srgb, var(--bad) 30%, transparent); background: color-mix(in srgb, var(--bad) 8%, var(--page)); }
.chip.agent-chip { margin-left: 0; margin-right: .4rem; color: var(--ink); }
.session-code { font: .8rem ui-monospace, monospace; background: var(--raised); padding: .08rem .38rem; border-radius: 4px; margin-right: .45rem; border: 1px solid var(--line); }

.ship-row.stacked { border-inline-start: 3px solid color-mix(in srgb, var(--act) 60%, transparent); padding-inline-start: .8rem; }
.ship-row.stack-first { border-top-left-radius: 4px; }
.ship-row.stack-last { border-bottom-left-radius: 4px; }

.check-badge { display: inline-flex; align-items: center; gap: .32rem; padding: .18rem .55rem; border-radius: 6px; background: color-mix(in srgb, currentColor 9%, var(--page)); font-size: .82rem; font-weight: 580; font-variant-numeric: tabular-nums; white-space: nowrap; }
.check-badge.passed { color: var(--good); }
.check-badge.pending { color: var(--doubt); }
.check-badge.failed { color: var(--bad); }

/* Folding & Other Pull Requests */
.fold-bar { padding: .45rem .25rem; }
.rest-block { margin-top: 1.5rem; border-top: 1px solid var(--line); padding-top: .5rem; }
.fold-btn { display: inline-flex; align-items: center; gap: .4rem; background: transparent; border: 1px solid transparent; color: var(--soft); font-size: .88rem; font-weight: 550; padding: .45rem .6rem; border-radius: 7px; width: 100%; justify-content: flex-start; }
.fold-btn:hover { color: var(--ink); background: var(--raised); border-color: var(--line); }

/* Agents & Empty States */
.agents-note { padding: .5rem .6rem; }
.empty { padding: 3.5rem 1rem; text-align: center; color: var(--soft); font-size: .95rem; }

/* Settings View */
.settings-view { display: grid; gap: 1.5rem; }
.settings-card { border: 1px solid var(--line); border-radius: 10px; background: var(--page); overflow: hidden; }
.settings-head { padding: 1rem 1.15rem .75rem; background: var(--raised); border-bottom: 1px solid var(--line); }
.settings-head h2 { padding: 0; border: 0; color: var(--ink); font-size: .88rem; }
.settings-head .note { margin: .35rem 0 0; }
.settings-head a { display: inline-flex; align-items: center; gap: .2rem; }
.settings-list .settings-row { padding: .8rem 1.15rem; }
.settings-list .settings-row:last-child { border-bottom: 0; }
.settings-empty { padding: 1rem 1.15rem; color: var(--soft); font-size: .9rem; }
.proof-list { padding: .6rem 1.15rem; }
.proof-list li { display: flex; align-items: flex-start; gap: .55rem; padding: .48rem 0; font-size: .9rem; border-bottom: 1px solid var(--line); }
.proof-list li:last-child { border-bottom: 0; }
.proof-list li .icon { margin-top: .22rem; color: var(--good); }
.proof-list li.bad .icon { color: var(--bad); }

/* Floating Undo Toast */
.toast { position: fixed; right: 1.5rem; bottom: 1.5rem; z-index: 40; display: flex; align-items: center; gap: .65rem; max-width: min(32rem, calc(100vw - 2rem)); padding: .7rem .85rem .7rem 1rem; border-radius: 10px; background: light-dark(#182026, #232a32); color: #f5f7fa; box-shadow: 0 10px 30px rgb(0 0 0 / 24%); border: 1px solid rgb(255 255 255 / 12%); font-size: .9rem; }
.toast.error { background: light-dark(#7f1d1d, #4c1717); }
.toast-text { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.toast-undo { background: rgb(255 255 255 / 14%); border-color: rgb(255 255 255 / 22%); color: #ffffff; padding: .3rem .65rem; font-size: .84rem; }
.toast-undo:hover, button.toast-undo:hover:enabled { background: rgb(255 255 255 / 24%); border-color: rgb(255 255 255 / 35%); color: #ffffff; }
.toast-close { color: rgb(255 255 255 / 70%); width: 1.8rem; height: 1.8rem; }
.toast-close:hover, button.toast-close:hover:enabled { color: #ffffff; background: rgb(255 255 255 / 14%); border-color: transparent; }

/* Keyboard Shortcut Footer */
.keys-footer { display: flex; flex-wrap: wrap; gap: .8rem 1.25rem; padding: 1.75rem .5rem 0; font-size: .8rem; color: var(--soft); opacity: .82; }
kbd { font: .75rem ui-monospace, monospace; border: 1px solid var(--line); padding: .1rem .34rem; border-radius: 5px; background: var(--raised); color: var(--ink); }

/* Desktop hover-reveal for row actions: quiet by default, crisp on hover/focus/selection */
@media (hover: hover) and (min-width: 801px) {
  .wait .row-actions,
  .failure-row .row-actions,
  .agent-row .row-actions,
  .ship-row .park-btn { opacity: .45; transition: opacity .12s ease; }
  .wait:is(:hover, :focus-within, .selected) > .row-actions,
  .failure-row:is(:hover, :focus-within, .selected) > .row-actions,
  .agent-row:is(:hover, :focus-within, .selected) > .row-actions,
  .ship-row:is(:hover, :focus-within, .selected) .park-btn { opacity: 1; }
}

/* Shared styles for Sync, Ship Diff & Activity pages (until PR 2 migrates them) */
.sync { max-width: 74rem; margin: auto; font-variant-numeric: tabular-nums; }
.sync-actions { gap: .6rem; flex-wrap: wrap; }
.sync .coverage { margin: 1rem 0 2rem; }
.sync strong { font-size: 1.75rem; letter-spacing: -.04em; }
.sync progress { width: 100%; display: block; height: 1.1rem; margin: .6rem 0; accent-color: var(--act); }
.sync .panels { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 27rem), 1fr)); gap: 2rem; }
.sync section { margin: 0; }
.sync dl { display: grid; grid-template-columns: minmax(0, 2fr) minmax(0, 3fr); margin: .5rem 0; }
.sync dt, .sync dd { margin: 0; padding: .55rem; border-bottom: 1px solid var(--line); }
.sync dd { text-align: right; font-weight: 550; }
dl { display: grid; grid-template-columns: auto 1fr; gap: .65rem 1rem; font-size: .9rem; margin-bottom: 1.4rem; }
dt { color: var(--soft); }
dd { margin: 0; }
summary { cursor: pointer; padding: .65rem .5rem; font-size: .88rem; font-weight: 550; color: var(--soft); }
summary:hover { color: var(--ink); }
.all { margin-top: 1rem; }
#layers a { display: inline-block; padding: .35rem .6rem; border-radius: 6px; font-size: .85rem; font-weight: 600; color: var(--act); background: color-mix(in srgb, var(--act) 9%, var(--page)); text-decoration: none; }
#layers, .merge-actions { display: flex; align-items: center; gap: .55rem; flex-wrap: wrap; }
#layers:not(:empty) { margin: .8rem 0; }
#layers a:hover { text-decoration: underline; }
#layers a[aria-current] { background: var(--act); color: var(--act-ink); }
#merge .note:empty { display: none; }
#merge { margin-block: .9rem; }
.merge-actions button { min-height: 2.5rem; padding-inline: 1rem; }
.merge-actions p { width: 100%; font-weight: 550; }
.change { max-width: 80rem; margin: auto; }
.change h1 { margin: 2rem 0 .75rem; font-size: clamp(1.4rem, 3vw, 2rem); }
.change .links { display: flex; flex-wrap: wrap; gap: 1rem; align-items: center; }
.change .links a { flex: none; }
.change .plus { color: var(--good); }
#checks progress { display: block; width: min(100%, 26rem); height: .85rem; margin-top: .45rem; accent-color: var(--good); }
#checks progress.pending { accent-color: light-dark(#ac6900, #f0c168); }
#checks progress.failed { accent-color: var(--bad); }
.change article { margin-bottom: 2rem; }
.change article section { max-width: 54rem; margin: 1.4rem auto; }
.change article h3 { margin: 0 0 .4rem; font-size: 1.1rem; }
.change section p { white-space: pre-wrap; line-height: 1.65; }
.change .decision { border-left: 3px solid var(--act); background: var(--raised); padding: 1rem; border-radius: 0 8px 8px 0; }
.tour > ol { list-style: none; padding: 0; }
.tour > ol > li { margin-top: 1rem; padding: 1.25rem; border: 1px solid var(--line); border-radius: 10px; }
.tour small { color: var(--act); }
.tour .location { display: block; margin: 1rem 0 .4rem; font-size: .92rem; }
.tour .note { margin-bottom: 0; }
.tour .note > p, .tour .note > .prose > p:only-child { display: inline; }
.tour .note > .prose:has(> p:only-child) { display: inline; }
.tour-note { display: flex; align-items: baseline; gap: .75rem; margin: .75rem 0; }
.tour-note button { flex: none; color: var(--act); }
.tour-note p { margin: 0; }
.excerpt pre > span::before { content: attr(data-number); display: inline-block; min-width: 8ch; text-align: right; margin-right: 1em; color: var(--soft); }
.excerpt pre > span[data-notes]::before { content: attr(data-notes) " · " attr(data-number); color: var(--act); font-weight: bold; }
.change .excerpt .annotated { background: light-dark(#e8eaff, #393658); }
.change .prose { min-width: 0; overflow-wrap: anywhere; line-height: 1.65; }
.change .prose p { white-space: normal; }
.prose ul { list-style: disc; padding-left: 1.5rem; }
.prose > * + * { margin-top: .7rem; }
.prose h4 { margin-bottom: .3rem; }
.prose table { display: block; overflow-x: auto; border-collapse: collapse; }
.prose th, .prose td { border: 1px solid var(--line); padding: .5rem .75rem; text-align: left; }
.prose blockquote { margin: 1rem 0; padding-left: 1rem; border-left: 3px solid var(--act); }
.prose code { background: var(--raised); padding: .12rem .28rem; border-radius: .25rem; }
.change .prose pre { padding: .85rem; }
.prose img { display: block; max-width: 100%; margin: 1rem auto; }
.excerpt { color: var(--soft); }
.excerpt pre { color: var(--ink); margin-bottom: .6rem; }
.focus-line { box-shadow: inset 3px 0 var(--act); }
.diff h2 { justify-content: space-between; gap: 1rem; }
.diff h2 a { text-transform: none; letter-spacing: normal; }
.diff summary { position: sticky; top: 0; background: var(--page); }
.diff details { border-top: 1px solid var(--line); }
.diff p { color: var(--soft); padding: .75rem 0; }
.change pre { margin: 0 0 1rem; overflow: auto; tab-size: 4; font: 13.5px/1.55 ui-monospace, monospace; background: var(--raised); }
.change pre > span { display: block; padding: 0 .75rem; width: max-content; min-width: 100%; }
.token:is(.keyword, .atrule, .tag, .important, .selector) { color: light-dark(#98203c, #ff98a0); }
.token:is(.string, .char, .attr-value, .url, .regex, .template-string) { color: light-dark(#084670, #a0d8ff); }
.token:is(.function, .class-name, .builtin, .macro, .title) { color: light-dark(#6632aa, #d7b6ff); }
.token:is(.number, .boolean, .constant, .property, .attr-name, .key, .symbol) { color: light-dark(#064eaa, #83c8ff); }
.token:is(.variable, .decorator, .annotation) { color: light-dark(#844000, #ffbf80); }
.token:is(.comment, .prolog, .doctype) { color: light-dark(#525c67, #b3becb); }
.change .addition { background: light-dark(#d9fbe3, #123c29); }
.change .deletion { background: light-dark(#ffe3e3, #50232b); }
.diff .hunk { color: var(--act); background: light-dark(#e8eaff, #282846); }
.links, .filters { display: flex; flex-wrap: wrap; gap: .6rem; align-items: center; }
.links a { flex: auto; }
.filters { margin-bottom: 1rem; align-items: end; }
.filters label { display: grid; gap: .25rem; font-weight: 550; font-size: .86rem; }
.filters input { font-weight: 400; width: 100%; }
.more-filters { flex: 1 0 100%; min-width: 0; }
.more-filters summary { cursor: pointer; font-weight: 550; font-size: .88rem; }
.more-filters > div { display: flex; flex-wrap: wrap; gap: .6rem; }
.filters label:first-child { flex: 1 1 15rem; }
.filters select { font: inherit; background: var(--page); color: var(--ink); padding: .48rem; border: 1px solid var(--line); border-radius: 7px; }
.views, #saved-views, #save-view { display: flex; flex-wrap: wrap; align-items: center; gap: .5rem; }
.views { border-top: 1px solid var(--line); padding: .8rem 0; }
#saved-views > span { display: inline-flex; align-items: center; background: var(--raised); border-radius: 6px; max-width: 100%; }
#saved-views a { padding-inline: .7rem .2rem; font-size: .88rem; }
#saved-views button { padding: .2rem .6rem; color: var(--soft); font-size: 1.1rem; background: transparent; border-color: transparent; }
#save-view { font-size: .86rem; color: var(--soft); }
#view-feedback:empty { display: none; }
.activity .buttons { gap: .6rem; flex-wrap: wrap; }
.activity .buttons:has(#activity-show:not([hidden])) { position: sticky; top: 0; z-index: 1; background: var(--page); }
.activity .row { grid-template-columns: minmax(0,1fr) auto; padding-block: .85rem; }
.filters .unread-only { display: flex; align-items: center; gap: .4rem; }
.filters .unread-only input { width: auto; margin: 0; }
.unread-dot { color: var(--act); font-size: .8em; }
.read-activity button { font-size: .84rem; }
:not(.activity-actions) > .read-activity { margin-block: .65rem; }
.activity .activity-preview-button { display: none; font-size: .84rem; }
.activity-ready .activity .activity-preview-button { display: inline-block; }
.activity .row:has(.title:focus) { box-shadow: inset .2rem 0 var(--act); background: var(--raised); }
.activity .row .title:focus { outline-offset: 3px; }
#activity-preview { background: var(--page); color: var(--ink); border: 1px solid var(--line); border-radius: .8rem; width: min(35rem, 85vw); overflow-wrap: anywhere; }
#activity-preview::backdrop { background: #0007; }
#activity-preview form { float: right; margin-left: .7rem; }
#activity-preview h3 { font-size: .95rem; color: var(--soft); }
#activity-preview p { white-space: pre-wrap; }
.activity .row .activity-actions { grid-area: 1 / 2 / 3 / 3; display: flex; flex-wrap: wrap; align-items: center; gap: .6rem; font-variant-numeric: tabular-nums; }
.activity .kind { grid-area: auto; font-weight: 600; }
.activity .closed { color: var(--soft); }

@media (max-width: 600px) {
  #save-view label { flex-basis: 100%; }
  #view-name { flex: 1; min-width: 0; }
  .activity .row .activity-actions { grid-area: 3 / 1; justify-content: space-between; }
  .activity .row { grid-template-columns: 1fr; }
  .filters label { flex: 1 1 10rem; min-width: 0; }
  .filters input, .filters select { min-width: 0; width: 100%; }
  .filters button { flex: 1 0 100%; }
}
@media (max-width: 800px) {
  .top { flex-wrap: wrap; gap: 0; padding-top: .65rem; }
  nav { order: 3; width: 100%; justify-content: space-between; gap: .15rem; margin: 0; overflow-x: auto; }
  nav a { padding: .72rem .45rem; gap: .3rem; font-size: .84rem; }
  .bar { align-items: stretch; flex-direction: column; padding: .95rem 0 .85rem; gap: .75rem; }
  .search-box { width: 100%; }
  .row { grid-template-columns: minmax(0, 1fr); padding: .75rem .45rem; }
  .row-actions, .ship-end { grid-area: 4 / 1; margin-top: .5rem; justify-self: start; flex-wrap: wrap; }
  .row button, .row .btn { min-height: 2.35rem; }
  .keys-footer { display: none; }
  .toast { left: 1rem; right: 1rem; bottom: 1rem; }
}
`;
