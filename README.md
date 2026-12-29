# guichet

guichet saves every GitHub notification you get, shows who is waiting for you, and says
so when it can't be sure that it has everything. It also lets agents claim what they work
on, so that two don't do the same work. It never changes anything on GitHub.

The name is French for a service counter, and sounds like "ghee-SHAY".

**This is an early experiment.** There are no releases yet, and everything may change.

## Documentation

The documentation is on [guichet.jdx.dev](https://guichet.jdx.dev). Its source is in
[docs](docs).

- [Set it up](https://guichet.jdx.dev/start) on your own Cloudflare account
- [Claim an issue or pull request](https://guichet.jdx.dev/working) before working on it
- [Approve pull requests with a passkey](https://guichet.jdx.dev/approvals/), if agents
  use your GitHub account. `guichet-approve` is a separate program for that
- [How it works](https://guichet.jdx.dev/design-catching)
- [Commands](https://guichet.jdx.dev/cli/)

## Development

```bash
mise run test
mise run test-worker # against the Worker with a local D1
mise run lint
mise run render      # after changing the command line
mise run docs        # show the documentation while you write
```

## License

[MIT](LICENSE)
