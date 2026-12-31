# Agent guide

guichet collects work from any source, sorts it and shows only what needs its
user. Read [docs/design-catching.md](docs/design-catching.md) before changing
how notifications are read or stored, and
[docs/design-work-items.md](docs/design-work-items.md) before changing work items.

## Rules

- **Nothing private in this repository.** It is public. Use made-up repositories,
  people and notifications in code, tests, docs, commits and pull requests.
- **Notification checks and the CLI only read GitHub.** Use
  `crates/guichet-github` for lookups. `worker/src/host.js` is the only code that
  may use the user's GitHub token, and only with `GET`. `worker/src/app.js`
  requests metadata-only tokens for lookups. Never print or store a token.
- **Security advisories that aren't published stay on GitHub.** `worker/src/advisories.js` reads
  them for one request, and passes them on only to the key that is for them. Never save or log
  them. If one can't be read, the answer has to say so. Only this code gets a token with
  advisory permissions.
- **Lookups use the app, never the user's own limit instead.** Only what GitHub tells nobody
  else is read with the user's token. If the app can't log in, the page says so.
- **Only `worker/src/merge.js` may merge or enable auto-merge from Ship.**
  Require the configured owner's sign-in and origin. Recheck the entire stack
  before targeting the top. Scope the app write token to one allowed repository,
  never cache it and never bypass rules.
- **`crates/guichet-approve` stays separate.** It is a separate program with its
  own GitHub App, and marks commits as approved. Nothing else may depend on it. Read
  [docs/approvals](docs/approvals/README.md) before changing it, and never let it
  merge, push or approve anything without a passkey.
- **Never drop anything silently.** Save first, interpret later. Something
  guichet doesn't understand is kept and counted. If it can't be sure that it
  caught everything, `guichet status` has to say so.
- **All access to the database goes through `crates/guichet-store`.** Its
  statements have to work on D1 and are run in batches. Keep the rows they read
  and write few, because D1 counts them.
- **Never change a released migration.** Add a new one to `MIGRATIONS`. A merge
  that changes the Worker goes live at once, so it has to work with the database
  version before it. When older Workers can safely read and write after the
  migration, start its SQL file with `-- Compatible with schema 25` (or the
  oldest safe version, if later). Without this line older Workers refuse the
  upgrade. Deploy compatibility support before the first marked migration.
- **Don't use `since` or `before`** on the notification list. They filter by a
  time that isn't in the response and leave entries out.
- **`skills/guichet` tells agents how to use the commands.** Change it in the same pull
  request as a command. It is for everyone, so nothing about one user's setup belongs there.
- **Nothing is released yet.** `start-release.yml` and `release.yml` are prepared, but don't
  start a release or push a `release/` branch until the maintainer says so.

## Commands

```bash
mise run test         # tests
mise run test-worker  # the Worker with a local D1
mise run lint-fix     # format and lint
mise run render       # regenerate guichet.usage.kdl and docs/cli
mise run build-docs   # build the site and look for broken links
mise run ci           # everything CI checks
```

`guichet.usage.kdl` and `docs/cli` are generated from `crates/guichet/src/cli.rs`. Don't edit
them.

`docs` is published as [guichet.jdx.dev](https://guichet.jdx.dev). Its pages describe only
what works today. A new page also needs a place in `docs/.vitepress/config.js`.

## Commits and pull requests

Titles follow [Conventional Commits](https://www.conventionalcommits.org):
`feat(status): show gaps`, `fix(catch): ...`, `docs: ...`, `chore: ...`. Describe
the final result for someone who hasn't read the diff, and keep pull requests
small.

<!-- entire-agent:begin -->

Read .entire/agent-guide.md for this repository's workflow, source inspection, and verification guidance.
@.entire/agent-guide.md

<!-- entire-agent:end -->
