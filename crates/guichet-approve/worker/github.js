// Only this module holds the GitHub App key. Mint a token for one repository
// and one operation. Never follow a rename or a URL supplied in a response.
function requireValid(condition) {
  if (!condition) throw new Error("GitHub refused or returned unexpected data");
}

const base64 = (bytes) => btoa(String.fromCharCode(...bytes))
  .replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
const encode = (value) => base64(new TextEncoder().encode(JSON.stringify(value)));

async function api(path, token, body) {
  const response = await fetch("https://api.github.com" + path, {
    method: body ? "POST" : "GET",
    headers: {
      "User-Agent": "guichet-approve",
      Authorization: "Bearer " + token,
      Accept: "application/vnd.github+json",
      "Content-Type": "application/json",
      "X-GitHub-Api-Version": "2022-11-28",
    },
    // This compatibility date rejects "error" before sending the request.
    // Return redirects to the response.ok check without following them.
    redirect: "manual",
    signal: AbortSignal.timeout(20_000),
    body: body && JSON.stringify(body),
  });
  requireValid(response.ok);
  return response.json();
}

async function token(env, repository, permissions, stage = () => {}) {
  stage("key");
  const key = await crypto.subtle.importKey("pkcs8",
    Uint8Array.from(atob(env.APP_KEY), (c) => c.charCodeAt(0)),
    { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, false, ["sign"]);
  const now = Math.floor(Date.now() / 1000);
  const input = encode({ alg: "RS256", typ: "JWT" }) + "." +
    encode({ iss: env.APP_ID, iat: now - 60, exp: now + 300 });
  const signature = await crypto.subtle.sign(key.algorithm.name, key, new TextEncoder().encode(input));
  const jwt = input + "." + base64(new Uint8Array(signature));
  stage("installation");
  const installation = await api("/repos/" + repository + "/installation", jwt);
  requireValid(Number.isSafeInteger(installation.id));
  stage("token");
  const result = await api("/app/installations/" + installation.id + "/access_tokens", jwt, {
    repository_ids: [JSON.parse(env.REPOSITORIES)[repository]], permissions,
  });
  requireValid(typeof result.token === "string" && result.token.length > 0);
  return result.token;
}

export async function pull(env, link, stage = () => {}) {
  stage("link");
  const match = /^https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/pull\/([1-9]\d*)$/.exec(link);
  requireValid(match);
  const [, repository, number] = match;
  stage("repository");
  const repoId = JSON.parse(env.REPOSITORIES)[repository];
  requireValid(Number.isSafeInteger(repoId) && repoId > 0 && Number.isSafeInteger(Number(number)));
  const read = await token(env, repository, { pull_requests: "read" }, stage);
  stage("read");
  const pr = await api("/repos/" + repository + "/pulls/" + number, read);
  stage("eligibility");
  requireValid(pr.number === Number(number) && pr.state === "open" && pr.merged_at === null &&
    pr.base.repo.id === repoId && pr.base.repo.full_name === repository &&
    pr.base.ref === pr.base.repo.default_branch && !pr.stack &&
    /^[0-9a-f]{40}$/.test(pr.head.sha) && /^[0-9a-f]{40}$/.test(pr.base.sha));
  return { repository, number: pr.number, base: pr.base.sha, commit: pr.head.sha };
}

export async function mark(env, target, id) {
  const { repository, commit } = target;
  const write = await token(env, repository, { checks: "write" });
  const body = {
    name: "owner-approval", head_sha: commit, status: "completed", conclusion: "success",
    external_id: id,
    output: { title: "Approved", summary: "The owner confirmed this commit with a passkey." },
  };
  const check = await api("/repos/" + repository + "/check-runs", write, body);
  requireValid(check.name === body.name && check.head_sha === commit &&
    check.conclusion === body.conclusion && String(check.app.id) === env.APP_ID &&
    Number.isSafeInteger(check.id));
  return check.id;
}
