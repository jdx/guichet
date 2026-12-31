// GitHub's events. Anyone can send something here, so nothing is read from it before its
// signature is checked.

/** Events about pull requests are much shorter. GitHub shows a refused one as failed. */
const LONGEST = 5_000_000;

/** The event in this request, or nothing if GitHub didn't sign it with this secret. */
export async function signed(request, secret) {
  const [, signature] = /^sha256=([0-9a-f]{64})$/.exec(request.headers.get("x-hub-signature-256") ?? "") ?? [];
  const [name] = /^[a-z_]{1,50}$/.exec(request.headers.get("x-github-event") ?? "") ?? [];
  const length = Number(request.headers.get("content-length") ?? NaN);
  if (!signature || !name) return undefined;
  if (!(length <= LONGEST)) throw new Error("the event is too long, or doesn't say how long it is");
  const body = await request.arrayBuffer();
  const algorithm = { name: "HMAC", hash: "SHA-256" };
  const key = await crypto.subtle.importKey("raw", new TextEncoder().encode(secret), algorithm, false, ["verify"]);
  const isGood = await crypto.subtle.verify("HMAC", key, Uint8Array.fromHex(signature), body);
  return isGood ? { name, body: new TextDecoder().decode(body) } : undefined;
}
