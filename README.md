# guichet

guichet collects work from any source, sorts it and shows only what needs you.
The name is French for a service counter, and sounds like "ghee-SHAY".

**This is an early experiment.** Only the first part exists: it saves every
GitHub notification you get and shows whether any can be missing. There are no
releases yet.

## Catching notifications

guichet runs on Cloudflare. A Worker checks your notification list every minute
and saves what it finds in a D1 database. It only reads. It never marks a
notification as read or done, unsubscribes, comments or changes anything on
GitHub.

You need [mise](https://mise.jdx.dev), [Rust](https://rustup.rs) and a
Cloudflare account with the Workers Paid plan. The free plan doesn't allow enough
requests per check to read a long list.

### Setting it up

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

Notifications can come from private repositories, and the second token opens all
of them. guichet refuses to use it if other users of the computer can read it. Set
`GUICHET_CONFIG_DIR` to keep both files somewhere else.

### Is anything missing?

`mise run build` builds the command, and `target/debug/guichet status` shows the
totals:

```
GitHub lists    214 threads (3 minutes ago)
Saved           214 of them
Missing         0

Since 2027-01-04T09:00:12Z
  Arrivals      361
  Threads       230
  Unrecognized  2
  Not listed    16 (done, unsubscribed, deleted or too old)
  Gaps          0

Sure: yes
```

If the Worker was stopped, GitHub or the database was down or something else
could have made it miss a notification, it says so and exits with 1. [How it can tell](docs/design-catching.md)
describes the design and its limits.

## Status page

The Worker also shows the status as a page, for whoever signs in. Without a login
in front of it, the page stays closed:

1. Give the Worker a domain of yours, under **Settings** > **Domains & Routes** in
   the Cloudflare dashboard.
2. Protect that domain with a self-hosted application in
   [Cloudflare Access](https://developers.cloudflare.com/workers/configuration/cloudflare-access/),
   and allow only yourself.

guichet itself keeps using the `workers.dev` address and its token. Don't put the
login in front of that one.

## Development

```bash
mise run test
mise run test-worker # against the Worker with a local D1
mise run lint
mise run render   # after changing the command line
```

## License

[MIT](LICENSE)
