// Node 24. Pin the public JWK out of band and load the original request
// from your own durable record. Never derive either from a poll response.
import { isDeepStrictEqual } from "node:util";
import { createPublicKey, verify } from "node:crypto";

export function verifyApproval({ receipt, publicJwk, issuer, provider, request }) {
  const parts = receipt.split(".");
  if (parts.length !== 3 || parts.some(p => !/^[\w-]+$/.test(p))) throw Error("Invalid receipt");
  const [header, body, signature] = parts;
  const decode = value => JSON.parse(Buffer.from(value, "base64url").toString());
  const { alg, typ } = decode(header);
  if (alg !== "ES256" || typ !== "guichet-approval+jwt" ||
      publicJwk.kty !== "EC" || publicJwk.crv !== "P-256" ||
      !verify("sha256", Buffer.from(header + "." + body), {
        key: createPublicKey({ key: publicJwk, format: "jwk" }), dsaEncoding: "ieee-p1363",
      }, Buffer.from(signature, "base64url"))) throw Error("Invalid signature");
  const claims = decode(body);
  const now = Math.floor(Date.now() / 1000);
  if (claims.iss !== issuer || claims.aud !== provider || claims.sub !== request.id ||
      !Number.isSafeInteger(claims.iat) || claims.iat > now || !claims.jti ||
      !Number.isSafeInteger(claims.exp) || claims.exp !== request.expires || now >= claims.exp ||
      request.mode !== "native" || !isDeepStrictEqual(claims.request, request) ||
      !["approved", "denied"].includes(claims.decision)) throw Error("Receipt does not match this request");
  return claims.decision;
}
