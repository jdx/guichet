// Tests of what the page says, without a Worker or a browser.

import assert from "node:assert/strict";
import { test } from "node:test";
import { NOW, SETTINGS, STATES, at, deployment, deploys, item, pull, pulls, row, waiting } from "./examples.mjs";
import { deploymentSite, waitingDeployments } from "./src/deployments.js";
import { approvalPage, approveLink, doubts, holes, inbox, render, renderError, stuckHours, view } from "./src/page.js";
import { activity } from "./src/activity.js";

const html = (row, settings = SETTINGS) => render(row, NOW, "America/Chicago", "n", settings);
const headline = (page) => /<h1[^>]*>(.*?)<\/h1>/.exec(page)[1].replace(/<[^>]+>/g, "");
/** Every link, wherever it goes, so that an unexpected one is noticed. */
const links = (page) => [...page.matchAll(/href="([^"]*)"/g)].map(([, link]) => link);
/** The row of something, up to the next one. */
const part = (page, id) => page.slice(page.indexOf(`id="${id}"`)).split(/<div class="row|<\/section>/)[0];
const text = (page) => page.replace(/<[^>]+>/g, "|").replaceAll("&#39;", "'");

test("checking repository access cannot look like an empty inbox", () => {
  const page = html(row({ failures: null }));
  assert.match(page, /Failed workflows are hidden/);
  assert.equal(inbox(row({ failures: null }), "UTC", {}, NOW).failures, null);
  assert.equal(inbox(row({ failures: [] }), "UTC", {}, NOW).failures.count, 0);
  const failed = html(row({ failures: [{ run: 123, repo: "example/widget", attempt: 1, name: "Build", updated: NOW }] }));
  assert.match(part(failed, "failure-123"), /class="inspect"/);
  assert.doesNotMatch(headline(page), /Nothing needs you/);
});

test("a fresh report without doubts is sure", () => {
  assert.deepEqual([doubts(row(), NOW), holes(row(), NOW)], [[], []]);
  const page = html(row());
  assert.match(page, /<span id="state">Nothing missed, 1 min ago</);
  assert.equal(headline(page), "Nothing needs you");
  assert.doesNotMatch(page, /id="doubt"/);
  assert.match(page, /GitHub lists 1,853 threads, and all of them are saved/);
  assert.match(page, /No gaps since Jan 14, 2027/);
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
    [{ deploys: deploys([], { behind: 2 }) }, {}, /look for waiting deployments in 2 repositories/],
  ];
  for (const [change, status, why] of cases) {
    const full = row({ ...some, ...change }, status);
    assert.match([...doubts(full, NOW), ...holes(full, NOW)].join(" "), why);
    const page = html(full);
    assert.equal(headline(page), "At least 1 waiting for you", `${why}`);
    assert.match(page, /id="doubt".*href="https:\/\/github\.com\/notifications"/);
    const empty = html({ ...full, waiting: { ...full.waiting, items: [] } });
    assert.equal(headline(empty), "guichet can't say if anything needs you", `${why}`);
    for (const page_ of [page, empty]) assert.doesNotMatch(page_, /Nothing missed|Nothing needs you|<script(?! type="module" src="\/live.js">)/);
  }
  assert.match(html(row({ report: null })), /<b>Not complete yet</);
  assert.match(html(STATES.first), /<b>Not complete yet</);
  assert.match(html(STATES.unsure), /<b>Something may be missing here</);
  assert.equal(headline(html({})), "guichet can't say if anything needs you");
});

test("the headline leads to each list and leaves out what is empty", () => {
  assert.equal(headline(html(STATES.normal)), "2 deployments to approve, 5 waiting for you, 5 ready to merge, 2 with only CI left and 1 stuck");
  assert.deepEqual(links(html(STATES.normal)).filter((link) => link.startsWith("#")), ["#inbox", "#ship", "#agents", "#deployments", "#waiting", "#ready", "#ci", "#stuck"]);
  for (const id of ["deployments", "waiting", "ready", "ci", "stuck"]) assert.ok(html(STATES.normal).includes(`<h2 id="${id}">`));
  const page = html(row({ pulls: pulls({ stuck: [pull(1)] }) }));
  assert.equal(headline(page), "1 stuck");
  assert.doesNotMatch(page, /<h2 id="(waiting|ready|ci)">/);
});

test("a deployment has the link to where it is approved", () => {
  const page = html(row({ deploys: deploys([
    deployment(501, { url: "https://releases.example/release?key=1", pull: { number: 7, title: "Add <a> lever" } }),
    deployment(502, { note: "guichet doesn't know where", pull: null, age: 30 }),
  ], { others: 2 }) }));
  assert.equal(headline(page), "2 deployments to approve");
  const first = part(page, "run-501-live");
  assert.match(first, /href="https:\/\/github\.com\/example\/widget\/actions\/runs\/501">deploy-site wants to deploy to live</);
  assert.match(first, /example\/widget · #7 Add &#60;a&#62; lever · commit 1a2b3c4 · waiting for 12 min</);
  assert.match(first, /<a class="button" href="https:\/\/releases\.example\/release\?key=1"[^>]*>Approve</);
  const second = part(page, "run-502-live");
  assert.match(text(second), /commit 1a2b3c4 · waiting for less than a minute · guichet doesn't know where\|.*\|Look\|/);
  assert.match(text(page), /2 waiting deployments aren't listed, because you can't approve them/);
  assert.equal(headline(html(row({ deploys: deploys([deployment(1)]) }))), "1 deployment to approve");
  const [json] = view(row({ deploys: deploys([deployment(501)]) }), NOW, "America/Chicago").deployments.rows;
  const { repo, workflow, environment, commit, pull, since, url, run } = json;
  assert.deepEqual({ repo, workflow, environment, commit, pull, since, url, run }, {
    repo: "example/widget", workflow: "deploy-site", environment: "live", commit: "1a2b3c4d".repeat(5),
    pull: { number: 7, title: "Add a lever" }, since: at(NOW - 720), url: run, run: "https://github.com/example/widget/actions/runs/501",
  });
});

test("the site for deployments is only asked with its key", async (t) => {
  assert.deepEqual(deploymentSite(undefined), {});
  assert.deepEqual(deploymentSite(" https://releases.example/list "), { address: "https://releases.example" });
  assert.match(html(row(), { DEPLOYMENTS: "releases.example" }), /DEPLOYMENTS doesn&#39;t start with an https address/);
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

test("only what is on the approval page has a link to it", () => {
  const link = (number, repo = "example/widget") => `https://github.com/${repo}/pull/${number}`;
  assert.equal(approveLink([link(6), link(7)], SETTINGS.APPROVALS), "https://approve.example/confirm?pr=https%3A%2F%2Fgithub.com%2Fexample%2Fwidget%2Fpull%2F6&pr=https%3A%2F%2Fgithub.com%2Fexample%2Fwidget%2Fpull%2F7");
  for (const [links, setting] of [[[], SETTINGS.APPROVALS], [[link(7)], undefined], [[link(7, "example/other")], SETTINGS.APPROVALS]]) {
    assert.equal(approveLink(links, setting), null);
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
    const page = part(html(row({ waiting: waiting([item(7, change)]) })), "w7");
    assert.ok(text(page).includes(`|${kind}|`), kind);
    assert.match(page, /name="item" value="7"><input type="hidden" name="until" value="1799996400"><button aria-label="Done: Example 7">/);
  }
  const named = part(html(row({ waiting: waiting([item(7, { title: null })]) })), "w7");
  assert.match(named, /href="https:\/\/github\.com\/example\/widget\/issues\/7">example\/widget#7</);
});

test("a row shows how the last word begins", () => {
  const page = html(row({ waiting: waiting([item(7, { text: "It <works>" }), item(8)]) }));
  assert.match(part(page, "w7"), /<q class="said">It &#60;works&#62;<\/q>/);
  // It has none, or guichet hasn't read it yet.
  assert.doesNotMatch(part(page, "w8"), /class="said"/);
});

test("a reply on something that is claimed says who has it", () => {
  const claim = { by: { agent: "<claude>", session: "0b5c" }, since: at(NOW - 2 * 86400) };
  const page = part(html(row({ waiting: waiting([item(7, { claim }), item(8)]) })), "w7");
  assert.match(page, /example\/widget#7 · someone, 1 h ago · claimed by &#60;claude&#62; 2 days ago, but not answered</);
  assert.doesNotMatch(part(html(row({ waiting: waiting([item(8)]) })), "w8"), /claimed/);
});

test("what is done leaves the list, and can be taken back", () => {
  const items = [item(1, { done: true }), ...Array.from({ length: 9 }, (_, i) => item(i + 2, { age: i * 86400 }))];
  const page = html(row({ waiting: waiting(items) }));
  assert.equal(headline(page), "9 waiting for you");
  assert.doesNotMatch(page, /id="w1"/);
  const undo = page.slice(page.indexOf('id="done"'), page.indexOf('id="work"'));
  assert.match(undo, /<summary>1 just taken off the list<.*issues\/1">Example 1<.*action="\/undo".*value="1".*Undo</);
  const [shown, more] = page.split('id="more-waiting"');
  assert.equal(shown.match(/class="row wait"/g).length, 6);
  assert.match(more, /<summary>3 more, the oldest from 8 days ago</);
  assert.equal(more.match(/class="row wait"/g).length, 3);
  // One or two more are shown.
  assert.doesNotMatch(html(row({ waiting: waiting(items.slice(0, 9)) })), /more-waiting/);
  const last = html(row({ waiting: waiting([item(1, { done: true })]) }));
  assert.equal(headline(last), "Nothing needs you");
  assert.match(last, /Undo</);
  assert.doesNotMatch(last, /Waiting for you/);
  assert.doesNotMatch(html(row()), /id="done"/);
});

test("what is ignored isn't counted, and is behind a line at the end", () => {
  const page = html(row({ waiting: waiting([item(2)], { ignored: STATES.normal.waiting.ignored }) }));
  assert.equal(headline(page), "1 waiting for you");
  assert.match(part(page, "w2"), /action="\/ignore"><input type="hidden" name="item" value="2"><button aria-label="Ignore: Example 2">/);
  const fold = page.slice(page.indexOf('id="ignored"'), page.indexOf('id="proof"'));
  assert.match(fold, /<summary>1 ignored<.*issues\/70">Yet another &#60;idea&#62;<.*ignored 3 days ago.*action="\/unignore".*value="70".*Stop ignoring</);
  assert.doesNotMatch(html(row()), /id="ignored"/);
});

test("what is hidden isn't stuck, but is counted and can be shown again", () => {
  const stuck = pull(8, { title: "A <lever>", why: ["it has a conflict"] });
  const listed = html(row({ pulls: pulls({ stuck: [stuck] }) }));
  assert.match(listed, /action="\/hide"><input type="hidden" name="pull" value="example\/widget#8"><button aria-label="Hide: A &#60;lever&#62;">Hide</);
  assert.doesNotMatch(listed, /id="hidden"/);
  const hidden = { ...stuck, hidden: at(NOW - 7200) };
  const page = html(row({ pulls: pulls({ hidden: [hidden] }) }));
  assert.equal(headline(page), "Nothing needs you");
  assert.doesNotMatch(page, /action="\/hide"|No visible pull requests/);
  const fold = page.slice(page.indexOf('id="hidden"'), page.indexOf('id="proof"'));
  assert.match(fold, /<summary>1 pull request of yours hidden<.*ship\/example\/widget\/8">A &#60;lever&#62;<.*it has a conflict · hidden 2 h ago.*action="\/unhide".*value="example\/widget#8".*Show again</);
  // Once it is ready, it is where it belongs, and a release is only counted.
  assert.equal(headline(html(row({ pulls: pulls({ ready: [hidden] }) }))), "1 ready to merge");
  const release = html(row({ pulls: pulls({ hidden: [{ ...hidden, release: true }] }) }));
  assert.doesNotMatch(release, /id="hidden"/);
  assert.match(release, /1 release pull request of yours isn&#39;t listed/);
});

test("what guichet can't see is said, and has no button", () => {
  const page = html(STATES.blind);
  assert.equal(headline(page), "Nothing needs you that guichet can see");
  const reports = part(page, "reports");
  assert.match(text(reports), /Security reports\|.*can't see which of 13 are still open.*example\/lathe\| \(12\), \|example\/widget\| \(1\).*newest 2 days ago/);
  assert.doesNotMatch(reports, /<button|<form/);
  assert.match(page, /1 that guichet can't look into.*private\/issues\/4">Something private</);
  // They come first.
  const normal = html(STATES.normal);
  assert.ok(normal.indexOf('id="reports"') < normal.indexOf('id="w1"'));
  for (const id of ["blind", "normal"]) assert.match(html(STATES[id]), /Nothing missed/);
});

const confirm = (...numbers) => `https://approve.example/confirm?${numbers.map((n) => `pr=https%3A%2F%2Fgithub.com%2Fexample%2Fwidget%2Fpull%2F${n}`).join("&#38;")}`;

test("pull requests lead to the approval page, or to GitHub where there is none", () => {
  const ready = [
    pull(1),
    pull(2, { below: [[1, false]], onto: "one" }),
    pull(3, { below: [[2, false], [1, false]], onto: "two" }),
    pull(4, { below: [[5, true]], onto: "five" }),
    pull(5, { approved: true }),
    pull(6, { repo: "example/other", onto: "<i>", size: null }),
  ];
  const page = html(row({ pulls: pulls({ ready }) }));
  const button = (number, repo = "widget") => /class="button" href="([^"]+)"[^>]*>([^<]+)</.exec(part(page, `pr-example/${repo}#${number}`)).slice(1);
  assert.deepEqual(button(1), [confirm(1), "Approve"]);
  assert.deepEqual(button(2), [confirm(1, 2), "Approve both"]);
  assert.deepEqual(button(3), [confirm(2, 1, 3), "Approve all 3"]);
  assert.deepEqual(button(4), [confirm(4), "Approve"]);
  assert.match(part(page, "pr-example/widget#5"), /class="github" href="https:\/\/github.com\/example\/widget\/pull\/5" target="_blank"/);
  assert.match(part(page, "pr-example/other#6"), /href="\/ship\/example\/other\/6"/);
  assert.match(part(page, "pr-example/widget#2"), /#2 · \+41 −9 · on top of #1 · 1 h ago/);
  assert.match(part(page, "pr-example/other#6"), /#6 · goes into &#60;i&#62; · 1 h ago/);
  assert.ok(page.includes(`<a class="button main all" href="${confirm(1, 2, 3, 4)}">Look at these 4 and approve<`));

  // Without a valid setting, only Ship and GitHub links remain for pull requests.
  for (const none of [undefined, "", " ", "example/widget", "javascript:alert(1) example/widget", "http://approve.example example/widget"]) {
    const page = html(row({ pulls: pulls({ ready }) }), { APPROVALS: none });
    assert.ok(links(page).every((link) => /^(https:\/\/github\.com\/|#|\/ship\/[\w.-]+\/[\w.-]+\/\d+$|\/activity$|\/preview\/report$|\/$)/.test(link)), none);
    assert.equal(page.includes("APPROVALS doesn&#39;t start with an https address"), Boolean(none?.trim()));
  }
  const { has } = approvalPage(SETTINGS.APPROVALS);
  assert.ok(has("https://github.com/Example/Widget/pull/7"));
  for (const link of ["https://github.com/example/widget/issues/7", "https://github.com/example/other/pull/7", "https://example.com/example/widget/pull/7"]) {
    assert.ok(!has(link), link);
  }
});

test("releases aren't listed, but counted", () => {
  const release = (number) => pull(number, { release: true, why: ["made up"] });
  const only = html(row({ pulls: pulls({ ready: [release(1), release(2)], ci: [release(5)], stuck: [release(3)], rest: [release(4)] }) }));
  assert.equal(headline(only), "Nothing needs you");
  assert.doesNotMatch(only, /pull\/\d|not ready yet|class="button main all"/);
  assert.match(text(only), /5 release pull requests of yours aren't listed/);

  const mixed = html(row({ pulls: pulls({ ready: [release(1), pull(5), pull(6)] }) }));
  assert.equal(headline(mixed), "2 ready to merge");
  assert.ok(mixed.includes(`href="${confirm(5, 6)}">Look at all 2 and approve<`));
  assert.match(text(mixed), /1 release pull request of yours isn't listed/);
  assert.doesNotMatch(html(row()), /release pull request/);
});

test("the approval page on Cloudflare works the same, but needs a sign-in", () => {
  const ready = [
    pull(1),
    pull(2, { below: [[1, false]], onto: "one" }),
    pull(3, { below: [[9, true]], onto: "nine" }),
    pull(4, { approved: true, onto: "five" }),
    pull(6, { repo: "example/other", onto: "six" }),
    pull(200, { below: Array.from({ length: 50 }, (_, i) => [100 + i, false]), onto: "many" }),
  ];
  // `single` is the word from when it took one at a time.
  for (const word of ["cloudflare", "single"]) {
    const APPROVALS = `https://approve.example ${word} example/widget`;
    const page = html(row({ pulls: pulls({ ready, rest: [pull(7, { why: ["made up"] })] }) }), { APPROVALS });
    const button = (number, repo = "widget") => /class="button" href="([^"]+)"[^>]*>([^<]+)</.exec(part(page, `pr-example/${repo}#${number}`)).slice(1);
    const github = (number, repo = "widget") => `https://github.com/example/${repo}/pull/${number}`;
    assert.deepEqual(button(1), [confirm(1), "Approve"]);
    assert.deepEqual(button(2), [confirm(1, 2), "Approve both"]);
    assert.deepEqual(button(3), [confirm(3), "Approve"]);
    assert.ok(part(page, "pr-example/widget#4").includes(`class="github" href="${github(4)}" target="_blank"`));
    assert.ok(part(page, "pr-example/other#6").includes(`class="github" href="${github(6, "other")}" target="_blank"`));
    assert.deepEqual(button(200), ["https://approve.example/", "Approval page"]);
    const approvals = links(page).filter((link) => link.startsWith("https://approve.example"));
    assert.deepEqual(approvals, [confirm(1), confirm(1, 2), confirm(3), "https://approve.example/", confirm(1, 2, 3), "https://approve.example/"]);
    assert.match(page, /It needs your sign-in and your passkey/);
    assert.ok(!page.includes("The setting"));
  }

  const wrong = html(row({ pulls: pulls({ ready }) }), { APPROVALS: "https://approve.example cloudflair example/widget" });
  assert.match(wrong, /The setting APPROVALS has &#34;cloudflair&#34;, which isn&#39;t a repository/);
});

test("at most 50 are approved at once, and never one without what is below", () => {
  const button = (ready) => /class="button main all" href="([^"]+)">([^<]+)</.exec(html(row({ pulls: pulls({ ready }) })));
  const many = (n) => Array.from({ length: n }, (_, i) => pull(i + 1));
  assert.equal(button(many(1)), null);
  assert.match(button(many(50))[2], /^Look at all 50 /);
  const [, link, label] = button([...many(49), pull(200, { below: [[199, false]] }), ...many(60).slice(49)]);
  assert.match(label, /^Look at 50 of 62 and approve$/);
  // Two, as many as are ready, but not the same.
  assert.match(button([pull(1, { repo: "example/other" }), pull(3, { below: [[2, false]] })])[2], /^Look at these 2 /);
  assert.equal(link.match(/pr=/g).length, 50);
  assert.doesNotMatch(link, /%2F(200|199)(&|$)/);
});

test("a stack that is too long for one approval leads to the whole list", () => {
  const below = (n) => Array.from({ length: n }, (_, i) => [i + 1, false]);
  const top = (n) => part(html(row({ pulls: pulls({ ready: [pull(99, { below: below(n) })] }) })), "pr-example/widget#99");
  assert.match(top(49), /class="button" href="[^"]+confirm[^"]+"[^>]*>Approve all 50</);
  assert.match(top(50), /class="button" href="https:\/\/approve\.example\/"[^>]*>Approval page</);
});

test("what isn't ready says why", () => {
  const page = html(STATES.normal);
  assert.match(text(part(page, "pr-example/lathe#409")), /failed: test \(windows-latest\), and nobody has worked on it for 5 h\|/);
  assert.match(text(page), /3 other pull requests of yours, not ready yet, or merging by itself.*#2240 · reviewer is still reviewing/);
  assert.match(text(part(page, "pr-example/lathe#422")), /example\/lathe#422 · 2 checks still running/);
  // What needs more than CI isn't there.
  const [ci] = /<section id="s-ci">.*?<\/section>/.exec(page);
  assert.deepEqual(ci.match(/id="pr-[^"]+/g), ['id="pr-example/lathe#422', 'id="pr-example/lathe#423']);
  assert.equal(headline(html(row({ pulls: pulls({ ci: [pull(1, { why: ["1 check still running"] })] }) }))), "1 with only CI left");
  assert.match(page, /href="https:\/\/approve.example\/">Everything on the approval page/);
  assert.deepEqual([undefined, "", " 12 ", "0"].map((s) => stuckHours(s).hours), [4, 4, 12, 0]);
  for (const wrong of ["soon", "-1", "1e9", "0.5"]) {
    assert.match(html(row(), { STUCK_HOURS: wrong }), /STUCK_HOURS isn&#39;t a whole number/);
  }
});

test("the page shows what is being worked on", () => {
  assert.match(html(row()), /Nothing is being worked on/);
  assert.match(html(STATES.normal), /<details class="fold" id="work"><summary>2 being worked on<.*issues\/2229">example\/widget#2229<\/a><br><span class="meta">claude, started 25 min ago · 0b5c</);
  // It is open if there is nothing else.
  assert.match(html(STATES.empty), /id="work" open>/);
});

test("the page shows how it knows that nothing is missing", () => {
  const page = (comparison, more) => text(html(row({}, { comparison, ...more })));
  for (const none of [undefined, null]) {
    assert.match(page(none), /no result of a second, separate check/);
    assert.doesNotMatch(page(none), /overdue/);
  }
  const found = { at: at(NOW - 7200), missing: 0, late: 0, unread: 0 };
  assert.match(page(found), /separate check found nothing missing 2 h ago/);
  assert.match(page({ ...found, missing: 2, late: 1, unread: 3 }), /2 missing, 1 late, 3 not checked/);
  assert.doesNotMatch(page(found), /overdue/);
  assert.match(page({ ...found, at: at(NOW - 43201) }), /nothing is missing\. \|One check is overdue/);
  const gap = { from: at(NOW - 9000), to: at(NOW - 8000), covered: true, removed: 0 };
  assert.match(page(found, { gaps: [gap] }), /Gap from .* to .*: covered; a thread marked done in it may not show/);
  assert.match(text(html(row({ error: "<oh>" }))), /The latest check failed: &#60;oh&#62;/);
});

test("`guichet inbox --json` says the state of each pull request", () => {
  const { ready, ci, stuck, rest } = view(STATES.normal, NOW, "America/Chicago", SETTINGS);
  const states = (list) => list.rows.map(({ state }) => state);
  assert.deepEqual([ready, ci, stuck, rest].map(states), [Array(5).fill("ready"), ["settled", "settled"], ["settled"], ["settling", "settled", "settled"]]);
});

test("what merges by itself stays behind the line, with the reason", () => {
  const why = ["1 check still running", "it merges by itself, because auto-merge is on"];
  const itself = (number) => pull(number, { state: "settled", why, auto_merge: true, merges_itself: true });
  const page = (rest) => html(row({ pulls: pulls({ rest }) }));
  const one = page([itself(1)]);
  assert.equal(headline(one), "Nothing needs you");
  assert.match(text(one), /1 other pull request of yours, merging by itself.*#1 · 1 check still running · it merges by itself, because auto-merge is on/);
  assert.match(one, /data-status="Merges by itself"/);
  assert.match(text(page([itself(1), itself(2)])), /2 other pull requests of yours, merging by themselves/);
  const unready = pull(3, { state: "settled", why: ["made up"] });
  assert.match(text(page([itself(1), unready])), /2 other pull requests of yours, not ready yet, or merging by itself/);
  assert.match(text(page([unready])), /1 other pull request of yours, not ready yet\|/);

  // One that waits for the user's approval keeps its place and its link.
  const all = { ready: [pull(4, { auto_merge: true })], ci: [pull(5, { auto_merge: null })], stuck: [pull(6, { auto_merge: true, why: ["it has a conflict"] })], rest: [itself(1)] };
  const seen = view(row({ pulls: pulls(all) }), NOW, "America/Chicago", SETTINGS);
  assert.equal(seen.ready.rows[0].next.url, confirm(4));
  assert.deepEqual([seen.ready, seen.ci, seen.stuck, seen.rest].map(({ rows }) => rows[0].auto_merge), [true, null, true, true]);
  assert.equal(seen.rest.rows[0].merges_itself, true);
});

test("`guichet inbox` gets the same lists as the page", () => {
  const unescape = (text) => text.replace(/&#(\d+);/g, (_, code) => String.fromCharCode(code));
  for (const [name, state] of Object.entries(STATES)) {
    const page = html(state);
    const seen = view(state, NOW, "America/Chicago", SETTINGS);
    assert.equal(seen.headline, unescape(headline(page)), name);
    const { deployments, waiting, ready, ci, stuck, unseen, hidden, rest, work, done, ignored } = seen;
    const rows = [...deployments.rows, ...waiting.rows, ...ready.rows, ...ci.rows, ...stuck.rows, ...[done, unseen, rest, hidden, work, ignored].flatMap((fold) => fold?.rows ?? [])];
    // Each title in the order of the page, with what is said about it.
    const said = unescape(text(page));
    let from = 0;
    for (const { title, meta, why } of rows) {
      for (const part of [title, meta ?? why]) {
        from = said.indexOf(part, from);
        assert.ok(from >= 0, `${name}: ${part}`);
        from += part.length;
      }
    }
    const listed = page.match(/class="row( wait)?" id="/g)?.length ?? 0;
    assert.equal(listed, deployments.rows.length + waiting.rows.length + ready.rows.length + ci.rows.length + stuck.rows.length, name);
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
    pulls: pulls({ ready: [pull(1, { ...thing, onto: bad })], ci: [pull(4, { ...thing, why: [bad] })], stuck: [pull(2, { ...thing, why: [bad] })], rest: [pull(3, { ...thing, why: [bad] })] }),
    work: [{ ...thing, by: { agent: bad, session: bad }, since: at(NOW) }],
  });
  for (const page of [html(evil, { APPROVALS: bad, STUCK_HOURS: bad }), renderError(bad, NOW, "America/Chicago", "n")]) {
    assert.equal(page.match(/<script/g).length, 1);
    assert.ok(!page.includes("alert('x')"));
  }
});

test("an error never looks like an empty list", () => {
  const page = renderError("the database failed", NOW, "America/Chicago", "n");
  assert.equal(headline(page), "guichet can't show your lists");
  assert.match(page, /the database failed, at Jan 15, 2027, 2:00:00 AM/);
  assert.deepEqual(links(page), ["/", "https://github.com/notifications"]);
  assert.doesNotMatch(page, /Nothing needs you|Nothing missed/);
});

test("repository activity keeps filters through pagination and labels incomplete coverage", async () => {
  const params = new URLSearchParams({ owner: "example", search: '"><script>', since: "2026-01-01", state: "unanswered", repo: "ignored" });
  const response = await activity(params, "UTC", async (filters) => {
    assert.deepEqual(filters, { kind: "all", owner: "example", search: '"><script>', since: "2026-01-01T00:00:00Z", unanswered: true, open: false, after: undefined });
    return { coverage: { included: 3, repositories: 4, stale: 1 }, checked: "2026-01-04T08:00:00Z", next: "1767398400000.42.discussion.example/widget.js",
      entries: [{ repo: "example/widget", kind: "discussion", number: 42, title: "<img src=x>", closed: false,
        updated: "2026-01-03T00:00:00Z", comments: 0 }] };
  });
  assert.equal(response.status, 200);
  assert.equal(response.headers.get("cache-control"), "no-store");
  assert.match(response.headers.get("content-security-policy"), /default-src 'none'/);
  const body = await response.text();
  assert.match(body, /3 of 4 repositories included/);
  assert.match(body, /Coverage is incomplete/);
  assert.match(body, /older than 15 minutes/);
  assert.match(body, /0 comments/);
  assert.doesNotMatch(body.replace('<script type="module" src="/saved-views.js"></script>', ""), /<script|<img/);
  assert.match(body, /Unanswered issues/);
  assert.match(body, /Discussions · 7 days/);
  assert.ok(links(body).includes("https://github.com/example/widget/discussions/42"));
  const older = links(body).at(-1).replaceAll("&#38;", "&");
  const query = new URL(older, "https://example.org").searchParams;
  assert.equal(query.get("after"), "1767398400000.42.discussion.example/widget.js");
  assert.equal(query.get("search"), params.get("search"));
  assert.equal(query.get("kind"), "all");
  assert.equal(query.get("state"), "unanswered");
  assert.equal(query.has("repo"), false);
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
  assert.match(await error.text(), /Unable to load activity.*&#60;no catalog&#62;/);
  const page = await activity(params, "UTC", () => ({ coverage: { included: 3, repositories: 3, stale: 0 }, entries: [], next: "more" }));
  assert.match(await page.text(), /No matching entries on this page.*Older activity/);
});

test("invalid activity filters return a client error before querying D1", async () => {
  for (const filters of [{ kind: "missing" }, { state: "missing" }, { owner: "@example" }, { search: "é".repeat(257) },
    { since: "2026-02-31" }, { since: "2026-13-01" }, { after: "missing" },
    { after: "999999999999999999999.1.issue.example/widget" }]) {
    const response = await activity(new URLSearchParams(filters), "UTC", () => assert.fail("unexpected read"));
    assert.equal(response.status, 400);
  }
});

test("quiet activity keeps the oldest check visible and warns about overdue or excluded data", async () => {
  const render = async (repositories, overdue) => (await activity(new URLSearchParams(), "UTC", () => ({
    coverage: { included: 2, repositories, stale: 2, freshness: { overdue, failed: repositories - 2, expired: 0, unchecked: 0 } },
    checked: "2026-01-04T08:00:00Z", entries: [],
  }))).text();
  const quiet = await render(2, 0);
  assert.match(quiet, /Oldest check/);
  assert.doesNotMatch(quiet, /class="doubt"|older than 15 minutes/);
  const late = await render(3, 2);
  assert.match(late, /Excluded 1 with failed checks/);
  assert.match(late, /older than 12 hours and 15 minutes/);
});
