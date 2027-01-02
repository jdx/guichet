// Providers own the request. Only the dashboard can issue a native decision.
const plain = (s, n) => typeof s === "string" && s.trim() && s.isWellFormed() &&
  s.length <= n && !/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/u.test(s);
const validId = id => typeof id === "string" && /^[a-zA-Z0-9][\w.-]{0,95}$/.test(id);
const fields = ["id", "mode", "title", "summary", "target", "risk", "expires", "url"];

function snapshot(data, provider) {
  if (Object.keys(data).some(k => !fields.includes(k))) return null;
  const { id, mode, title, summary, target, risk, expires, url } = data;
  if (!["external", "native"].includes(mode) || !plain(title, 120) || !plain(summary, 500) ||
      typeof target !== "string" || !/^[!-~]{1,256}$/.test(target) ||
      !["low", "medium", "high"].includes(risk) || !Number.isSafeInteger(expires) ||
      expires < 1 || expires > Date.now() / 1000 + 2592000) return null;
  if (mode === "external" || url !== undefined) {
    if (!plain(url, 1024) || !/^https:\/\//.test(url) || /[\s\\]/.test(url)) return null;
    try {
      const parsed = new URL(url);
      if (parsed.username || parsed.password || parsed.origin !== provider.approval_origin) return null;
    } catch {
      return null;
    }
  }
  return JSON.stringify({ id, mode, title, summary, target, risk, expires, url });
}

export function publicRow(row) {
  return { ...row, request: JSON.parse(row.request) };
}

export async function providerApproval(request, provider, store, answer) {
  const bad = () => answer(400, { error: "invalid approval request" });
  const conflict = () => answer(409, { error: "request changed or closed" });
  if (request.method === "GET") {
    const id = new URL(request.url).searchParams.get("id");
    if (!validId(id)) return bad();
    const row = await store({ op: "get", provider: provider.name, id });
    return row ? answer(200, publicRow(row)) : answer(404, { error: "unknown request" });
  }
  const size = Number(request.headers.get("content-length"));
  if (!Number.isInteger(size) || size < 1 || size > 8192) return bad();
  const data = await request.json().catch(() => null);
  if (!validId(data?.id)) return bad();
  const key = { provider: provider.name, id: data.id };
  if (data.state !== undefined) {
    if (Object.keys(data).length !== 2 ||
        !["cancelled", "superseded", "approved", "denied"].includes(data.state)) return bad();
    if (["cancelled", "superseded"].includes(data.state)) {
      const row = await store({ op: "withdraw", ...key, state: data.state });
      return row.state === data.state ? answer(200, publicRow(row)) : conflict();
    }
    const current = await store({ op: "get", ...key });
    if (!current) return answer(404, { error: "unknown request" });
    const original = JSON.parse(current.request);
    if (original?.mode !== "external") return bad();
    // Reading a completed decision is still allowed after a site rotation.
    if (current.state !== "pending") {
      return current.state === data.state ? answer(200, publicRow(current)) : conflict();
    }
    if (new URL(original.url).origin !== provider.approval_origin) {
      return answer(403, { error: "review site no longer trusted" });
    }
    const row = await store({ op: "close", ...key, request: current.request, state: data.state });
    return row.state === data.state ? answer(200, publicRow(row)) : conflict();
  }
  const body = snapshot(data, provider);
  if (!body) return bad();
  // Never admit a new expired request. A delayed retry can still recover
  // the original outcome without extending or reopening its lifetime.
  const row = data.expires <= Math.floor(Date.now() / 1000)
    ? await store({ op: "get", ...key })
    : await store({ op: "create", ...key, request: body, expires: data.expires });
  if (!row) return bad();
  return row.request === body ? answer(200, publicRow(row)) : conflict();
}
