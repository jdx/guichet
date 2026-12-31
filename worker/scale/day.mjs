import assert from "node:assert/strict";

const requests = [];
for (let day = 0; day < 2; day++) {
  const totals = { graphql: 0, catalogs: 0, read: 0, written: 0 };
  let peak = 0;
  for (let minute = day * 1440; minute < (day + 1) * 1440; minute++) {
    const response = await fetch(process.argv[2] + "/" + minute, {
      method: "POST", headers: { "X-Scale-ID": process.argv[3] },
    });
    if (!response.ok) throw new Error((await response.text()).slice(0, 500));
    const tick = await response.json();
    for (const key of Object.keys(totals)) {
      assert.ok(Number.isSafeInteger(tick[key]), key);
      totals[key] += tick[key];
    }
    assert.ok(tick.graphql <= 4);
    assert.equal(tick.catalogs, Number(minute % 10 === 0), "catalog cadence at minute " + minute);
    requests.push(tick.graphql);
    if (requests.length > 60) requests.shift();
    peak = Math.max(peak, requests.reduce((a, b) => a + b, 0));
    if (minute === 499 || minute === 500 || minute % 1440 === 1439) {
      console.log({ minute, ...tick.feed });
      assert.equal(tick.feed.repositories, 1000);
      assert.equal(tick.feed.included, Math.min(1000, minute * 2));
      assert.equal(tick.feed.scanning, minute < 500);
      assert.equal(tick.feed.freshness.overdue, 0);
      assert.equal(tick.feed.entries, 100);
      assert.equal(tick.feed.written, 0);
    }
  }
  console.log({ day: day + 1, ...totals, peakGraphqlPerHour: peak });
  assert.equal(totals.catalogs, 144);
  assert.equal(totals.graphql, 4000);
  assert.equal(peak, 240);
  if (day === 1) assert.ok(totals.written < 100_000, "unchanged feeds should stay below 100,000 daily writes");
  assert.ok(totals.read > 0 && totals.written > 0);
}
