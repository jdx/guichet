# Self-hosting approvals on Cloudflare

This optional Worker serves one owner with one passkey and their own GitHub
App. It handles one unstacked PR at a time into the default branch. For a
list, multiple keys, stacks, batch approval or withdrawal, use the
[standalone server](README.md). The two share the Rust passkey verifier.
Neither the notification Worker nor a central Guichet service needs your key.

## Before you install

Anyone who can deploy code to this Worker can use its GitHub App. Use a trusted
computer and an account protected by MFA. Check every token available to CI or
agents, including old account-wide tokens. The regular Guichet deploy token
should have [Editor for the notification Worker only](https://developers.cloudflare.com/workers/authorization/workers/).
It must have no rights to deploy the approval Worker, change its hostname,
change Access policies, or grant itself those rights. Check the token's
resource list in Cloudflare. Don't continue if you can't establish that.

Use a separate hostname with [Cloudflare Access](https://developers.cloudflare.com/workers/configuration/cloudflare-access/)
requiring your identity on every path. The Worker checks the Access email and
origin. The SQLite Durable Object also requires a private binding credential
because other Workers can be given bindings. There is no shared D1 database.
Keep the approval hostname, GitHub App administration and repository rules
out of reach of agents. Use a browser they don't control.

## Install

1. Register a private GitHub App with **Checks** read and write and **Pull
   requests** read only, webhooks disabled. Install it only on the repositories
   you want to approve. Generate a private key. Keep it outside this checkout.
2. Review the source and build on the trusted computer. Use the repository's
   mise tools and Wrangler. From the repository root run

   ```sh
   mise run test-approvals
   cargo build --release --locked -p guichet-approve
   cd crates/guichet-approve/worker
   mise x node@24 npm:wrangler@4.177.0 -- wrangler deploy
   ```

   The first deploy has no credentials. Configure the custom domain and Access
   in Cloudflare. Leave workers.dev and preview URLs disabled. For subsequent
   deployments keep the same Worker name, Durable Object migration and domain.
   Deploy manually after reviewing changes. The normal CI deployment only
   updates the notification Worker.
3. From the same directory, set these Worker secrets with
   `mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put NAME`. Do not commit values to the repository.

   | Name | Value |
   | --- | --- |
   | ORIGIN | Exact origin such as `https://approve.example.org` without a trailing slash |
   | OWNER | Your Access email address |
   | APP_ID | Numeric GitHub App ID |
   | REPOSITORIES | JSON such as `{"example/widget":12345}` using the ID from `gh api repos/example/widget --jq .id` |

   Generate a fresh internal key and convert the GitHub App key to base64
   PKCS#8 DER. Use Bash or Zsh for these examples.

   ```sh
   (
     set -o pipefail
     internal=$(openssl rand -hex 32) && test -n "$internal" &&
       app_key=$(openssl pkcs8 -topk8 -nocrypt -in /path/to/app.pem -outform DER |
         openssl base64 -A) && test -n "$app_key" &&
       printf '%s' "$internal" | mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put INTERNAL_KEY &&
       printf '%s' "$app_key" | mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put APP_KEY
   )
   ```

4. Check that a signed-out browser cannot view the page. Sign in on your device
   and open `https://approve.example.org/enroll`. Run the following command,
   substituting your origin. Copy the options into the page, create the passkey,
   then copy its response back to the terminal within two minutes.

   ```sh
   (
     set -o pipefail
     passkey=$(../../../target/release/guichet-approve enroll-worker https://approve.example.org) &&
       test -n "$passkey" && printf '%s' "$passkey" | mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put PASSKEY
   )
   ```

   The CLI verifies the response locally. Only the operator can replace the
   trusted public credential. To revoke it, delete the PASSKEY secret. To
   replace it, enroll again. Each new deployment cancels pending confirmations.
5. Try an ordinary PR in a test repository. Paste its GitHub URL into the
   approval page, inspect the exact changes on GitHub and confirm. Check the
   commit and the app that wrote the check before requiring `owner-approval`
   from that specific app in the default branch ruleset. You may also link
   to this origin from Guichet's [status page](../page.md#link-to-approvals), with
   the word `single` in the setting.

Only one challenge is live. Reloading a review, opening another review or
eviction of the object invalidates it. If the response is lost, check GitHub
before trying again. The Durable Object journal records the target and intent
before sending the check, then the outcome. An administrator can change the
Worker or its storage. Treat this as an operational log.
