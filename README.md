# <img src="docs/public/favicon.svg" width="48" align="absmiddle" alt=""> guichet

> [!CAUTION]
> ## This is a personal project. It isn't meant for others to use yet.
>
> Nothing is released, and anything may change or break without notice.

guichet saves every GitHub notification you get, shows who is waiting for you, and says
so when it can't be sure that it has everything. It also lets agents claim what they work
on, so that two don't do the same work. Notification checks and the CLI only read GitHub.
Anyone signed in to the dashboard can [merge from Ship](https://guichet.jdx.dev/page#merge-from-ship)
where the GitHub App has write access. Restrict dashboard access to yourself.

The name is French for a service counter, and sounds like "ghee-SHAY".

## Documentation

The documentation is on [guichet.jdx.dev](https://guichet.jdx.dev). Its source is in
[docs](docs).

- [Set it up](https://guichet.jdx.dev/start) on your own Cloudflare account
- [Claim an issue or pull request](https://guichet.jdx.dev/working) before working on it
- [Approve pull requests with a passkey](https://guichet.jdx.dev/approvals/), if agents
  use your GitHub account. Run `guichet-approve` on your own server or
  [on Cloudflare](https://guichet.jdx.dev/approvals/cloudflare)
- [How it works](https://guichet.jdx.dev/design-catching)
- [Commands](https://guichet.jdx.dev/cli/)

## Development

See the [proposal for connecting your own tools to guichet](proposals/integrations.md).

```bash
mise run test
mise run test-worker # against the Worker with a local D1
mise run test-feed-scale # two simulated days with 1,000 public repositories (worker/scale/README.md)
mise run test-approvals # against the approval Worker with a software passkey
mise run lint
mise run render      # after changing the command line
mise run docs        # show the documentation while you write
```

## License

[MIT](LICENSE)
