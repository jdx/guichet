// Unit tests for the LiveHub Durable Object and helper functions.

import assert from "node:assert/strict";
import { test } from "node:test";
import { LiveHub, connectLive, notifyLive, tabId } from "./src/live-hub.js";

function fakeSocket(at = Date.now(), { failSend = false } = {}) {
  let attachment = { at };
  return {
    sent: [],
    closed: null,
    serializeAttachment(value) {
      attachment = value;
    },
    deserializeAttachment() {
      return attachment;
    },
    send(data) {
      if (failSend) throw new Error("broken pipe");
      this.sent.push(data);
    },
    close(code, reason) {
      this.closed = { code, reason };
    },
  };
}

test("LiveHub broadcasts valid topics, filters noise, recycles expired sessions and handles broken sockets", async () => {
  const sockets = [
    fakeSocket(Date.now()),
    fakeSocket(Date.now() - 2 * 60 * 60 * 1000), // expired (> 1 hour)
    fakeSocket(Date.now(), { failSend: true }),
  ];
  const hub = new LiveHub({
    getWebSockets: () => sockets,
    setWebSocketAutoResponse: () => {},
  });

  const res = await hub.fetch(
    new Request("https://live/notify", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ topics: ["inbox", "inbox", "bogus", "ship"], source: "tab_1" }),
    }),
  );
  assert.equal(res.status, 204);
  assert.equal(sockets[0].sent.length, 1);
  const frame = JSON.parse(sockets[0].sent[0]);
  assert.equal(frame.type, "changed");
  assert.deepEqual(frame.topics, ["inbox", "ship"]);
  assert.equal(frame.source, "tab_1");
  assert.equal(typeof frame.at, "number");
  assert.deepEqual(sockets[1].closed, { code: 4001, reason: "refresh session" });
  assert.deepEqual(sockets[2].closed, { code: 1000, reason: "send failed" });

  // Invalid tab IDs are omitted instead of echoed.
  await hub.fetch(
    new Request("https://live/notify", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ topics: ["sync"], source: "bad source!" }),
    }),
  );
  const second = JSON.parse(sockets[0].sent[1]);
  assert.deepEqual(second.topics, ["sync"]);
  assert.equal("source" in second, false);

  // Manual ping fallback replies pong; expired socket gets 4001.
  hub.webSocketMessage(sockets[0], "ping");
  assert.equal(sockets[0].sent.at(-1), "pong");
  const expired = fakeSocket(Date.now() - 2 * 60 * 60 * 1000);
  hub.webSocketMessage(expired, "ping");
  assert.deepEqual(expired.closed, { code: 4001, reason: "refresh session" });
});

test("connectLive, notifyLive and tabId validate inputs and tolerate missing binding", async () => {
  assert.equal(tabId(new Request("https://example.org", { headers: { "x-guichet-tab": "tab-1_ok" } })), "tab-1_ok");
  assert.equal(tabId(new Request("https://example.org", { headers: { "x-guichet-tab": "bad id!" } })), undefined);
  assert.equal((await connectLive(new Request("https://example.org/ui/ws"), {})).status, 404);
  assert.equal((await connectLive(new Request("https://example.org/ui/ws"), { LIVE: {} })).status, 426);
  // notifyLive with no LIVE binding is a silent no-op.
  assert.equal(notifyLive({}, null, ["inbox"]), undefined);
});
