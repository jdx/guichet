// This query is fixed. Never accept a query, field list or link from a caller.
// The token is restricted to this one repository and Issues read.
const QUERY = `query($owner:String!,$name:String!,$after:String){
  repository(owner:$owner,name:$name){
    databaseId nameWithOwner visibility isArchived
    issues(states:[OPEN],first:100,after:$after,orderBy:{field:CREATED_AT,direction:ASC}){
      totalCount pageInfo{hasNextPage endCursor} nodes{number updatedAt}
    }
  }
}`;

function requireValid(ok) {
  if (!ok) throw new Error("Incomplete private inventory");
}

async function issues(send, token, id, repo, budget) {
  const [owner, name] = repo.split("/");
  const rows = new Map();
  const cursors = new Set();
  let total;
  let after = null;
  for (;;) {
    requireValid(Date.now() < budget.until && !budget.low);
    const body = JSON.stringify({ query: QUERY, variables: { owner, name, after } });
    const result = await send("graphql", token, { method: "POST", body });
    const remaining = new Headers(result.headers).get("x-ratelimit-remaining");
    if (remaining !== null && Number(remaining) < 500) budget.low = true;
    requireValid(result.status === 200);
    const { data, errors } = JSON.parse(result.body);
    const r = data?.repository;
    requireValid(!errors && r?.databaseId === id && r.nameWithOwner.toLowerCase() === repo &&
      r.visibility === "PRIVATE" && r.isArchived === false);
    const { totalCount, pageInfo, nodes } = r.issues;
    total ??= totalCount;
    requireValid(Number.isSafeInteger(total) && total === totalCount && Array.isArray(nodes));
    for (const { number, updatedAt } of nodes) {
      requireValid(Number.isSafeInteger(number) && number > 0 && !rows.has(number) &&
        typeof updatedAt === "string" && Number.isFinite(Date.parse(updatedAt)));
      rows.set(number, new Date(updatedAt).toISOString());
    }
    if (pageInfo.hasNextPage === false) {
      requireValid(rows.size === total);
      return [...rows].map(([number, updated]) => [`${repo}#${number}`, updated]);
    }
    after = pageInfo.endCursor;
    requireValid(pageInfo.hasNextPage === true && nodes.length && rows.size < total &&
      typeof after === "string" && after && !cursors.has(after));
    cursors.add(after);
  }
}

// Only identifiers and normalized timestamps cross the host boundary. Discard
// an entire repository on any error, including loss of access between pages.
export async function privateInventory(owner, turn, app, send, repositories) {
  // Leave time for the scheduled Worker to save coverage and respect the
  // same GraphQL reserve as the public search.
  const budget = { until: Date.now() + 120_000, low: false };
  const { token, id: installation, issues: allowed, all } = await app.ownerCatalog(owner);
  const names = new Set();
  const active = [];
  const rows = [];
  let failed = 0;
  let checked = 0;
  for await (const { id, full_name, private: hidden, visibility, archived } of repositories(token)) {
    const repo = full_name.toLowerCase();
    requireValid(repo.split("/")[0] === owner && /^[\w-]+\/[\w.-]+$/.test(repo) &&
      !names.has(repo) && typeof archived === "boolean" && id > 0);
    names.add(repo);
    if (archived || (!hidden && visibility === "public")) continue;
    requireValid(hidden && visibility === "private");
    active.push({ id, repo });
  }
  // Rotate even after a failed attempt so a slow repository cannot always
  // consume the budget before later repositories get a turn.
  active.sort((a, b) => a.id - b.id);
  for (let i = 0; i < active.length; i++) {
    const { id, repo } = active[(turn + i) % active.length];
    try {
      requireValid(allowed && !budget.low && Date.now() < budget.until);
      const reader = await app.issueReader(id, installation);
      const found = await issues(send, reader, id, repo, budget);
      for (const row of found) rows.push(row);
      checked++;
    } catch {
      failed++;
    }
  }
  rows.sort(([a], [b]) => a.localeCompare(b, "en"));
  return JSON.stringify({ all, checked, failed, rows });
}
