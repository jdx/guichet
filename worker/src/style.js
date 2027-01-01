export const STYLE = `
:root {
  color-scheme: light dark;
  --page: light-dark(#ffffff, #121518);
  --raised: light-dark(#f6f7f9, #191d21);
  --ink: light-dark(#182026, #e4e9ec);
  --soft: light-dark(#5c6873, #96a3ad);
  --line: light-dark(#e7e9ee, #262c32);
  --act: light-dark(#4543b5, #b7b5ff);
  --act-ink: light-dark(#ffffff, #0d1b29);
  --doubt: light-dark(#7a4b00, #f0c168);
  --doubt-bg: light-dark(#fff3d6, #30260f);
  --good: light-dark(#176536, #93e5a5);
  --bad: light-dark(#ae2121, #ff9389);
  font: 14px/1.45 system-ui, sans-serif;
  -webkit-text-size-adjust: 100%;
  /* live.js keeps the place itself, because Safari doesn't. */
  overflow-anchor: none;
}
* { box-sizing: border-box; }
[hidden] { display: none !important; }
body { margin: 0; background: var(--page); color: var(--ink); overflow-wrap: anywhere; }
a { color: var(--act); text-underline-offset: .18em; }
:focus-visible { outline: 2px solid var(--act); outline-offset: 2px; border-radius: 4px; }
h1, h2, p, ul { margin: 0; padding: 0; }
ul { list-style: none; }
.wrap { max-width: 60rem; margin: auto; padding: 0 clamp(1rem, 3vw, 2rem) 3rem; }
.wrap:has(.change) { max-width: 78rem; }
.wrap:has(.sync) { max-width: 72rem; }
.wrap:has(.activity) { max-width: 68rem; }
.sync { max-width: 72rem; margin: auto; font-variant-numeric: tabular-nums; }
.sync-actions { gap: .6rem; flex-wrap: wrap; }
.sync .coverage { margin: 1rem 0 2rem; }
.sync strong { font-size: 1.7rem; letter-spacing: -.04em; }
.sync progress { width: 100%; display: block; height: 1.1rem; margin: .6rem 0; accent-color: var(--act); }
.sync .panels { display: grid; grid-template-columns: repeat(auto-fit, minmax(min(100%, 27rem), 1fr)); gap: 2rem; }
.sync section { margin: 0; }
.sync dl { display: grid; grid-template-columns: minmax(0, 2fr) minmax(0, 3fr); margin: .5rem 0; }
.sync dt, .sync dd { margin: 0; padding: .5rem; border-bottom: 1px solid var(--line); }
.sync dd { text-align: right; font-weight: 550; }
.top, nav, nav a, .bar, .does, .buttons, .ship-end { display: flex; align-items: center; }
.top, .bar { justify-content: space-between; gap: 1rem; }
.top { border-bottom: 1px solid var(--line); }
.top b { font-size: 1.15rem; letter-spacing: -.04em; display: flex; align-items: center; gap: .5rem; }
.brand-mark { width: 1.3rem; height: 1.3rem; flex: none; fill: light-dark(#1b1158, #c3c0ff); }
.brand-mark rect { fill: light-dark(#ff4c0a, #ff7842); }
nav { gap: 1.35rem; margin: 0 auto 0 1.75rem; }
nav a { gap: .38rem; color: var(--soft); padding: .85rem 0; font-size: .88rem; font-weight: 550; text-decoration: none; border-bottom: 2px solid transparent; transition: color .12s ease; }
nav span { font-size: .74rem; font-weight: 500; color: var(--soft); font-variant-numeric: tabular-nums; }
nav a[aria-current], nav a:hover { color: var(--ink); }
nav a[aria-current] { border-color: var(--act); }
#state, .meta, .note, footer, #proof summary { color: var(--soft); font-size: .8rem; }
#state { font-size: .76rem; white-space: nowrap; font-variant-numeric: tabular-nums; }
#state.old { visibility: hidden; }
.bar { padding: 1.15rem 0 1.3rem; }
h1, h3 { font-size: 1.2rem; line-height: 1.35; letter-spacing: -.025em; font-weight: 600; }
#page:has(#lists) #headline { font-size: .86rem; font-weight: 450; line-height: 1.5; letter-spacing: -.005em; color: var(--soft); }
#page:has(#lists) #headline a { color: var(--ink); font-weight: 500; }
h1 a, .title, .day a { color: inherit; text-decoration: none; }
h1 a:hover, .title:hover, .day a:hover { color: var(--act); text-decoration: underline; }
h2, small { font-size: .72rem; text-transform: uppercase; letter-spacing: .07em; color: var(--soft); font-weight: 600; }
h2 { display: flex; align-items: baseline; gap: .45rem; padding: 0 .5rem .45rem; border-bottom: 1px solid var(--line); }
h2 .count { font-weight: 500; opacity: .7; font-variant-numeric: tabular-nums; }
#stuck, .bad { color: var(--bad); }
#inbox, #ship, #agents { scroll-margin-top: 100vh; }
#stuck, #ci, #ready, #waiting, #security, #deployments { scroll-margin-top: 1rem; }
section + section { margin-top: 2rem; }
.note, .buttons { margin: .65rem 0; }
.activity .buttons { gap: .6rem; flex-wrap: wrap; }
.activity .buttons:has(#activity-show:not([hidden])) { position: sticky; top: 0; z-index: 1; background: var(--page); }
.doubt { background: var(--doubt-bg); color: var(--doubt); padding: .85rem 1rem; margin-top: .75rem; border-radius: 6px; font-size: .88rem; }
.doubt a { color: inherit; }
summary { cursor: pointer; padding: .6rem .5rem; font-size: .82rem; font-weight: 550; color: var(--soft); }
summary:hover { color: var(--ink); }
.day li, .row { padding: .6rem .5rem; border-bottom: 1px solid var(--line); transition: background .12s ease; }
button, .button, input { font: inherit; font-size: .8rem; padding: .34rem .65rem; border-radius: 6px; border: 1px solid var(--line); background: var(--page); color: var(--ink); }
button, .button { cursor: pointer; text-decoration: none; font-weight: 550; display: inline-flex; justify-content: center; align-items: center; }
button:hover:enabled, .button:hover { border-color: var(--act); }
button:disabled { opacity: .65; cursor: default; }
.main { background: var(--act); border-color: var(--act); color: var(--act-ink); }
.all { margin-top: 1rem; }
#filter { width: 14rem; max-width: 100%; background: var(--raised); border-color: transparent; flex-shrink: 0; }
#filter:hover, #filter:focus { border-color: var(--line); background: var(--page); }
.row, :is(#rest, #hidden, #done, #ignored, #ignored-repositories, #unseen, #work) li { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; column-gap: 1rem; row-gap: .15rem; }
.title, :is(#done, #ignored, #ignored-repositories, #unseen, #work) li > a { font-weight: 550; grid-area: 1 / 1; }
.row .meta, :is(#rest, #hidden, #done, #ignored, #ignored-repositories, #unseen, #work) .meta { grid-area: 2 / 1; }
:is(#done, #ignored, #ignored-repositories, #unseen, #work) li br { display: none; }
.does, .ship-end, .row > .button, .row > form, :is(#done, #ignored, #ignored-repositories, #unseen) li > form { grid-area: 1 / 2 / 3 / 3; gap: .35rem; }
.does form + form button, :is(#ship, #rest) .ship-end form button { background: transparent; border-color: transparent; color: var(--soft); }
.does form + form button:hover:enabled, :is(#ship, #rest) .ship-end form button:hover:enabled { background: var(--raised); border-color: var(--line); color: var(--ink); }
.kind { color: var(--ink); font-weight: 500; }
.reports .kind { color: var(--bad); font-weight: 600; }
.said { grid-column: 1 / 2; margin-top: .2rem; font-size: .82rem; color: var(--soft); quotes: none; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 1; overflow: hidden; }
.empty { padding: 3rem 1rem; text-align: center; color: var(--soft); }
#filter, footer { display: none; }
.enhanced #filter, .enhanced footer { display: block; }
.enhanced :is(.row, #rest li, #hidden li, #work li):hover { background: var(--raised); }
.enhanced .selected { background: color-mix(in srgb, var(--act) 7%, var(--page)); box-shadow: inset 2px 0 var(--act); }
.enhanced #work > summary, .filtering :is(.all, .all + p, .empty:not(#no-results)) { display: none; }
.filtering section:not(:has(.row:not([hidden]))), .filtering details:not(:has(:is(.row, li):not([hidden]))) { display: none; }
#inbox:has(~ .fold:not([hidden])), #ship:has(~ .fold:not([hidden])) { margin-bottom: 1.25rem; }
#lists > .fold { border-bottom: 1px solid var(--line); }
#lists .fold > .note { padding: 0 .5rem; }
h3 { margin: .65rem 0 1rem; }
dl { display: grid; grid-template-columns: auto 1fr; gap: .65rem 1rem; font-size: .84rem; margin-bottom: 1.4rem; }
dt { color: var(--soft); }
dd { margin: 0; }
.github { display: inline-flex; align-items: center; justify-content: center; width: 2rem; height: 2rem; color: var(--soft); opacity: .65; border-radius: 6px; transition: opacity .12s ease, background .12s ease; }
.github:hover { opacity: 1; color: var(--ink); background: var(--line); }
:is(#ship, #rest, #hidden) :is(.row, li) { position: relative; cursor: pointer; }
:is(#ship, #rest, #hidden) .title::after { content: ""; position: absolute; inset: 0; }
:is(#ship, #rest, #hidden) .ship-end { pointer-events: none; }
:is(#ship, #rest, #hidden) :is(.github, .button, form) { pointer-events: auto; position: relative; z-index: 1; }
.layer, .report-tag { display: inline-block; padding: .04rem .4rem; margin-left: .35rem; border-radius: 4px; font-size: .73rem; font-weight: 550; color: var(--soft); background: var(--raised); border: 1px solid var(--line); font-variant-numeric: tabular-nums; vertical-align: .02em; }
.report-tag.outdated { color: var(--bad); border-color: color-mix(in srgb, var(--bad) 25%, transparent); background: color-mix(in srgb, var(--bad) 7%, var(--page)); }
:is(#ship, #rest, #hidden) :is(.row, li):has(.layer) { border-inline-start: 2px solid color-mix(in srgb, var(--act) 55%, transparent); }
#layers a { display: inline-block; padding: .3rem .55rem; border-radius: 5px; font-size: .8rem; font-weight: 600; color: var(--act); background: color-mix(in srgb, var(--act) 9%, var(--page)); text-decoration: none; }
#layers, .merge-actions { display: flex; align-items: center; gap: .55rem; flex-wrap: wrap; }
#layers:not(:empty) { margin: .8rem 0; }
#layers a:hover { text-decoration: underline; }
#layers a[aria-current] { background: var(--act); color: var(--act-ink); }
#merge .note:empty { display: none; }
#merge { margin-block: .9rem; }
.merge-actions button { min-height: 2.45rem; padding-inline: 1rem; }
.merge-actions p { width: 100%; font-weight: 550; }
.change { max-width: 78rem; margin: auto; }
.change h1 { margin: 2rem 0 .75rem; font-size: clamp(1.35rem, 3vw, 2rem); }
.change .links { gap: 1rem; }
.change .links a { flex: none; }
.change .plus { color: var(--good); }
.check-badge { display: inline-flex; align-items: center; gap: .25rem; padding: .1rem .45rem; border-radius: 5px; background: color-mix(in srgb, currentColor 8%, var(--page)); font-size: .76rem; font-weight: 550; font-variant-numeric: tabular-nums; white-space: nowrap; }
.check-badge b { font-size: .85rem; line-height: 1; }
.check-badge.passed { color: var(--good); }
.check-badge.pending { color: var(--doubt); }
.check-badge.failed { color: var(--bad); }
#checks progress { display: block; width: min(100%, 26rem); height: .85rem; margin-top: .45rem; accent-color: var(--good); }
#checks progress.pending { accent-color: light-dark(#ac6900, #f0c168); }
#checks progress.failed { accent-color: var(--bad); }
.change article { margin-bottom: 2rem; }
.change article section { max-width: 52rem; margin: 1.4rem auto; }
.change article h3 { margin: 0 0 .4rem; font-size: 1.05rem; }
.change section p { white-space: pre-wrap; line-height: 1.65; }
.change .decision { border-left: 3px solid var(--act); background: var(--raised); padding: 1rem; }
.tour > ol { list-style: none; padding: 0; }
.tour > ol > li { margin-top: 1rem; padding: 1.25rem; border: 1px solid var(--line); border-radius: 10px; }
.tour small { color: var(--act); }
.tour .location { display: block; margin: 1rem 0 .4rem; font-size: .9rem; }
.tour .note { margin-bottom: 0; }
.tour .note > p, .tour .note > .prose > p:only-child { display: inline; }
.tour .note > .prose:has(> p:only-child) { display: inline; }
.tour-note { display: flex; align-items: baseline; gap: .75rem; margin: .75rem 0; }
.tour-note button { flex: none; color: var(--act); }
.tour-note p { margin: 0; }
.excerpt pre > span::before { content: attr(data-number); display: inline-block; min-width: 8ch; text-align: right; margin-right: 1em; color: var(--soft); }
.excerpt pre > span[data-notes]::before { content: attr(data-notes) " · " attr(data-number); color: var(--act); font-weight: bold; }
.change .excerpt .annotated { background: light-dark(#e8eaff, #393658); }
.change .prose { min-width: 0; overflow-wrap: anywhere; line-height: 1.6; }
.change .prose p { white-space: normal; }
.prose ul { list-style: disc; padding-left: 1.5rem; }
.prose > * + * { margin-top: .7rem; }
.prose h4 { margin-bottom: .3rem; }
.prose table { display: block; overflow-x: auto; border-collapse: collapse; }
.prose th, .prose td { border: 1px solid var(--line); padding: .45rem .7rem; text-align: left; }
.prose blockquote { margin: 1rem 0; padding-left: 1rem; border-left: 3px solid var(--act); }
.prose code { background: var(--raised); padding: .1rem .25rem; border-radius: .25rem; }
.change .prose pre { padding: .8rem; }
.prose img { display: block; max-width: 100%; margin: 1rem auto; }
.excerpt { color: var(--soft); }
.excerpt pre { color: var(--ink); margin-bottom: .6rem; }
.focus-line { box-shadow: inset 3px 0 var(--act); }
.diff h2 { justify-content: space-between; gap: 1rem; }
.diff h2 a { text-transform: none; letter-spacing: normal; }
.diff summary { position: sticky; top: 0; background: var(--page); }
.diff details { border-top: 1px solid var(--line); }
.diff p { color: var(--soft); padding: .75rem 0; }
.change pre { margin: 0 0 1rem; overflow: auto; tab-size: 4; font: 13px/1.55 ui-monospace, monospace; background: var(--raised); }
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
#proof { margin: 2.25rem 0 .75rem; border-top: 1px solid var(--line); }
#proof summary { font-weight: 500; font-size: .78rem; }
footer { padding: .35rem .5rem 0; font-size: .75rem; opacity: .75; }
kbd { font: .72rem ui-monospace, monospace; border: 1px solid var(--line); padding: .08rem .28rem; border-radius: 4px; background: var(--raised); }
.links, .filters { display: flex; flex-wrap: wrap; gap: .6rem; align-items: center; }
.links a { flex: auto; }
.filters { margin-bottom: 1rem; align-items: end; }
.filters label { display: grid; gap: .25rem; font-weight: 550; font-size: .82rem; }
.filters input { font-weight: 400; width: 100%; }
.more-filters { flex: 1 0 100%; min-width: 0; }
.more-filters summary { cursor: pointer; font-weight: 550; font-size: .85rem; }
.more-filters > div { display: flex; flex-wrap: wrap; gap: .6rem; }
.filters label:first-child { flex: 1 1 15rem; }
.filters select { font: inherit; background: var(--page); color: var(--ink); padding: .45rem; border: 1px solid var(--line); border-radius: 6px; }
.views, #saved-views, #save-view { display: flex; flex-wrap: wrap; align-items: center; gap: .5rem; }
.views { border-top: 1px solid var(--line); padding: .8rem 0; }
#saved-views > span { display: inline-flex; align-items: center; background: var(--raised); border-radius: 6px; max-width: 100%; }
#saved-views a { padding-inline: .7rem .2rem; font-size: .85rem; }
#saved-views button { padding: .2rem .6rem; color: var(--soft); font-size: 1.1rem; background: transparent; border-color: transparent; }
#save-view { font-size: .82rem; color: var(--soft); }
#view-feedback:empty { display: none; }
.activity .row { grid-template-columns: minmax(0,1fr) auto; padding-block: .85rem; }
.filters .unread-only { display: flex; align-items: center; gap: .4rem; }
.filters .unread-only input { width: auto; margin: 0; }
.unread-dot { color: var(--act); font-size: .8em; }
.read-activity button { font-size: .8rem; }
:not(.activity-actions) > .read-activity { margin-block: .65rem; }
.activity .activity-preview-button { display: none; font-size: .8rem; }
.activity-ready .activity .activity-preview-button { display: inline-block; }
.activity .row:has(.title:focus) { box-shadow: inset .2rem 0 var(--act); background: var(--raised); }
.activity .row .title:focus { outline-offset: 3px; }
#activity-preview { background: var(--page); color: var(--ink); border: 1px solid var(--line); border-radius: .8rem; width: min(35rem, 85vw); overflow-wrap: anywhere; }
#activity-preview::backdrop { background: #0007; }
#activity-preview form { float: right; margin-left: .7rem; }
#activity-preview h3 { font-size: .9rem; color: var(--soft); }
#activity-preview p { white-space: pre-wrap; }
.activity .row:hover { background: var(--raised); }
.activity .row .activity-actions { grid-area: 1 / 2 / 3 / 3; display: flex; flex-wrap: wrap; align-items: center; gap: .6rem; font-variant-numeric: tabular-nums; }
.activity .kind { grid-area: auto; font-weight: 600; }
.activity .closed { color: var(--soft); }
@media (hover: hover) and (min-width: 801px) {
  .wait .does, :is(#ship, #rest) .ship-end > form { opacity: 0; pointer-events: none; transition: opacity .12s ease; }
  .wait:is(:hover, :focus-within, .selected) > .does,
  :is(#ship, #rest) :is(.row, li):is(:hover, :focus-within, .selected) .ship-end > form { opacity: 1; pointer-events: auto; }
}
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
  nav { order: 3; width: 100%; justify-content: space-between; gap: .35rem; margin: 0; overflow-x: auto; }
  nav a { padding: .7rem 0; gap: .25rem; font-size: .8rem; white-space: nowrap; }
  .bar { align-items: stretch; flex-direction: column; padding: .9rem 0 1rem; gap: .65rem; }
  #filter { width: 100%; }
  .row, :is(#rest, #hidden, #done, #ignored, #ignored-repositories, #unseen) li { grid-template-columns: minmax(0, 1fr); padding: .65rem .35rem; }
  .does, .ship-end, .row > .button, .row > form, :is(#done, #ignored, #ignored-repositories, #unseen) li > form { grid-area: 4 / 1; margin-top: .45rem; justify-self: start; flex-wrap: wrap; }
  .row button, .row .button { min-height: 2.2rem; }
  .enhanced footer { display: none; }
}
`;
