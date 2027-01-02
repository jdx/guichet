# Provider approvals

Open **Approvals** in the dashboard. Native requests show the provider,
request ID, risk, title, summary, exact target and expiry. Select one to ten
requests and choose **Approve** or **Deny**. Nothing is selected in advance.
One dashboard passkey confirmation covers that selection and decision.
Refresh to see new requests. **History** includes closed and expired requests.

External requests link to the provider for review. Existing
[deployment gates](page.md#deployments-to-approve), including Communiqué,
also appear here and still open their original review pages. Keep
`DEPLOYMENTS` and `DEPLOYMENTS_KEY` as configured. The dashboard passkey
cannot mark GitHub commits or replace [guichet-approve](approvals/README.md).

## Connect a provider

Add a scoped key to the **existing** `INTEGRATIONS` array on the notification
Worker. Keep the previous entries. Use a fresh random token and store its
lowercase SHA-256 hex digest as for [builds](builds.md). GitHub Actions OIDC
remains limited to builds. Pin an exact HTTPS origin for external reviews
or optional native details links. Omit it to disallow links.

```json
[{"name":"publisher","capabilities":["approvals"],"sha256":"<64 hex digits>","approval_origin":"https://release.example.org"}]
```

Keep the name stable and never transfer its namespace to another operator.
Only submit public data. Provider text and links are visible to dashboard and
CLI readers. Guichet never fetches the supplied URL.

Send JSON over HTTPS to `POST /integrations/v1/approvals` with
`X-Guichet-Provider: publisher` and `Authorization: Bearer <provider key>`.
Send a fixed-size body with `Content-Length` on every POST, including withdrawals.
Most clients set it automatically when given the complete JSON string.
Use a new ID for every action and a Unix expiry in seconds within 30 days.
For example, send this object after substituting the expiry.

```js
const request = {
  id: "widget-42", mode: "native", title: "Publish widget 4.2",
  summary: "Publish the reviewed package to the public registry.",
  target: "registry.example.org/example/widget@481bbd23dd5346cbe791fdd0e5f07c863c7a68d2",
  risk: "high", expires: Math.floor(Date.now() / 1000) + 3600,
  url: "https://release.example.org/widget/42"
};
```

Use an immutable target including the exact version or digest and destination.
IDs start with a letter or digit and allow letters, digits, dots, underscores
and hyphens up to 96 characters. The target accepts up to 256 printable ASCII
characters without spaces. Supply single-line text for title (120) and summary
(500). Risk is `low`, `medium` or `high`. A request fits in 8192 bytes.
Repeating an identical active request is safe. Editing it returns 409.

Poll `GET /integrations/v1/approvals?id=widget-42` with the same headers.
The response includes `provider`, `id`, `request`, `state`, `updated`, `expires`
and `receipt`. Wait while pending. To withdraw, POST just
`{"id":"widget-42","state":"cancelled"}`. To replace a request, close it as
`superseded` first and use a fresh ID. The first terminal transition wins.
An early withdrawal reserves its ID even if delivery is still in flight.
Polling that ID returns a null request and the withdrawal state. A conflict
requires reading the outcome again. A withdrawal during a passkey
prompt skips that request. The others can still succeed. If a connection
fails, check each outcome separately.

For `mode: "external"`, a review URL is required. Report `approved` or
`denied` in the same way as cancellation after deciding at the provider.
These states describe what the provider reported and carry no receipt.
If the trusted origin changes, withdraw requests for the old site. Guichet
rejects new decisions for them.

## Enable native decisions

The notification Worker signs decisions. Trust its deployment, its Access
policy and its secret storage accordingly. Restrict dashboard access to the
owner. Set the following Worker secrets using the same deployment procedure
as [other credentials](start.md).

| Setting | Value |
| --- | --- |
| `APPROVAL_OWNER` | Exact email from the owner's Cloudflare Access identity |
| `APPROVAL_ORIGIN` | Exact dashboard HTTPS origin without a trailing slash |
| `APPROVAL_SIGNING_KEY` | Private ES256 signing JWK dedicated to this Worker |
| `APPROVAL_ENROLL_SHA256` | Lowercase SHA-256 hex digest of a fresh random enrollment code of at least 32 characters |

Generate the key outside the checkout on a trusted machine. With Node 24,
this writes two new files and refuses to overwrite existing keys.

```sh
node --input-type=module <<'JS'
import { generateKeyPairSync } from "node:crypto";
import { writeFileSync } from "node:fs";
const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
for (const [file, key] of [["private.jwk", privateKey], ["public.jwk", publicKey]]) {
  writeFileSync(file, JSON.stringify(key.export({ format: "jwk" })), { flag: "wx", mode: 0o600 });
}
JS
```

Install the private file's contents as the signing secret. Distribute only
the public file to providers through trusted configuration. Use a password
manager to generate the enrollment code. Enter the original code on
**Approvals**, enroll the dashboard passkey, then delete the enrollment
secret. Enrollment is locked after the first key for this owner and origin.
There is no self-service replacement. Keep access to the enrolled credential.
Starting another prompt replaces the previous one. Prompts expire in two minutes.

## Verify a decision

Only act after verifying a native receipt. It is a compact ES256 JWT with
type `guichet-approval+jwt`. Pin the public key and dashboard issuer. Check
the audience (provider), subject (request ID), expiration and **every field**
of the request against the exact object you saved before submitting. The
[Node verifier](https://github.com/jdx/guichet/blob/main/examples/verify-approval.mjs)
shows the checks. It returns `approved` or `denied` and throws on mismatch.

```js
const decision = verifyApproval({
  receipt: poll.receipt, publicJwk, issuer: "https://desk.example.org",
  provider: "publisher", request
});
```

Require `approved`, check that the action still targets the same resource and
atomically consume the request ID once in your own system. Polling can return
the same receipt many times. A signature alone does not prevent replay.
A denial, missing or invalid receipt, cancellation, supersession or expiry
must never authorize work.

Use `guichet approvals` for the first 100 pending provider requests by expiry
and `guichet approvals --history` for up to 100 recent closures by last update.
Both accept `--json`. The CLI token reads the lists and cannot make decisions.
