// A separate Worker on the dashboard's /merge/* route. No CLI or service
// token can authorize a merge. No credential is shared with the dashboard.
import { loginAsApp } from "../worker/src/login.js";

const query = `query Ship($owner:String!, $name:String!, $number:Int!) {
  repository(owner:$owner, name:$name) {
    databaseId nameWithOwner isPrivate defaultBranchRef { name }
    autoMergeAllowed squashMergeAllowed
    pullRequest(number:$number) {
      ...Member
      stack {
        number size baseRefName
        entries(first:100) {
          totalCount nodes { position pullRequest { ...Member } }
        }
      }
    }
  }
}
fragment Member on PullRequest {
  id number state isDraft headRefOid headRefName baseRefOid baseRefName isCrossRepository
  labels(first:100) { pageInfo { hasNextPage } nodes { name } }
  autoMergeRequest { mergeMethod }
  covered: autoMergeRequest(includeStack:true) { mergeMethod }
  canEnable: viewerCanEnableAutoMerge
  canStack: viewerCanEnableAutoMerge(includeStack:true)
}`;

const enable = `mutation Auto($input:EnablePullRequestAutoMergeInput!) {
  enablePullRequestAutoMerge(input:$input) {
    pullRequest { id state autoMergeRequest { mergeMethod } covered:autoMergeRequest(includeStack:true) { mergeMethod } }
  }
}`;

const reply = (status, body) => Response.json(body, { status, headers: { "cache-control": "no-store" } });
const problem = (status, error) => reply(status, { error });
const changed = () => problem(409, "The pull request or stack changed. Reload and review it again.");

async function github(token, path, method, body) {
  return fetch("https://api.github.com/" + path, {
    method, redirect: "error", cache: "no-store", signal: AbortSignal.timeout(15000),
    headers: {
      "user-agent": "guichet-merge", authorization: "Bearer " + token,
      "content-type": "application/json", "x-github-api-version": "2026-03-10",
    },
    body: body && JSON.stringify(body),
  });
}

// An installation token for this repository only, used for one request.
async function installation(env, id) {
  if (!/^[1-9]\d*$/.test(env.INSTALLATION_ID)) throw new Error();
  const jwt = await loginAsApp(env.APP_ID, env.APP_KEY);
  const response = await github(jwt, "app/installations/" + env.INSTALLATION_ID + "/access_tokens", "POST", {
    repository_ids: [id], permissions: { contents: "write", pull_requests: "write" },
  });
  if (!response.ok) throw new Error();
  const { token } = await response.json();
  if (!token) throw new Error();
  return token;
}

// The list is GitHub's, never a chain inferred from branch names. Verify
// every edge before targeting the top, even when viewing the bottom.
function scope(repo, request) {
  const selected = repo.pullRequest;
  if (!selected || selected.state !== "OPEN") return problem(409, "This pull request is no longer open.");
  if (selected.id !== request.id || selected.headRefOid !== request.head || selected.baseRefOid !== request.base) return changed();
  const branch = repo.defaultBranchRef?.name;
  const { stack } = selected;
  let members = [selected];
  if (stack) {
    const { nodes, totalCount } = stack.entries;
    // GitHub retains merged entries. Check completeness before selecting
    // the remaining open members, whose base must now be the default branch.
    if (nodes.length !== totalCount || totalCount !== stack.size || !nodes.length || stack.baseRefName !== branch) return changed();
    const entries = nodes.slice().sort((a, b) => a.position - b.position);
    if (entries.some((e, i) => !e.pullRequest || (i && e.position <= entries[i - 1].position))) return changed();
    members = entries.map((entry) => entry.pullRequest).filter((p) => p.state === "OPEN");
    if (new Set(members.map((p) => p.id)).size !== members.length ||
        !members.some((p) => p.id === selected.id && p.headRefOid === request.head && p.baseRefOid === request.base)) return changed();
  }
  const top = members.at(-1);
  const revision = JSON.stringify([repo.databaseId, stack?.number, members.map((p) =>
    [p.id, p.number, p.baseRefName, p.baseRefOid, p.headRefName, p.headRefOid])]);
  const plan = {
    branch, revision, stack: stack?.number,
    members: members.map((p) => ({ number: p.number, head: p.headRefOid })),
    automatic: Boolean(top.covered || top.autoMergeRequest),
    canEnable: repo.autoMergeAllowed && (stack ? top.canStack : top.canEnable),
  };
  if (!repo.squashMergeAllowed) plan.blocked = "This repository doesn't allow squash merges.";
  for (const [i, p] of members.entries()) {
    const lower = members[i - 1];
    if (!branch || !p.headRefOid || !p.baseRefOid || !p.id || !Number.isSafeInteger(p.number)) return changed();
    if (i ? p.baseRefName !== lower.headRefName || p.baseRefOid !== lower.headRefOid : p.baseRefName !== branch) {
      plan.blocked = stack ? "Rebase the stack onto the default branch first." : "Only pull requests into the default branch can merge here.";
    }
    if (p.isDraft || p.isCrossRepository || p.headRefName.startsWith("release/") ||
        p.labels.pageInfo.hasNextPage || p.labels.nodes.some((label) => label.name.toLowerCase() === "release")) {
      plan.blocked = "Drafts, forks and release pull requests can't merge here.";
    }
  }
  return { plan, top };
}

async function merge(send, repo, top) {
  const path = "repos/" + repo + "/pulls/" + top.number + "/merge-async";
  let response = await send(path, "PUT", {
    sha: top.headRefOid, merge_method: "squash", merge_action: "direct_merge", bypass_rules: false,
  });
  if (response.status === 409) return problem(409, "Another merge is pending. Reload to check its status.");
  if (!response.ok) return problem(409, "GitHub declined the merge. Check the branch rules and reload.");
  let result = await response.json();
  const uuid = result.details?.uuid;
  if (result.status === "pending" && /^[a-f0-9-]{36}$/i.test(uuid)) {
    await new Promise((done) => setTimeout(done, 1500));
    response = await send(path + "/" + uuid, "GET");
    if (response.ok) result = await response.json();
  }
  switch (result.status) {
    case "merged": return reply(200, { message: "Merged." });
    case "enqueued": return reply(200, { message: "In the merge queue." });
    case "pending": return reply(202, { message: "Merge requested. Reload to check the result." });
    case "failed": return problem(409, "Merge failed. Check required reviews, checks and branch rules.");
    default: throw new Error();
  }
}

// Only these fixed operations are available. Never accept a URL, query,
// merge method, bypass option or target PR from a confirmation.
export async function handle(request, env, ctx, login = installation, call = github) {
  const url = new URL(request.url);
  const action = url.pathname;
  if (request.method !== "POST" || !["/merge/plan", "/merge/now", "/merge/auto"].includes(action)) return problem(404, "Unknown action.");
  if (!env.OWNER || url.origin !== env.ORIGIN || url.protocol !== "https:" ||
      request.headers.get("origin") !== env.ORIGIN || request.headers.get("sec-fetch-site") !== "same-origin" ||
      request.headers.get("content-type") !== "application/json" ||
      (await ctx.access?.getIdentity())?.email !== env.OWNER) return problem(403, "Owner sign-in required.");
  if (Number(request.headers.get("content-length") ?? Infinity) > 65536) return problem(413, "Request too large.");
  const input = await request.json();
  const match = /^([a-z\d-]+)\/([\w.-]+)#([1-9]\d*)$/i.exec(input.pull);
  if (!match || [".", ".."].includes(match[2])) return changed();
  const [, owner, name, number] = match;
  const repo = (owner + "/" + name).toLowerCase();
  const id = JSON.parse(env.REPOSITORIES)[repo];
  if (!Number.isSafeInteger(id) || id <= 0) return problem(403, "Merging isn't configured for this repository.");
  const token = await login(env, id);
  const send = (...args) => call(token, ...args);
  const response = await send("graphql", "POST", { query, variables: { owner, name, number: Number(number) } });
  if (!response.ok) throw new Error();
  const { data, errors } = await response.json();
  const repository = data?.repository;
  if (errors?.length || repository?.databaseId !== id || repository.nameWithOwner.toLowerCase() !== repo || repository.isPrivate !== false) {
    return problem(403, "Couldn't verify this public repository with the merge app.");
  }
  const result = scope(repository, input);
  if (result instanceof Response) return result;
  const { plan, top } = result;
  if (action === "/merge/plan") return reply(200, plan);
  if (input.revision !== plan.revision) return changed();
  if (plan.blocked) return problem(409, plan.blocked);
  if (action === "/merge/now") return merge(send, repo, top);
  if (plan.automatic || !plan.canEnable) return problem(409, "Auto-merge isn't available. Reload to check the status.");
  const options = { pullRequestId: top.id, expectedHeadOid: top.headRefOid, mergeMethod: "SQUASH", includeStack: Boolean(plan.stack) };
  const auto = await send("graphql", "POST", { query: enable, variables: { input: options } });
  if (!auto.ok) throw new Error();
  const answer = await auto.json();
  const pull = answer.data?.enablePullRequestAutoMerge?.pullRequest;
  if (answer.errors?.length || pull?.id !== top.id) return problem(409, "GitHub didn't confirm auto-merge. Reload to check whether you can merge now.");
  if (pull.state === "MERGED") return reply(200, { message: "Merged." });
  if ((pull.covered ?? pull.autoMergeRequest)?.mergeMethod !== "SQUASH") throw new Error();
  return reply(200, { message: "Auto-merge enabled." });
}

export default {
  async fetch(request, env, ctx) {
    try {
      return await handle(request, env, ctx);
    } catch {
      return problem(502, "Couldn't confirm the result with GitHub. Reload before trying again.");
    }
  },
};
