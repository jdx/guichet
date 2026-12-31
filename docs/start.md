---
description: What guichet needs, and how to run it on your own Cloudflare account.
---

# Set it up

guichet runs on Cloudflare. A Worker checks your notification list every minute
and saves what it finds in a D1 database. It only reads. It never marks a
notification as read or done, unsubscribes, comments or changes anything on
GitHub.

## What you need

- [mise](https://mise.jdx.dev) and [Rust](https://rustup.rs)
- A Cloudflare account with the Workers Paid plan. The free plan doesn't allow enough
  requests per check to read a long list.
- guichet's code. There are no releases yet, so you build it yourself:

  ```bash
  git clone https://github.com/jdx/guichet
  cd guichet
  ```

## The Worker

1. Make a [classic token](https://github.com/settings/tokens/new?scopes=notifications&description=guichet)
   on GitHub with only the `notifications` scope. Other kinds of token can't read
   notifications.
2. Give it to the Worker. This asks for the token, and offers to create the Worker:

   ```bash
   mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put GITHUB_TOKEN --name guichet
   ```

3. Make a second token, for asking the Worker about the status, and deploy the
   Worker with its SHA-256:

   ```bash
   mkdir -p ~/.config/guichet
   (umask 077 && openssl rand -hex 32 > ~/.config/guichet/token)
   mise run deploy-worker
   ```

4. Put the address it prints in `~/.config/guichet/config.toml`. A new address can
   take two minutes to work everywhere, and the first check up to 15 minutes.

   ```toml
   url = "https://guichet.example.workers.dev"
   ```

The second token opens [what is on the page](page.md), which can come from private
repositories. guichet refuses to use it if other users of the computer can read it. Set
`GUICHET_CONFIG_DIR` to keep both files somewhere else.

## A limit of its own

GitHub allows you 5,000 requests an hour, for all your programs together, and guichet can need
more than a thousand. With a GitHub App of your own, it uses the app's limit instead for
[everything but the notification list](design-catching.md#the-app-for-lookups). This is optional,
but [`guichet pr`](pull-requests.md) and [`guichet read`](issues.md) need it.

1. [Create the app](https://github.com/settings/apps/new?url=https://guichet.jdx.dev&public=false&webhook_active=false).
   Give it a name that nobody else has. Under **Repository permissions**, set **Metadata** to
   **Read-only**. Leave everything else as it is, with **Webhook** off.
2. On the app's page, note the **App ID**. Then choose **Generate a private key**, which
   downloads a file.
3. Choose **Install App**, and install it on your own account with **Only select repositories**
   and any one public repository. That is enough to read all public ones.
4. Give both to the Worker. The first command asks for the App ID. The second converts the key
   and sends it. Put the name of the downloaded file in it.

   ```bash
   mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put GITHUB_APP_ID --name guichet
   ```

   ```bash
   openssl pkcs8 -topk8 -nocrypt -in ~/Downloads/NAME.private-key.pem | mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put GITHUB_APP_KEY --name guichet
   ```

5. Open [the page](page.md) two minutes later. If the app can't log in, it says why. Between the
   two commands, that is normal. Then delete the downloaded file. You can always make another key.

### Events

GitHub can tell guichet when something changes on a pull request, or when someone writes a comment on
an issue. Then `guichet pr` and `guichet read` don't use a copy from before that. This is optional too.

1. Make a secret, and store it in the Worker. The second command asks for it.

   ```bash
   openssl rand -hex 32
   ```

   ```bash
   mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put WEBHOOK_SECRET --name guichet
   ```

2. On the app's page, turn on **Webhook**. Its URL is the Worker's address with `/events` at the
   end, and its secret is the one from before. Choose **Save changes**.
3. Under **Permissions & events**, set **Pull requests**, **Issues**, **Checks** and **Commit
   statuses** to **Read-only**. Then subscribe to **Pull request**, **Pull request review**, **Pull
   request review comment**, **Pull request review thread**, **Issue comment**, **Check run** and
   **Status**. guichet's own token still can't read more than what is public.
   For discussions, set **Discussions** to **Read-only** too, and subscribe to **Discussion** and
   **Discussion comment**. For changes to an issue itself, subscribe to **Issues**.
4. GitHub asks you to accept the new permissions. Then install the app on the public
   repositories that you want events from. No others send any.

[`guichet status`](status.md#events) shows what arrives. To stop it, turn **Webhook** off and delete
the secret.

### Without the app

To stop using the app, delete both secrets with `wrangler secret delete`.

## The command

This builds `guichet` and puts it where Cargo keeps its programs:

```bash
cargo install --locked --path crates/guichet
```

Then see if it works. [Is anything missing?](status.md) explains what it prints.

```bash
guichet status
```

## Keep the token on another computer

Whatever runs as you can read the token file, agents too. A
[shared fnox proxy](https://fnox.jdx.dev/guide/shared-proxy) keeps the token on another
computer instead. guichet then sends a placeholder, and the proxy puts the token in its place.
This works on Linux and macOS.

1. On the computer with the proxy, store the token as `GUICHET_TOKEN` and add this rule, with
   your Worker's address and the name of the computer that may use it:

   ```toml
   [[proxy.rules]]
   secret = "GUICHET_TOKEN"
   placeholder = "placeholder-for-guichet"
   machines = ["buildbox"]
   domain = "guichet.example.workers.dev"
   methods = ["GET", "POST"]
   paths = ["/status", "/list", "/inbox", "/start", "/stop", "/done", "/ignore", "/pr"]
   ```

2. Where you use `guichet`, add `--domain guichet.example.workers.dev` to `fnox proxy relay`.
3. There, tell guichet about the relay's socket in `~/.config/guichet/config.toml`:

   ```toml
   url = "https://guichet.example.workers.dev"

   [proxy]
   socket = "/run/user/1000/fnox/relay.sock"
   placeholder = "placeholder-for-guichet"
   ```

4. Delete `~/.config/guichet/token` there. guichet doesn't read it anymore.

**Never put the placeholder in the token file.** `mise run deploy-worker` gives the Worker the
SHA-256 of what is in that file, and the placeholder isn't secret. Without the file, the Worker
keeps the token that it knows.

Agents can still use the commands, and so read what is on the page. But they can't take the token
elsewhere, and the rule leaves out what only the
[independent check](design-catching.md#checking-guichet-itself) needs. When the proxy is down,
guichet's commands fail and say so. The Worker goes on.

## What to do next

- [Open the page](page.md) that shows who is waiting for you.
- [Let your agents claim](working.md#let-agents-do-it) what they work on.
