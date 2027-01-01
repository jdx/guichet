export const STYLE = `
:root {
  color-scheme: light dark;
  --page: light-dark(#ffffff, #121518);
  --raised: light-dark(#f6f7fa, #1a1e22);
  --ink: light-dark(#182026, #e4e9ec);
  --soft: light-dark(#56636d, #9ba8b1);
  --line: light-dark(#e4e6ec, #2d343a);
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
:focus-visible { outline: 3px solid var(--act); outline-offset: 2px; border-radius: 4px; }
h1, h2, p, ul { margin: 0; padding: 0; }
ul { list-style: none; }
.wrap { max-width: 96rem; margin: auto; padding: 0 3vw 2rem; }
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
.top, nav, nav a, .bar, .does, .buttons { display: flex; align-items: center; }
.top, .bar { justify-content: space-between; gap: 1rem; }
.top { border-bottom: 1px solid var(--line); }
.top b { font-size: 1.22rem; letter-spacing: -.05em; display: flex; align-items: center; gap: .55rem; }
.top b::before { content: ""; background: var(--act); width: 1.25rem; height: 1.25rem; border-radius: 50% 50% 50% 3px; box-shadow: inset 0 0 0 5px var(--act), inset 0 0 0 7px var(--page); }
nav { gap: 1.7rem; margin: 0 auto 0 2vw; }
nav a { gap: .45rem; color: var(--soft); padding: 1.1rem 0; font-weight: 600; text-decoration: none; border-bottom: 2px solid transparent; }
nav svg { width: 18px; fill: none; stroke: currentColor; stroke-width: 1.7; stroke-linejoin: round; stroke-linecap: round; }
nav span { font-size: .75rem; padding: .05rem .4rem; border-radius: 5px; background: var(--raised); }
nav a[aria-current], nav a:hover { color: var(--act); border-color: currentColor; }
#state, .meta, .note, footer, #proof summary { color: var(--soft); font-size: .8rem; }
#state.old { visibility: hidden; }
.bar { padding: 1.6rem 0; }
h1, h3 { font-size: 1.25rem; line-height: 1.35; letter-spacing: -.03em; font-weight: 630; }
h1 a, .title, .day a { color: inherit; text-decoration: none; }
h1 a:hover, .title:hover, .day a:hover { color: var(--act); text-decoration: underline; }
h2, small { font-size: .73rem; text-transform: uppercase; letter-spacing: .08em; color: var(--soft); font-weight: 650; }
h2 { padding: .6rem .8rem; border-block: 1px solid var(--line); background: var(--raised); }
#stuck, .bad { color: var(--bad); }
#inbox, #ship, #agents { scroll-margin-top: 100vh; }
#stuck, #ci, #ready, #waiting, #security, #deployments { scroll-margin-top: 1rem; }
section + section { margin-top: 1.6rem; }
.note, .buttons { margin: .65rem 0; }
.activity .buttons { gap: .6rem; flex-wrap: wrap; }
.activity .buttons:has(#activity-show:not([hidden])) { position: sticky; top: 0; z-index: 1; background: var(--page); }
.doubt { background: var(--doubt-bg); color: var(--doubt); padding: .9rem 1rem; margin-top: .75rem; border-radius: 6px; }
.doubt a { color: inherit; }
summary { cursor: pointer; padding: .9rem .6rem; font-weight: 550; }
.day li, .row { padding: .55rem .8rem; border-bottom: 1px solid var(--line); }
button, .button, input { font: inherit; font-size: .82rem; padding: .4rem .7rem; border-radius: 6px; border: 1px solid var(--line); background: var(--page); color: var(--ink); }
button, .button { cursor: pointer; text-decoration: none; font-weight: 550; display: inline-flex; justify-content: center; align-items: center; }
button:hover:enabled, .button:hover { border-color: var(--act); }
button:disabled { opacity: .65; cursor: default; }
.main { background: var(--act); border-color: var(--act); color: var(--act-ink); }
.all { margin-top: 1rem; }
.row, .day li:has(.inspect), :is(#rest, #hidden) li { display: grid; grid-template-columns: minmax(0, 1fr) auto auto; align-items: center; column-gap: .6rem; }
.title, .day li:has(.inspect) a { font-weight: 550; grid-area: 1 / 1; }
.row .meta, .day li:has(.inspect) .meta, :is(#rest, #hidden) .meta { grid-area: 2 / 1; }
.does, .row .button, .row > form, :is(#rest, #hidden) li > form { grid-area: 1 / 2 / 3 / 3; gap: .2rem; }
.does form + form button { background: transparent; border-color: transparent; color: var(--soft); }
.kind { grid-area: 1 / 2; color: var(--act); font-size: .76rem; }
.wait .does { grid-area: 1 / 3 / 3 / 4; }
.wait { grid-template-columns: minmax(0, 1fr) auto auto auto; }
.wait .meta { grid-column-end: 3; }
.reports .kind { color: var(--bad); }
.said { grid-column: 1 / -1; margin-top: .25rem; font-size: .85rem; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 3; overflow: hidden; }
.empty { padding: 3rem 1rem; text-align: center; color: var(--soft); }
.inspect, #filter, footer, li:has(.inspect) br { display: none; }
.enhanced #filter, .enhanced footer { display: block; }
.enhanced .inspect { display: flex; grid-area: 1 / -2 / 3 / -1; padding: 0; min-width: 2rem; min-height: 2rem; background: transparent; border-color: transparent; font-size: 1.3rem; color: var(--soft); }
.enhanced :is(.row, li):has(.inspect) { cursor: pointer; }
.enhanced :is(.row, li):has(.inspect):hover { background: var(--raised); }
.enhanced .selected { background: color-mix(in srgb, var(--act) 8%, var(--page)); box-shadow: inset 3px 0 var(--act); }
.enhanced :is([id^="more-"], #work, #rest) > summary, .filtering :is(.all, .all + p, .empty:not(#no-results)) { display: none; }
.filtering section:not(:has(.row:not([hidden]))), .filtering details:not(:has(:is(.row, li):not([hidden]))) { display: none; }
.enhanced #rest::before { content: "Other pull requests"; display: block; margin: 1.6rem .8rem .5rem; font-weight: 600; }
#detail { background: var(--raised); border: 1px solid var(--line); border-radius: 10px; padding: 1.35rem; }
#detail > small { color: var(--act); }
h3 { margin: .65rem 0 1rem; }
dl { display: grid; grid-template-columns: auto 1fr; gap: .65rem 1rem; font-size: .84rem; margin-bottom: 1.4rem; }
dt { color: var(--soft); }
dd { margin: 0; }
.github { display: inline-flex; align-items: center; justify-content: center; width: 2.5rem; height: 2.5rem; color: var(--soft); border-radius: 6px; }
.github:hover { color: var(--ink); background: var(--line); }
:is(#ship, #rest, #hidden) .inspect { display: none; }
:is(#ship, #rest, #hidden) .github { grid-area: 1 / -2 / 3 / -1; }
:is(#ship, #rest, #hidden) :is(.row, li) { position: relative; }
:is(#ship, #rest, #hidden) .title::after { content: ""; position: absolute; inset: 0; }
:is(#ship, #rest, #hidden) :is(.github, .button, form) { position: relative; }
.layer, .report-tag, #layers a { display: inline-block; padding: .16rem .5rem; border-radius: 5px; font-size: .8rem; font-weight: 600; color: var(--act); background: color-mix(in srgb, var(--act) 9%, var(--page)); }
.report-tag.outdated { color: var(--bad); background: color-mix(in srgb, var(--bad) 9%, var(--page)); }
.layer, .report-tag { margin-right: .35rem; font-variant-numeric: tabular-nums; }
:is(#ship, #rest, #hidden) :is(.row, li):has(.layer) { border-inline-start: 2px solid var(--act); }
#layers, .merge-actions { display: flex; align-items: center; gap: .55rem; flex-wrap: wrap; }
#layers:not(:empty) { margin: .8rem 0; }
#layers a { padding: .3rem .55rem; text-decoration: none; }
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
.check-badge { display: inline-flex; align-items: center; gap: .32rem; vertical-align: .05em; margin-right: .3rem; padding: .1rem .55rem; border-radius: 99px; background: color-mix(in srgb, currentColor 10%, var(--page)); font-size: .8rem; font-weight: 650; font-variant-numeric: tabular-nums; white-space: nowrap; }
.check-badge b { font-size: 1rem; line-height: 1; }
.check-badge.passed { color: var(--good); }
.check-badge.pending { color: var(--doubt); }
.check-badge.failed { color: var(--bad); }
:is(#checks, #detail) progress { display: block; width: min(100%, 26rem); height: .85rem; margin-top: .45rem; accent-color: var(--good); }
:is(#checks, #detail) progress.pending { accent-color: light-dark(#ac6900, #f0c168); }
:is(#checks, #detail) progress.failed { accent-color: var(--bad); }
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
.diff h2 { display: flex; justify-content: space-between; gap: 1rem; }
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
.preview { margin-top: 1.4rem; padding-top: 1rem; border-top: 1px dashed var(--line); color: var(--soft); }
.preview p { margin: .5rem 0; }
.preview button { margin-right: .4rem; }
#proof { margin: 2rem 0 1rem; border-block: 1px solid var(--line); }
kbd { font: .75rem monospace; border: 1px solid var(--line); padding: .1rem .3rem; border-radius: 4px; }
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
@media (max-width: 600px) {
  #save-view label { flex-basis: 100%; }
  #view-name { flex: 1; min-width: 0; }
  .activity .row .activity-actions { grid-area: 3 / 1; justify-content: space-between; }
  .activity .row { grid-template-columns: 1fr; }
  .filters label { flex: 1 1 10rem; min-width: 0; }
  .filters input, .filters select { min-width: 0; width: 100%; }
  .filters button { flex: 1 0 100%; }
}
@media (min-width: 801px) {
  .desk:has(#detail:not([hidden])) { display: grid; grid-template-columns: minmax(0, 1fr) clamp(18rem, 27vw, 25rem); align-items: start; gap: 2vw; }
  #detail { position: sticky; top: 1rem; max-height: calc(100vh - 2rem); overflow: auto; }
}
@media (max-width: 1050px) {
  .wait .kind { grid-area: 1 / 1; }
  .wait .title { grid-area: 2 / 1; }
  .wait .meta { grid-area: 3 / 1 / 4 / 4; }
  .wait .does { grid-area: 1 / 2 / 3 / 4; }
}
@media (max-width: 800px) {
  .top { flex-wrap: wrap; gap: 0; padding-top: .7rem; }
  nav { order: 3; width: 100%; justify-content: space-between; gap: .2rem; margin: 0; }
  nav a { padding: .8rem 0; gap: .25rem; font-size: .82rem; }
  .bar { align-items: stretch; flex-direction: column; padding: 1rem 0; }
  h1 { font-size: 1.05rem; }
  .row { padding: .65rem .25rem .65rem .6rem; column-gap: .25rem; }
  .wait .does, .row .button, .row > form, :is(#rest, #hidden) li > form { grid-area: 5 / 1 / 6 / -1; margin-top: .45rem; justify-self: start; }
  .row button, .row .button { min-height: 2.4rem; }
  .enhanced .inspect { min-width: 2.5rem; }
  .enhanced footer { display: none; }
  #detail { margin-top: 1rem; }
}
`;
