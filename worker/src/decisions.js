import { importJWK, SignJWT } from "jose";
import { optionsFor, verifyPasskey } from "./passkeys.js";
import { providers } from "./providers.js";

export function ownerFor(request, env, email) {
  const { origin, protocol, hostname } = new URL(request.url);
  if (!email || email !== env.APPROVAL_OWNER || origin !== env.APPROVAL_ORIGIN ||
      (protocol !== "https:" && hostname !== "localhost") || !env.APPROVAL_SIGNING_KEY) return null;
  return JSON.stringify([origin, email]);
}

async function enrollmentAllowed(code, hash) {
  if (!/^[a-f0-9]{64}$/.test(hash ?? "") || typeof code !== "string" || code.length < 32) return false;
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(code));
  return crypto.subtle.timingSafeEqual(new Uint8Array(digest), Uint8Array.fromHex(hash));
}

async function selected(store, env, items) {
  if (!Array.isArray(items) || !items.length || items.length > 10) throw Error();
  const registry = providers(env);
  const seen = new Set();
  const targets = [];
  for (const { provider, request } of items) {
    if (!registry?.get(provider)?.capabilities.includes("approvals") || request?.mode !== "native" ||
        typeof request.id !== "string") throw Error();
    const key = { provider, id: request.id };
    const name = JSON.stringify(key);
    if (seen.has(name)) throw Error();
    seen.add(name);
    const row = await store({ op: "get", ...key });
    if (row?.state !== "pending" || row.request !== JSON.stringify(request)) throw Error();
    targets.push({ ...key, request: row.request });
  }
  return targets;
}

// One private, single-use challenge covers the exact rows reviewed and the
// direction of the decision. Finish accepts no new targets or decision.
export async function ceremony(request, env, owner, store, answer) {
  const size = Number(request.headers.get("content-length"));
  if (!owner || request.headers.get("origin") !== env.APPROVAL_ORIGIN ||
      request.headers.get("sec-fetch-site") !== "same-origin" ||
      request.headers.get("content-type") !== "application/json" ||
      !Number.isInteger(size) || size < 1 || size > 65536) return answer(403, { error: "unavailable" });
  try {
    const data = await request.json();
    const origin = env.APPROVAL_ORIGIN;
    if (data.action === "start") {
      // Establish the order before any potentially slow target reads.
      const id = crypto.randomUUID();
      await store({ op: "reserve", id, owner });
      const enrolled = await store({ op: "key", owner });
      const { decision } = data;
      let targets = [];
      if (decision === "enroll") {
        if (enrolled || !await enrollmentAllowed(data.code, env.APPROVAL_ENROLL_SHA256)) throw Error();
      } else {
        if (!enrolled || !["approved", "denied"].includes(decision)) throw Error();
        targets = await selected(store, env, data.items);
      }
      const options = { publicKey: await optionsFor(origin, enrolled) };
      const ceremony = JSON.stringify({ state: options.publicKey.challenge, targets, decision, enrolled, until: Date.now() + 120000 });
      if (!await store({ op: "begin", id, owner, ceremony })) throw Error();
      return answer(200, { id, options });
    }
    if (data.action !== "finish" || typeof data.id !== "string" ||
        Object.keys(data).some(k => !["action", "id", "credential"].includes(k))) throw Error();
    const saved = await store({ op: "take", owner, id: data.id });
    const { state, targets, decision, enrolled, until } = JSON.parse(saved);
    if (Date.now() >= until) throw Error();
    const register = decision === "enroll";
    const result = await verifyPasskey(origin, enrolled, state, data.credential);
    if (register) {
      if (!await store({ op: "enroll", owner, credential: result })) throw Error();
      return answer(200, { enrolled: true });
    }
    if (!await store({ op: "advance", owner, credential: enrolled, counter: Number(result) })) throw Error();
    const key = await importJWK(JSON.parse(env.APPROVAL_SIGNING_KEY), "ES256");
    const registry = providers(env);
    const results = [];
    for (const target of targets) {
      const { provider, id } = target;
      const exact = JSON.parse(target.request);
      if (Date.now() >= until || !registry?.get(provider)?.capabilities.includes("approvals")) {
        results.push({ provider, id, state: "skipped" });
        continue;
      }
      const receipt = await new SignJWT({ request: exact, decision })
        .setProtectedHeader({ alg: "ES256", typ: "guichet-approval+jwt" })
        .setIssuer(origin).setAudience(provider).setSubject(id).setJti(crypto.randomUUID())
        .setIssuedAt().setExpirationTime(exact.expires).sign(key);
      // A lost race never exposes the discarded signature, even to the browser.
      const row = await store({ op: "close", ...target, state: decision, receipt });
      results.push({ provider, id, state: row.receipt === receipt ? decision : "skipped" });
    }
    return answer(200, { results });
  } catch {
    return answer(422, { error: "Confirmation incomplete. Refresh and check history before retrying." });
  }
}
