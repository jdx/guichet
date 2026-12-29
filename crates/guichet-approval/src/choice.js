// What is ticked, and confirming exactly that. This part doesn't touch the page, so
// that `tests/choice.test.mjs` can check it.

/**
 * Keep what goes together ticked together, after someone changed `box`. The commit
 * of a pull request contains what it is on top of (`with`), so it can't be approved
 * without that.
 */
export function follow(boxes, box) {
  const needs = (upper, lower) => upper.dataset.with.split(" ").includes(lower.id);
  for (const other of boxes) {
    if (box.checked && needs(box, other)) other.checked = true;
    if (!box.checked && needs(other, box)) other.checked = false;
  }
}

const ticked = (boxes) => boxes.filter((box) => box.checked);

/** The commits that are ticked, and nothing else. */
export const chosen = (boxes) => ticked(boxes).map((box) => JSON.parse(box.dataset.target));

/** What the bar at the bottom says. At most `max` fit in one confirmation. */
export function bar(boxes, max) {
  const n = ticked(boxes).length;
  const text = `${n} of ${boxes.length} selected`;
  return {
    text: n > max ? `${text}, but at most ${max} fit in one confirmation` : text,
    button: n ? `Approve ${n}` : "Approve",
    possible: n > 0 && n <= max,
  };
}

/** An error after which it is certain that nothing was changed. */
export class Refused extends Error {}

/**
 * Get a passkey's confirmation for exactly `targets`. Returns what happened to each.
 *
 * `send` posts to the program and throws `Refused` if it said no. `ask` asks for the
 * passkey. `agree` shows what a go-ahead excuses first, and throws if that isn't wanted.
 */
export async function confirm(action, targets, send, ask, agree) {
  const { id, options, covers = [] } = await send("/api/confirm/start", { action, targets });
  if (covers.length) await agree(covers);
  const credential = await ask(options);
  try {
    const { outcomes } = await send("/api/confirm/finish", { id, targets, credential });
    if (outcomes.length === targets.length) return outcomes;
    throw new Error("the answer isn't complete");
  } catch (error) {
    if (error instanceof Refused) throw error;
    // The program may have carried it out before the answer got lost.
    const message = `The program gave no clear answer: ${error.message}`;
    return targets.map((target) => ({ ...target, done: false, unclear: true, message }));
  }
}

/**
 * Everything on the page that isn't in `targets`, as titles with rows. `others` are
 * the names that have no box, and why. `own` is whether a button for only some of them
 * was used, so that nobody left the rest out on purpose.
 */
export function leftOut(boxes, others, targets, own) {
  const sent = new Set(targets.map((t) => `${t.repository} #${t.number}`));
  const waiting = boxes.map(({ dataset: { name, risks } }) => {
    const ordinary = own ? "It still waits for your approval" : "You didn't tick it";
    return [name, risks ? `Changes ${risks}` : ordinary];
  });
  const sections = own
    ? [["Not included", [...waiting, ...others]]]
    : [["You left out", waiting], ["Not included either", others]];
  return sections.map(([title, rows]) => [title, rows.filter(([name]) => !sent.has(name))]);
}

/** What happened, for the page after it. */
export function result(action, outcomes) {
  const done = outcomes.filter((o) => o.done);
  const unclear = outcomes.filter((o) => !o.done && o.unclear);
  const failed = outcomes.filter((o) => !o.done && !o.unclear);
  const word = { approve: "Approved", withdraw: "Withdrew" }[action] ?? "Go-ahead for";
  const what = action === "withdraw" ? "approval" : "pull request";
  const all = `${outcomes.length} ${what}${outcomes.length === 1 ? "" : "s"}`;
  let title = `${word} ${done.length} of ${outcomes.length}`;
  if (done.length === outcomes.length) title = `${word} ${all}`;
  else if (unclear.length === outcomes.length) title = "It isn't known whether that worked";
  else if (!done.length && !unclear.length) {
    title = action === "when-done" ? "No go-ahead was given" : `${word} nothing`;
  }
  return { title, done, unclear, failed };
}
