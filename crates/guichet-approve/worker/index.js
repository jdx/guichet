import wasm from "./build/guichet_approval_bg.wasm";
import { Challenge, initSync } from "./build/guichet_approval.js";
import { pull, mark } from "./github.js";
import { page, script, style } from "./page.js";

initSync({ module: wasm });

const denied = () => new Response("Approval unavailable", { status: 403 });
const headers = {
  "cache-control": "no-store",
  "content-security-policy": "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
  "referrer-policy": "no-referrer",
  "x-content-type-options": "nosniff",
};

export default {
  async fetch(request, env, ctx) {
    try {
      const url = new URL(request.url);
      const identity = await ctx.access?.getIdentity();
      if (!env.OWNER || identity?.email !== env.OWNER || url.origin !== env.ORIGIN ||
          (url.protocol !== "https:" && url.hostname !== "localhost")) return denied();
      if (request.method === "GET") {
        if (url.pathname === "/page.css") {
          return new Response(style, { headers: { ...headers, "content-type": "text/css" } });
        }
        if (url.pathname === "/page.js") {
          return new Response(script, { headers: { ...headers, "content-type": "text/javascript" } });
        }
        if (["/", "/confirm", "/enroll"].includes(url.pathname)) {
          return new Response(page, { headers: { ...headers, "content-type": "text/html;charset=utf-8" } });
        }
      }
      if (request.method !== "POST" || !["/start", "/finish"].includes(url.pathname) ||
          request.headers.get("origin") !== env.ORIGIN ||
          request.headers.get("sec-fetch-site") !== "same-origin" ||
          request.headers.get("content-type") !== "application/json" ||
          !env.INTERNAL_KEY || env.INTERNAL_KEY.length < 32) return denied();
      const text = await request.text();
      if (text.length > 65536) return denied();
      const desk = env.DESK.getByName("owner");
      return await desk.fetch("https://desk" + url.pathname, {
        method: "POST", headers: { authorization: env.INTERNAL_KEY }, body: text,
      });
    } catch {
      return denied();
    }
  },
};

// Use a fetch-only Durable Object. A binding from another Worker in the same
// account must not be sufficient to use it. No database or service is shared.
export class ApprovalDesk {
  constructor(ctx, env) {
    this.ctx = ctx;
    this.env = env;
    this.sql = ctx.storage.sql;
    this.sql.exec("CREATE TABLE IF NOT EXISTS counters (credential TEXT PRIMARY KEY, value INTEGER)");
    this.sql.exec("CREATE TABLE IF NOT EXISTS journal (id TEXT, at INTEGER, target TEXT, result TEXT)");
  }

  /** The waiting confirmation, which is gone from here on. */
  take() {
    const { pending } = this;
    clearTimeout(pending?.timer);
    this.pending = null;
    return pending;
  }

  async fetch(request) {
    const { env } = this;
    const key = request.headers.get("authorization");
    if (!key || !env.INTERNAL_KEY || env.INTERNAL_KEY.length < 32 || key.length !== env.INTERNAL_KEY.length ||
        !crypto.subtle.timingSafeEqual(new TextEncoder().encode(key), new TextEncoder().encode(env.INTERNAL_KEY))) {
      return denied();
    }
    // Only expose fixed stage names after both access checks.
    let stage;
    try {
      const body = await request.json();
      const path = new URL(request.url).pathname;
      if (path === "/start") {
        const target = await pull(env, body.pr, (name) => { stage = name; });
        stage = "passkey";
        const challenge = new Challenge(env.ORIGIN, env.PASSKEY);
        stage = "challenge";
        const id = crypto.randomUUID();
        this.take()?.challenge.free();
        const lifetime = challenge.lifetime() * 1000;
        // Cloudflare clears the memory of an idle object within seconds. A waiting timer
        // keeps it, for as long as a confirmation is valid.
        const timer = setTimeout(() => this.take()?.challenge.free(), lifetime);
        this.pending = { id, target, challenge, timer, expires: Date.now() + lifetime };
        return Response.json({ id, target, options: JSON.parse(challenge.options()) }, { headers });
      }
      if (path !== "/finish" || !this.pending || body.id !== this.pending.id) return denied();
      // Consume before verification or any await. Eviction also cancels it.
      const { id, target, challenge, expires } = this.take();
      if (Date.now() >= expires || JSON.stringify(body.target) !== JSON.stringify(target)) {
        challenge.free();
        return denied();
      }
      const counter = challenge.finish(JSON.stringify(body.credential));
      // Synced passkeys may always return zero. Once a hardware key reports a
      // counter, require it to advance even after the object restarts.
      const credential = JSON.parse(env.PASSKEY).cred.cred_id;
      if (typeof credential !== "string") return denied();
      const [last] = this.sql.exec("SELECT value FROM counters WHERE credential = ?", credential);
      if (last && counter <= last.value) return denied();
      if (counter) this.sql.exec("INSERT OR REPLACE INTO counters VALUES (?, ?)", credential, counter);
      const link = "https://github.com/" + target.repository + "/pull/" + target.number;
      const current = await pull(env, link);
      if (Date.now() >= expires || JSON.stringify(current) !== JSON.stringify(target)) return denied();
      const log = async (result) => {
        this.sql.exec("INSERT INTO journal VALUES (?, ?, ?, ?)", id, Date.now(), JSON.stringify(target), result);
        await this.ctx.storage.sync();
      };
      await log("sending");
      try {
        const check = await mark(env, target, id);
        await log("confirmed " + check);
        return Response.json({ check }, { headers });
      } catch {
        await log("unconfirmed");
        return new Response("Check the pull request on GitHub", { status: 502 });
      }
    } catch {
      if (stage) return Response.json({ stage }, { status: 403, headers });
      return denied();
    }
  }
}
