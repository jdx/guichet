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

## The command

This builds `guichet` and puts it where Cargo keeps its programs:

```bash
cargo install --locked --path crates/guichet
```

Then see if it works. [Is anything missing?](status.md) explains what it prints.

```bash
guichet status
```

## What to do next

- [Open the page](page.md) that shows who is waiting for you.
- [Let your agents claim](working.md#let-agents-do-it) what they work on.
