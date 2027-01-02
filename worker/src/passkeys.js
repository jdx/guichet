import {
  generateAuthenticationOptions, generateRegistrationOptions,
  verifyAuthenticationResponse, verifyRegistrationResponse,
} from "@simplewebauthn/server";
import { decodeClientDataJSON } from "@simplewebauthn/server/helpers";
import { base64url } from "jose";

export async function optionsFor(origin, enrolled) {
  const rpID = new URL(origin).hostname;
  const timeout = 120000;
  if (!enrolled) return generateRegistrationOptions({
    rpID, timeout, rpName: "Guichet", userName: "Dashboard approvals",
    attestationType: "none", authenticatorSelection: { userVerification: "required" },
  });
  return generateAuthenticationOptions({
    rpID, timeout, userVerification: "required", allowCredentials: [{ id: JSON.parse(enrolled).id }],
  });
}

export async function verifyPasskey(origin, enrolled, challenge, response) {
  const client = decodeClientDataJSON(response.response.clientDataJSON);
  if (client.crossOrigin || client.topOrigin !== undefined) throw Error();
  const check = { response, expectedOrigin: origin, expectedRPID: new URL(origin).hostname,
    expectedChallenge: challenge, requireUserVerification: true };
  if (!enrolled) {
    const { verified, registrationInfo } = await verifyRegistrationResponse(check);
    if (!verified || !registrationInfo.userVerified) throw Error();
    const { id, publicKey, counter } = registrationInfo.credential;
    if (id !== response.id) throw Error();
    return JSON.stringify({ id, publicKey: base64url.encode(publicKey), counter });
  }
  const key = JSON.parse(enrolled);
  if (key.id !== response.id) throw Error();
  const { verified, authenticationInfo } = await verifyAuthenticationResponse({
    ...check, credential: { ...key, publicKey: base64url.decode(key.publicKey) },
  });
  if (!verified || !authenticationInfo.userVerified) throw Error();
  return authenticationInfo.newCounter;
}
