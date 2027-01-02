import { validTrust } from "./oidc.js";

// The operator chooses the namespace and delay. The caller supplies only an observation.
const providerName = /^[a-z][a-z0-9-]{0,47}$/;
const identifier = /^[A-Za-z0-9][A-Za-z0-9._/-]{0,127}$/;
const fields = new Set(["id", "seq", "resource", "kind", "state", "title"]);

export function providers({ WORK_PROVIDERS, INTEGRATIONS, TOKEN_SHA256, ADVISORIES_TOKEN_SHA256 }) {
  try {
    // An older Worker treats all WORK_PROVIDERS tokens as incident writers.
    // Keep new credentials separate so a rollback cannot widen their scope.
    const legacy = JSON.parse(WORK_PROVIDERS || "[]");
    const entries = JSON.parse(INTEGRATIONS || "[]");
    if (!Array.isArray(entries) || !Array.isArray(legacy)) return null;
    for (const entry of legacy) entries.push({ ...entry, capabilities: ["work"] });
    const result = new Map();
    const keys = new Set([TOKEN_SHA256, ADVISORIES_TOKEN_SHA256].map(hash => hash?.trim().toLowerCase()));
    for (const { name, sha256, oidc, approval_origin, capabilities, delay_seconds = 0, rules = [] } of entries) {
      if (!Array.isArray(capabilities) || !capabilities.length ||
          new Set(capabilities).size !== capabilities.length ||
          capabilities.some(c => !["work", "builds", "approvals"].includes(c))) return null;
      if (typeof name !== "string" || !providerName.test(name) || result.has(name) ||
          !Number.isInteger(delay_seconds) || delay_seconds < 0 || delay_seconds > 86400) return null;
      if (approval_origin !== undefined && (!capabilities.includes("approvals") ||
          !approval_origin.startsWith("https://") || new URL(approval_origin).origin !== approval_origin)) return null;
      if (oidc !== undefined) {
        if (sha256 !== undefined || capabilities.length !== 1 || capabilities[0] !== "builds" ||
            !validTrust(oidc) || keys.has(oidc.audience)) return null;
        keys.add(oidc.audience);
      } else {
        if (typeof sha256 !== "string" || !/^[a-f0-9]{64}$/.test(sha256) || keys.has(sha256)) return null;
        keys.add(sha256);
      }
      if (!Array.isArray(rules)) return null;
      const routes = new Map();
      for (const rule of rules) {
        const { kind, dispatch, delay_seconds: delay = delay_seconds, escalate_seconds: seconds } = rule;
        if (Object.keys(rule).some(k => !["kind", "dispatch", "delay_seconds", "escalate_seconds"].includes(k)) ||
            typeof kind !== "string" || !identifier.test(kind) || routes.has(kind) ||
            !Number.isInteger(delay) || delay < 0 || delay > 86400 ||
            !["human", "agent", "both"].includes(dispatch)) return null;
        if (dispatch === "human" ? seconds !== undefined :
            !Number.isInteger(seconds) || seconds < 1 || seconds > 86400) return null;
        routes.set(kind, { delay, dispatch: dispatch === "human" ? null : { seconds, shared: dispatch === "both" } });
      }
      result.set(name, { name, capabilities, approval_origin, sha256, oidc, delay: delay_seconds, routes });
    }
    return result;
  } catch {
    return null;
  }
}

export async function incident(request) {
  const size = Number(request.headers.get("content-length"));
  if (!Number.isInteger(size) || size < 1 || size > 4096) return null;
  const data = await request.json().catch(() => null);
  if (!data || Object.keys(data).some(key => !fields.has(key))) return null;
  const { id, resource, kind, seq, state, title } = data;
  if (![id, resource, kind].every(s => typeof s === "string" && identifier.test(s)) ||
      !Number.isInteger(seq) || seq < 1 || seq > 0xffffffff ||
      !["open", "resolved", "cancelled"].includes(state) ||
      typeof title !== "string" || !title.trim() || !title.isWellFormed() || title.length > 240 ||
      /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u.test(title)) return null;
  return data;
}
