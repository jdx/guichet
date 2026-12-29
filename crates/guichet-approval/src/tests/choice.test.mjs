// What the page ticks and sends. `mise run test` runs this.

import assert from "node:assert/strict";
import { test } from "node:test";
import { Refused, bar, chosen, confirm, follow, leftOut, result } from "../choice.js";

const target = (number) => ({
  repository: "example/widget",
  number,
  commit: String(number % 10).repeat(40),
});

/** What the page has for a pull request that is on top of `on`. */
const box = (number, checked, ...on) => ({
  id: `example/widget#${number}`,
  checked,
  dataset: {
    name: `example/widget #${number}`,
    risks: "",
    target: JSON.stringify(target(number)),
    with: on.map((n) => `example/widget#${n}`).join(" "),
  },
});

const numbers = (boxes) => chosen(boxes).map((t) => t.number);

function change(boxes, number, checked) {
  const changed = boxes.find((b) => b.id === `example/widget#${number}`);
  changed.checked = checked;
  follow(boxes, changed);
  return numbers(boxes);
}

test("a stack is ticked and unticked together", () => {
  // #17 isn't part of it, although its number starts the same.
  const boxes = [box(1, false), box(2, false, 1), box(3, false, 1, 2), box(17, false)];
  assert.deepEqual(change(boxes, 3, true), [1, 2, 3]);
  assert.deepEqual(change(boxes, 2, false), [1]);
  assert.deepEqual(change(boxes, 2, true), [1, 2]);
  assert.deepEqual(change(boxes, 17, true), [1, 2, 17]);
  assert.deepEqual(change(boxes, 1, false), [17]);
});

test("ticking a lower one leaves what is on top alone", () => {
  const boxes = [box(1, false), box(2, false, 1)];
  assert.deepEqual(change(boxes, 1, true), [1]);
});

test("the bar counts what is ticked", () => {
  const boxes = [box(1, true), box(2, false), box(3, true)];
  assert.deepEqual(bar(boxes, 50), { text: "2 of 3 selected", button: "Approve 2", possible: true });
  assert.equal(bar(boxes, 1).possible, false);
  assert.match(bar(boxes, 1).text, /at most 1/);
  assert.equal(bar([box(1, false)], 50).possible, false);
  assert.equal(bar([box(1, false)], 50).button, "Approve");
});

/** Stands in for the program, and notes what it gets. */
function program(finish) {
  const sent = [];
  const send = async (path, body) => {
    sent.push([path, structuredClone(body)]);
    if (path.endsWith("start")) return { id: "one", options: "a challenge" };
    return finish(body);
  };
  return { sent, send };
}

const approved = ({ targets }) => ({
  outcomes: targets.map((t) => ({ ...t, done: true, unclear: false, message: "Approved" })),
});

test("only what is ticked is confirmed", async () => {
  const boxes = [box(1, true), box(2, false), box(3, true)];
  const { sent, send } = program(approved);
  const ask = async (options) => {
    assert.equal(options, "a challenge");
    // Whatever happens to the page meanwhile, the list stays the same.
    boxes[1].checked = true;
    return "a passkey";
  };
  const outcomes = await confirm("approve", chosen(boxes), send, ask);
  const targets = [target(1), target(3)];
  assert.deepEqual(sent, [
    ["/api/confirm/start", { action: "approve", targets }],
    ["/api/confirm/finish", { id: "one", targets, credential: "a passkey" }],
  ]);
  assert.equal(outcomes.length, 2);
});

test("nothing is sent without a passkey", async () => {
  const { sent, send } = program(approved);
  const ask = async () => {
    throw new Error("closed");
  };
  await assert.rejects(confirm("approve", [target(1)], send, ask), /closed/);
  assert.deepEqual(sent.map(([path]) => path), ["/api/confirm/start"]);
});

test("a lost answer isn't called a failure", async () => {
  const lost = [
    () => {
      throw new TypeError("Failed to fetch");
    },
    () => ({ outcomes: [] }),
    () => ({}),
  ];
  for (const finish of lost) {
    const outcomes = await confirm("approve", [target(1)], program(finish).send, async () => "");
    assert.equal(outcomes[0].number, 1);
    assert.equal(outcomes[0].done, false);
    assert.equal(outcomes[0].unclear, true);
  }
  // If the program says no, that is certain.
  const refuse = () => {
    throw new Refused("the passkey wasn't accepted");
  };
  const refused = confirm("approve", [target(1)], program(refuse).send, async () => "");
  await assert.rejects(refused, Refused);
});

test("the result says what happened to each", () => {
  const done = { ...target(1), done: true, unclear: false };
  const failed = { ...target(2), done: false, unclear: false };
  const unclear = { ...target(3), done: false, unclear: true };
  const title = (action, ...outcomes) => result(action, outcomes).title;
  assert.equal(title("approve", done), "Approved 1 pull request");
  assert.equal(title("withdraw", done, done), "Withdrew 2 approvals");
  assert.equal(title("approve", done, failed, unclear), "Approved 1 of 3");
  assert.equal(title("approve", failed), "Approved nothing");
  assert.equal(title("approve", unclear), "It isn't known whether that worked");
  // Something may be approved, so this can't say that nothing is.
  assert.equal(title("approve", unclear, failed), "Approved 0 of 2");
  const sorted = result("approve", [unclear, done, failed]);
  assert.deepEqual([sorted.done, sorted.unclear, sorted.failed], [[done], [unclear], [failed]]);
});

test("everything that wasn't included is named", () => {
  const boxes = [box(1, true), box(2, false), box(3, false)];
  boxes[2].dataset.risks = "workflows";
  const others = [
    ["example/widget #4", "It isn't ready"],
    ["example/widget #5", "This page didn't read it"],
  ];
  assert.deepEqual(leftOut(boxes, others, chosen(boxes), false), [
    [
      "You left out",
      [
        ["example/widget #2", "You didn't tick it"],
        ["example/widget #3", "Changes workflows"],
      ],
    ],
    ["Not included either", others],
  ]);
  // One that isn't ready was approved by its own button.
  assert.deepEqual(leftOut(boxes, others, [target(4)], true), [
    [
      "Not included",
      [
        ["example/widget #1", "It still waits for your approval"],
        ["example/widget #2", "It still waits for your approval"],
        ["example/widget #3", "Changes workflows"],
        others[1],
      ],
    ],
  ]);
});

test("what a go-ahead excuses is shown before the passkey", async () => {
  const targets = [target(1)];
  const run = async (covers, agree) => {
    const steps = [];
    const send = async (path) => {
      steps.push(path);
      if (path.endsWith("start")) return { id: "x", options: {}, covers };
      return { outcomes: [{ ...targets[0], done: true }] };
    };
    const ask = async () => steps.push("passkey");
    const shown = async (list) => {
      steps.push(list);
      return agree();
    };
    await confirm("when-done", targets, send, ask, shown).catch((e) => steps.push(e));
    return steps;
  };
  const [start, finish] = ["/api/confirm/start", "/api/confirm/finish"];
  assert.deepEqual(await run([], () => {}), [start, "passkey", finish]);
  assert.deepEqual(await run(["a"], () => {}), [start, ["a"], "passkey", finish]);
  const no = new Refused("you cancelled it");
  const cancelled = await run(["a"], () => Promise.reject(no));
  assert.deepEqual(cancelled, [start, ["a"], no]);
});

test("a go-ahead isn't called an approval", () => {
  const done = { ...target(1), done: true };
  assert.equal(result("when-done", [done]).title, "Go-ahead for 1 pull request");
  const failed = { ...done, done: false };
  assert.equal(result("when-done", [failed]).title, "No go-ahead was given");
  assert.equal(result("approve", [failed]).title, "Approved nothing");
});

test("a result whose answer got lost is asked for again", async () => {
  const targets = [target(1)];
  const outcomes = [{ ...target(1), done: true, unclear: false, message: "Approved" }];
  const run = async (answers, page) => {
    const sent = [];
    const send = async (path, body) => {
      sent.push([path, body]);
      if (path.endsWith("/start")) return { id: "one", options: {} };
      if (path.endsWith("/finish")) throw new Error("the connection broke");
      const answer = answers.shift();
      if (answer instanceof Error) throw answer;
      return answer;
    };
    const found = await confirm("approve", targets, send, async () => "", null, page, () => {});
    return { found, sent };
  };
  const { found, sent } = await run([new Error("still broken"), { outcomes: null }, { outcomes }], "a page");
  assert.deepEqual(found, outcomes);
  assert.equal(sent[0][1].page, "a page");
  assert.deepEqual(sent.at(-1), ["/api/confirm/result", { id: "one" }]);
  // It isn't known, or the answer is about something else.
  for (const answer of [new Refused("it isn't known"), { outcomes: [] }]) {
    assert.equal((await run([answer], "a page")).found[0].unclear, true);
  }
  // Without a remembered page, nothing is asked.
  const plain = await run([]);
  assert.equal(plain.sent.length, 2);
});
