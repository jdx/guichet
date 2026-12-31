// How guichet's page looks. One blue for what can be tapped, yellow for doubt, red for what
// is broken, and no other colors.

export const STYLE = `
:root {
  color-scheme: light dark;
  --page: light-dark(#f7f9fa, #121518);
  --raised: light-dark(#ffffff, #1a1e22);
  --ink: light-dark(#182026, #e4e9ec);
  --soft: light-dark(#56636d, #9ba8b1);
  --line: light-dark(#d6dde2, #2d343a);
  --act: light-dark(#0b57a4, #8fc1f5);
  --act-ink: light-dark(#ffffff, #0d1b29);
  --doubt: light-dark(#7a4b00, #f0c168);
  --doubt-bg: light-dark(#fff3d6, #30260f);
  --bad: light-dark(#ae2121, #ff9389);
  font: 16px/1.45 system-ui, sans-serif;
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
.wrap { max-width: 72rem; margin: 0 auto; padding: 0 1rem 3rem; }
.top { display: flex; justify-content: space-between; align-items: baseline; gap: 1rem; padding: .9rem 0; }
.top b { font-size: 1.05rem; flex: none; }
.top span { color: var(--soft); font-size: .875rem; text-align: right; }
.top .old { visibility: hidden; }
h1 { font-size: 1.6rem; line-height: 1.25; font-weight: 650; letter-spacing: -.012em; margin: .6rem 0 1.6rem; text-wrap: balance; }
h1 a { color: inherit; text-decoration-color: var(--act); text-decoration-thickness: 2px; }
h2 { font-size: 1.1rem; font-weight: 650; padding-bottom: .5rem; border-bottom: 2px solid var(--ink); scroll-margin-top: 1rem; }
section { margin-bottom: 2.25rem; }
.meta { color: var(--soft); font-size: .875rem; font-variant-numeric: tabular-nums; }
.note { color: var(--soft); font-size: .875rem; margin-top: .6rem; }
.bad { color: var(--bad); }
button, .button { font: inherit; font-weight: 600; min-height: 2.75rem; padding: .5rem 1rem; border-radius: 6px; border: 1px solid var(--line); background: var(--raised); color: var(--ink); cursor: pointer; text-decoration: none; display: inline-flex; align-items: center; justify-content: center; }
button:disabled { opacity: .55; cursor: default; }
.main { background: var(--act); border-color: var(--act); color: var(--act-ink); }
.buttons { display: flex; flex-wrap: wrap; gap: .5rem; margin: 1.25rem 0; }
.doubt { background: var(--doubt-bg); color: var(--doubt); border-radius: 8px; padding: .9rem 1rem; margin: .25rem 0 1.25rem; }
.doubt b { display: block; font-size: 1.05rem; }
.doubt a { color: inherit; }
.doubt p + p { margin-top: .4rem; }
summary { cursor: pointer; }
.fold > summary { padding: .85rem 0; color: var(--act); font-weight: 500; }
.day li { padding: .55rem 0; border-bottom: 1px solid var(--line); }

/* Rows: what it is, details below, and on the right what can be done. */
.row { border-bottom: 1px solid var(--line); display: grid; grid-template-columns: 1fr auto; gap: 0 .9rem; align-items: center; padding: .45rem 0 .7rem; }
.row .title { color: inherit; text-decoration: none; font-weight: 500; }
.row a.title:hover { text-decoration: underline; }
.row .meta { grid-area: 2 / 1 / 3 / 3; }
.row .button { grid-area: 1 / 2; }
.row .button, .row button { background: none; border-color: transparent; color: var(--act); padding: .5rem; margin: -.3rem -.5rem -.3rem 0; white-space: nowrap; }
.row .button:hover, .row button:hover:enabled { background: var(--raised); border-color: var(--line); }
.kind { font-size: .875rem; font-weight: 600; }
.wait { padding-top: .7rem; }
.wait .kind { grid-area: 1 / 1; }
.wait .title { grid-area: 2 / 1; }
.wait .meta { grid-area: 3 / 1 / 4 / 3; }
.wait .does { grid-area: 1 / 2 / 3 / 3; display: flex; gap: .9rem; }
.wait button { color: var(--soft); font-weight: 400; font-size: .925rem; }
.said { grid-area: 4 / 1 / 5 / 3; margin-top: .25rem; font-size: .925rem; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 3; overflow: hidden; }
.reports .title { grid-area: 2 / 1 / 3 / 3; }
.day form { margin-top: .3rem; }
.all { width: 100%; margin-top: 1rem; }

@media (min-width: 60rem) {
  .wrap { padding: 0 2rem 3rem; }
  h1 { font-size: 2rem; margin: 1rem 0 2rem; }
  .cols { display: grid; grid-template-columns: 1.15fr 1fr; grid-template-rows: auto 1fr; gap: 0 3.5rem; align-items: start; }
  .pulls { grid-area: 1 / 2 / 3 / 3; }
}
`;
