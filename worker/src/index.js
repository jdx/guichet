// guichet's Worker. Cloudflare starts it every minute to check GitHub. The code
// for that is in `crates/guichet-worker`.
//
// `GET /` is the status page, for whoever signed in with Cloudflare Access.
// What `API` lists is for whoever has the token, such as the `guichet` command.

import wasm from "../build/guichet_worker_bg.wasm";
import { api, check, initSync, report } from "../build/guichet_worker.js";
import { batch, Host } from "./host.js";
import { page } from "./page.js";

initSync({ module: wasm });

const API = ["GET /status", "GET /list", "POST /start", "POST /stop"];

export default {
  async scheduled(_controller, env) {
    // What went wrong is in the database. This marks the run in Cloudflare too.
    if (!(await check(new Host(env)))) throw new Error("the check failed; see guichet status");
  },

  async fetch(request, env, ctx) {
    const { pathname } = new URL(request.url);
    const route = `${request.method} ${pathname}`;
    try {
      if (route === "GET /" && (await isSignedIn(ctx))) {
        return page(JSON.parse(await report(new Host(env))), request.cf?.timezone);
      }
      if (API.includes(route) && (await hasToken(request, env))) {
        return answer(200, JSON.parse(await api(new Host(env), pathname, await request.text())));
      }
      // For the independent check, and for guichet from before it ran here.
      if (route === "POST /batch" && (await hasToken(request, env))) {
        return answer(200, await batch(env, await request.json()));
      }
    } catch (error) {
      return answer(500, { error: String(error?.message ?? error) });
    }
    return answer(401, { error: "unauthorized" });
  },
};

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
