// Tests of what the page data and HTML shells contain, without a Worker or a browser.

import assert from "node:assert/strict";
import { test } from "node:test";
import { NOW, SETTINGS, STATES, at, deployment, deploys, item, pull, pulls, row, waiting } from "./examples.mjs";
import { deploymentSite, previewSite, waitingDeployments } from "./src/deployments.js";
import { approvalPage, approveLink, doubts, holes, inbox, render, renderError, stuckHours, view } from "./src/page.js";
import { activity, preview } from "./src/activity.js";

const html = (row, settings = SETTINGS) => render(row, NOW, "America/Chicago", "n", settings);
const data = (row, settings = SETTINGS) => {
  const page = html(row, settings);
  const match = /<script id="initial-data" type="application\/json">(.*?)<\/script>/s.exec(page);
  assert.ok(match, "SPA shell embeds initial-data JSON");
  return JSON.parse(match[1]);
};
const titleText = (page) => /<title>(.*?) · guichet<\/title>/.exec(page)[1].replaceAll("&#39;", "'");
const headline = (page) => /<h1[^>]*>(.*?)<\/h1>/.exec(page)[1].replace(/<[^>]+>/g, "");
/** Every link, wherever it goes, so that an unexpected one is noticed. */
const links = (page) => [...page.matchAll(/href="([^"]*)"/g)].map(([, link]) => link);

test("checking repository access cannot look like an empty inbox", () => {
  const seen = data(row({ failures: null }));
  assert.equal(seen.failures, null);
  assert.ok(seen.doubt.reasons.some((r) => /Failed workflows are hidden/.test(r)));
  assert.equal(inbox(row({ failures: null }), "UTC", {}, NOW).failures, null);
  assert.equal(inbox(row({ failures: [] }), "UTC", {}, NOW).failures.count, 0);
  const failed = data(row({ failures: [{ run: 123, repo: "example/widget", attempt: 1, name: "Build", updated: NOW }] }));
  assert.equal(failed.failures.rows[0].runId, 123);
  assert.equal(failed.failures.rows[0].url, "https://github.com/example/widget/actions/runs/123/attempts/1");
  assert.doesNotMatch(seen.headline, /Nothing needs you/);
});

test("a fresh report without doubts is sure", () => {
  assert.deepEqual([doubts(row(), NOW), holes(row(), NOW)], [[], []]);
  const seen = data(row());
  assert.equal(seen.state, "Nothing missed, 1 min ago");
  assert.equal(seen.headline, "Nothing needs you");
  assert.equal(seen.doubt, null);
  assert.ok(seen.proof.facts.some((f) => /GitHub lists 1,853 threads, and all of them are saved/.test(f.text)));
  assert.ok(seen.proof.facts.some((f) => /No gaps since Jan 14, 2027/.test(f.text)));
});

test("the page never claims more than it knows", () => {
  const some = { waiting: waiting([item(7)]) };
  const cases = [
    [{ report: null }, {}, /hasn't read the list/],
    [{ last_check: NOW - 301, error: "<503>" }, {}, /last successful check was 5 min ago.*failed: <503>/],
    [{ last_check: null }, {}, /last successful check was never/],
    [{ current: 0 }, {}, /didn't get the result/],
    [{}, { list: { at: at(NOW - 2701), counted: 1, saved: 1 } }, /complete read of the list was 45 min ago/],
    [{}, { doubts: ["Nothing was checked."] }, /Nothing was checked/],
    [{ waiting: waiting([item(7)], { behind: 1, total: 9 }) }, {}, /still has to look at 1 thing that/],
    [{ waiting: waiting([item(7)], { behind: 1540, total: 1850 }) }, {}, /1,540 of 1,850 things .* about 2 more hours. The newest and what has waited longest take turns/],
    [{ waiting: waiting([item(7)], { failed: 2 }) }, {}, /couldn't look at 2 things/],
    [{ app_error: "GitHub <answered> 500", app_failed_since: NOW - 7200 }, {}, /App can't log in.* failed first 2 h ago.* was: GitHub <answered> 500\./],
    [{ pulls: undefined }, {}, /hasn't searched for your pull requests/],
    [{ pulls: pulls({ partial: true }) }, {}, /may be missing. The last search for them was 1 min ago/],
    [{ pulls: pulls({ behind: 2 }) }, {}, /still has to look at 2 pull requests/],
    [{ deploys: deploys([], { failed: [{ repo: "example/widget", why: "GitHub answered 503" }] }) }, {}, /wait for you in example\/widget may be missing: GitHub answered 503\./],
    [{ deploys: { ...deploys([]), site_error: "it answered 503" } }, {}, /Release approvals may be missing.*503/],
    [{ deploys: deploys([], { behind: 2 }) }, {}, /look for waiting deployments in 2 repositories/],
  ];
  for (const [change, status, why] of cases) {
    const full = row({ ...some, ...change }, status);
    assert.match([...doubts(full, NOW), ...holes(full, NOW)].join(" "), why);
    const seen = data(full);
    assert.equal(seen.headline, "At least 1 waiting for you", `${why}`);
    assert.ok(seen.doubt, `${why}`);
    const empty = data({ ...full, waiting: { ...full.waiting, items: [] } });
    assert.equal(empty.headline, "guichet can't say if anything needs you", `${why}`);
    for (const s of [seen, empty]) assert.doesNotMatch(s.state + " " + s.headline, /Nothing missed|Nothing needs you/);
  }
  assert.equal(data(row({ report: null })).doubt.title, "Not complete yet");
  assert.equal(data(STATES.first).doubt.title, "Not complete yet");
  assert.equal(data(STATES.unsure).doubt.title, "Something may be missing here");
  assert.equal(data({}).headline, "guichet can't say if anything needs you");
});

test("the headline summarizes non-empty lists and leaves out what is empty", () => {
  assert.equal(data(STATES.normal).headline, "2 deployments to approve, 5 waiting for you, 4 ready to merge, 2 with only CI left and 1 stuck");
  assert.equal(titleText(html(STATES.normal)), "2 deployments to approve, 5 waiting for you, 4 ready to merge, 2 with only CI left and 1 stuck");
  const stuck = data(row({ pulls: pulls({ stuck: [pull(1)] }) }));
  assert.equal(stuck.headline, "1 stuck");
  assert.equal(stuck.waiting.count, 0);
  assert.equal(stuck.ready.count, 0);
  assert.equal(stuck.ci.count, 0);
});

test("a deployment says what it is for and how it was started", () => {
  const seen = data(row({ deploys: deploys([
    deployment(501, { pull: null, started: "by example-bot[bot]", release: "1.2.3" }),
    deployment(502, { pull: null, started: "on a schedule" }),
  ]) })).deployments.rows;
  assert.equal(seen[0].title, "deploy-site wants to deploy 1.2.3 to live");
  assert.match(seen[0].meta, /^example\/widget · started by example-bot\[bot\] · commit /);
  assert.equal(seen[1].title, "deploy-site wants to deploy to live");
  assert.match(seen[1].meta, / · started on a schedule · commit /);
  assert.deepEqual([seen[1].pull, seen[1].release], [null, null]);
});

test("a deployment has the link to where it is approved", () => {
  const seen = data(row({ deploys: deploys([
    deployment(501, { url: "https://releases.example/release?key=1", pull: { number: 7, title: "Add <a> lever" } }),
    deployment(502, { note: "guichet doesn't know where", pull: null, age: 30 }),
  ], { others: 2 }) }));
  assert.equal(seen.headline, "2 deployments to approve");
  assert.equal(seen.deployments.incomplete, false);
  for (const change of [{ report: null }, { app_error: "offline", app_failed_since: NOW - 10 }, { last_check: NOW - 301 }]) {
    assert.equal(data(row(change)).deployments.incomplete, true);
  }
  assert.equal(data(row({ deploys: deploys([], { behind: 1 }) })).deployments.incomplete, true);
  assert.equal(data(row({ deploys: deploys([], { site_error: "offline" }) })).deployments.incomplete, true);
  assert.equal(data(row({ pulls: pulls({ partial: true }) })).deployments.incomplete, false);
  const [first, second] = seen.deployments.rows;
  assert.equal(first.run, "https://github.com/example/widget/actions/runs/501");
  assert.equal(first.title, "deploy-site wants to deploy to live");
  assert.equal(first.meta, "example/widget · #7 Add <a> lever · commit 1a2b3c4 · waiting for 12 min");
  assert.deepEqual(first.next, { label: "Approve", url: "https://releases.example/release?key=1" });
  assert.equal(second.meta, "example/widget · commit 1a2b3c4 · waiting for less than a minute · guichet doesn't know where");
  assert.equal(second.next.label, "Look");
  assert.ok(seen.proof.facts.some((f) => /2 waiting deployments aren't listed, because you can't approve them/.test(f.text)));
  assert.equal(data(row({ deploys: deploys([deployment(1)]) })).headline, "1 deployment to approve");
  const [json] = view(row({ deploys: deploys([deployment(501)]) }), NOW, "America/Chicago").deployments.rows;
  const { repo, workflow, environment, commit, pull: pr, since, url, run } = json;
  assert.deepEqual({ repo, workflow, environment, commit, pull: pr, since, url, run }, {
    repo: "example/widget", workflow: "deploy-site", environment: "live", commit: "1a2b3c4d".repeat(5),
    pull: { number: 7, title: "Add a lever" }, since: at(NOW - 720), url: run, run: "https://github.com/example/widget/actions/runs/501",
  });
});

test("the site for deployments is only asked with its key", async (t) => {
  assert.deepEqual(deploymentSite(undefined), {});
  assert.deepEqual(deploymentSite(" https://releases.example/list "), { address: "https://releases.example" });
  assert.match(data(row(), { DEPLOYMENTS: "releases.example" }).problems[0], /DEPLOYMENTS doesn't start with an https address/);
  const settings = { DEPLOYMENTS: "https://releases.example/", DEPLOYMENTS_KEY: "made-up\n" };
  let answer = () => new Response("{}");
  const asked = t.mock.method(globalThis, "fetch", async () => answer());
  await assert.rejects(waitingDeployments({ ...settings, DEPLOYMENTS_KEY: "" }), /DEPLOYMENTS_KEY is missing/);
  assert.equal(asked.mock.callCount(), 0);
  assert.equal(await waitingDeployments(settings), "{}");
  const [url, { headers, redirect, method = "GET" }] = asked.mock.calls[0].arguments;
  assert.deepEqual([url, headers.authorization, redirect, method], ["https://releases.example/api/v1/waiting", "Bearer made-up", "manual", "GET"]);
  answer = () => new Response("made-up", { status: 503 });
  await assert.rejects(waitingDeployments(settings), { message: "it answered 503" });
  answer = () => { throw new Error("made-up"); };
  await assert.rejects(waitingDeployments(settings), { message: "it can't be reached" });
});

test("release previews have a site of their own", () => {
  const { page } = previewSite(" https://approve.example/list Example/Widget, example/gadget");
  assert.equal(page("example/widget"), "https://approve.example/previews");
  assert.equal(page("EXAMPLE/gadget"), "https://approve.example/previews");
  assert.equal(page("example/lathe"), undefined);
  assert.deepEqual(data(row(), { PREVIEWS: " " }).problems, []);
  for (const [setting, problem] of [
    ["approve.example example/widget", /PREVIEWS doesn't start with an https address/],
    ["https://approve.example", /PREVIEWS doesn't name a repository/],
    ["https://approve.example widget", /PREVIEWS has "widget", which isn't a repository/],
  ]) {
    const seen = data(row(), { PREVIEWS: setting });
    assert.match(seen.problems[0], problem);
    assert.equal(seen.deployments.incomplete, true);
    assert.equal(previewSite(setting).page("example/widget"), undefined);
  }
});

test("only what is on the approval page has a link to it", () => {
  const link = (number, repo = "example/widget") => `https://github.com/${repo}/pull/${number}`;
  assert.equal(approveLink([link(6), link(7)], SETTINGS.APPROVALS), "https://approve.example/confirm?pr=https%3A%2F%2Fgithub.com%2Fexample%2Fwidget%2Fpull%2F6&pr=https%3A%2F%2Fgithub.com%2Fexample%2Fwidget%2Fpull%2F7");
  for (const [links_, setting] of [[[], SETTINGS.APPROVALS], [[link(7)], undefined], [[link(7, "example/other")], SETTINGS.APPROVALS]]) {
    assert.equal(approveLink(links_, setting), null);
  }
});

test("each row says why someone waits", () => {
  const kinds = [
    [{ answered: false }, "Never answered"],
    [{ answered: true }, "Replied after you"],
    [{ answered: null }, "Had the last word"],
    [{ answered: true, mine: true }, "Replied after you"],
    [{ answered: true, mine: true, path: "pull" }, "Wrote on your pull request"],
    [{ answered: true, mine: null, path: "pull" }, "Replied after you"],
    // A person or a repository can have that name.
    ...["pull/widget", "example/pull"].map((repo) => [{ answered: true, mine: true, repo }, "Replied after you"]),
    [{ answered: true, mine: true, path: "pull", closed: true }, "Wrote after it was closed"],
  ];
  for (const [change, kind] of kinds) {
    const [row_] = data(row({ waiting: waiting([item(7, change)]) })).waiting.rows;
    assert.equal(row_.why, kind);
    assert.equal(row_.id, 7);
  }
  const [named] = data(row({ waiting: waiting([item(7, { title: null })]) })).waiting.rows;
  assert.equal(named.title, "example/widget#7");
});

test("a row shows how the last word begins", () => {
  const [first, second] = data(row({ waiting: waiting([item(7, { text: "It <works>" }), item(8)]) })).waiting.rows;
  assert.equal(first.text, "It <works>");
  assert.equal(second.text, null);
});

test("a reply on something that is claimed says who has it", () => {
  const claim = { by: { agent: "<claude>", session: "0b5c" }, since: at(NOW - 2 * 86400) };
  const [first, second] = data(row({ waiting: waiting([item(7, { claim }), item(8)]) })).waiting.rows;
  assert.match(first.meta, /example\/widget#7 · someone, 1 h ago · claimed by <claude> 2 days ago, but not answered/);
  assert.doesNotMatch(second.meta, /claimed/);
});

test("what is done leaves the list, and can be taken back", () => {
  const items = [item(1, { done: true }), ...Array.from({ length: 9 }, (_, i) => item(i + 2, { age: i * 86400 }))];
  const seen = data(row({ waiting: waiting(items) }));
  assert.equal(seen.headline, "9 waiting for you");
  assert.equal(seen.waiting.rows.some((r) => r.id === 1), false);
  assert.equal(seen.done.text, "1 just taken off the list");
  assert.equal(seen.done.rows[0].id, 1);
  assert.deepEqual(seen.waiting.more, { from: 6, text: "3 more, the oldest from 8 days ago" });
  // One or two more are shown.
  assert.equal(data(row({ waiting: waiting(items.slice(0, 9)) })).waiting.more, null);
  const last = data(row({ waiting: waiting([item(1, { done: true })]) }));
  assert.equal(last.headline, "Nothing needs you");
  assert.equal(last.waiting.count, 0);
  assert.equal(last.done.rows.length, 1);
  assert.equal(data(row()).done, null);
});

test("what is ignored isn't counted, and is listed for Settings", () => {
  const seen = data(row({ waiting: waiting([item(2)], { ignored: STATES.normal.waiting.ignored }) }));
  assert.equal(seen.headline, "1 waiting for you");
  assert.equal(seen.ignored.text, "1 ignored");
  assert.equal(seen.ignored.rows[0].id, 70);
  assert.equal(seen.ignored.rows[0].title, "Yet another <idea>");
  assert.match(seen.ignored.rows[0].meta, /ignored 3 days ago/);
  assert.equal(data(row()).ignored, null);
});

test("any listed pull request can be parked and unparked", () => {
  const stuck = pull(8, { title: "A <lever>", why: ["it has a conflict"] });
  for (const group of ["ready", "ci", "stuck", "rest"]) {
    const listed = data(row({ pulls: pulls({ [group]: [stuck] }) }));
    assert.equal(listed.parked, null);
    assert.equal((listed[group].rows ?? []).length, 1);
  }
  const parked = { ...stuck, parked: at(NOW - 7200) };
  const seen = data(row({ pulls: pulls({ parked: [parked] }) }));
  assert.equal(seen.headline, "Nothing needs you");
  assert.equal(seen.parked.text, "1 pull request of yours parked");
  assert.equal(seen.parked.rows[0].name, "example/widget#8");
  assert.match(seen.parked.rows[0].meta, /it has a conflict · parked 2 h ago/);
  const release = data(row({ pulls: pulls({ parked: [{ ...parked, release: true }] }) }));
  assert.equal(release.parked, null);
  assert.ok(release.proof.facts.some((f) => /1 release pull request of yours isn't listed/.test(f.text)));
});

test("inaccessible items can be hidden individually or by repository, except security reports", () => {
  const seen = data(STATES.blind);
  assert.equal(seen.headline, "Nothing needs you that guichet can see");
  assert.equal(seen.waiting.reports.title, "guichet can't see which of 13 are still open");
  assert.equal(seen.waiting.reports.repos[0].repo, "example/lathe");
  assert.equal(seen.waiting.reports.repos[0].count, 12);
  assert.equal(seen.unseen.rows[0].id, 4);
  assert.equal(seen.unseen.rows[0].repo_id, 6);
  assert.equal(seen.unseen.rows[0].title, "Something private");
  const blocked = data(row({ waiting: waiting([], { ignored_repositories: [{ repo_id: 40, repo: "example/private" }] }) }));
  assert.deepEqual(blocked.ignored_repositories, [{ repo_id: 40, repo: "example/private" }]);
  for (const id of ["blind", "normal"]) assert.match(data(STATES[id]).state, /Nothing missed/);
});

test("open security reports are listed without what they say", () => {
  const seen = data(STATES.reports);
  assert.equal(seen.headline, "4 open security reports");
  assert.deepEqual(seen.security.rows.map((r) => r.url.split("-").at(-1)), ["0004", "0003", "0002", "0001"]);
  assert.equal(seen.security.rows[0].why, "Severity critical, in triage");
  assert.equal(seen.security.rows[2].why, "No severity yet, in triage");
  assert.equal(seen.waiting.reports.repos[0].why, "the app isn't installed on this repository");

  const { waiting: listed, advisories } = STATES.reports;
  const without = (change) => data(row({ waiting: listed, advisories: { ...advisories, open: [], ...change } }));
  assert.equal(without({ unread: [] }).headline, "Nothing needs you");
  assert.equal(without({ unread: [] }).waiting.reports, null);
  assert.ok(without({ unread: [] }).proof.facts.some((f) => /read the security reports of 1 repository 1 min ago/.test(f.text)));
  assert.equal(without({}).headline, "Nothing needs you that guichet can see");
});

test("it says that a text is private instead of quoting it", () => {
  const [first, second] = data(row({ waiting: waiting([item(1, { text: null, private: true }), item(2, { text: null })]) })).waiting.rows;
  assert.equal(first.private, true);
  assert.equal(first.text, null);
  assert.equal(second.private, false);
});

const confirm = (...numbers) => `https://approve.example/confirm?${numbers.map((n) => `pr=https%3A%2F%2Fgithub.com%2Fexample%2Fwidget%2Fpull%2F${n}`).join("&")}`;

test("Ship labels check counts separately from readiness and leaves unknowns blank", () => {
  const checked = (id, running, failed = 0, total = 8) => pull(id, { check_counts: { total, running, failed } });
  const seen = data(row({ pulls: pulls({
    ready: [checked(1, 0)],
    ci: [checked(2, 3)],
    stuck: [checked(3, 2, 1)],
    rest: [checked(4, 8), pull(5), checked(6, 0, 0, 0)],
    parked: [checked(7, 0, 2)],
  }) }));
  assert.deepEqual(seen.ready.rows[0].check_counts, { total: 8, running: 0, failed: 0 });
  assert.deepEqual(seen.ci.rows[0].check_counts, { total: 8, running: 3, failed: 0 });
  assert.deepEqual(seen.stuck.rows[0].check_counts, { total: 8, running: 2, failed: 1 });
  assert.deepEqual(seen.rest.rows[0].check_counts, { total: 8, running: 8, failed: 0 });
  assert.equal(seen.rest.rows[1].check_counts, undefined);
  assert.deepEqual(seen.parked.rows[0].check_counts, { total: 8, running: 0, failed: 2 });
});

test("web and CLI show one stack target and keep member details without obsolete approvals", () => {
  for (const seen of [data(STATES.normal), inbox(STATES.normal, "UTC", SETTINGS, NOW)]) {
    const targets = seen.ready.rows.filter((r) => r.stack?.number === 72);
    assert.equal(targets.length, 1);
    assert.match(targets[0].meta, /stack #72 · #140 → #141/);
    assert.equal(targets[0].next.url, "https://github.com/example/gadget/pull/141");
    assert.ok(seen.rest.rows.some((r) => r.name === "example/gadget#140"));
    assert.equal(seen.ready.approve, null);
    assert.equal(seen.rest.approvals, null);
  }
});

test("Ship groups member details within each section and repository", () => {
  const stacked = (n, position, repo) => pull(n, { repo, state: "settled", why: ["waiting for CI"],
    stack: { number: 8, position, size: 3 }, report_current: n === 1 });
  const rest = [stacked(3, 3), stacked(4, 1, "example/other"), stacked(1, 1)];
  const seen = data(row({ pulls: pulls({ rest, ci: [stacked(2, 2)] }) }));
  assert.deepEqual(seen.rest.rows.map((r) => r.name), ["example/widget#1", "example/widget#3", "example/other#4"]);
  assert.equal(seen.rest.rows[0].report_current, true);
  assert.equal(seen.ci.rows[0].report_current, false);
  assert.equal(seen.ready.count, 0);
  assert.equal(seen.ready.approve, null);
});

test("releases aren't listed, but counted", () => {
  const release = (number) => pull(number, { release: true, why: ["made up"] });
  const only = data(row({ pulls: pulls({ ready: [release(1), release(2)], ci: [release(5)], stuck: [release(3)], rest: [release(4)] }) }));
  assert.equal(only.headline, "Nothing needs you");
  assert.equal(only.ready.count + only.ci.count + only.stuck.count, 0);
  assert.equal(only.rest, null);
  assert.ok(only.proof.facts.some((f) => /5 release pull requests of yours aren't listed/.test(f.text)));

  const mixed = data(row({ pulls: pulls({ ready: [release(1), pull(5), pull(6)] }) }));
  assert.equal(mixed.headline, "2 ready to merge");
  assert.ok(mixed.proof.facts.some((f) => /1 release pull request of yours isn't listed/.test(f.text)));
  assert.equal(data(row()).proof.facts.some((f) => /release pull request/.test(f.text)), false);
});

test("legacy CLI approval links still include lower PRs and respect the confirmation limit", () => {
  const required = (n) => pull(n, { needs_approval: true });
  const top = (n) => ({ ...required(99), below: Array.from({ length: n }, (_, i) => required(n - i)) });
  const seen = (ready) => inbox(row({ pulls: pulls({ ready }) }), "UTC", SETTINGS, NOW).ready;
  const clean = seen([pull(1, { needs_approval: false }), pull(2)]);
  assert.equal(clean.approve, null);
  assert.equal(clean.rows[0].next.url, clean.rows[0].url);
  assert.equal(seen([top(2)]).rows[0].next.url, confirm(1, 2, 99));
  assert.equal(seen([top(50)]).rows[0].next.url, "https://approve.example/");
  assert.equal(seen([top(50), required(65), required(66)]).approve.url, confirm(65, 66));
});

test("what isn't ready says why", () => {
  const seen = data(STATES.normal);
  assert.match(seen.stuck.rows[0].why, /failed: test \(windows-latest\), and nobody has worked on it for 5 h/);
  assert.equal(seen.rest.text, "4 other pull requests of yours, not ready yet, or merging by itself");
  assert.match(seen.rest.rows[0].meta, /#2240 · reviewer is still reviewing/);
  assert.match(seen.ci.rows[0].meta, /example\/lathe#422 · 2 checks still running/);
  assert.deepEqual(seen.ci.rows.map((r) => r.name), ["example/lathe#422", "example/lathe#423"]);
  assert.equal(data(row({ pulls: pulls({ ci: [pull(1, { why: ["1 check still running"] })] }) })).headline, "1 with only CI left");
  assert.deepEqual([undefined, "", " 12 ", "0"].map((s) => stuckHours(s).hours), [4, 4, 12, 0]);
  for (const wrong of ["soon", "-1", "1e9", "0.5"]) {
    assert.match(data(row(), { STUCK_HOURS: wrong }).problems[0], /STUCK_HOURS isn't a whole number/);
  }
});

test("one that only lacks a review has its own list and isn't ready", () => {
  const why = "CodeRabbit paused, Greptile reviewed this commit";
  const lacking = pull(1, { state: "settling", why: [why] });
  const seen = data(row({ pulls: pulls({ unreviewed: [lacking, pull(2, { release: true })], ready: [pull(3)] }) }));
  assert.equal(seen.headline, "1 ready to merge and 1 with only a review missing");
  assert.equal(seen.unreviewed.count, 1);
  assert.deepEqual(seen.ready.rows.map((r) => r.name), ["example/widget#3"]);
  assert.match(seen.unreviewed.rows[0].meta, /example\/widget#1 · CodeRabbit paused, Greptile reviewed this commit/);
  assert.equal(seen.unreviewed.rows[0].next, undefined);
  // A Worker from before this list doesn't send it.
  const { unreviewed: _, ...before } = pulls({});
  assert.equal(data(row({ pulls: before })).unreviewed.count, 0);
});

test("the page shows what is being worked on", () => {
  assert.equal(data(row()).work, null);
  const seen = data(STATES.normal);
  assert.equal(seen.work.text, "2 being worked on");
  assert.equal(seen.work.rows[0].name, "example/widget#2229");
  assert.equal(seen.work.rows[0].meta, "claude, started 25 min ago · 0b5c");
  assert.equal(data(STATES.empty).work.open, true);
});

test("the page shows how it knows that nothing is missing", () => {
  const facts = (comparison, more) => data(row({}, { comparison, ...more })).proof;
  for (const none of [undefined, null]) {
    assert.ok(facts(none).facts.some((f) => /no result of a second, separate check/.test(f.text)));
    assert.equal(facts(none).overdue, false);
  }
  const found = { at: at(NOW - 7200), missing: 0, late: 0, unread: 0 };
  assert.ok(facts(found).facts.some((f) => /separate check found nothing missing 2 h ago/.test(f.text)));
  assert.ok(facts({ ...found, missing: 2, late: 1, unread: 3 }).facts.some((f) => /2 missing, 1 late, 3 not checked/.test(f.text)));
  assert.equal(facts(found).overdue, false);
  assert.equal(facts({ ...found, at: at(NOW - 43201) }).overdue, true);
  const gap = { from: at(NOW - 9000), to: at(NOW - 8000), covered: true, removed: 0 };
  assert.ok(facts(found, { gaps: [gap] }).facts.some((f) => /Gap from .* to .*: covered; a thread marked done in it may not show/.test(f.text)));
  assert.ok(data(row({ error: "<oh>" })).proof.facts.some((f) => f.bad && f.text === "The latest check failed: <oh>"));
});

test("`guichet inbox --json` says the state of each pull request", () => {
  const { ready, ci, stuck, rest } = view(STATES.normal, NOW, "America/Chicago", SETTINGS);
  const states = (list) => list.rows.map(({ state }) => state);
  assert.deepEqual([ready, ci, stuck, rest].map(states), [Array(4).fill("ready"), ["settled", "settled"], ["settled"], ["settling", "settled", "settled", "settled"]]);
});

test("what merges by itself stays behind the line, with the reason", () => {
  const why = ["1 check still running", "it merges by itself, because auto-merge is on"];
  const itself = (number) => pull(number, { state: "settled", why, auto_merge: true, merges_itself: true });
  const seen = (rest) => data(row({ pulls: pulls({ rest }) }));
  const one = seen([itself(1)]);
  assert.equal(one.headline, "Nothing needs you");
  assert.equal(one.rest.text, "1 other pull request of yours, merging by itself");
  assert.match(one.rest.rows[0].meta, /#1 · 1 check still running · it merges by itself, because auto-merge is on/);
  assert.equal(seen([itself(1), itself(2)]).rest.text, "2 other pull requests of yours, merging by themselves");
  const unready = pull(3, { state: "settled", why: ["made up"] });
  assert.equal(seen([itself(1), unready]).rest.text, "2 other pull requests of yours, not ready yet, or merging by itself");
  assert.equal(seen([unready]).rest.text, "1 other pull request of yours, not ready yet");

  const all = { ready: [pull(4, { auto_merge: true, needs_approval: true })], ci: [pull(5, { auto_merge: null })], stuck: [pull(6, { auto_merge: true, why: ["it has a conflict"] })], rest: [itself(1)] };
  const cli = view(row({ pulls: pulls(all) }), NOW, "America/Chicago", SETTINGS);
  assert.equal(cli.ready.rows[0].next.url, confirm(4));
  assert.deepEqual([cli.ready, cli.ci, cli.stuck, cli.rest].map(({ rows }) => rows[0].auto_merge), [true, null, true, true]);
  assert.equal(cli.rest.rows[0].merges_itself, true);
});

test("`guichet inbox` and the SPA embedded snapshot share the exact same lists", () => {
  for (const [name, state] of Object.entries(STATES)) {
    const embedded = data(state, { ...SETTINGS, APPROVALS: undefined });
    const cli = JSON.parse(JSON.stringify(inbox(state, "America/Chicago", { ...SETTINGS, APPROVALS: undefined }, NOW)));
    assert.deepEqual(embedded, cli, name);
  }
});

test("text from outside stays text", () => {
  const bad = `"><script>alert('x')</script>`;
  const thing = { name: bad, url: bad, title: bad, by: bad, text: bad };
  const evil = row({
    deploys: deploys([deployment(1, { repo: bad, workflow: bad, environment: bad, pull: { number: 1, title: bad }, url: bad, run: bad, note: bad })], { failed: [{ repo: bad, why: bad }] }),
    error: bad,
    last_check: NOW - 9999,
    waiting: waiting([item(1, thing), item(2, { ...thing, done: true })], { unseen: [thing], security: [{ repo: bad, url: bad, count: 1, newest: at(NOW) }] }),
    advisories: { read: 0, at: at(NOW), open: [{ repo: bad, state: bad, severity: bad, since: at(NOW), url: bad }], unread: [{ repo: bad, url: bad, count: 1, newest: at(NOW), why: bad }] },
    pulls: pulls({ ready: [pull(1, { ...thing, onto: bad })], ci: [pull(4, { ...thing, why: [bad] })], stuck: [pull(2, { ...thing, why: [bad] })], rest: [pull(3, { ...thing, why: [bad] })] }),
    work: [{ ...thing, by: { agent: bad, session: bad }, since: at(NOW) }],
  });
  const spa = html(evil, { APPROVALS: bad, STUCK_HOURS: bad });
  assert.equal(spa.match(/<script/g).length, 2);
  assert.equal(spa.match(/<\/script>/g).length, 2);
  assert.ok(!spa.includes("<script>alert"));
  const err = renderError(bad, NOW, "America/Chicago", "n");
  assert.equal(err.match(/<script/g).length, 1);
  assert.ok(!err.includes("<script>alert"));
});

test("an error never looks like an empty list", () => {
  const page = renderError("the database failed", NOW, "America/Chicago", "n");
  assert.equal(headline(page), "guichet can't show your lists");
  assert.match(page, /the database failed, at Jan 15, 2027, 2:00:00 AM/);
  assert.deepEqual(links(page), ["/favicon.svg", "/", "https://github.com/notifications"]);
  assert.doesNotMatch(page, /Nothing needs you|Nothing missed/);
});

test("repository activity keeps filters through pagination and labels incomplete coverage", async () => {
  const params = new URLSearchParams({ owner: "example", search: '"><script>', since: "2026-01-01", state: "unanswered", repo: "ignored", repository: "!example/widget", author: "pat", label: '"><script>', assignee: "!bot", bot: "only" });
  const response = await activity(params, "UTC", async (filters) => {
    assert.deepEqual(filters, { repository: "!example/widget", author: "pat", label: '"><script>', assignee: "!bot", bot: "only", kind: "all", owner: "example", search: '"><script>', since: "2026-01-01T00:00:00Z", unanswered: true, open: false, after: undefined });
    return { coverage: { included: 3, repositories: 4, stale: 1 }, checked: "2026-01-04T08:00:00Z", next: "1767398400000.42.discussion.example/widget.js",
      entries: [{ repo: "example/widget", kind: "discussion", number: 42, title: "<img src=x>", closed: false,
        updated: "2026-01-03T00:00:00Z", comments: 0 }] };
  });
  assert.equal(response.status, 200);
  assert.equal(response.headers.get("cache-control"), "no-store");
  assert.match(response.headers.get("content-security-policy"), /default-src 'none'/);
  const body = await response.text();
  assert.equal(body.match(/<script/g).length, 2);
  assert.ok(!body.includes("<img src=x>"));
  const snap = JSON.parse(/<script id="initial-data" type="application\/json">([\s\S]*?)<\/script>/.exec(body)[1]);
  assert.equal(snap.coverage.included, 3);
  assert.equal(snap.coverage.repositories, 4);
  assert.ok(snap.warnings.some((w) => w.includes("Coverage is incomplete")));
  assert.ok(snap.warnings.some((w) => w.includes("older than 15 minutes")));
  assert.equal(snap.entries[0].comments, 0);
  assert.equal(snap.entries[0].url, "https://github.com/example/widget/discussions/42");
  const query = new URLSearchParams(snap.moreQuery);
  assert.equal(query.get("after"), "1767398400000.42.discussion.example/widget.js");
  assert.equal(query.get("search"), params.get("search"));
  assert.equal(query.get("kind"), "all");
  assert.equal(query.get("state"), "unanswered");
  assert.equal(query.has("repo"), false);
  for (const field of ["repository", "author", "label", "assignee", "bot"]) assert.equal(query.get(field), params.get(field));
  const second = await activity(query, "UTC", ({ after }) => {
    assert.equal(after, query.get("after"));
    return { coverage: { included: 3, repositories: 4, stale: 1 }, entries: [] };
  });
  assert.equal(second.status, 200);
});

test("activity errors differ from an empty result and empty pages can have more matches", async () => {
  const params = new URLSearchParams();
  const error = await activity(params, "UTC", () => { throw new Error("<no catalog>"); });
  assert.equal(error.status, 503);
  const errBody = await error.text();
  assert.match(errBody, /Unable to load activity.*\\u003cno catalog\\u003e/);
  const pageRes = await activity(params, "UTC", () => ({ coverage: { included: 3, repositories: 3, stale: 0 }, entries: [], next: "more" }));
  const snap = JSON.parse(/<script id="initial-data" type="application\/json">([\s\S]*?)<\/script>/.exec(await pageRes.text())[1]);
  assert.deepEqual(snap.entries, []);
  assert.ok(snap.moreQuery.includes("after=more"));
});

test("invalid activity filters return a client error before querying D1", async () => {
  for (const filters of [{ repository: "no-owner" }, { bot: "some" }, { author: "!" }, { kind: "missing" }, { state: "missing" }, { owner: "@example" }, { search: "é".repeat(257) },
    { since: "2026-02-31" }, { since: "2026-13-01" }, { after: "missing" },
    { after: "999999999999999999999.1.issue.example/widget" }]) {
    const response = await activity(new URLSearchParams(filters), "UTC", () => assert.fail("unexpected read"));
    assert.equal(response.status, 400);
  }
});

test("quiet activity keeps the oldest check visible and warns about overdue or excluded data", async () => {
  const snap_ = async (repositories, overdue) => {
    const text = await (await activity(new URLSearchParams(), "UTC", () => ({
      coverage: { included: 2, repositories, stale: 2, freshness: { overdue, failed: repositories - 2, expired: 0, unchecked: 0 } },
      checked: "2026-01-04T08:00:00Z", entries: [],
    }))).text();
    return JSON.parse(/<script id="initial-data" type="application\/json">([\s\S]*?)<\/script>/.exec(text)[1]);
  };
  const quiet = await snap_(2, 0);
  assert.ok(quiet.checkedLabel);
  assert.deepEqual(quiet.warnings, []);
  const late = await snap_(3, 2);
  assert.ok(late.warnings.some((w) => w.includes("Excluded 1 with failed checks")));
  assert.ok(late.warnings.some((w) => w.includes("older than 12 hours and 15 minutes")));
});

test("feed sync distinguishes partial data and expired samples from idle work", async () => {
  const { syncData } = await import("./src/sync.js");
  const now = Date.UTC(2026, 0, 2, 10);
  const progress = { repositories: 100, backfilled: 90, failed: 0, queue_bound: false };
  const hour = { first: now - 600000, last_scheduled: now, scheduled: 10, batches: 0,
    rows_read: 12000, rows_written: 15, unavailable: 0, observed: now - 60000,
    remaining: 0, quota: 5000, resets: now + 60000 };
  const fact = (data, panelId, label) => data.panels.find((p) => p.id === panelId).facts.find(([k]) => k === label)[1];
  assert.equal(syncData({ configured: false, progress, hours: [], recent: 5 }, now).configured, false);
  assert.ok(syncData({ configured: true, progress, hours: [], recent: 5 }, now).warnings.some((w) => w.includes("No scheduled run recorded")));
  const good = syncData({ configured: true, progress, hours: [hour], recent: 5 }, now);
  assert.equal(fact(good, "indexing", "Estimated finish"), "2026-01-02 10:20:00 UTC");
  assert.equal(fact(good, "graphql", "Points remaining"), "0 of 5,000");
  assert.equal(fact(good, "queue", "Queue binding"), "Scheduled scans only");
  assert.equal(fact(good, "d1", "Rows read"), "12,000");
  progress.failed = 1;
  const partial = syncData({ configured: true, progress, hours: [{ ...hour, unavailable: 1, resets: now }], recent: 5 }, now);
  assert.ok(partial.warnings.some((w) => w.includes("Checks failed for 1 repository")));
  assert.equal(fact(partial, "indexing", "Estimated finish"), "Unavailable");
  assert.equal(fact(partial, "graphql", "Points remaining"), "Sample expired");
  assert.equal(fact(partial, "d1", "Rows read"), "Unavailable");
});

test("previews choose visible conversation replies and omit review threads", () => {
  const post = (at_, body) => ({ at: at_ + "T00:00:00Z", by: { name: "alex" }, body });
  const opening = post("2026-01-01", "Question");
  const comment = post("2026-01-02", "Answer");
  const reply = post("2026-01-03", "Follow up");
  const hidden = { ...post("2026-01-04", "Hidden"), hidden: true };
  assert.equal(preview({ topic: { opening, comments: [] } }).text, "Question");
  assert.deepEqual(preview({ topic: { opening, comments: [{ ...comment, replies: [reply] }, hidden] } }),
    { label: "Latest comment by alex", text: "Follow up" });
  assert.equal(preview({ pull: { comments: [comment, hidden], reviews: [reply], threads: [{ posts: [reply] }] } }).text, "Answer");
  assert.equal(preview({ result: "private" }), null);
});

test("pages include the brand mark, favicon and single img-src directive", async () => {
  const { FAVICON_SVG } = await import("./src/brand.js");
  const { reportPreview } = await import("./src/report-preview.js");
  const { syncPage } = await import("./src/sync.js");
  const { page } = await import("./src/page.js");
  const icon = '<link rel="icon" type="image/svg+xml" href="/favicon.svg">';
  const home = page(row(), "UTC", SETTINGS, NOW);
  assert.match(home.headers.get("content-security-policy"), /img-src 'self' blob:;/);
  assert.equal(home.headers.get("content-security-policy").match(/img-src/g).length, 1);
  const homeHtml = await home.text();
  assert.ok(homeHtml.includes(icon));
  assert.ok(homeHtml.includes('<script type="module" src="/app.js"></script>'));
  assert.match(homeHtml, /class="brand-mark"/);
  assert.ok(renderError("boom", NOW, "UTC", "n").includes(icon));
  assert.match(renderError("boom", NOW, "UTC", "n"), /class="brand-mark"/);
  const act = await activity(new URLSearchParams(), "UTC", () => ({ coverage: { included: 0, repositories: 0, stale: 0 }, entries: [] }));
  assert.match(await act.text(), /class="brand-mark"/);
  const sync = syncPage({ configured: false, progress: { repositories: 0, backfilled: 0, failed: 0 }, hours: [], recent: 0 });
  assert.match(await sync.text(), /class="brand-mark"/);
  const previewRes = reportPreview();
  assert.match(previewRes.headers.get("content-security-policy"), /img-src 'self';/);
  const previewHtml = await previewRes.text();
  assert.ok(previewHtml.includes(icon));
  assert.match(previewHtml, /class="brand-mark"/);
  assert.match(FAVICON_SVG, /prefers-color-scheme: dark/);
  const { shipPage } = await import("./src/ship.js");
  const ship = await shipPage("example/widget", "7", async () => ({
    pull: { title: "Fix", node_id: "PR_1", changed_files: 0, additions: 0, deletions: 0, base: { sha: "0".repeat(40) }, head: { sha: "1".repeat(40) } },
    saved: null,
  }));
  const shipCsp = ship.headers.get("content-security-policy");
  assert.match(shipCsp, /img-src 'self' blob:/);
  assert.equal(shipCsp.match(/img-src/g).length, 1);
  assert.ok((await ship.text()).includes(icon));
});

test("favicon indicators distinguish inbox items and pull requests ready to ship", async () => {
  const { FAVICON_SVG, faviconHref, faviconSvg } = await import("./src/brand.js");
  const { page } = await import("./src/page.js");
  assert.equal(faviconSvg(), FAVICON_SVG);
  assert.doesNotMatch(FAVICON_SVG, /<circle/);

  const inboxOnly = faviconSvg({ inbox: true });
  assert.match(inboxOnly, /<circle class="inbox" cx="5" cy="5" r="5"\/>/);
  assert.doesNotMatch(inboxOnly, /class="ready"/);
  assert.match(inboxOnly, /\.inbox \{ fill: #e02424; \}/);
  assert.match(inboxOnly, /\.inbox \{ fill: #ff5555; \}/);

  const readyOnly = faviconSvg({ ready: true });
  assert.match(readyOnly, /<circle class="ready" cx="27" cy="5" r="5"\/>/);
  assert.doesNotMatch(readyOnly, /class="inbox"/);
  assert.match(readyOnly, /\.ready \{ fill: #16a34a; \}/);
  assert.match(readyOnly, /\.ready \{ fill: #22c55e; \}/);

  const both = faviconSvg({ inbox: true, ready: true });
  assert.match(both, /class="inbox"/);
  assert.match(both, /class="ready"/);

  const iconHref = async (state) => {
    const body = await page(state, "UTC", SETTINGS, NOW).text();
    return /<link rel="icon" type="image\/svg\+xml" href="([^"]+)">/.exec(body)[1];
  };
  assert.equal(await iconHref(row()), "/favicon.svg");
  assert.equal(await iconHref(row({ failures: null, pulls: pulls({ ci: [pull(1)], stuck: [pull(2)], rest: [pull(3)] }), work: [{ name: "example/widget#1", url: item(1).url, by: { agent: "claude", session: "1" }, since: at(NOW) }] })), "/favicon.svg");
  assert.equal(await iconHref(row({ waiting: waiting([item(1)]) })), "/favicon.svg?badge=inbox");
  assert.equal(await iconHref(row({ deploys: deploys([deployment(1)]) })), "/favicon.svg?badge=inbox");
  assert.equal(await iconHref(row({ failures: [{ run: 1, repo: "example/widget", attempt: 1, name: "CI", updated: NOW }] })), "/favicon.svg?badge=inbox");
  assert.equal(await iconHref(row({ advisories: { read: 1, at: at(NOW), open: [{ repo: "example/widget", state: "triage", severity: "high", since: at(NOW), url: "https://github.com/example/widget/security/advisories/GHSA-1" }], unread: [] } })), "/favicon.svg?badge=inbox");
  assert.equal(await iconHref(row({ pulls: pulls({ ready: [pull(1)] }) })), "/favicon.svg?badge=ready");
  assert.equal(await iconHref(row({ waiting: waiting([item(1)]), pulls: pulls({ ready: [pull(2)] }) })), "/favicon.svg?badge=both");
  assert.equal(faviconHref(null), "/favicon.svg");
});

test("open work that only lacks a review needs the user", () => {
  const lacking = pull(1, { state: "settling", why: ["CodeRabbit paused, Greptile reviewed this commit"] });
  const open = { title: "Example 1", kind: "pr", author: "example", updated: at(NOW), linked: [] };
  const snapshot = { owner: "example", checked: NOW, rows: { "example/widget#1": open } };
  const { groups } = data(row({ inventory: snapshot, pulls: pulls({ unreviewed: [lacking] }) })).inventory;
  const [needs] = groups.filter((g) => g.count);
  assert.equal(needs.label, "Needs you");
  assert.equal(needs.rows[0].why, "Only a review is missing · CodeRabbit paused, Greptile reviewed this commit");
});

test("open work is partitioned once even without a notification", () => {
  const issue = { title: "Plan", kind: "issue", author: "example", updated: at(NOW), linked: [] };
  const draft = { ...issue, kind: "pr", draft: true, author: "visitor", linked: ["example/widget#1"] };
  const snapshot = { owner: "example", checked: NOW, rows: {
    "example/widget#1": issue,
    "example/widget#2": draft,
    "example/widget#3": { ...issue, reminder: "2099-04-12" },
    "example/widget#4": { ...issue, updated: at(NOW - 8 * 86400) },
    "example/widget#5": { ...issue, reminder: "2020-01-01" },
    "example/widget#6": issue,
    "example/widget#7": issue,
  } };
  const work = [6, 7].map((n) => ({
    name: `example/widget#${n}`, by: { agent: "helper" }, since: at(NOW - (n === 6 ? 10 : 90000)),
  }));
  const input = row({ inventory: snapshot, work });
  const result = data(input).inventory;
  assert.deepEqual(result, JSON.parse(JSON.stringify(inbox(input, "UTC", {}, NOW).inventory)));
  assert.deepEqual([result.total, result.issues, result.pulls], [7, 6, 1]);
  assert.deepEqual(result.groups.map((g) => g.count), [3, 1, 2, 0, 1]);
  assert.match(result.groups[1].rows[0].meta, /Draft · visitor · No next action/);
  assert.equal(new Set(result.groups.flatMap((g) => g.rows.map((r) => r.name))).size, 7);
  for (const change of [{ failed: 1 }, { checked: NOW - 901 }]) {
    const page = data(row({ inventory: { ...snapshot, ...change } }));
    assert.equal(page.sure, false);
    assert.equal(page.inventory.complete, false);
    assert.equal(page.inventory.total, 7);
    assert.match(page.headline, /can.t say if anything needs you · 7 open in your projects/);
    assert.ok(page.doubt.reasons.includes(page.inventory.warning));
  }
});

test("an issue that an open pull request of the user's will close doesn't wait for an answer", () => {
  const issue = { title: "Lever sticks", kind: "issue", author: "visitor", updated: at(NOW), linked: [] };
  const fix = { ...issue, kind: "pr", author: "Example", created: at(NOW - 1800), linked: ["example/widget#1"] };
  const seen = ({ word = {}, pr = {}, scan = {}, rows = {} } = {}) => data(row({
    waiting: waiting([item(1, { repo: "Example/Widget", ...word })]),
    // As from the database, so what is undefined is missing.
    inventory: JSON.parse(JSON.stringify({ owner: "example", checked: NOW, private_checked: NOW, private_issues: { all: true, rows: [], failed: 0 },
      rows: { "example/widget#1": issue, "example/widget#2": { ...fix, ...pr }, ...rows }, ...scan })),
  }));
  const hidden = seen();
  assert.equal(hidden.waiting.count, 0);
  assert.equal(hidden.sure, true);
  // It isn't dropped: the open work still has it, with the pull request.
  const progress = hidden.inventory.groups.find((g) => g.label === "In progress").rows;
  assert.deepEqual(progress.map((r) => [r.name, r.why]), [["example/widget#1", "Linked to example/widget#2"]]);
  // A second one that was opened after the comment answers it too.
  const second = { "example/widget#3": { ...fix, created: at(NOW - 60) } };
  assert.equal(seen({ word: { since: at(NOW - 600) }, rows: second }).waiting.count, 0);
  for (const change of [
    { word: { since: at(NOW - 600) } },
    { word: { closed: true } },
    { word: { private: true } },
    { pr: { author: "visitor" } },
    { pr: { author: null } },
    { pr: { linked: [] } },
    { pr: { created: undefined } },
    { scan: { failed: 1 } },
    { scan: { checked: NOW - 901 } },
    { scan: { checked: null } },
    { rows: { "example/widget#1": undefined } },
  ]) assert.equal(seen(change).waiting.count, 1, JSON.stringify(change));
});

test("a verified merge needs one decision in open work on the page and CLI", () => {
  const name = "example/widget#1";
  const fix = { name: "example/widget#2", merged_at: at(NOW - 900) };
  const issue = { title: "Lever sticks", kind: "issue", updated: at(NOW - 3600), linked: [], merged_fix: fix };
  const input = ({ scan = {}, change = {}, more = {}, ...rest } = {}) => row({
    inventory: { owner: "example", checked: NOW, rows: { [name]: { ...issue, ...change }, ...more }, ...scan },
    ...rest,
  });
  const open = data(input()).inventory;
  assert.deepEqual(open, JSON.parse(JSON.stringify(inbox(input(), "UTC", {}, NOW).inventory)));
  assert.equal(open.total, 1);
  const [decision] = open.groups.find((g) => g.label === "Needs you").rows;
  assert.match(decision.meta, /Still open after example\/widget#2 merged · Check whether to close/);
  assert.equal(decision.url, "https://github.com/example/widget/issues/1");
  assert.deepEqual(decision.merged_fix, { ...fix, url: "https://github.com/example/widget/pull/2" });
  const reply = data(input({ waiting: waiting([item(1)]) }));
  assert.equal(reply.inventory.total, 1);
  assert.match(reply.inventory.groups[0].rows[0].why, /Waiting for your reply · Still open/);
  for (const since of [fix.merged_at, at(NOW - 10)]) {
    const later = data(input({ waiting: waiting([item(1, { since })]) }));
    const [issue] = later.inventory.groups[0].rows;
    assert.equal(issue.why, "Waiting for your reply");
    assert.equal(issue.merged_fix, undefined);
  }
  for (const change of [
    { scan: { checked: NOW - 1 } }, // grace hadn't elapsed at the scan
    { scan: { checked: NOW - 901 }, change: { merged_fix: { ...fix, merged_at: at(NOW - 2000) } } },
    { scan: { checked: NOW + 1 } },
    { scan: { failed: 1 } },
    { scan: { attempted: NOW + 1 } },
    { change: { reminder: "2028-01-01" } },
    { work: [{ name, by: { agent: "helper" }, since: at(NOW - 60) }] },
    { waiting: waiting([], { ignored: [item(1)] }) },
    { waiting: waiting([item(1, { closed: true })]) },
    { waiting: waiting([item(1, { private: true })]) },
    { change: { merged_fix: undefined } },
    { scan: { private_checked: NOW, private_issues: { rows: [[name, issue.updated]], all: true } } },
    { more: { "example/widget#3": { kind: "pr", updated: at(NOW), linked: [name] } } },
  ]) {
    const rows = data(input(change)).inventory.groups.flatMap((g) => g.rows);
    assert.equal(rows.filter((r) => r.name === name).length, 1);
    assert.ok(rows.every((r) => !r.merged_fix && !r.meta.includes("Still open")));
  }
});

test("open inventory warns about disagreements and leaves auto-merge folded", () => {
  const rows = { "example/widget#9": { kind: "pr", linked: [], updated: at(NOW), title: "Fix" } };
  const seen = data(row({
    inventory: { owner: "example", checked: NOW - 120, private_checked: NOW, private_issues: { all: true, rows: [], failed: 0 }, rows },
    pulls: pulls({ rest: [pull(9, { merges_itself: true })], ready: [pull(10)] }),
    waiting: waiting([item(11, { private: true, path: "pull" })]),
  }));
  assert.deepEqual(seen.inventory.missing, ["example/widget#10"]);
  assert.equal(seen.inventory.warning, "1 open item seen elsewhere is missing from the last inventory snapshot (2027-01-15 07:58:00 UTC).");
  assert.equal(seen.inventory.complete, false);
  assert.equal(seen.inventory.groups[3].rows[0].why, "Auto-merge");
  assert.equal(seen.ready.count, 1);
});

test("only confirmed arrivals await the next inventory scan", () => {
  const checked = NOW - 120;
  const recent = { created_at: checked + 1 };
  const input = row({
    inventory: { owner: "example", checked, private_checked: NOW, private_issues: { all: true, rows: [], failed: 0 } },
    waiting: waiting([
      item(1, recent), item(2, { created_at: checked }), item(3, { created_at: checked - 1 }),
      item(4, { since: at(NOW) }), item(5, { ...recent, private: true }),
      item(6, { ...recent, closed: true }), item(7, { ...recent, repo: "other/widget" }),
      item(8, { path: "pull" }),
    ]),
    pulls: pulls({ ready: [pull(8, recent), pull(9, { age: 1 }), pull(10, { created_at: NOW + 1 })] }),
  });
  const page = data(input);
  const open = page.inventory;
  assert.deepEqual(open.missing, [1, 2, 3, 4, 8, 9, 10].map((n) => `example/widget#${n}`));
  assert.deepEqual(open.pending, ["example/widget#1", "example/widget#8"]);
  assert.equal(open.warning, "5 open items seen elsewhere are missing from the last inventory snapshot (2027-01-15 07:58:00 UTC). A private issue awaiting a reply is missing from the scan.");
  assert.equal(open.complete, false);
  assert.equal(page.sure, false);
  assert.deepEqual(inbox(input, "UTC", {}, NOW).inventory.pending, open.pending);
});

test("a new PR stays visible until the next scan accounts for it", () => {
  const checked = NOW - 120;
  const scan = (change) => data(row({
    inventory: { owner: "example", checked, private_checked: NOW, private_issues: { all: true, rows: [], failed: 0 }, ...change },
    pulls: pulls({ ready: [pull(1, { created_at: checked + 10 })] }),
  }));
  const first = scan({});
  assert.equal(first.ready.count, 1);
  assert.equal(first.inventory.total, 0);
  assert.equal(first.inventory.complete, false);
  assert.deepEqual(first.inventory.pending, first.inventory.missing);
  assert.equal(first.inventory.warning, null);
  assert.match(first.inventory.text, /^0 open found/);
  assert.equal(first.doubt, null);
  assert.equal(first.sure, true);
  for (const [change, warning] of [
    [{ failed: 1, attempted: NOW }, /search was incomplete/],
    [{ checked: NOW - 901 }, /over 15 minutes/],
    [{ checked: null }, /not been verified/],
    [{ checked: NOW }, /1 open item seen elsewhere is missing/],
  ]) {
    const open = scan(change).inventory;
    assert.deepEqual(open.pending, []);
    assert.deepEqual(open.missing, ["example/widget#1"]);
    assert.match(open.warning, warning);
    assert.equal(open.complete, false);
  }
  const found = scan({ checked: NOW, rows: { "example/widget#1": { kind: "pr", linked: [], updated: at(NOW) } } });
  assert.equal(found.inventory.complete, true);
  assert.deepEqual(found.inventory.missing, []);
  assert.deepEqual(found.inventory.pending, []);
  assert.equal(found.inventory.total, 1);
});

test("inventory keeps parked and release status and checks repository names literally", () => {
  const pr = { kind: "pr", linked: [], updated: at(NOW), title: "Fix" };
  const seen = data(row({
    inventory: { owner: "example", checked: NOW, private_checked: NOW, private_issues: { all: true, rows: [], failed: 0 }, rows: { "example/widget#1": pr, "example/widget#2": pr } },
    pulls: pulls({ ready: [pull(1, { release: true })], parked: [pull(2, { parked: at(NOW) })] }),
    waiting: waiting([item(3, { repo: "example/discussions" }), item(4, { path: "discussions" }), item(5)]),
  }));
  assert.deepEqual(seen.inventory.missing, ["example/discussions#3", "example/widget#5"]);
  assert.equal(seen.inventory.warning, "2 open items seen elsewhere are missing from the last inventory snapshot (2027-01-15 08:00:00 UTC).");
  assert.equal(seen.inventory.complete, false);
  assert.match(seen.inventory.groups[0].rows[0].meta, /Release · Ready to merge/);
  assert.match(seen.inventory.groups[3].rows[0].why, /Parked · ready/);
  assert.equal(seen.ready.count, 0);
});

test("recent agent activity keeps an old claim current and explains the wait", () => {
  const name = "example/widget#7";
  const work = [{ name, by: { agent: "helper" }, since: at(NOW - 90000), activity: NOW, waiting: "review" }];
  const inventory = { owner: "example", checked: NOW, rows: { [name]: {
    title: "Work", kind: "issue", updated: at(NOW), linked: [],
  } } };
  assert.equal(data(row({ work, inventory })).inventory.groups[3].rows[0].why, "helper · waiting for review");
  work[0].activity -= 14400;
  assert.match(data(row({ work, inventory })).inventory.groups[0].rows[0].why, /stale claim/);
});

test("ignored open work stays counted without stale reminders", () => {
  const old = { title: "Plan", kind: "issue", linked: [], updated: at(NOW - 9 * 86400) };
  const inventory = { owner: "example", checked: NOW, rows: {
    "example/widget#1": old,
    "example/gadget#2": old,
    "example/gadget#3": { ...old, kind: "pr" },
  } };
  const seen = data(row({
    inventory,
    waiting: waiting([], {
      ignored: [item(1, { repo: "Example/Widget" })],
      ignored_repositories: [{ repo: "Example/Gadget", repo_id: 5 }],
    }),
    pulls: pulls({ ready: [pull(3, { repo: "Example/Gadget" })] }),
  }));
  assert.equal(seen.inventory.total, 3);
  assert.deepEqual(seen.inventory.missing, []);
  assert.deepEqual(seen.inventory.groups[0].rows.map((r) => r.name), ["example/gadget#3"]);
  assert.deepEqual(seen.inventory.groups[3].rows.map((r) => r.why), ["Ignored", "Repository ignored"]);
});

test("provider settings fail closed and never reuse an existing key", async () => {
  const { providers, incident } = await import("./src/providers.js");
  const key = "a".repeat(64);
  const fleet = { name: "fleet", sha256: key, delay_seconds: 600 };
  const config = (...rows) => ({ WORK_PROVIDERS: JSON.stringify(rows) });
  assert.equal(providers(config(fleet)).get("fleet").delay, 600);
  assert.equal(providers(config(fleet, { ...fleet, name: "other" })), null);
  assert.equal(providers({ ...config(fleet), TOKEN_SHA256: key.toUpperCase() }), null);
  assert.equal(providers(config({ ...fleet, delay_seconds: -1 })), null);
  assert.equal(providers({ WORK_PROVIDERS: "broken" }), null);
  const data = { id: "disk/1", resource: "oak", kind: "disk-pressure", state: "open", seq: 1, title: "Disk full" };
  const parse = (patch, length = 128) => incident(new Request("https://example.org", {
    method: "POST", body: JSON.stringify({ ...data, ...patch }), headers: { "content-length": String(length) },
  }));
  assert.deepEqual(await parse({}), data);
  for (const patch of [{ seq: 0 }, { state: "assigned" }, { title: "abc\u202edef" }, { instructions: "test" }, { delay_seconds: 0 }]) {
    assert.equal(await parse(patch), null);
  }
  assert.equal(await parse({}, 8192), null);
});

test("standalone work counts toward attention and truncated lists warn", async () => {
  const { faviconHref } = await import("./src/brand.js");
  const incident = { item: 1, title: "Low disk space", provider: "fleet", kind: "disk-pressure", resource: "oak", updated: NOW };
  const seen = data(row({ incidents: [incident] }));
  assert.equal(seen.headline, "1 incident");
  assert.equal(faviconHref(seen), "/favicon.svg?badge=inbox");
  assert.match(seen.incidents.rows[0].meta, /fleet · oak · disk-pressure/);
  const many = data(row({ incidents: Array(101).fill(incident) }));
  assert.equal(many.incidents.count, 100);
  assert.equal(many.sure, false);
  assert.match(many.headline, /At least 100 incidents/);
});

test("provider routing rejects ambiguous and unbounded agent rules", async () => {
  const { providers } = await import("./src/providers.js");
  const read = (...rules) => providers({ WORK_PROVIDERS: JSON.stringify([{ name: "fleet", sha256: "a".repeat(64), rules }]) });
  const rule = { kind: "disk-pressure", dispatch: "agent", escalate_seconds: 1800 };
  assert.deepEqual(read(rule).get("fleet").routes.get(rule.kind), { delay: 0, dispatch: { seconds: 1800, shared: false } });
  assert.equal(read(rule, rule), null);
  for (const patch of [{ dispatch: "run" }, { escalate_seconds: 0 }, { escalate_seconds: undefined }, { command: "run" }]) {
    assert.equal(read({ ...rule, ...patch }), null);
  }
});

test("private inventory replaces duplicate public rows and shows unknown separately from zero", () => {
  const name = "example/widget#1";
  const scan = { checked: 1, failed: 0, all: true, rows: [[name, at(NOW)]] };
  const input = { owner: "example", checked: NOW, private_checked: NOW, private_issues: scan };
  const read = (change) => data(row({ inventory: { ...input, ...change } })).inventory;
  const snapshot = { ...input, rows: { [name]: { title: "forbidden", linked: [] } } };
  const example = row({ inventory: snapshot, waiting: waiting([item(1, { private: true, title: "forbidden", text: "forbidden" })]) });
  const result = data(example).inventory;
  assert.deepEqual(result, JSON.parse(JSON.stringify(inbox(example, "UTC", {}, NOW).inventory)));
  assert.doesNotMatch(html(example), /forbidden/);
  assert.equal(result.total, 1);
  assert.equal(result.private_issues.count, 1);
  assert.equal(result.groups[0].rows[0].url, "https://github.com/example/widget/issues/1");
  assert.equal(result.groups[0].rows[0].why, "Waiting for your reply");
  const empty = { ...scan, rows: [] };
  assert.equal(read({ private_issues: empty }).private_issues.count, 0);
  const disagreement = data(row({ inventory: { ...input, private_issues: empty }, waiting: example.waiting }));
  assert.equal(disagreement.inventory.private_issues.count, null);
  assert.match(disagreement.inventory.warning, /private issue awaiting a reply/);
  for (const change of [{ private_checked: NOW - 901 }, { private_issues: null },
    { private_issues: { ...scan, failed: 1 } }, { private_issues: { ...scan, all: false } }]) {
    const partial = read(change);
    assert.equal(partial.private_issues.count, null);
    assert.equal(partial.complete, false);
    assert.match(partial.text, /private issues unknown/);
  }
  assert.equal(read({ private_checked: NOW - 901 }).total, 0);
});

test("integration credentials have explicit capabilities and one namespace", async () => {
  const { providers } = await import("./src/providers.js");
  const old = { name: "fleet", sha256: "a".repeat(64) };
  const build = { name: "ci", sha256: "b".repeat(64), capabilities: ["builds"] };
  const read = entry => providers({ WORK_PROVIDERS: JSON.stringify([old]), INTEGRATIONS: JSON.stringify([entry]) });
  assert.deepEqual(read(build).get("fleet").capabilities, ["work"]);
  assert.deepEqual(read(build).get("ci").capabilities, ["builds"]);
  for (const patch of [{ name: old.name }, { sha256: old.sha256 }, { capabilities: [] },
    { capabilities: undefined }, { capabilities: ["builds", "builds"] }, { capabilities: ["admin"] }]) {
    assert.equal(read({ ...build, ...patch }), null);
  }
});

test("Actions build identity requires the pinned workflow, repository and branch", async t => {
  const { exportJWK, generateKeyPair, SignJWT } = await import("jose");
  const { actionsIdentity } = await import("./src/oidc.js");
  const { providers } = await import("./src/providers.js");
  const oidc = { repository: "example/widget", repository_id: "123", audience: "https://ci.example.org/forge",
    workflow_ref: "example/widget/.github/workflows/check.yml@refs/heads/main" };
  const config = patch => providers({ INTEGRATIONS: JSON.stringify([{ name: "ci", capabilities: ["builds"], oidc, ...patch }]) });
  assert.ok(config({}));
  assert.equal(config({ capabilities: ["work"] }), null);
  assert.equal(config({ sha256: "a".repeat(64) }), null);
  assert.equal(config({ oidc: { ...oidc, workflow_ref: "*" } }), null);
  const { privateKey, publicKey } = await generateKeyPair("RS256");
  const jwk = await exportJWK(publicKey);
  const fetchKeys = t.mock.method(globalThis, "fetch", async (url, options) => {
    assert.equal(url, "https://token.actions.githubusercontent.com/.well-known/jwks");
    assert.equal(options.method, "GET");
    assert.equal(options.redirect, "manual");
    assert.equal(options.headers, undefined);
    return Response.json({ keys: [{ ...jwk, kid: "test" }] });
  });
  const verify = async patch => {
    const token = await new SignJWT({ iss: "https://token.actions.githubusercontent.com", sub: "example",
      aud: oidc.audience, repository: oidc.repository, repository_id: "123", workflow_ref: oidc.workflow_ref,
      ref: "refs/heads/main", run_id: "41", run_attempt: "2", event_name: "push", exp: Math.floor(Date.now()/1000)+60, ...patch })
      .setIssuedAt(patch.iat ?? Math.floor(Date.now()/1000)).setProtectedHeader({ alg: "RS256", kid: "test" }).sign(privateKey);
    return actionsIdentity(new Request("https://example.org", { headers: { authorization: "Bearer " + token } }), oidc);
  };
  assert.deepEqual(await verify({}), { repo: "example/widget", prefix: "41/2/" });
  assert.equal(fetchKeys.mock.callCount(), 1);
  const now = Math.floor(Date.now()/1000);
  assert.deepEqual(await verify({ iat: now + 3, nbf: now + 3 }), { repo: "example/widget", prefix: "41/2/" });
  for (const patch of [{ iat: now + 60 }, { nbf: now + 60 }, { exp: 1 }, { aud: "other" }, { iss: "other" }, { repository_id: "124" },
    { workflow_ref: "other" }, { ref: "refs/heads/other" }, { event_name: "pull_request_target" }]) {
    assert.equal(await verify(patch), null);
  }
});

test("a failed workflow that is done only stays for Undo", async () => {
  const { faviconHref } = await import("./src/brand.js");
  const failure = { run: 123, repo: "example/widget", attempt: 2, name: "<Build>", updated: NOW - 3600, item: 7 };
  for (const other of [{}, { quiet: 1, agent: "bot", agent_until: NOW + 600 }]) {
    const source = row({ failures: [{ ...failure, ...other, done_at: NOW }] });
    const seen = data(source);
    assert.equal(seen.headline, "Nothing needs you");
    assert.equal(seen.failures.count, 0);
    assert.equal(seen.handling.count, 0);
    assert.equal(faviconHref(seen), "/favicon.svg");
    assert.equal(seen.done.text, "1 just taken off the list");
    assert.deepEqual(seen.done.rows, [{
      failure: true, runId: 123, attempt: 2, title: "<Build>", name: "example/widget",
      url: "https://github.com/example/widget/actions/runs/123/attempts/2", since: at(NOW - 3600),
      meta: "example/widget · failed on main, 1 h ago",
    }]);
  }
  const both = data(row({ waiting: waiting([item(1, { done: true })]), failures: [{ ...failure, done_at: NOW }, { ...failure, run: 124, item: 8 }] }));
  assert.equal(both.headline, "1 failed workflow on main");
  assert.equal(both.done.text, "2 just taken off the list");
  assert.deepEqual(both.failures.rows.map((r) => r.runId), [124]);
});

test("a failure links to the newer run that hasn't ended, and still counts", () => {
  const failure = { run: 123, repo: "example/widget", attempt: 1, name: "Build", updated: NOW, item: 7, event: "push" };
  const shown = (change) => inbox(row({ failures: [{ ...failure, ...change }] }), "UTC", {}, NOW);
  assert.equal(shown({}).failures.rows[0].newer, null);
  const next = { newer_run: 124, newer_attempt: 1, newer_status: "waiting" };
  const seen = shown(next);
  assert.equal(seen.failures.count, 1);
  assert.match(seen.headline, /1 failed workflow on main/);
  assert.deepEqual(seen.failures.rows[0].newer, {
    run: 124, attempt: 1, status: "waiting", text: "Newer run waiting",
    url: "https://github.com/example/widget/actions/runs/124/attempts/1",
  });
  for (const [change, text] of [
    [{ newer_status: "in_progress" }, "Newer run in progress"],
    [{ newer_status: "pending" }, "Newer run queued"],
    [{ event: "workflow_dispatch" }, "Newer run waiting, maybe with other inputs"],
    [{ event: "workflow_dispatch", newer_run: 123, newer_attempt: 2 }, "Retry waiting"],
  ]) assert.equal(shown({ ...next, ...change }).failures.rows[0].newer.text, text);
  const { handling } = shown({ ...next, newer_status: "in_progress", quiet: 1, retry_until: NOW + 600 });
  assert.equal(handling.rows[0].newer.text, "Newer run in progress");
  assert.doesNotMatch(handling.rows[0].meta, /Retry running/);
});

test("investigations stay available without counting as actionable failures", () => {
  const source = row({ failures: [{ run: 123, repo: "example/widget", attempt: 1, name: "Build", updated: NOW,
    item: 7, agent: "bot", agent_until: NOW + 600, quiet: 1 }] });
  for (const seen of [data(source), inbox(source, "UTC", {}, NOW)]) {
    assert.equal(seen.failures.count, 0);
    assert.doesNotMatch(seen.headline, /failed workflow/);
    assert.match(seen.handling.rows[0].meta, /incident 7 · bot \(investigating\)/);
  }
});
