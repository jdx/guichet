// The user's own site where they approve deployments, from the settings DEPLOYMENTS and
// DEPLOYMENTS_KEY. guichet only asks it what waits, and links there. The key can't approve
// anything. https://communique.jdx.dev/guide/release-site.html describes the answer.

// It is part of a check that has other things to do.
const TIMEOUT = 5_000;

/** The address of the site, or what is wrong with the setting. Neither if there is none. */
export function deploymentSite(setting) {
  const address = setting?.trim();
  if (!address) return {};
  const url = URL.parse(address);
  if (url?.protocol !== "https:") return { problem: "The setting DEPLOYMENTS doesn't start with an https address." };
  return { address: url.origin };
}

/**
 * Where release previews are confirmed, from the setting PREVIEWS, such as
 * `https://approve.example.org example/widget`: the address of `guichet-approve` on Cloudflare, and
 * the repository in its own setting PREVIEW. guichet only links there.
 */
export function previewSite(setting) {
  const [address, ...repos] = (setting ?? "").split(/[\s,]+/).filter(Boolean);
  const none = { page: () => undefined };
  if (!address) return none;
  const url = URL.parse(address);
  if (url?.protocol !== "https:") return { ...none, problem: "The setting PREVIEWS doesn't start with an https address." };
  const wrong = repos.find((name) => !/^[\w.-]+\/[\w.-]+$/.test(name));
  if (wrong) return { ...none, problem: `The setting PREVIEWS has "${wrong}", which isn't a repository.` };
  if (!repos.length) return { ...none, problem: "The setting PREVIEWS doesn't name a repository after the address." };
  const names = new Set(repos.map((name) => name.toLowerCase()));
  return { page: (repo) => (names.has(repo.toLowerCase()) ? `${url.origin}/previews` : undefined) };
}

/** What waits there, as text. The reason it throws is shown on the page, so it never says anything
 * about the key. */
export async function waitingDeployments({ DEPLOYMENTS, DEPLOYMENTS_KEY: key }) {
  if (!key?.trim()) throw new Error("the setting DEPLOYMENTS_KEY is missing");
  let response;
  try {
    response = await fetch(`${deploymentSite(DEPLOYMENTS).address}/api/v1/waiting`, {
      headers: { accept: "application/json", authorization: `Bearer ${key.trim()}`, "user-agent": "guichet" },
      cache: "no-store",
      // The key is only for this site.
      redirect: "manual",
      signal: AbortSignal.timeout(TIMEOUT),
    });
  } catch {
    throw new Error("it can't be reached");
  }
  if (!response.ok) throw new Error(`it answered ${response.status}`);
  return response.text();
}
