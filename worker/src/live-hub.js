// Durable Object hub for pushing lightweight invalidation signals to signed-in
// browser tabs over WebSockets. Uses the Hibernation API so idle tabs incur
// no Durable Object duration billing. No private text, titles, repository names
// or security advisories pass through this object.

const TOPICS = new Set(["inbox", "activity", "sync", "ship", "builds"]);
const MAX_SOCKETS = 64;
// Cloudflare Access validates the session only on the initial HTTP upgrade.
// Recycle long-lived sockets periodically so the browser re-authenticates.
const MAX_SESSION_MS = 60 * 60 * 1000;
const TAB_ID = /^[A-Za-z0-9_-]{1,64}$/;

/** Extract an optional opaque tab identifier sent on browser mutations. */
export function tabId(request) {
  const id = request.headers.get("x-guichet-tab");
  return id && TAB_ID.test(id) ? id : undefined;
}

/** Upgrade a signed-in same-origin browser request to the live hub WebSocket. */
export function connectLive(request, env) {
  if (!env?.LIVE) return new Response(null, { status: 404, headers: { "cache-control": "no-store" } });
  if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
    return Response.json(
      { error: "expected websocket upgrade" },
      { status: 426, headers: { upgrade: "websocket", "cache-control": "no-store" } },
    );
  }
  const stub = env.LIVE.get(env.LIVE.idFromName("hub"));
  return stub.fetch("https://live/connect", { headers: { upgrade: "websocket" } });
}

/** Notify connected tabs that one or more views should refresh. Never throws. */
export function notifyLive(env, ctx, topics, source) {
  if (!env?.LIVE) return;
  const valid = [...new Set(topics.filter((topic) => TOPICS.has(topic)))];
  if (!valid.length) return;
  const payload = source && TAB_ID.test(source) ? { topics: valid, source } : { topics: valid };
  const stub = env.LIVE.get(env.LIVE.idFromName("hub"));
  const send = stub
    .fetch("https://live/notify", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(payload),
    })
    .then((response) => response.body?.cancel())
    .catch(() => {});
  if (ctx?.waitUntil) ctx.waitUntil(send);
  return send;
}

function safeClose(ws, code, reason) {
  const validCode = code === 1000 || (code >= 3000 && code <= 4999) ? code : 1000;
  try {
    ws.close(validCode, reason);
  } catch {}
}

export class LiveHub {
  constructor(ctx) {
    this.ctx = ctx;
    if (typeof WebSocketRequestResponsePair === "function") {
      this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
    }
  }

  async fetch(request) {
    const { pathname } = new URL(request.url);
    if (request.method === "GET" && pathname === "/connect") {
      if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
        return new Response("Expected Upgrade: websocket", { status: 426 });
      }
      const now = Date.now();
      const existing = this.ctx.getWebSockets();
      let active = 0;
      for (const ws of existing) {
        const attached = ws.deserializeAttachment?.();
        if (attached?.at && now - attached.at > MAX_SESSION_MS) {
          safeClose(ws, 4001, "refresh session");
        } else {
          active++;
        }
      }
      if (active >= MAX_SOCKETS) {
        return new Response("Too many live connections", {
          status: 429,
          headers: { "retry-after": "60", "cache-control": "no-store" },
        });
      }
      const pair = new WebSocketPair();
      const [client, server] = Object.values(pair);
      this.ctx.acceptWebSocket(server);
      server.serializeAttachment({ at: now });
      return new Response(null, { status: 101, webSocket: client });
    }

    if (request.method === "POST" && pathname === "/notify") {
      let payload;
      try {
        payload = await request.json();
      } catch {
        return new Response(null, { status: 400 });
      }
      const topics = Array.isArray(payload?.topics)
        ? [...new Set(payload.topics.filter((topic) => TOPICS.has(topic)))]
        : [];
      if (!topics.length) return new Response(null, { status: 204 });
      const sockets = this.ctx.getWebSockets();
      if (!sockets.length) return new Response(null, { status: 204 });
      const now = Date.now();
      const source = typeof payload?.source === "string" && TAB_ID.test(payload.source) ? payload.source : undefined;
      const frame = JSON.stringify({ type: "changed", topics, ...(source ? { source } : {}), at: now });
      for (const ws of sockets) {
        const attached = ws.deserializeAttachment?.();
        if (attached?.at && now - attached.at > MAX_SESSION_MS) {
          safeClose(ws, 4001, "refresh session");
          continue;
        }
        try {
          ws.send(frame);
        } catch {
          safeClose(ws, 1011, "send failed");
        }
      }
      return new Response(null, { status: 204 });
    }

    return new Response(null, { status: 404 });
  }

  webSocketMessage(ws, message) {
    const attached = ws.deserializeAttachment?.();
    if (attached?.at && Date.now() - attached.at > MAX_SESSION_MS) {
      safeClose(ws, 4001, "refresh session");
      return;
    }
    if (message === "ping") {
      try {
        ws.send("pong");
      } catch {}
    }
  }

  webSocketClose(ws, code, reason) {
    safeClose(ws, code, reason);
  }

  webSocketError(ws) {
    safeClose(ws, 1011, "socket error");
  }
}
