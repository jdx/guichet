// A headless Chrome or Chromium, for tests of what runs in the browser.

import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";

/** `GUICHET_TEST_BROWSER`, or one that is installed. */
export function findBrowser() {
  const names = ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"];
  const paths = (process.env.PATH ?? "").split(delimiter);
  return (
    process.env.GUICHET_TEST_BROWSER ||
    names.flatMap((name) => paths.map((path) => join(path, name))).find((path) => existsSync(path))
  );
}

export async function open(program) {
  const profile = await mkdtemp(join(tmpdir(), "guichet-browser-"));
  // It only opens pages of the test, and a sandbox isn't possible everywhere.
  const args = ["--headless", "--no-sandbox", "--disable-gpu", "--remote-debugging-port=0", `--user-data-dir=${profile}`];
  // A mouse, also on a machine without one: 2 can hover, and 4 is a fine pointer.
  args.push("--blink-settings=primaryHoverType=2,availableHoverTypes=2,primaryPointerType=4,availablePointerTypes=4");
  const child = spawn(program, args, { stdio: ["ignore", "ignore", "pipe"] });
  const ended = new Promise((done) => child.on("exit", done).on("error", done));
  const address = await new Promise((resolve, reject) => {
    let text = "";
    child.on("error", reject);
    child.on("exit", () => reject(new Error(`the browser ended: ${text}`)));
    child.stderr.on("data", (data) => {
      text += data;
      const [, found] = /listening on (ws:\S+)/.exec(text) ?? [];
      if (found) resolve(found);
    });
  });
  const socket = new WebSocket(address);
  await new Promise((resolve, reject) => ((socket.onopen = resolve), (socket.onerror = reject)));
  const waiting = new Map();
  let last = 0;
  socket.onmessage = ({ data }) => {
    const { id, result, error } = JSON.parse(data);
    const { resolve, reject } = waiting.get(id) ?? {};
    waiting.delete(id);
    if (error) reject?.(new Error(error.message));
    else resolve?.(result);
  };
  socket.onclose = () => {
    for (const { reject } of waiting.values()) reject(new Error("the browser has ended"));
    waiting.clear();
  };
  const send = (method, params, sessionId) =>
    new Promise((resolve, reject) => {
      if (socket.readyState !== WebSocket.OPEN) throw new Error("the browser has ended");
      const id = ++last;
      const late = setTimeout(() => {
        waiting.delete(id);
        reject(new Error(`the browser didn't answer ${method}`));
      }, 20_000);
      const done = (then) => (value) => (clearTimeout(late), then(value));
      waiting.set(id, { resolve: done(resolve), reject: done(reject) });
      socket.send(JSON.stringify({ id, method, params, sessionId }));
    });
  const stop = () => (child.kill(), ended);
  return {
    /** A new tab. `script` runs in it before the page's own. */
    async tab(url, { width = 390, height = 800, dark = false, script = "" } = {}) {
      const { targetId } = await send("Target.createTarget", { url: "about:blank" });
      const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
      const tell = (method, params = {}) => send(method, params, sessionId);
      await tell("Page.enable");
      // Only one tab of a window is visible, and a hidden page doesn't update itself.
      await tell("Emulation.setFocusEmulationEnabled", { enabled: true });
      await tell("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: width < 600 });
      await tell("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: dark ? "dark" : "light" }] });
      if (script) await tell("Page.addScriptToEvaluateOnNewDocument", { source: script });
      await tell("Page.navigate", { url });
      const run = async (expression) => {
        const { result, exceptionDetails } = await tell("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
        if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
        return result.value;
      };
      /** Wait until the expression is true. */
      const until = async (expression) => {
        for (const end = Date.now() + 10_000; Date.now() < end; await new Promise((done) => setTimeout(done, 25))) {
          if (await run(expression).catch(() => false)) return;
        }
        throw new Error(`this never became true: ${expression}`);
      };
      await until(`location.href !== "about:blank" && document.readyState === "complete"`);
      const picture = async () => {
        const { data } = await tell("Page.captureScreenshot", { captureBeyondViewport: true, clip: { x: 0, y: 0, width, height: await run("document.documentElement.scrollHeight"), scale: 1 } });
        return Buffer.from(data, "base64");
      };
      const point = (x, y) => tell("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
      return { run, until, picture, point };
    },
    stop,
    async close() {
      await stop();
      await rm(profile, { recursive: true, force: true, maxRetries: 5 });
    },
  };
}
