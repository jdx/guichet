// The operator chooses the namespace and delay. The caller supplies only an observation.
const providerName = /^[a-z][a-z0-9-]{0,47}$/;
const identifier = /^[A-Za-z0-9][A-Za-z0-9._/-]{0,127}$/;
const fields = new Set(["id", "seq", "resource", "kind", "state", "title"]);

export function providers({ WORK_PROVIDERS: setting, TOKEN_SHA256, ADVISORIES_TOKEN_SHA256 }) {
  if (!setting) return new Map();
  try {
    const entries = JSON.parse(setting);
    if (!Array.isArray(entries)) return null;
    const result = new Map();
    const keys = new Set([TOKEN_SHA256, ADVISORIES_TOKEN_SHA256].map(hash => hash?.trim().toLowerCase()));
    for (const { name, sha256, delay_seconds = 0 } of entries) {
      if (typeof name !== "string" || !providerName.test(name) || result.has(name) ||
          typeof sha256 !== "string" || !/^[a-f0-9]{64}$/.test(sha256) || keys.has(sha256) ||
          !Number.isInteger(delay_seconds) || delay_seconds < 0 || delay_seconds > 86400) return null;
      keys.add(sha256);
      result.set(name, { sha256, delay: delay_seconds });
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
