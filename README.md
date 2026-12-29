# guichet

guichet collects work from any source, sorts it and shows only what needs you.
The name is French for a service counter, and sounds like "ghee-SHAY".

**This is an early experiment.** Only the first part exists: it saves every
GitHub notification you get and shows whether any can be missing. There are no
releases yet.

## Catching notifications

You need [mise](https://mise.jdx.dev), a [`gh`](https://cli.github.com) login
that may read notifications, and a Cloudflare account. Notifications are saved in
a D1 database there, behind a small Worker that only answers to a token.

Make the token, and deploy the Worker with its SHA-256:

```bash
mkdir -p ~/.config/guichet
(umask 077 && openssl rand -hex 32 > ~/.config/guichet/token)
mise run deploy-worker
```

Put the address it prints in `~/.config/guichet/config.toml`. A new address can take
two minutes to work everywhere.

```toml
url = "https://guichet.example.workers.dev"
```

Then start guichet:

```bash
mise run build
target/debug/guichet catch
```

`guichet catch` keeps running and reads the notification list about once a
minute. It only reads. It never marks a notification as read or done,
unsubscribes, comments or changes anything on GitHub.

Notifications can come from private repositories, and the token opens all of
them. guichet refuses to start if other users of the computer can read it. Set
`GUICHET_CONFIG_DIR` to keep both files somewhere else.

In another terminal, `guichet status` shows the totals:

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

If guichet was stopped, GitHub or the database was down or something else could
have made it miss a notification, it says so and exits with 1. [How it can tell](docs/design-catching.md)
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
