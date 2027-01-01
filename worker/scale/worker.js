// Only loaded by the local scale test. No credentials, production bindings or network.
import wasm from "../build/guichet_worker_bg.wasm";
import { api, collect, initSync } from "../build/guichet_worker.js";
import { Host } from "../src/host.js";

initSync({ module: wasm });
const repos = Array.from({ length: 1000 }, (_, i) => ["example/project" + i, i + 1]);
const nodes = Array.from({ length: 50 }, (_, i) => ({
  number: i + 1, title: "Example " + i, comments: { totalCount: i },
  updatedAt: "2026-01-01T00:00:00Z", closed: false,
}));

// Measure local D1's own row counts, including indexes, for the real Store SQL.
function measured(db, counters) {
  return {
    prepare: (sql) => db.prepare(sql),
    async batch(statements) {
      const results = await db.batch(statements);
      for (const { meta } of results) {
        counters.read += meta.rows_read;
        counters.written += meta.rows_written;
      }
      return results;
    },
  };
}

export default {
  async fetch(request, { DB, SCALE_ID }) {
    const path = new URL(request.url).pathname;
    if (path === "/ready") return new Response(SCALE_ID);
    if (!SCALE_ID || request.headers.get("X-Scale-ID") !== SCALE_ID) return new Response(null, { status: 409 });
    const minute = Number(path.slice(1));
    if (request.method !== "POST" || !Number.isInteger(minute) || minute < 0 || minute >= 2880) {
      return new Response("Expected a simulated minute", { status: 400 });
    }
    const counters = { graphql: 0, catalogs: 0, read: 0, written: 0 };
    const host = new Host({ DB: measured(DB, counters) });
    host.hasApp = () => true;
    host.repositories = async () => {
      counters.catalogs++;
      return JSON.stringify({ active: repos, archived: [], nonpublic: [] });
    };
    host.query = async (body) => {
      counters.graphql++;
      const { owner, name } = JSON.parse(body).variables;
      const page = { totalCount: nodes.length, nodes, pageInfo: { hasNextPage: false } };
      const repository = { enabled: true, isPrivate: false, nameWithOwner: owner + "/" + name, page };
      const headers = [["x-ratelimit-limit", "5000"], ["x-ratelimit-remaining", "4000"]];
      return JSON.stringify({ status: 200, headers, body: JSON.stringify({ data: { repository } }) });
    };
    // One sequential request per cron tick, in a dedicated local Worker.
    const real = Date.now;
    Date.now = () => Date.UTC(2026, 0, 2) + minute * 60000;
    try {
      await collect(host, false);
      const tick = { ...counters };
      if (minute === 499 || minute === 500 || minute % 1440 === 1439) {
        const feed = JSON.parse(await api(host, "/feed", "{}", "{}"));
        tick.feed = { ...feed.coverage, scanning: feed.scanning, entries: feed.entries.length,
          read: counters.read - tick.read, written: counters.written - tick.written };
      }
      return Response.json(tick);
    } finally {
      Date.now = real;
    }
  },
};
