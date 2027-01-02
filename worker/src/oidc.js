import { createRemoteJWKSet, customFetch, jwtVerify } from "jose";
import { actionsKeys } from "./host.js";

const issuer = "https://token.actions.githubusercontent.com";
const keys = createRemoteJWKSet(new URL(issuer + "/.well-known/jwks"), { [customFetch]: actionsKeys });

export function validTrust(trust) {
  return trust && Object.keys(trust).every(k => ["repository", "repository_id", "workflow_ref", "audience"].includes(k)) &&
    typeof trust.repository === "string" && /^[\w.-]+\/[\w.-]+$/.test(trust.repository) &&
    typeof trust.repository_id === "string" && /^[1-9]\d*$/.test(trust.repository_id) &&
    typeof trust.workflow_ref === "string" && trust.workflow_ref.startsWith(trust.repository + "/") &&
    /^[\w.-]+\/[\w.-]+\/\.github\/workflows\/[\w.-]+\.ya?ml@refs\/heads\/[\w./-]+$/.test(trust.workflow_ref) &&
    typeof trust.audience === "string" && /^https:\/\/[^\s]+$/.test(trust.audience);
}

// Each credential is scoped to a single workflow on a trusted branch. The
// caller chooses a job suffix, never another repository, run or attempt.
export async function actionsIdentity(request, trust, verifier = keys) {
  const token = /^Bearer ([\w.-]+)$/.exec(request.headers.get("authorization") ?? "")?.[1];
  if (!token || token.length > 16384) return null;
  try {
    const { payload: p } = await jwtVerify(token, verifier, {
      issuer, audience: trust.audience, algorithms: ["RS256"], maxTokenAge: "10m", clockTolerance: 5,
      requiredClaims: ["exp", "iat", "sub", "run_id", "run_attempt"],
    });
    if (p.repository !== trust.repository || p.repository_id !== trust.repository_id ||
        p.workflow_ref !== trust.workflow_ref || p.ref !== trust.workflow_ref.split("@")[1] ||
        !["push", "workflow_dispatch"].includes(p.event_name) ||
        ![p.run_id, p.run_attempt].every(v => typeof v === "string" && /^[1-9]\d*$/.test(v))) return null;
    return { repo: p.repository, prefix: p.run_id + "/" + p.run_attempt + "/" };
  } catch {
    return null;
  }
}
