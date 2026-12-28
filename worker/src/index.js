// The only way to guichet's D1 database from outside Cloudflare. It runs the
// statements it is sent in one transaction, for whoever has the token.

export default {
  async fetch(request, env) {
    if (!(await hasToken(request, env))) {
      return answer(401, { error: "unauthorized" });
    }
    if (request.method !== "POST" || new URL(request.url).pathname !== "/batch") {
      return answer(404, { error: "not found" });
    }
    try {
      const statements = await request.json();
      const results = await env.DB.batch(
        statements.map(({ sql, params }) => env.DB.prepare(sql).bind(...params)),
      );
      return answer(
        200,
        results.map(({ results }) => results),
      );
    } catch (error) {
      return answer(500, { error: String(error?.message ?? error) });
    }
  },
};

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
