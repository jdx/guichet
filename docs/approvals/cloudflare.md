# Self-hosting approvals on Cloudflare

This optional Worker serves one owner with one passkey and their own GitHub
App. Its first page lists the open PRs. One confirmation approves up to 50 of
them, also whole stacks, or withdraws their approvals. It can also
[merge a PR when it's done](#merge-when-its-done). For several passkeys, use the
[standalone server](README.md). The two share their rules and their pages. The list and large confirmations need the
Workers Paid plan. On the Free plan, only a few PRs fit, because the Worker can send
[50 requests](https://developers.cloudflare.com/workers/platform/limits/#subrequests) at a time to GitHub.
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

1. Register a private GitHub App with **Checks** read and write, **Pull
   requests** read only and **Commit statuses** read only, webhooks disabled.
   Some CI services report as commit statuses. Without that permission, the
   page can't tell whether CI has passed, and says so. For private
   repositories, add **Actions** read only. Otherwise a cancelled CI run
   counts as failed, even if a newer one passed. Install the app only on
   the repositories you want to approve. Generate a private key. Keep it
   outside this checkout.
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

   With one private App installation, choose **Only select repositories** on
   GitHub. Leave `REPOSITORIES` out. The Worker lists the selection with a
   metadata-only token when you load a page or start a confirmation. Changes
   on GitHub take effect on refresh. Each check or deployment still gets its
   own token for one repository.

   Existing installations can keep `REPOSITORIES` to limit the selection
   further. To switch, verify the App's selection, deploy the new Worker,
   then delete that secret and reload the page. The first successful lookup
   records the installation ID and the numeric ID for each repository name.
   If a name is reused with another ID or the App is reinstalled, discovery
   stops. Verify the change before continuing with an explicit list.

   For multiple installations, access to all repositories, or a narrower
   list, set `REPOSITORIES` to JSON such as `{"example/widget":12345}`.
   Get the ID with `gh api repos/example/widget --jq .id`. A present but
   invalid setting blocks discovery.

   If you use guichet's own page, also set `GUICHET` to its address, such as
   `https://guichet.example.org`. The approval page then has a link back to it.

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
   replace it, enroll again. A change
   can take up to [five minutes](https://developers.cloudflare.com/durable-objects/deployments/durable-objects-code-updates/)
   to reach an object that is running, and until then the old passkey may still
   work. If a device was stolen, also end its Access session right away.
5. Open `https://approve.example.org`. As long as something isn't set up, the
   page says what. Then try an ordinary PR in a test repository: approve just
   that one from the list. Check the commit and the
   app that wrote the check before requiring `owner-approval` from that
   specific app in the default branch ruleset. You may also link to this
   origin from Guichet's [status page](../page.md#link-to-approvals), with
   the word `cloudflare` in the setting.

## Approve and withdraw

The first page lists what is open in the repositories. It names the PRs at once
and then reads what each one changes, which takes a few seconds. To stay quick,
it reads at most 30 of them. Each repository gets a share of these, and its
newest PRs come first. A stack counts as one with its newest PR and is read from
the lowest one up, so if the share ends within a stack, its upper PRs aren't
read. What isn't read is listed too, and each can be approved on its own page.
PRs that are approved but not merged yet have a **Withdraw** link.

A link to `/confirm` names the PRs, each as `pr=` with its GitHub URL. With
`action=withdraw`, it is about taking approvals back. The Worker takes only the
names from a link and reads everything else from GitHub: the files, CI, reviews
and what is below in a stack.

- PRs that change files such as workflows aren't ticked, so that you look at
  them first.
- A PR in a stack needs those below it, in the same confirmation or approved
  before. The lowest one can be approved by itself. After a push to
  one of them, those above wait until they contain the new commits: rebase them
  or merge the lower branch into them.
- The passkey confirms exactly what the page showed. The Worker looks at each
  PR again right before it marks it. If there is a new commit, another base or
  another order in the stack, that one isn't approved, and the page says why.
- **Withdraw** takes an approval back, also those of the PRs on top. The link is
  on the page after you approved something, and on the page of a PR that is
  already approved. A PR that was merged meanwhile stays merged.
- If only some of it works, the page says which. If GitHub's answer got lost,
  it says that it isn't known. Check that PR on GitHub.

Only one confirmation is open at a time. It ends after two minutes, or when you
start another one. A page can be confirmed for a day after you load it. Once the
passkey is accepted, the Worker finishes even if your device loses its
connection, and the page asks for the result when it is back.

## Merge when it's done

This is off until you turn it on for a repository. You then give your go-ahead once,
before the reviews and fixes are finished, and the PR merges after them. The
[standalone server's guide](README.md#what-happens-then) says what it waits for, what
brings it back to you, what agents have to do and what can still slip through. All of
that is the same here.

1. Require in the default branch ruleset that conversations are resolved. The Worker
   doesn't mark anything without that rule.
2. Give the GitHub App the permission **Issues** read only, and accept it for the
   installation. It needs **Commit statuses** read only too.
3. Save the setting `WHEN_DONE` as a secret, like the others. This is an example:

   ```json
   {
     "owner": "example",
     "repositories": {
       "example/widget": {
         "ci": ["github-actions:final"],
         "reviewers": ["coderabbitai", "cursor"]
       }
     }
   }
   ```

   The names mean the same as in the
   [standalone server's file](README.md#merge-when-its-done), and the optional ones work
   too: `lasts_hours`, `patience_hours`, `quiet_bots` and `careful`.

**Merge when it's done** is then next to **Approve**, except for stacks. The first page
lists what is waiting and for what, what needs you again, and what was merged this way in
the last week.

- The Worker looks once a minute, and only as long as something waits. At most 15 PRs can
  wait at a time. Each takes about 180 of the 5000 requests that GitHub allows the app in
  an hour.
- If Cloudflare stops the Worker right after it marked a commit, it takes the mark back a
  minute later, unless GitHub has merged by then.
- To turn it off, remove `WHEN_DONE`, or take a repository out of it. What still waits
  there then comes back to you. Another passkey ends every go-ahead too.
- Leave the repository out that this Worker is deployed from. Otherwise a later change to
  the Worker could go live without you seeing it.

## The log

The Durable Object's log has the intent before each check is sent, then the
outcome. An administrator can change the Worker or its storage. Treat this as
an operational log.

## Automatic updates

The optional `deploy-approvals` workflow builds changes to the approval Worker
and its build inputs on pushes to `main`. It doesn't run the tests again: they
are part of the CI that every pull request has to pass. A fresh runner
uploads the bundle to the existing `guichet-approve` Worker. It leaves the
domain, Access setup and secrets in place.

1. Finish the manual installation above. Protect `main` with required PRs,
   CI and `owner-approval` from an **independent** passkey app, without
   bypasses. Keep this repository out of the deployed App's installation. The passkey prompt is at PR approval. There is no second prompt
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

## Optional release previews

You can confirm one secret-free GitHub Actions job with the same passkey.
This experiment tests a [custom deployment protection rule](https://docs.github.com/en/actions/how-tos/deploy/configure-and-manage-deployments/create-custom-protection-rules).
Keep signing, publishing, tag changes and deployment credentials out of the
workflow and environment. An administrator can change the rule. A successful
job alone does not establish that the rule ran.

1. Review `.github/workflows/release-preview.yml` on `main`. Exactly one job
   may use the `release-preview` environment. Require
   `github.ref == 'refs/heads/main' && github.run_attempt == '1'` on that job.
   Give it `permissions: {}`, no secrets and only a summary step. GitHub's
   decision applies to a run and environment, without an attempt number.
2. Restrict the existing App installation to selected repositories **before**
   expanding permissions. Every selected repository grants the App those
   permissions even if the Worker only enables previews for one. Add Actions
   and Contents read and Deployments read and write. Subscribe to Deployment
   protection rule events and accept the permission update. Use a separate
   webhook receiver you control for deliveries. The approval hostname stays
   behind Access on every path. The Worker reads GitHub directly and does
   not accept webhooks.
3. Create the `release-preview` environment. Allow only the branch `main`,
   exclude tags, disable administrator bypass and enable the App rule.
4. If you use `REPOSITORIES`, include the preview repository there. Set the Worker
   secret `PREVIEW` to JSON like
   `{"repository":"example/widget","workflow_blob":"0123456789abcdef0123456789abcdef01234567"}`.
   Use the Git blob ID from
   `git rev-parse HEAD:.github/workflows/release-preview.yml` at the reviewed
   commit. Review any workflow change before replacing the pin.
5. Dispatch on `main` and verify the job waits for the App in Actions. On the
   approvals home page open **Release previews** and choose **Check waiting runs**. Inspect the linked run
   and commit before confirming. Check the result in Actions.

Only scheduled and manually dispatched first attempts less than twelve hours
old are eligible. The Worker checks the run and workflow before and after
passkey verification. It requests a separate deployment token restricted to
one repository. The Durable Object records the attempt in `previews` before
sending the callback. A row still marked `sending` has an unknown outcome.
Check GitHub before trying again. Remove `PREVIEW` to disable the feature.

### If GitHub hides Subscribe to events

In the App's **General** settings, enable **Webhook → Active** and save a
webhook URL before returning to **Permissions & events**. The Events read
permission is unrelated. If you have no receiver, create a separate empty
Worker with a public workers.dev address, no secrets and no bindings. This
example acknowledges POSTs at `/github` without reading the payload.

```js
export default {
  fetch(request) {
    const delivery = request.method === "POST" && new URL(request.url).pathname === "/github";
    return new Response(null, { status: delivery ? 204 : 404 });
  },
};
```

Use that Worker's HTTPS address with `/github` appended. Leave SSL verification
enabled. Anyone can get a 204 here. It never means approval. This endpoint
must stay independent of the approval Worker. If you ever process deliveries,
[verify their signatures](https://docs.github.com/en/webhooks/using-webhooks/validating-webhook-deliveries)
before acting on any data.
