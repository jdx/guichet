# guichet

guichet collects work from any source, sorts it and shows only what needs you.
The name is French for a service counter, and sounds like "ghee-SHAY".

**This is an early experiment.** So far it saves every GitHub notification you
get, shows whether any can be missing, and keeps track of what is being worked
on. There are no releases yet.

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
  Work items    219
  Unrecognized  2
  Not listed    16 (done, unsubscribed, deleted or too old)
  Gaps          0

Sure: yes
```

If the Worker was stopped, GitHub or the database was down or something else
could have made it miss a notification, it says so and exits with 1. [How it can tell](docs/design-catching.md)
describes the design and its limits.

## Working on something

Claim an issue, pull request or discussion before working on it, so that two
agents don't do the same work:

```bash
guichet start https://github.com/example/widget/issues/7
guichet list    # what is being worked on, and by whom
guichet stop https://github.com/example/widget/issues/7
```

`guichet start` exits with 1 if someone else has it, and `guichet stop` only ends
your own claim. If the other work has stopped, use `start --take` or `stop --force`.
None of this changes anything on GitHub.

Sessions of Claude Code and Codex are recognized. Anyone else uses `--agent NAME`,
and `stop --force`, because guichet can't tell two of the same name apart.

To make agents do it when you paste a link, add this to their instructions, such as
`AGENTS.md`:

```markdown
When you are asked to work on a GitHub issue, pull request or discussion, run
`guichet start <link>` first. If it says that the item is taken, stop and tell
me who has it. If the command fails for another reason, say so and go on. Run
`guichet stop <link>` when the work is finished or given up.
```

Codex runs commands in a sandbox without a network, so there `guichet` can't reach
the Worker. This rule in `~/.codex/rules/guichet.rules` lets it out:

```python
prefix_rule(pattern = ["guichet", ["start", "stop", "list", "status"]], decision = "allow")
```

[Work items](docs/design-work-items.md) describes the design.

## Approving pull requests

If agents use your GitHub account, GitHub can't tell your approval from theirs.
`guichet-approve` is a separate program that marks commits as approved once you confirm
them with a passkey. [How it works and how to set it up](docs/approvals/README.md)

## Status page

The Worker also shows the status as a page, for whoever signs in: who is waiting for you,
which of your pull requests are ready to merge or stuck, and what is being worked on. Without a login in front of it, the page stays closed:

1. Give the Worker a domain of yours, under **Settings** > **Domains & Routes** in
   the Cloudflare dashboard.
2. Protect that domain with a self-hosted application in
   [Cloudflare Access](https://developers.cloudflare.com/workers/configuration/cloudflare-access/),
   and allow only yourself.

guichet itself keeps using the `workers.dev` address and its token. Don't put the
login in front of that one.

Someone is waiting if they had the last word in an issue, pull request or discussion,
and no agent has claimed it. GitHub Apps don't count. If a machine uses an ordinary
account, tell the Worker its name. Several names are separated by commas:

```bash
mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put MACHINES --name guichet
```

It isn't a secret, but a deploy keeps secrets and removes other settings.

A pull request of yours is ready if [nothing that guichet can see is left to do](docs/design-work-items.md#the-users-pull-requests).
It doesn't merge anything, and can't see private repositories. More settings are for that,
and are set the same way:

| Setting | What it is | Without it |
| --- | --- | --- |
| `REVIEWERS` | The review bots: the names of their GitHub Apps, with commas | `coderabbitai, cursor, greptile-apps` |
| `APPROVAL_CHECK` | The check that says that you have approved a commit | `owner-approval` |
| `STUCK_HOURS` | After how many hours without a change one that needs work is stuck | `4` |

If you [approve pull requests with a passkey](docs/approvals/README.md), the page can link
to where you do that. Set `APPROVALS` the same way, to the address of that page and the
repositories it is for:

```text
https://machine.example.ts.net example/widget example/gadget
```

The page then links to the list of pull requests to approve, and from each pull request
it shows in these repositories to its approval. guichet itself can't approve anything.

## Development

```bash
mise run test
mise run test-worker # against the Worker with a local D1
mise run lint
mise run render   # after changing the command line
```

## License

[MIT](LICENSE)
