// guichet's Worker. `POST /batch` is the only way to the D1 database from outside
// Cloudflare: it runs the statements it is sent in one transaction, for whoever
// has the token. `GET /` is the status page, for whoever signed in with
// Cloudflare Access.

import { page } from "./page.js";

export default {
  async fetch(request, env, ctx) {
    const route = `${request.method} ${new URL(request.url).pathname}`;
    try {
      if (route === "POST /batch" && (await hasToken(request, env))) {
        return await batch(request, env);
      }
      if (route === "GET /" && (await isSignedIn(ctx))) {
        return await page(env, request.cf?.timezone);
      }
    } catch (error) {
      return answer(500, { error: String(error?.message ?? error) });
    }
    return answer(401, { error: "unauthorized" });
  },
};

async function batch(request, env) {
  const statements = await request.json();
  const results = await env.DB.batch(
    statements.map(({ sql, params }) => env.DB.prepare(sql).bind(...params)),
  );
  return answer(
    200,
    results.map(({ results }) => results),
  );
}

// Cloudflare sets `ctx.access` only for a request that Access let through. The
// Worker's other addresses have no login in front, so there it is missing. A
// machine login has no email address.
async function isSignedIn(ctx) {
  return Boolean((await ctx.access?.getIdentity())?.email);
}

// The Worker knows only the SHA-256 of the token, so nothing that can be read
// in Cloudflare opens the database.
async function hasToken(request, env) {
  const [scheme, token] = (request.headers.get("authorization") ?? "").split(" ");
  const expected = env.TOKEN_SHA256?.toLowerCase();
  if (scheme !== "Bearer" || !token || !/^[0-9a-f]{64}$/.test(expected ?? "")) {
    return false;
  }
  const digest = new Uint8Array(
    await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token)),
  );
  return crypto.subtle.timingSafeEqual(digest, Uint8Array.fromHex(expected));
}

function answer(status, body) {
  return Response.json(body, { status, headers: { "cache-control": "no-store" } });
}
