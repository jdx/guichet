// One pass over one machine's fleet snapshot. Only a public alias and fixed
// observations cross the provider boundary. Keep this state outside the repo.
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";

const kinds = [
  ["disk-pressure", "Disk check needs attention", name => name.startsWith("disk ")],
  ["os-update", "OS update check needs attention", name => name === "OS updates"],
];

export function observe(db, resource, fleet) {
  if (typeof resource !== "string" || !/^[a-zA-Z0-9][a-zA-Z0-9._-]{0,127}$/.test(resource) ||
      fleet.format !== 1 || !Array.isArray(fleet.machines) || fleet.machines.length !== 1) {
    throw Error("Expected a public resource alias and one format 1 fleet machine");
  }
  const { name, seen, state, checks } = fleet.machines[0];
  if (!["ok", "warn", "fail"].includes(state)) throw Error("No current fleet observation");
  // Fleet omits healthy checks. Accept an empty list only on an explicit OK.
  if (!Number.isSafeInteger(seen) || seen <= 0 || typeof name !== "string" || !name ||
      !Array.isArray(checks) || checks.some(c => typeof c.name !== "string" || !["warn", "fail"].includes(c.state)) ||
      state !== (checks.some(c => c.state === "fail") ? "fail" : checks.length ? "warn" : "ok")) {
    throw Error("Incomplete fleet report");
  }
  db.exec("BEGIN IMMEDIATE");
  try {
    const previous = db.prepare("SELECT * FROM source").get();
    if (previous && (previous.name !== name || previous.resource !== resource)) {
      throw Error("Use a separate state file for each machine and alias");
    }
    if (!previous || seen > previous.seen) {
      for (const [kind, title, matches] of kinds) {
        const open = db.prepare("SELECT id FROM active WHERE kind=?").get(kind);
        const alert = checks.some(c => matches(c.name));
        if (alert === Boolean(open)) continue;
        const id = open?.id ?? randomUUID();
        if (alert) db.prepare("INSERT INTO active VALUES (?,?)").run(kind, id);
        else db.prepare("DELETE FROM active WHERE kind=?").run(kind);
        // Cancellation can supersede a lost open even if Guichet never saw it.
        const body = { id, resource, kind, title: alert ? title : "Warning cleared",
          seq: alert ? 1 : 2, state: alert ? "open" : "cancelled" };
        db.prepare("INSERT OR REPLACE INTO pending VALUES (?,?)").run(id, JSON.stringify(body));
      }
      db.exec("DELETE FROM source");
      db.prepare("INSERT INTO source VALUES (?,?,?)").run(name, resource, seen);
    }
    db.exec("COMMIT");
  } catch (error) {
    db.exec("ROLLBACK");
    throw error;
  }
}

export function connect(path, origin, provider) {
  const db = new DatabaseSync(path);
  db.exec(`
    CREATE TABLE IF NOT EXISTS destination(origin TEXT, provider TEXT);
    CREATE TABLE IF NOT EXISTS source(name TEXT, resource TEXT, seen INTEGER);
    CREATE TABLE IF NOT EXISTS active(kind TEXT PRIMARY KEY, id TEXT);
    CREATE TABLE IF NOT EXISTS pending(id TEXT PRIMARY KEY, body TEXT);
  `);
  db.prepare("INSERT OR IGNORE INTO destination(rowid,origin,provider) VALUES(1,?,?)").run(origin, provider);
  const target = db.prepare("SELECT * FROM destination").get();
  if (target.origin !== origin || target.provider !== provider) {
    db.close();
    throw Error("State belongs to another Guichet destination");
  }
  return db;
}

export async function deliver(db, send) {
  const failures = [];
  for (const { id, body } of db.prepare("SELECT * FROM pending ORDER BY rowid").all()) {
    try { await send(body); }
    catch (error) {
      failures.push(error);
      continue;
    }
    db.prepare("DELETE FROM pending WHERE id=? AND body=?").run(id, body);
  }
  if (failures.length) throw new AggregateError(failures, "Undelivered incidents remain in local state");
}

// Apply a recovery before retrying its old alert. Missing telemetry must
// neither invent a recovery nor prevent delivery of earlier observations.
export async function forward(db, alias, read, send) {
  const failures = [];
  try {
    let fleet;
    try { fleet = JSON.parse(read()); }
    catch { throw Error("Expected one fleet JSON report on stdin"); }
    observe(db, alias, fleet);
  } catch (error) {
    failures.push(error);
  }
  try { await deliver(db, send); }
  catch (error) { failures.push(error); }
  if (failures.length) throw new AggregateError(failures, "Fleet observation or delivery failed");
}

if (import.meta.main) {
  process.umask(0o077);
  const [, , path, alias] = process.argv;
  const { GUICHET_URL, GUICHET_PROVIDER_TOKEN: token, GUICHET_PROVIDER: provider = "fleet" } = process.env;
  if (!path || !alias || !token || !GUICHET_URL || !/^[a-z][a-z0-9-]{0,47}$/.test(provider)) {
    throw Error("Set GUICHET_URL and GUICHET_PROVIDER_TOKEN and supply a state path and public alias");
  }
  const url = new URL(GUICHET_URL);
  if (url.protocol !== "https:" || url.origin + "/" !== url.href) throw Error("Expected an HTTPS origin");
  const db = connect(path, url.origin, provider);
  try {
    await forward(db, alias, () => readFileSync(0, "utf8"), async body => {
      const response = await fetch(new URL("/integrations/v1/work", url), {
        method: "POST", redirect: "error", signal: AbortSignal.timeout(15000),
        headers: { authorization: "Bearer " + token, "x-guichet-provider": provider, "content-type": "application/json" },
        body,
      });
      if (response.status !== 200 || (await response.json()).accepted !== true) {
        throw Error("Incident delivery failed (HTTP " + response.status + ")");
      }
    });
  } finally {
    db.close();
  }
}
