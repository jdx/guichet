// A software authenticator for the dashboard Worker's localhost origin.
import { generateKeyPairSync, createHash, sign, randomBytes } from "node:crypto";
const hash = (data) => createHash("sha256").update(data).digest();
const text = (data) => data.toString("base64url");
const { publicKey, privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
const key = publicKey.export({ format: "jwk" });
const id = randomBytes(32);

export function credential(origin, options, registration = false, flags = 5) {
  const client = Buffer.from(JSON.stringify({
    origin, challenge: options.publicKey.challenge,
    type: registration ? "webauthn.create" : "webauthn.get",
  }));
  const auth = Buffer.concat([hash("localhost"), Buffer.from([flags | (registration ? 64 : 0), 0, 0, 0, 0])]);
  const response = { clientDataJSON: text(client) };
  if (registration) {
    // A 'none' attestation with a COSE EC2 public key.
    const data = Buffer.concat([auth, Buffer.alloc(17), Buffer.from([32]), id,
      Buffer.from("a5010203262001215820", "hex"), Buffer.from(key.x, "base64url"),
      Buffer.from("225820", "hex"), Buffer.from(key.y, "base64url")]);
    response.attestationObject = text(Buffer.concat([
      Buffer.from("a363666d74646e6f6e656761747453746d74a068617574684461746158", "hex"),
      Buffer.from([data.length]), data]));
  } else {
    response.authenticatorData = text(auth);
    response.signature = text(sign("sha256", Buffer.concat([auth, hash(client)]), privateKey));
  }
  return { id: text(id), rawId: text(id), type: "public-key", response };
}
