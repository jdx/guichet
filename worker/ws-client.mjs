// Minimal RFC 6455 WebSocket client for Worker integration tests, allowing
// exact Origin and Sec-Fetch-Site headers on the HTTP upgrade request.

import { createHash, randomBytes } from "node:crypto";
import { request as httpRequest } from "node:http";

const WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

export function connectWs(targetUrl, { origin, site = "same-origin" } = {}) {
  const parsed = new URL(targetUrl);
  const key = randomBytes(16).toString("base64");
  const expectedAccept = createHash("sha1").update(key + WS_GUID).digest("base64");
  return new Promise((resolve, reject) => {
    const headers = {
      connection: "Upgrade",
      upgrade: "websocket",
      "sec-websocket-version": "13",
      "sec-websocket-key": key,
      ...(origin ? { origin } : {}),
      ...(site ? { "sec-fetch-site": site } : {}),
    };
    const req = httpRequest({
      hostname: parsed.hostname,
      port: parsed.port,
      path: parsed.pathname + parsed.search,
      method: "GET",
      headers,
    });
    req.on("response", (res) => {
      res.resume();
      resolve({ status: res.statusCode });
    });
    req.on("upgrade", (res, socket, head) => {
      if (res.headers["sec-websocket-accept"] !== expectedAccept) {
        socket.destroy();
        reject(new Error("invalid sec-websocket-accept"));
        return;
      }
      let buffer = Buffer.from(head);
      const messages = [];
      const waiters = [];
      let closed = false;
      const deliver = (msg) => {
        if (waiters.length) waiters.shift()(msg);
        else messages.push(msg);
      };
      const drain = () => {
        while (buffer.length >= 2) {
          const opcode = buffer[0] & 0x0f;
          const masked = (buffer[1] & 0x80) !== 0;
          let len = buffer[1] & 0x7f;
          let offset = 2;
          if (len === 126) {
            if (buffer.length < 4) return;
            len = buffer.readUInt16BE(2);
            offset = 4;
          } else if (len === 127) {
            if (buffer.length < 10) return;
            len = Number(buffer.readBigUInt64BE(2));
            offset = 10;
          }
          const maskLen = masked ? 4 : 0;
          if (buffer.length < offset + maskLen + len) return;
          const payload = Buffer.from(buffer.subarray(offset + maskLen, offset + maskLen + len));
          if (masked) {
            const mask = buffer.subarray(offset, offset + 4);
            for (let i = 0; i < payload.length; i++) payload[i] ^= mask[i & 3];
          }
          buffer = buffer.subarray(offset + maskLen + len);
          if (opcode === 1) deliver(payload.toString("utf8"));
          else if (opcode === 8) {
            closed = true;
            socket.end();
          }
        }
      };
      socket.on("data", (chunk) => {
        buffer = Buffer.concat([buffer, chunk]);
        drain();
      });
      socket.on("close", () => {
        closed = true;
        while (waiters.length) waiters.shift()(null);
      });
      drain();
      const sendFrame = (opcode, data) => {
        const payload = Buffer.from(data);
        const mask = randomBytes(4);
        const header =
          payload.length < 126
            ? Buffer.from([0x80 | opcode, 0x80 | payload.length])
            : Buffer.from([0x80 | opcode, 0x80 | 126, payload.length >> 8, payload.length & 0xff]);
        const masked = Buffer.allocUnsafe(payload.length);
        for (let i = 0; i < payload.length; i++) masked[i] = payload[i] ^ mask[i & 3];
        socket.write(Buffer.concat([header, mask, masked]));
      };
      resolve({
        status: 101,
        send: (text) => sendFrame(1, text),
        next: (timeoutMs = 5_000) => {
          if (messages.length) return Promise.resolve(messages.shift());
          if (closed) return Promise.resolve(null);
          return new Promise((done, fail) => {
            const timer = setTimeout(() => {
              const i = waiters.indexOf(onMsg);
              if (i >= 0) waiters.splice(i, 1);
              fail(new Error("timed out waiting for WebSocket message"));
            }, timeoutMs);
            const onMsg = (msg) => {
              clearTimeout(timer);
              done(msg);
            };
            waiters.push(onMsg);
          });
        },
        close: () => {
          if (!closed) {
            try {
              sendFrame(8, Buffer.alloc(0));
            } catch {}
            socket.end();
          }
        },
      });
    });
    req.on("error", reject);
    req.end();
  });
}
