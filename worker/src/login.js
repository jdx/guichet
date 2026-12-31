const base64 = (bytes) => btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
const encode = (value) => base64(new TextEncoder().encode(JSON.stringify(value)));

/** Proves for some minutes that this is the app. */
export async function loginAsApp(id, pem) {
  if (!id) throw new Error("the setting GITHUB_APP_ID is missing");
  if (!pem) throw new Error("the setting GITHUB_APP_KEY is missing");
  let key;
  try {
    const der = Uint8Array.fromBase64(pem.replace(/-----[^-]+-----/g, "").replace(/\s/g, ""));
    const algorithm = { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" };
    key = await crypto.subtle.importKey("pkcs8", der, algorithm, false, ["sign"]);
  } catch {
    // Its own message could be about the key.
    throw new Error("the key in GITHUB_APP_KEY can't be read. It has to be in the PKCS#8 format");
  }
  const now = Math.floor(Date.now() / 1000);
  // The clocks may differ a little. GitHub allows at most 10 minutes.
  const text = `${encode({ alg: "RS256", typ: "JWT" })}.${encode({ iss: id, iat: now - 60, exp: now + 300 })}`;
  const signature = await crypto.subtle.sign(key.algorithm.name, key, new TextEncoder().encode(text));
  return `${text}.${base64(new Uint8Array(signature))}`;
}
