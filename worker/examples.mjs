// Made-up data for the page, in the shape of `Store::page`.

export const NOW = 1_800_000_000;
export const at = (seconds) => new Date(seconds * 1000).toISOString();
const MINUTE = 60;
const HOUR = 3600;
const DAY = 86400;

export function row(change = {}, status = {}) {
  return {
    report: JSON.stringify({
      status: {
        doubts: [],
        list: { at: at(NOW - 600), counted: 1853, saved: 1853 },
        saved: { arrivals: 4130, threads: 1901, subjects: 1899, unrecognized: 2, unlisted: 48 },
        gaps: [],
        first_check: at(NOW - DAY),
        comparison: { at: at(NOW - 2 * HOUR), missing: 0, late: 0, unread: 0 },
        ...status,
      },
      longest_without_check: 300,
      longest_without_list: 2700,
      longest_without_comparison: 43200,
    }),
    current: 1,
    last_check: NOW - 60,
    error: null,
    work: [],
    waiting: waiting([]),
    pulls: pulls({}),
    deploys: deploys([]),
    ...change,
  };
}

export const waiting = (items, change) => ({ items, behind: 0, total: null, failed: 0, unseen: [], security: [], ignored: [], ...change });
export const pulls = (change) => ({ ready: [], unreviewed: [], ci: [], stuck: [], parked: [], rest: [], searched: at(NOW - 60), partial: false, behind: 0, ...change });

export const deploys = (waiting, change) => ({ waiting, others: 0, failed: [], behind: 0, ...change });

export function deployment(id, change = {}) {
  const { repo = "example/widget", age = 12 * MINUTE, ...rest } = change;
  const run = `https://github.com/${repo}/actions/runs/${id}`;
  return {
    repo,
    workflow: "deploy-site",
    environment: "live",
    commit: "1a2b3c4d".repeat(5),
    pull: { number: 7, title: "Add a lever" },
    since: at(NOW - age),
    url: run,
    run,
    run_id: id,
    note: null,
    ...rest,
  };
}

export function item(id, change = {}) {
  const { repo = "example/widget", path = "issues", number = id, age = HOUR, ...rest } = change;
  return {
    id,
    repo_id: 5,
    done: false,
    name: `${repo}#${number}`,
    url: `https://github.com/${repo}/${path}/${number}`,
    title: `Example ${number}`,
    by: "someone",
    since: at(NOW - age),
    closed: false,
    answered: false,
    mine: false,
    ...rest,
  };
}

export function pull(number, change = {}) {
  const { repo = "example/widget", age = HOUR, below = [], ...rest } = change;
  const url = (number) => `https://github.com/${repo}/pull/${number}`;
  return {
    name: `${repo}#${number}`,
    url: url(number),
    title: `Example ${number}`,
    state: "ready",
    why: [],
    updated: at(NOW - age),
    approved: false,
    auto_merge: false,
    merges_itself: false,
    onto: null,
    size: { additions: 41, deletions: 9 },
    release: false,
    parked: null,
    below: below.map(([number, approved]) => ({ number, url: url(number), approved })),
    ...rest,
  };
}

export const SETTINGS = { APPROVALS: "https://approve.example example/widget example/gadget", DEPLOYMENTS: "https://releases.example" };

const DEPLOYMENTS = [
  deployment(501, { url: "https://releases.example/release?key=%5B1%5D" }),
  deployment(502, { repo: "example/gadget", workflow: "publish <docs>", environment: "docs", pull: null, age: 3 * HOUR }),
];

const WAITING = [
  item(1, { number: 2231, title: "Let a task name the tools it needs", by: "mira-okt", age: 3 * HOUR, text: "A task that needs a tool can't say so today, so it fails on a new machine until someone installs it by hand. I'd like a list of tools in the task itself. They would be installed right before the first run, and other tasks wouldn't see them. What I tried so far is a second task that installs them…" }),
  item(2, { number: 418, repo: "example/lathe", path: "discussions", title: "Is the checksum file trusted before the signature is checked?", by: "tobias-wren", age: 6 * HOUR }),
  item(3, { number: 97, repo: "example/gadget", title: "Cache isn't used on network drives", by: "sofie-lund", age: DAY, answered: true, text: "Tested on 3.7.2. It's <fixed>, thanks!" }),
  item(4, { number: 131, repo: "example/gadget", path: "pull", title: "Remove the old lock file format", by: "hb-renner", age: 2 * DAY, answered: true, mine: true }),
  item(5, { number: 52, repo: "example/sprocket", title: "Crash when the home folder is missing", by: "ana-reis", age: 4 * DAY, answered: true, closed: true }),
];
const READY = [
  pull(2236, { title: "fix(cache): keep entries when the clock goes backwards", age: 12 * MINUTE }),
  pull(2234, { title: "feat(run): show which task failed first", age: 40 * MINUTE, size: { additions: 1118, deletions: 32 } }),
  pull(141, { stack: { number: 72, position: 2, size: 2 }, repo: "example/gadget", title: "feat(store): read from a second copy", age: 55 * MINUTE, onto: "split", below: [[140, false]] }),
  pull(58, { repo: "example/sprocket", title: "fix(cli): say which file couldn't be read", age: 2 * HOUR }),
  pull(2230, { title: "chore: release 3.8.0", age: DAY, release: true, approved: true }),
];
const STUCK = [
  pull(409, { repo: "example/lathe", title: "test: run the slow tests on Windows too", age: 5 * HOUR, state: "settled", why: ["failed: test (windows-latest)"] }),
];
const PARKED = [
  pull(77, { repo: "example/sprocket", title: "Put the <plugin> where it is found", age: 6 * DAY, state: "settled", why: ["it has a conflict"], parked: at(NOW - 2 * DAY) }),
];
const CI = [
  pull(422, { stack: { number: 83, position: 1, size: 2 }, repo: "example/lathe", title: "docs: a page about versions", state: "settled", why: ["2 checks still running"] }),
  pull(423, { stack: { number: 83, position: 2, size: 2 }, repo: "example/lathe", title: "docs: link to the page about versions", state: "settled", why: ["it is on top of #422, where only CI is left"], onto: "versions", below: [[422, false]] }),
];
const REST = [
  pull(2240, { title: "feat: ask before a large download", state: "settling", why: ["reviewer is still reviewing"] }),
  pull(424, { repo: "example/lathe", title: "feat: start faster", state: "settled", why: ["it has a conflict", "2 checks still running"] }),
  pull(2241, { title: "fix: keep the order of tasks", state: "settled", why: ["1 check still running", "it merges by itself, because auto-merge is on"], auto_merge: true, merges_itself: true }),
  pull(140, { stack: { number: 72, position: 1, size: 2 }, repo: "example/gadget", title: "refactor(store): split reads from writes", state: "settled", why: ["merge stack #72 from #141"], age: 50 * MINUTE }),
];
const WORK = [
  { name: "example/widget#2229", url: "https://github.com/example/widget/issues/2229", by: { agent: "claude", session: "0b5c" }, since: at(NOW - 25 * MINUTE) },
  { name: "example/lathe#417", url: "https://github.com/example/lathe/pull/417", by: { agent: "codex", session: "" }, since: at(NOW - HOUR) },
];
const SECURITY = [
  { repo: "example/lathe", repo_id: 1, url: "https://github.com/example/lathe/security/advisories", count: 12, newest: at(NOW - 2 * DAY) },
  { repo: "example/widget", repo_id: 2, url: "https://github.com/example/widget/security/advisories", count: 1, newest: at(NOW - 9 * DAY) },
];
const REPORT = (n, change) => ({ repo: "example/widget", state: "triage", severity: "high", since: at(NOW - n * DAY), url: `https://github.com/example/widget/security/advisories/GHSA-aaaa-bbbb-000${n}`, ...change });
/** One repository was read, and the other wasn't. */
const ADVISORIES = { read: 1, at: at(NOW - 60), open: [REPORT(1, { state: "draft", severity: "low" }), REPORT(2, { severity: null }), REPORT(3), REPORT(4, { severity: "critical" })], unread: [{ ...SECURITY[0], why: "the app isn't installed on this repository" }] };
const UNSEEN = [{ id: 4, repo_id: 6, name: "example/private#4", url: "https://github.com/example/private/issues/4", title: "Something private", why: "it is private, and the app isn't installed there" }];
const IGNORED = [{ id: 70, name: "example/lathe#70", url: "https://github.com/example/lathe/issues/70", title: "Yet another <idea>", since: at(NOW - 3 * DAY) }];
const more = (list, n, change) => Array.from({ length: n }, (_, i) => ({ ...list[i % list.length], ...change(i) }));

/** Every state of the page. */
export const STATES = {
  normal: row({ deploys: deploys(DEPLOYMENTS, { others: 1 }), waiting: waiting(WAITING, { security: SECURITY, unseen: UNSEEN, ignored: IGNORED }), pulls: pulls({ ready: READY, ci: CI, stuck: STUCK, parked: PARKED, rest: REST }), work: WORK }),
  busy: row({
    waiting: waiting([{ ...WAITING[0], id: 99, done: true }, ...more(WAITING, 38, (i) => ({ id: 100 + i, since: at(NOW - (i + 1) * DAY) }))]),
    pulls: pulls({ ready: more(READY, 24, (i) => ({ name: `example/widget#${i + 1}`, url: `https://github.com/example/widget/pull/${i + 1}` })), stuck: STUCK, rest: REST }),
    work: WORK,
  }),
  reports: row({ work: WORK, waiting: waiting([], { security: SECURITY }), advisories: ADVISORIES }),
  empty: row({ work: WORK }),
  blind: row({ work: WORK, waiting: waiting([], { security: SECURITY, unseen: UNSEEN }) }),
  unsure: row({ last_check: NOW - 47 * MINUTE, error: "GitHub answered 503", waiting: waiting(WAITING), pulls: pulls({ ready: READY, stuck: STUCK }) }),
  unsureEmpty: row({ last_check: NOW - 47 * MINUTE, error: "GitHub answered 503" }),
  first: row({ waiting: waiting(WAITING.slice(0, 2), { behind: 1540, total: 1850 }), pulls: pulls({ ready: READY.slice(0, 3), behind: 12 }) }),
};
