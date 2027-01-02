// Read a complete public build snapshot on stdin. Use a write-only provider key.
import { readFileSync } from "node:fs";

const { GUICHET_URL, GUICHET_PROVIDER, GUICHET_PROVIDER_TOKEN } = process.env;
if (!GUICHET_URL || !GUICHET_PROVIDER || !GUICHET_PROVIDER_TOKEN) {
  throw Error("Set GUICHET_URL, GUICHET_PROVIDER and GUICHET_PROVIDER_TOKEN");
}
const url = new URL(GUICHET_URL);
if (url.protocol !== "https:" || url.href !== url.origin + "/") throw Error("Expected an HTTPS origin");
const body = readFileSync(0, "utf8");
const result = await fetch(new URL("/integrations/v1/builds", url), {
  method: "POST",
  redirect: "error",
  signal: AbortSignal.timeout(15000),
  headers: {
    "content-type": "application/json",
    "x-guichet-provider": GUICHET_PROVIDER,
    authorization: "Bearer " + GUICHET_PROVIDER_TOKEN,
  },
  body,
});
if (!result.ok || (await result.json()).accepted !== true) {
  throw Error("Build report was not accepted (HTTP " + result.status + ")");
}
