// Providers send bounded snapshots. Nothing here dereferences a provider URL.
const fields = new Set(["id", "seq", "repo", "task", "state", "summary", "item", "url", "logs", "artifacts"]);
const states = new Set(["queued", "running", "succeeded", "failed", "cancelled", "infrastructure_error"]);
const plain = (s, n) => typeof s === "string" && s.trim() && s.isWellFormed() &&
  s.length <= n && !/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u.test(s);

function link(value) {
  if (!plain(value, 1024) || !/^https:\/\//.test(value) || /[\s\\]/.test(value)) return false;
  try {
    const url = new URL(value);
    return url.protocol === "https:" && !url.username && !url.password;
  } catch {
    return false;
  }
}

export async function buildReport(request) {
  const length = Number(request.headers.get("content-length"));
  if (!Number.isInteger(length) || length < 1 || length > 8192) return null;
  const data = await request.json().catch(() => null);
  if (!data || typeof data !== "object" || Object.keys(data).some(key => !fields.has(key))) return null;
  const { id, seq, repo, task, state, summary, item, url, logs, artifacts } = data;
  if (typeof id !== "string" || !/^[a-zA-Z0-9][\w./-]{0,127}$/.test(id) ||
      !Number.isInteger(seq) || seq < 1 || seq > 0xffffffff ||
      typeof repo !== "string" || !/^[\w.-]{1,80}\/[\w.-]{1,80}$/.test(repo) ||
      !plain(task, 80) || !states.has(state) ||
      (summary !== undefined && !plain(summary, 240)) ||
      (item !== undefined && (!Number.isSafeInteger(item) || item < 1)) ||
      (url !== undefined && !link(url)) || (logs !== undefined && !link(logs))) return null;
  if (artifacts !== undefined && (!Array.isArray(artifacts) || artifacts.length > 8 ||
      artifacts.some(a => !a || !plain(a.name, 80) || !link(a.url) ||
        Object.keys(a).some(k => k !== "name" && k !== "url")))) return null;
  return data;
}
