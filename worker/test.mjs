// Tests of the status page. `worker/test` runs them.

import assert from "node:assert/strict";
import { test } from "node:test";
import { doubts, render } from "./src/page.js";

const NOW = 1_800_000_000;
const at = (seconds) => new Date(seconds * 1000).toISOString();

function row(change = {}, status = {}) {
  return {
    report: JSON.stringify({
      status: {
        doubts: [],
        list: { at: at(NOW - 600), counted: 120, saved: 120 },
        saved: { arrivals: 130, threads: 121, subjects: 119, unrecognized: 2, unlisted: 1 },
        gaps: [],
        first_check: at(NOW - 86400),
        ...status,
      },
      longest_without_check: 300,
      longest_without_list: 2700,
    }),
    current: 1,
    last_check: NOW - 30,
    error: null,
    ...change,
  };
}

test("a fresh report without doubts is sure", () => {
  assert.deepEqual(doubts(row(), NOW), []);
  const html = render(row(), NOW, "America/Chicago", "n");
  assert.match(html, /<title>Sure/);
  assert.match(html, /<dt>Missing<\/dt><dd>0</);
});

test("the page never claims more than it knows", () => {
  const why = (r, now = NOW) => doubts(r, now).join(" ");
  assert.match(why({}), /hasn't read the list/);
  assert.match(why(row({ last_check: NOW - 301 })), /last successful check was 5 minutes ago/);
  assert.match(why(row({ last_check: null })), /last successful check/);
  assert.match(why(row({ current: 0 })), /didn't get the result/);
  assert.match(why(row({ last_check: NOW + 2100 }), NOW + 2101), /complete read of the list was 45/);
  assert.match(why(row({}, { doubts: ["Nothing was checked."] })), /Nothing was checked/);
  assert.match(render({}, NOW, undefined, "n"), /<title>Not sure/);
});

test("text from outside stays text", () => {
  const html = render(row({ error: "<script>alert('x')</script>" }), NOW, undefined, "n");
  assert.ok(!html.includes("<script"));
  assert.match(html, /&#60;script&#62;/);
});

const url = process.env.GUICHET_TEST_URL;
test("only someone who signed in sees the page", { skip: !url }, async () => {
  const get = (base, init) => fetch(`${base}/`, init);
  const token = { authorization: `Bearer ${process.env.GUICHET_TEST_TOKEN}` };
  for (const headers of [{}, token, { "cf-access-jwt-assertion": "x.y.z" }]) {
    assert.equal((await get(url, { headers })).status, 401);
  }
  const res = await get(process.env.GUICHET_TEST_SIGNED_IN_URL);
  assert.equal(res.status, 200);
  assert.match(res.headers.get("content-security-policy"), /default-src 'none'/);
  // The Rust test before this one left a report in the database.
  assert.match(await res.text(), /<dt>GitHub lists<\/dt><dd>\d+</);
  // Signing in doesn't open the database.
  const batch = await fetch(`${process.env.GUICHET_TEST_SIGNED_IN_URL}/batch`, { method: "POST", body: "[]" });
  assert.equal(batch.status, 401);
});
