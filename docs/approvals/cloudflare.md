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
   Updates are manual unless you enable [automatic updates](#automatic-updates).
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
   substituting your origin. Open the private link it prints on your device,
   choose **Create passkey**, then **Copy response**. Paste into the
   waiting terminal and press Enter within two minutes. The paste is
   hidden. This also works in an interactive SSH session. The CLI never
   reads the remote clipboard. The command below saves the
   verified credential as the Worker’s `PASSKEY` secret.

   ```sh
   (
     set -o pipefail
     passkey=$(../../../target/release/guichet-approve enroll-worker https://approve.example.org) &&
       test -n "$passkey" && printf '%s' "$passkey" | mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put PASSKEY
   )
   ```

   If you ran `guichet-approve enroll-worker` on its own, it only verified
   the passkey locally. Copy the entire JSON line the CLI printed after
   verification. In the approval Worker’s **Settings → Variables and Secrets**,
   save that line as a **Secret** named `PASSKEY` and choose **Deploy**.
   The browser’s **Copy response** value is only for the CLI.

   Your password manager chooses the item title. You can rename the item
   or choose an existing login for this site when saving. New enrollments
   use the same account ID for the same origin. Password managers may
   replace the previous passkey immediately, even before you update
   `PASSKEY`. Older registrations used a different ID on each attempt.

   Keep the link private. Its fragment carries the registration options and
   stays out of the Worker request. If your terminal wraps the link or you
   have an older CLI, expand **Already have a link or options?** and paste
   the complete link or the original JSON. If the browser blocks clipboard
   access, use **Copy manually**. For an expired link, restart the command.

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

## Automatic updates

The optional `deploy-approvals` workflow tests and packages changes to the
approval Worker and its build inputs on pushes to `main`. A fresh runner
uploads the bundle to the existing `guichet-approve` Worker. It leaves the
domain, Access setup and secrets in place.

1. Finish the manual installation above. Protect `main` with required PRs,
   CI and `owner-approval` from an **independent** passkey app, without
   bypasses. Keep this repository out of the deployed Worker's approval
   list. The passkey prompt is at PR approval. There is no second prompt
   at deployment unless you add a separate deployment protection rule.
2. Create the GitHub environment `cloudflare-approvals`. Allow only the
   branch `main`, no tags, and disable administrator bypass. Anyone who
   can change the rules or run arbitrary workflows on that branch can
   control the Worker. Keep those permissions away from agents.
3. In that environment only, set `APPROVALS_ACCOUNT_ID` and
   `APPROVALS_DEPLOY_TOKEN` as secrets. Use a new Cloudflare API token with
   Editor access only to `guichet-approve`. Never copy the Worker's GitHub
   App key, internal key or passkey into GitHub Actions.
4. Set the repository Actions variable `DEPLOY_APPROVALS` to `true` and run
   **deploy-approvals** on `main` once. Verify the deployed version and try a
   test PR. If `main` moves during a build, dispatch again on the latest
   commit. To pause automatic updates, remove the variable and cancel any
   outstanding runs. Revoke the token to remove deployment access.

Before merging a change that adds a Durable Object migration, remove
`DEPLOY_APPROVALS` and cancel outstanding deployment runs. After merging,
build and deploy the approved `main` revision manually as in step 2 of
[Install](#install). Verify the migration before setting `DEPLOY_APPROVALS`
back to `true`.
