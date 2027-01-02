import assert from "node:assert/strict";
import { test } from "node:test";
import { connect, deliver, forward, observe } from "./entrepot-incidents.mjs";

const report = (seen, ...names) => ({ format: 1, machines: [{
  name: "elm", seen, state: names.length ? "warn" : "ok",
  checks: names.map(name => ({ name, state: "warn", text: "do not forward" })),
}] });

test("one incident per kind until a newer, healthy fleet report", async t => {
  const db = connect(":memory:", "https://example.org", "fleet");
  t.after(() => db.close());
  const output = [];
  const flush = () => deliver(db, body => output.push(JSON.parse(body)));
  observe(db, "oak", report(10, "disk /", "disk /data", "OS updates"));
  await flush();
  assert.deepEqual(output.map(x => x.kind), ["disk-pressure", "os-update"]);
  assert.doesNotMatch(JSON.stringify(output), /elm|forward|\/data/);
  observe(db, "oak", report(11, "disk /data", "OS updates"));
  observe(db, "oak", report(9));
  for (const state of ["silent", "late", "never", "unusable", "fail"]) {
    const bad = report(12);
    bad.machines[0].state = state;
    assert.throws(() => observe(db, "oak", bad));
  }
  assert.throws(() => observe(db, "pine", report(13)));
  await flush();
  assert.equal(output.length, 2);
  observe(db, "oak", report(14, "OS updates"));
  await flush();
  assert.equal(output[2].state, "cancelled");
  assert.equal(output[2].id, output[0].id);
  assert.equal(output[2].seq, 2);
  observe(db, "oak", report(15, "OS updates", "disk /"));
  await flush();
  assert.notEqual(output[3].id, output[0].id);
});

test("retry a lost response and preserve a pending cancellation", async t => {
  const db = connect(":memory:", "https://example.org", "fleet");
  t.after(() => db.close());
  observe(db, "oak", report(10, "disk /"));
  let first;
  await assert.rejects(deliver(db, body => { first = body; throw Error("offline"); }));
  observe(db, "oak", report(11, "disk /"));
  await deliver(db, body => {
    assert.equal(body, first);
    observe(db, "oak", report(12));
  });
  const sent = [];
  await deliver(db, body => sent.push(JSON.parse(body)));
  assert.equal(sent[0].id, JSON.parse(first).id);
  assert.equal(sent[0].state, "cancelled");
  await deliver(db, () => assert.fail("already delivered"));
});

test("a failed observation still drains pending reports and fails the pass", async t => {
  const db = connect(":memory:", "https://example.org", "fleet");
  t.after(() => db.close());
  const sent = [];
  const pass = input => forward(db, "oak", () => input, body => sent.push(JSON.parse(body)));
  observe(db, "oak", report(10, "disk /"));
  const silent = report(11);
  silent.machines[0].state = "silent";
  await assert.rejects(pass(JSON.stringify(silent)), AggregateError);
  assert.equal(sent[0].state, "open");
  observe(db, "oak", report(12));
  await assert.rejects(pass(""), AggregateError);
  assert.equal(sent[1].id, sent[0].id);
  assert.equal(sent[1].state, "cancelled");
  await pass(JSON.stringify(report(13)));
  assert.equal(sent.length, 2);
});
