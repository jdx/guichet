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
