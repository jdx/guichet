// GitHub for the test: a stack of three (#1 to #3) and others by themselves. The test
// changes `hub` between showing and approving.
const sha = (letter) => letter.repeat(40);
const repo = (id = 9) => ({ id, full_name: "example/widget", default_branch: "main" });

function pull(number, head, ref, base, stacked) {
  return {
    number, title: "Change part " + number, state: "open", merged_at: null, draft: false,
    updated_at: "2026-01-02T03:04:05Z", user: { login: "someone" }, commits: 1,
    additions: 1, deletions: 0, changed_files: 1,
    head: { ref: "part-" + number, sha: sha(head), repo: repo() },
    base: { ref, sha: sha(base), repo: repo() },
    stack: stacked ? { number: 5, position: number, base: { ref: "main" } } : null,
  };
}

export function fresh() {
  return {
    pulls: {
      1: pull(1, "a", "main", "0", true), 2: pull(2, "b", "part-1", "a", true),
      3: pull(3, "c", "part-2", "b", true),
      7: pull(7, "d", "main", "0"), 8: pull(8, "e", "main", "0"),
      9: pull(9, "7", "main", "0"),
    },
    stack: [1, 2, 3],
    files: {},
    marks: [],
    // What GraphQL says about every pull request, besides what is in `pulls`.
    talk: { comments: [], reviews: [], threads: [], checks: [] },
    // How many milliseconds GraphQL and the run of a preview take.
    slow: 0,
    // Whether open review threads block a merge.
    blocks: true,
    // Whether the app may read issues.
    issues: true,
    // Changes that happen when a commit is marked as approved.
    then: null,
    // After how many reads GitHub merges what is marked.
    merges: null,
    // By commit: "refuse", "lose" or "hold", which takes this many milliseconds.
    broken: {},
    hold: 3000,
    // Whether nothing can be read.
    down: false,
    // Whether the app may read commit statuses.
    statuses: false,
    // The same for the runs of workflows. Then a cancelled run comes before the last one.
    actions: false,
    // How many reads there were, without tokens.
    reads: 0,
    // Whether the app isn't installed, or gets no token.
    uninstalled: false,
    refused: false,
    // Whether the key belongs to another app.
    stranger: false,
  };
}

const list = (nodes) => ({ pageInfo: { hasNextPage: false, endCursor: null }, nodes });

function graph(hub, { number }) {
  const one = hub.pulls[number];
  const { comments, reviews, threads, checks } = hub.talk;
  return {
    headRefOid: one.head.sha, baseRefName: one.base.ref, updatedAt: one.updated_at, isDraft: one.draft,
    state: one.merged_at ? "MERGED" : one.state.toUpperCase(), mergeable: one.conflict ? "CONFLICTING" : "MERGEABLE",
    body: one.body ?? "", autoMergeRequest: one.manual ? null : {}, closingIssuesReferences: { totalCount: 0, nodes: [] },
    commits: { nodes: [{ commit: { oid: one.head.sha, statusCheckRollup: { contexts: list(checks) } } }] },
    comments: list(comments), reviews: list(reviews), reviewThreads: list(threads),
  };
}

export function answer(hub, url, { method, body, headers, signal, redirect }) {
  if (!(signal instanceof AbortSignal) || redirect !== "manual") throw Error("not a careful request");
  const { pathname } = new URL(url);
  const date = { headers: { date: "Fri, 02 Jan 2026 04:00:00 GMT" } };
  if (hub.stranger) return new Response("{}", { status: 401 });
  if (pathname === "/app/installations") {
    return Response.json(hub.installs ?? [{ id: 10, app_id: 8, repository_selection: "selected" }]);
  }
  if (pathname === "/installation/repositories") {
    if (headers.Authorization !== 'Bearer {"metadata":"read"}') throw Error("unexpected permissions");
    const list = hub.selected ?? [repo()];
    const start = (Number(new URL(url).searchParams.get("page")) - 1) * 100;
    return Response.json({ total_count: list.length, repositories: list.slice(start, start + 100) });
  }
  if (hub.uninstalled && pathname.endsWith("/installation")) return new Response("{}", { status: 404 });
  if (hub.refused && pathname.endsWith("/access_tokens")) return new Response("{}", { status: 422 });
  if (pathname.endsWith("/installation")) return Response.json({ id: 10, repository_selection: "selected", permissions: {
    checks: "write", pull_requests: "read", ...(hub.statuses && { statuses: "read" }),
    ...(hub.actions && { actions: "read" }), ...(hub.issues && { issues: "read" }),
  } });
  if (pathname.endsWith("/access_tokens")) {
    const { repository_ids, permissions } = JSON.parse(body);
    if (JSON.stringify(permissions) === '{"metadata":"read"}' && !repository_ids) {
      return Response.json({ token: JSON.stringify(permissions) });
    }
    if (String(repository_ids) !== "9") throw Error("not for this repository only");
    return Response.json({ token: JSON.stringify(permissions) });
  }
  const token = JSON.parse(headers.Authorization.slice("Bearer ".length));
  if (pathname === "/graphql") {
    const { repository, ...rest } = token;
    if (method !== "POST" || Object.values(rest).some((access) => access !== "read") || !token.issues) {
      throw Error("not allowed");
    }
    if (hub.down) throw Error("down");
    const found = Response.json({ data: { repository: { pullRequest: graph(hub, JSON.parse(body).variables) } } });
    return hub.slow ? new Promise((resolve) => setTimeout(resolve, hub.slow, found)) : found;
  }
  const path = pathname.replace("/repos/example/widget/", "").split("/");
  if (hub.preview && path[0] === "actions" && path[3] === "deployment_protection_rule") {
    if (method !== "POST" || path[2] !== "123" || JSON.stringify(token) !== '{"deployments":"write"}') throw Error();
    hub.callbacks.push(JSON.parse(body));
    return new Response(null, { status: hub.callbackStatus ?? 204 });
  }
  if (hub.preview && (path[0] === "actions" || path[0] === "contents")) {
    if (method !== "GET" || JSON.stringify(token) !== '{"actions":"read","contents":"read"}') throw Error();
    if (path[0] === "contents" && new URL(url).searchParams.get("ref") === hub.preview.head_sha) {
      return Response.json({ type: "file", path: path.slice(1).join("/"), sha: hub.blob });
    }
    if (path[1] === "workflows") {
      const params = new URL(url).searchParams;
      if (params.get("per_page") !== "100") throw Error();
      const first = params.get("page") === "1";
      const skipped = { ...hub.preview, run_attempt: 2 };
      return Response.json({ total_count: 101, workflow_runs: first ? Array(100).fill(skipped) : [hub.preview] });
    }
    if (path[1] === "runs" && path[2] === "123") {
      const found = Response.json(hub.preview);
      return hub.slow ? new Promise((resolve) => setTimeout(resolve, hub.slow, found)) : found;
    }
    throw Error();
  }
  if (method === "POST") {
    if (path[0] !== "check-runs" || JSON.stringify(token) !== '{"checks":"write"}') throw Error("not allowed");
    const check = JSON.parse(body);
    const broken = hub.broken[check.head_sha[0]];
    if (broken === "refuse") return Response.json({ message: "No commit found" }, { status: 422 });
    hub.marks.push([check.head_sha[0], check.conclusion]);
    if (check.conclusion === "success" && hub.then) {
      const { pull, ...change } = hub.then;
      Object.assign(hub, change, { then: null });
      Object.assign(hub.pulls[7], pull);
    }
    if (broken === "lose") throw Error("the connection broke");
    const done = Response.json({ ...check, id: 90 + hub.marks.length, app: { id: 8 } });
    return broken === "hold" ? new Promise((resolve) => setTimeout(resolve, hub.hold, done)) : done;
  }
  if (Object.values(token).includes("write")) throw Error("a read with a token that can write");
  if (hub.down) throw Error("down");
  hub.reads++;
  const [kind, name, part] = path;
  if (kind === "stacks") {
    return Response.json({ pull_requests: hub.stack.map((number) => ({ number, state: hub.pulls[number].state })) });
  }
  if (kind === "rules") {
    return Response.json([{ type: "pull_request", parameters: { required_review_thread_resolution: hub.blocks } }]);
  }
  if (kind === "actions") {
    if (!token.actions) return new Response("{}", { status: 403 });
    const run = { workflow_id: 5, event: "pull_request", head_sha: new URL(url).searchParams.get("head_sha"),
      head_branch: "part", pull_requests: [{ number: 7 }] };
    return Response.json({ workflow_runs: [1, 2].map((n) => ({ ...run, check_suite_id: n, run_number: n })) });
  }
  if (kind === "commits") {
    if (part === "status" && token.statuses) return Response.json({ state: "success", total_count: 1 });
    if (part === "status") return Response.json({ message: "Resource not accessible by integration" }, { status: 403 });
    const last = hub.marks.findLast(([commit]) => sha(commit) === name);
    const ci = { id: 80, name: "test", head_sha: name, conclusion: "success", app: { id: 1 } };
    const early = { ...ci, id: 79, conclusion: "cancelled", check_suite: { id: 1 } };
    const runs = [...(hub.actions ? [early] : []), { ...ci, check_suite: { id: 2 } }, ...(last ? [{ id: 90, name: "owner-approval", head_sha: name, conclusion: last[1], app: { id: 8 } }] : [])];
    return Response.json({ total_count: runs.length, check_runs: runs });
  }
  if (!name) {
    const open = Object.values(hub.pulls).filter((one) => one.state === "open").sort((a, b) => b.number - a.number);
    const page = Number(new URL(url).searchParams.get("page")) - 1;
    return Response.json(open.slice(page * 100, (page + 1) * 100));
  }
  const one = hub.pulls[name];
  if (!one) return Response.json({ message: "Not Found" }, { status: 404 });
  switch (part) {
    case undefined:
      if (hub.merges !== null && hub.marks.at(-1)?.[1] === "success" && hub.merges-- <= 0) {
        Object.assign(one, { state: "closed", merged_at: "2026-01-02T03:04:05Z" });
      }
      return Response.json(one, date);
    case "commits": return Response.json([{ sha: one.head.sha, parents: [{ sha: one.base.sha }] }]);
    case "reviews": return Response.json([]);
    case "files": return Response.json([{
      filename: hub.files[name] ?? "src/part.rs", status: "modified", additions: 1, deletions: 0, sha: sha("f"),
      contents_url: "https://api.github.com/x?ref=" + one.head.sha,
      patch: "@@ -1 +1 @@\n+" + (hub.patches?.[name] ?? "a line"),
    }]);
  }
  throw Error("unknown request");
}
