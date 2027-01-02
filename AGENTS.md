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
  requests metadata-only tokens for public lookups. Never print or store a token.
- **Private text stays on GitHub.** Only the look at who had the last word
  (`crates/guichet-worker/src/look.rs`) may read private issues, pull requests and discussions,
  with a token for only that repository. Never save, log or show what is written there: only who
  wrote last, when, and whether it is closed.
- **Private issue inventory is metadata only.** For the owner's open issues,
  `look.rs` uses the fixed query in `worker/src/private-inventory.js` with an
  Issues read token scoped to one repository ID. Never request private text.
  Only issue identifiers, update times and coverage may leave this scan.
- **Security advisories that aren't published stay on GitHub.** `worker/src/advisories.js` reads
  them for one request, and passes them on only to the key that is for them. The page and
  `guichet inbox` only get the repository, state, severity, time and link of open ones, which stay
  in memory for some minutes. Never save or log them. If one can't be read, the answer has to say so. Only this code gets a token with
  advisory permissions.
- **Lookups use the app, never the user's own limit instead.** Only what GitHub tells nobody
  else is read with the user's token. If the app can't log in, the page says so.
- **Only `worker/src/merge.js` may merge or enable auto-merge from Ship.**
  Require a human Cloudflare Access sign-in and a same-origin HTTPS request.
  Check the app installation and the entire stack before targeting the top.
  Scope each write token to the public repository ID verified with GitHub,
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
- **Never tag, publish or bump the version by hand.** See [Releases](#releases).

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

## Releases

`start-release.yml` cuts `release/<version>` from the newest commit on `main` that passed CI, daily if a release is due (`communique.toml`) or by hand. It starts `release.yml` on `main`, which tests and builds that commit, writes the notes, has the changes reviewed, waits for the maintainer in the environment `release`, publishes, and merges the release back with a merge commit. Don't rename `release.yml`: installers check that it signed the release.

- Other pull requests can merge meanwhile. They go into the next release.
- Never squash or rebase a release pull request, never force-push its branch, and never merge it by hand: the tag has to stay in `main`'s history.
- The version comes from the conventional commits since the last release. Before 1.0.0, `feat` and `!` raise the minor version, and anything else the patch version.
- If a check of the release fails, fix it on `main`, and once CI has passed there, run `start-release.yml` with `replace`. If the version changes by that, close the old release pull request first. If publishing stops halfway, repeat the failed jobs of that run. If the release is public already, run `release.yml` on `main` again with that branch instead: it only tests the release and merges it back.
- If the merge back conflicts with `main` after publishing, repeating the job doesn't help. Resolve the conflict on the release branch with a merge of `main`, push it, and run `release.yml` on `main` again with that branch. It publishes nothing twice: it tests the branch and merges it back.

## Commits and pull requests

Titles follow [Conventional Commits](https://www.conventionalcommits.org):
`feat(status): show gaps`, `fix(catch): ...`, `docs: ...`, `chore: ...`. Describe
the final result for someone who hasn't read the diff, and keep pull requests
small.

<!-- entire-agent:begin -->

Read .entire/agent-guide.md for this repository's workflow, source inspection, and verification guidance.
@.entire/agent-guide.md

<!-- entire-agent:end -->
