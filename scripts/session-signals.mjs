// One local pass. The host supplies its existing sessions and persists the returned
// checkpoints after accepting the notices. Nothing here starts or contacts an agent.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

function guichet(...args) {
  return JSON.parse(execFileSync("guichet", args, {
    encoding: "utf8", timeout: 60000, maxBuffer: 8000000, stdio: ["ignore", "pipe", "pipe"],
  }));
}

// Match the shared copy settlement interval in guichet-core. Allow a
// little longer to coalesce bursts before requesting a fresh copy.
const settleMs = 10000;
const debounceMs = 15000;
const digest = value => createHash("sha256").update(JSON.stringify(value)).digest("hex");
const item = /^(?!\.)[\w.-]+\/[\w.-]+#[1-9]\d*$/;

function snapshot(data, runs, truncated) {
  const feedback = [data.comments, data.threads, data.reviews];
  const result = {};
  if (feedback.some(rows => rows?.length)) result[data.head ? "review" : "reply"] = digest(feedback);
  if (!data.head) return result;
  const failed = data.checks.filter(c => c.ended && !["SUCCESS", "SKIPPED", "NEUTRAL"].includes(c.state));
  if (failed.length) result.failure = digest([data.head, failed]);
  const settled = Date.parse(data.read_at) - Date.parse(data.head_at) >= 300000;
  if (!truncated && settled && !data.threads?.some(t => !t.resolved || t.unanswered) &&
      !data.draft && data.state === "OPEN" && data.mergeable === "MERGEABLE" &&
      data.merge_state === "CLEAN" && (!data.review || data.review === "APPROVED") &&
      data.checks.every(c => c.ended && !c.unreviewed) && !failed.length && !runs.some(r => r.phase < 3))
    result.ready = data.head;
  return result;
}

export function collect(routes, read = guichet, now = Date.now()) {
  if (!Array.isArray(routes) || routes.length > 32) throw Error("expected at most 32 routes");
  const { rings, runs, truncated } = read("signals");
  const owners = () => read("list", "--json");
  const current = owners();
  const owns = (list, r) => list.find(o => o.claim === r.claim && o.agent === "codex" &&
    o.session === r.session && !o.stale && o.repo.toLowerCase() + "#" + o.number === r.item);
  const results = [];
  for (const route of routes) {
    const { claim, session, item: key, dependency, release, previous } = route;
    if (!Number.isSafeInteger(claim) || !item.test(key) || typeof session !== "string" || !/^[\w-]+$/.test(session) ||
        (dependency && !item.test(dependency)) || (release && !item.test(release + "#1")))
      throw Error("invalid route");
    const owner = owns(current, route);
    if (!owner) continue;
    const [repo, number] = key.split("#");
    const relevantFor = head => rings.filter(e => (e.repo === repo && (e.what === "#" + number || e.what === head)) ||
      (dependency && e.repo + e.what === dependency) || (e.repo === release && e.what.startsWith("release:")));
    const latestFor = head => Math.max(0, ...relevantFor(head).map(e => e.rung_at));
    const latest = latestFor(previous?.head);
    const same = previous?.route === digest([claim, session, key, dependency, release]);
    if (same && now >= previous.checked && now - previous.checked < 300000 &&
        (latest <= previous.latest || latest > now - debounceMs)) {
      results.push({ claim, session, previous, reasons: [] });
      continue;
    }
    try {
      const pull = owner.type === "PullRequest";
      const data = read(pull ? "pr" : "read", key, "--fresh", "--json");
      if (data.repo.toLowerCase() !== repo || String(data.number) !== number || !!data.head !== pull)
        throw Error("item changed");
      // A shared copy may still be inside the minimum interval between reads.
      // Leave this event pending if either copy was read before the change settled.
      const currentEnough = (copy, target) => rings.every(e => {
        if (e.repo + e.what !== target && !(e.repo === copy.repo?.toLowerCase() && e.what === copy.head))
          return true;
        return Date.parse(copy.read_at) >= e.rung_at + settleMs;
      });
      if (!currentEnough(data, key)) throw Error("item refresh pending");
      const matching = runs.filter(r => r.repo === repo && r.head === data.head);
      const state = snapshot(data, matching, truncated);
      if (dependency) {
        const base = read("pr", dependency, "--fresh", "--json");
        if (!currentEnough(base, dependency)) throw Error("dependency refresh pending");
        if (base.state === "MERGED") state.dependency = true;
      }
      const releases = relevantFor(data.head).filter(e => release && e.repo === release && /^release:\d+$/.test(e.what));
      // A draft can be published after a newer release. IDs are identities, not clocks.
      const seen = new Set(same ? previous.releases : []);
      const reasons = same ? Object.keys(state).filter(k => state[k] !== previous.state[k]) : [];
      // Withdraw previously actionable hints explicitly. A cleared failure
      // must not look like a newly failed check to the host.
      if (same) {
        for (const reason of ["failure", "review", "reply", "ready", "dependency"])
          if (Object.hasOwn(previous.state, reason) && !Object.hasOwn(state, reason))
            reasons.push(reason + "_cleared");
      }
      if (same && releases.some(e => !seen.has(e.what))) reasons.push("release");
      for (const e of releases.reverse()) seen.add(e.what);
      results.push({ claim, session, reasons, previous: {
        route: digest([claim, session, key, dependency, release]), head: data.head,
        state, latest: latestFor(data.head),
        checked: now, releases: [...seen].slice(-2000),
      } });
    } catch {
      results.push({ claim, session, error: "refresh_failed", reasons: [], previous });
    }
  }
  const confirmed = owners();
  return { truncated, results: results.filter(r => owns(confirmed, routes.find(t => t.claim === r.claim && t.session === r.session))) };
}

if (import.meta.main) {
  try { console.log(JSON.stringify(collect(JSON.parse(readFileSync(0, "utf8"))))); }
  catch { console.error("Cannot read sessions or signals"); process.exitCode = 1; }
}
