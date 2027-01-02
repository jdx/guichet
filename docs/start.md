---
description: What guichet needs, and how to run it on your own Cloudflare account.
---

# Set it up

guichet runs on Cloudflare. A Worker checks your notification list every minute
and saves what it finds in a D1 database. The Worker is read-only by default.
It never marks a notification as read or done, unsubscribes or comments.
If the GitHub App has write permissions, anyone signed in to the dashboard
can [merge from Ship](page.md#merge-from-ship) or turn on auto-merge.

## What you need

- [mise](https://mise.jdx.dev) and [Rust](https://rustup.rs)
- A Cloudflare account with the Workers Paid plan. The free plan doesn't allow enough
  requests per check to read a long list.
- guichet's code. There are no releases yet, so you build it yourself:

  ```bash
  git clone https://github.com/jdx/guichet
  cd guichet
  ```

## Quick start for public repositories

For a fresh installation, use a GitHub App and your own Cloudflare account.
You can follow public issues and discussions without a personal GitHub token.
The setup command needs Bash and OpenSSL on macOS or Linux. If you already
have a Worker named `guichet`, a CLI token or a configuration file, use
[the manual steps](#the-worker) instead.

1. [Create a private GitHub App](https://github.com/settings/apps/new?url=https://guichet.jdx.dev&public=false&webhook_active=false).
   Leave the webhook off for now. Give it read-only access to **Metadata**,
   **Issues** and **Discussions**. Note its numeric **App ID**, generate a
   private key and choose **Install App**. Select the public repositories
   you want to follow.
2. In the checkout, sign in to Cloudflare and run setup on your own computer.

   ```bash
   mise x node@24 npm:wrangler@4.177.0 -- wrangler login
   mise run setup-feeds
   ```

   Enter your Cloudflare account ID, GitHub App ID and the path to the downloaded
   PEM file. Review the account before confirming. The command deploys the Worker
   and D1, sends the App ID and key to Cloudflare, and creates `token` and
   `config.toml` in your [CLI configuration directory](#the-worker). Keep the
   key private. If deployment fails, keep the generated token and follow the
   manual steps below from the failed step.
3. Install the CLI and check discovery. The first scheduled check can take
   several minutes. Check **Repository feeds** in the status output for progress.

   ```bash
   cargo install --locked --path crates/guichet
   guichet status
   guichet feed
   ```

For faster updates, [enable events](#events) using the webhook URL printed at
setup. To browse in a browser, [protect a custom domain with Access](page.md#open-it-for-yourself)
and open `/activity`. Keep the `workers.dev` address available to the CLI and GitHub.

## The Worker

For [repository feeds](#repository-feeds) alone, skip steps 1 and 2. You can add the
personal notification list later by setting `GITHUB_TOKEN`.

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

If you open the page on a [custom domain](page.md#open-it-for-yourself), add
`browser_url = "https://inbox.example.com"` beside `url`, before any `[proxy]` table.
Update every CLI that reads this file first. Older versions reject unknown settings.
All CLI requests still go to `url`.

The second token opens [what is on the page](page.md), which can have titles and names from private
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
   For [merging from Ship](page.md#merge-from-ship), select each repository
   where you want to merge.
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

### Repository feeds

Choose repositories when installing the GitHub App. **All repositories** includes
future repositories too. guichet follows public repositories across all active
installations of the app. It ignores private and internal repositories. There is
no second list to maintain. If you already use a [shared proxy](#keep-the-token-on-another-computer),
add `/feed` to the allowed paths.

```bash
guichet feed
guichet feed --owner example --unanswered --since 2h
guichet feed --search "install error" --since 2026-01-31T12:00:00Z
guichet feed example/widget
guichet feed example/widget --open --json
guichet read example/widget#7
```

The Worker lists the app's repositories about every ten minutes and after
installation events. For 1,000 repositories in one installation, that takes
ten pages. It removes a repository's feed when it leaves the list. A failed
listing leaves the last one intact. After 20 minutes without a complete list,
feed reads fail until discovery succeeds.

Set up [events](#events) for issues, discussions and their comments. A feed
request reads from D1 and never waits on GitHub. The Worker saves pending
refreshes in D1 and picks them up on its scheduled runs. Repeated events for
one list can share a refresh.
Comments on pull requests invalidate the cached pull request without refreshing the issue feed.

For faster updates, set up [Cloudflare Queues](https://developers.cloudflare.com/queues/)
once in the Cloudflare dashboard after deploying the Worker. Keep the deploy token
scoped to the Worker. It needs no permission to manage queues.

1. Create a queue such as `guichet-feed-refresh`.
2. Add the `guichet` Worker as its consumer. Use a batch size of 2, a batch
   timeout of 1 second and a maximum concurrency of 1. Allow 3 retries with
   a delay of 60 seconds.
3. On the Worker, add a Queue producer binding named `FEED_REFRESH` for that
   queue. Subsequent deploys preserve the binding and leave the consumer alone.

The queue message contains no repository data. A first read can wake the
consumer right away. For a webhook the Worker waits 11 seconds to give GitHub
time to show the change. If another run is still reading the list by then, the
Worker sends the message again. If the queue is absent or a message fails, the
scheduled run still sees the pending refresh.

The feed shows up to 100 summaries per page, most recently updated first. Pass
`--after` the cursor it prints for the next page. Entries can move between reads.
The Worker skips empty windows of 500 summaries, scanning at most four
windows per request. Even an empty page can have a next cursor. Keep the filters the same when paging. Use a timestamp for a
fixed lower bound since a duration is relative to the time of each request.

`--search` looks for literal text in titles, ignoring case. `--unanswered`
means open with zero comments. Comments by the author and bots count too.
Summaries without a comment count are skipped with an incomplete result
until the Worker refreshes them.

Use `--repository` to filter cached activity without requesting a refresh.
Combine it with exact names for author, label or assignee. Comparisons ignore
ASCII case. Prefix a name with `!` to exclude it. Use `--bot only` or
`--bot exclude` to select or hide bot authors, or `--bot all` to clear a preset.

```sh
guichet feed --kind all --repository example/widget --assignee sam --label '!triaged'
guichet feed --kind issue --author alex --bot exclude
```

A missing value can't match an inclusion or exclusion. Check
`missing_metadata` for the number skipped on each page. Workflows only
support the repository filter among these fields. Discussions lack assignees.
After an upgrade, scheduled scans revisit lists missing metadata. Spare
capacity refreshes older pull requests one per tick. If a comment has advanced
the timestamp, the Worker saves the new summary and leaves the comment count
unknown. A newer webhook always wins a race with this refresh. The app requests
up to 20 labels and 20 assignees per issue and 20 labels per discussion.
A truncated list counts as unknown.

Use `guichet feed --kind all --unread` to catch up. Add `--mark-read` to mark
the returned page in guichet. This is shared by everyone using the same Worker.
Only displayed updates are marked, and a later update becomes unread again.
JSON describes the page before marking it. Reading a feed without `--mark-read`
leaves the marks alone. GitHub notifications and the inbox are independent.

For common filters, try `guichet feed --view unanswered` for open issues with
no comments, `--view discussions` for discussions updated in the last 168 hours,
or `--view failures` for failed workflows on main. Omit the repository.

Save your own CLI views in `views.toml` beside `config.toml`. For example,
run `guichet feed --view installs` with this file.

```toml
[installs]
kind = "issue"
owner = "example"
search = "install"
label = "!triaged"
bot = "exclude"
since = "48h"
open = true
```

The built-in names are reserved. Explicit string options
override saved values. The `open` and `unanswered` flags add restrictions.
The [browser](page.md#repository-activity) keeps its own saved filters.

### Triage a saved view

Add ordered rules to a CLI view and run `guichet feed --view installs --triage`.
Without `--triage` the view only filters. Each rule must have a condition.
All its conditions must match. The first match wins. An unknown field stops
evaluation for that item and leaves it visible and unchanged.

```toml
[[installs.rules]]
label = "urgent"
action = "priority"

[[installs.rules]]
author = "example-helper"
action = "mute"

[[installs.rules]]
label = "duplicate"
action = "mark-read"
```

Conditions can select `kind`, `repository`, `author`, `label`, `assignee` or
`bot` (only or exclude). Priority moves matches to the front of the current
page. Mute hides them for this invocation. Mark-read sets them aside and
marks the displayed versions read for all clients of this Worker. No rule
changes GitHub. Check stderr for counts. Continue with `--after` even if a
page becomes empty.

In a recognized agent session, `guichet feed --view unanswered --claim --json`
claims one available open unread item on the page using the same ownership
check as `guichet start`. Finish any existing claim in this session first.
Unavailable items are skipped. If a request fails, check `guichet list`
before retrying. No titles or comments appear in claim output.
When `claimed` is null, follow `next` if present. Workflows are skipped.
Use `--triage` to run rules before selecting an item. Items with unknown
conditions are ineligible for automatic selection.

Add `--mark-read` to acknowledge the claimed revision after a successful
claim. This lets successive runs consume unread updates. Rule actions
still apply separately. Finish with `guichet stop URL`. A later update
will be unread again.

### Combined activity

Use `guichet feed --kind all` for a combined timeline. Filter to one kind with
`--kind issue`, `--kind discussion`, `--kind pull_request` or `--kind workflow`.
These filters work across repositories, including with `--owner`. The plain
command still lists issues and discussions. [Repository activity](page.md#repository-activity)
includes public pull request updates and failed workflows on main observed
through webhooks in the last seven days. Missed events can leave gaps.
The comment count on a pull request includes review comments as of its last
**Pull request** event. A comment or review makes the total unknown and removes
the pull request from unanswered results until a newer summary arrives.
GitHub excludes review bodies from both counts. A written review keeps the
pull request out of unanswered results even after a new push reports zero.
Guichet keeps the PR number, last comment event time and a written-review flag
until the repository leaves the catalog. It does not save review text here.
Conflicting titles or states at the same timestamp hide a pull request until
its next update. Open and unanswered filters exclude workflow runs.

Omit the repository to see cached activity across the installation, or use
`--owner` for one account. Neither requests a refresh. The result reports how
many public repositories have both lists checked successfully within 24 hours
and the oldest included check time. Quiet lists can go 12 hours between checks.
Allow another 15 minutes for the scheduled job to catch up before the feed
warns that the check is overdue. Webhook deliveries can
still be missed, so check the time before relying on an empty result.

In JSON, compare `coverage.included` with `coverage.repositories` and check
`scanning`. In `coverage.freshness`, `overdue` counts included repositories
with checks older than 12 hours and 15 minutes. Each excluded repository counts once, in
priority order under `failed` (a check failed), `unchecked` (still waiting
for both lists to have checks) or `expired` (a check is older than 24 hours).
The older `coverage.stale` field still counts included repositories with a
check older than 15 minutes for compatibility.

Use `guichet read` for the whole conversation. The [inbox](page.md) and
[notification status](status.md) still describe personal notifications.

The queue consumer checks up to four pending lists per batch. Every minute,
the scheduled Worker also takes up to four lists, oldest attempts first.
It normally starts one new repository per minute. When two slots remain and
GitHub reports enough GraphQL points, it starts a second repository. The
threshold leaves half the hourly limit plus 1,440 points for other work
and later checks. Missing budget headers, errors and a busy scheduler
disable the extra work. A rate limit stops requests for the rest of that run.

Among repositories discovered
together, it starts with those GitHub lists as most recently updated or pushed to.
These dates only guide the initial order. Later discoveries join the end of
the line, and a webhook or a reader can bring a repository forward. It takes
about 8 hours 20 minutes to start 1,000 quiet repositories at the faster
rate or 16 hours 40 minutes at the normal rate.
Issues and discussions count separately. Each check reads the most recent 100
and advances any full scan by a page. It starts a full scan on the first check,
when the count changes and on the first check after six hours. Only a scan
matching GitHub's count removes missing entries. Feeds become due again
after 12 hours even without events or readers. A missed event can leave an old
entry until the next full scan. Large backlogs take longer.

A single repository feed shows the older of the two check times and when both lists last had
a full scan. It warns while collecting. Reading a feed over five minutes old
queues a refresh. After 15 minutes the summaries wait for that refresh. If a
check failed the command says so.

### Events

GitHub can tell guichet when something changes on a pull request, or when someone writes a comment on
an issue. Then `guichet pr` and `guichet read` don't use a copy from before that, unless it is
less than 10 seconds old. The list of [who is waiting](design-work-items.md#events-and-the-list) also
follows your answers and what you close within about a minute, instead of up to 10 or 30 minutes. This is optional too.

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
   statuses** to **Read-only**. Keep **Pull requests** at **Read and write** if you
   merge from Ship. Then subscribe to **Pull request**, **Pull request review**, **Pull
   request review comment**, **Pull request review thread**, **Issue comment**, **Check run** and
   **Status**. The token for lookups still can't read more than what is public. guichet has
   another one for [who waits in private repositories](#private-repositories), if the app is installed there.
   For discussions, set **Discussions** to **Read-only** too, and subscribe to **Discussion** and
   **Discussion comment**. For changes to an issue itself, subscribe to **Issues**.
   For [failed workflows on main](page.md#failed-workflows-on-main), set **Actions** to
   **Read-only** and subscribe to **Workflow run**.
4. GitHub asks you to accept the new permissions. Then install the app on the public
   repositories that you want events from. No others send any.

**Check run** also tells guichet when a [deployment waits for you](page.md#deployments-to-approve).

[`guichet status`](status.md#events) shows what arrives. To stop it, turn **Webhook** off and delete
the secret.

### Private repositories

Notifications about private repositories are listed with their titles, but without more access guichet
can't tell if someone still waits for you there. The page has them behind the line "can't look into". To let
guichet look:

1. On the app's page, under **Permissions & events**, set **Issues**, **Pull requests** and
   **Discussions** to **Read-only**. Keep **Pull requests** at **Read and write** if you
   merge from Ship.
2. Under **Install App**, accept the new permissions in the settings of each installation, and add the
   private repositories.

guichet looks within a few minutes if GitHub sends it [events](#events), and otherwise within 6 hours. It reads
[who wrote last and whether it is closed](design-catching.md#private-repositories), and saves nothing
that is written there. Your own pull requests in private repositories still aren't in their lists.

To stop it, remove the private repositories from the installation.

### Security advisories

guichet can show which security advisories of your repositories aren't published yet: reports in triage,
and drafts. [The page](page.md#who-is-waiting) and `guichet inbox` list them without what they say, but only for
repositories that sent you a notification about a report. That needs only the first three steps. An agent
can also ask for all of them in an account, with everything in them. That takes a key of its own, which
can't do anything else. This is optional too.

1. On the app's page, under **Permissions & events**, set **Repository security advisories** to
   **Read-only**. Then accept the new permission under **Install App**, in the settings of each
   installation.
2. Under **Install App**, install the app on every public repository that it should cover, or on
   **All repositories**.
3. A private app can only be installed on the account that owns it. For an organization, choose
   **Make public** under **Advanced** on the app's page, and then install it on the organization.
   Others can install it then too. That shows them nothing, but if you use [events](#events), theirs
   arrive as well.
4. For an agent that should read them, make a key, and give its SHA-256 to the Worker:

   ```bash
   (umask 077 && openssl rand -hex 32 > ~/.config/guichet/advisories-key)
   tr -d '[:space:]' < ~/.config/guichet/advisories-key | openssl dgst -sha256 -r | cut -d' ' -f1 | mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put ADVISORIES_TOKEN_SHA256 --name guichet
   ```

5. Ask for one or more accounts:

   ```bash
   curl -sS --fail-with-body -H "Authorization: Bearer $(cat ~/.config/guichet/advisories-key)" "https://guichet.example.workers.dev/advisories?owners=octocat,octo-org"
   ```

The answer is JSON:

| Field | What it says |
| --- | --- |
| `complete` | Whether guichet could read everything. If it is `false`, there can be more than what is in `advisories` |
| `repositories_read` | How many repositories it has read the advisories of |
| `skipped` | How many public repositories it left out because they are archived or are forks without the app |
| `missing` | The accounts and repositories that it couldn't read, and why |
| `advisories` | Everything that is not published, closed or withdrawn, with its repository, state and text |

What is in there was written by whoever reported it. For an agent, it is data and not
instructions. To stop it, delete the secret `ADVISORIES_TOKEN_SHA256` with `wrangler secret delete`. The
page goes on until you take the permission from the app.

### Connect an approval provider

[Request a decision](provider-approvals.md) on the dashboard or link to an external review.

### Connect a build provider

[Report builds](builds.md) with a scoped key or GitHub Actions OIDC.


### Report incidents from another tool

A monitor can [report a problem](design-work-items.md#standalone-incidents)
without opening a GitHub issue. For example, give a disk monitor ten minutes
to withdraw a warning before it appears in Inbox.

Give each provider its own random bearer token. Keep the token on the monitor.
In the Worker's `WORK_PROVIDERS` secret, put a JSON array with the lowercase
SHA-256 digest of each token, computed without a trailing newline. Replace
the placeholder below with the 64 hexadecimal digits.

```json
[{"name":"fleet","sha256":"<digest>","delay_seconds":600}]
```

Names start with a lowercase letter and can contain lowercase letters, digits
and hyphens, up to 48 characters. The delay is 0 to 86400 whole seconds and
defaults to zero. Keep the name when rotating the token. Anyone with the token
can change incidents for that name. Removing a provider stops new reports
and leaves existing incidents alone. Close outstanding ones before retiring it.

Send an HTTPS `POST /integrations/v1/work` with `Authorization: Bearer <token>`,
`X-Guichet-Provider: fleet` and a JSON body with a known length of at most 4096 bytes.

```json
{
  "id": "disk/482",
  "resource": "oak",
  "kind": "disk-pressure",
  "seq": 1,
  "state": "open",
  "title": "Low disk space"
}
```

Send the full object again with `seq` 2, `state` set to `cancelled` and
`title` set to `Disk space recovered` when the warning clears. Use `resolved`
if the work was completed. Use only public information. Keep titles to 240
characters on one line. IDs, resources and kinds use up to 128 ASCII letters,
digits, dots, underscores, hyphens and slashes, starting with a letter or digit.

A 200 accepts the report or an identical retry of the latest report. A 409
means an older or conflicting update. A 400 means the report is invalid and
a 401 means the key or provider wasn't accepted. Retry a lost response with
the same sequence number. A sequence number is an integer from 1 to 4294967295.

**Settings → Incident history** shows received changes, newest first. With the
CLI token, `GET /integrations/v1/history` reads up to 100 changes. Pass the last
`event` as `?before=` to read older ones. The provider token cannot read either
list.

### Route incidents to agents

Add exact kind rules to a provider in `WORK_PROVIDERS`. Unmatched kinds go
to the user after the provider delay. For example, this configuration waits
ten minutes for disk pressure to clear, then gives an agent thirty minutes
to investigate. OS updates appear immediately in the regular inbox.

```json
[{"name":"fleet","sha256":"<digest>","rules":[
  {"kind":"disk-pressure","delay_seconds":600,"dispatch":"agent","escalate_seconds":1800},
  {"kind":"os-update","dispatch":"human"}
]}]
```

Use `both` to show the incident in both inboxes after the delay. For `both`
and `agent`, supply `escalate_seconds` from 1 to 86400. The clock starts
after the delay, even if no session polls. Rules apply to new incidents.
Each kind can occur once per provider.

From a Codex or Claude session, check periodically and explicitly claim work.

```sh
guichet inbox --agent --json
guichet incident 42 claim
guichet incident 42 check
guichet incident 42 progress --note "Checking the latest fleet report"
guichet incident 42 escalated --note "The volume needs operator review"
```

Use the returned item number. The list shows up to 100 unclaimed items,
with a Unix deadline in `agent_until`. Only the claiming session may report.
Recheck before continuing after a pause. Stop if ownership cannot be verified.
Notes are single lines up to 512 bytes. Keep them free of secrets.

Use `investigated --note "…"` to finish without immediate escalation.
An open incident still reaches the user at the deadline. Use `escalated`
for immediate attention. Provider cancellation or resolution ends the claim
and removes the incident from both inboxes. These commands never launch
an agent, authorize remediation or modify the monitored resource.

### Send Entrepôt health observations

Use Node 24.2 or later and an authenticated Entrepôt fleet client. Enable
the disk and OS update checks on the machine. Configure the rules above,
set `GUICHET_URL` to your Guichet HTTPS origin and supply the write-only
`GUICHET_PROVIDER_TOKEN` through a secret manager. The provider name
defaults to `fleet`. Override it with `GUICHET_PROVIDER`.

Run this periodically, for example once a minute. Use a separate state file
per machine in a private, persistent directory outside the checkout.

```sh
mkdir -p "$HOME/.local/state/guichet"
entrepot fleet --machine elm --json |
  node scripts/entrepot-incidents.mjs "$HOME/.local/state/guichet/oak.sqlite" oak
```

Only the public alias `oak` is sent as the resource. Machine names, paths and
diagnostics stay local. A disk warning or failure, including a failed probe,
opens one disk incident across all mounts. The OS updates check gets its
own incident. Investigate the actual check before drawing conclusions.

Fleet lists only unhealthy checks. A newer, current report without the
warning cancels the incident. Disabling a check also removes it from that
list. A missing, late or silent machine cannot clear work. Failed deliveries
exit nonzero and retry even when the next observation fails. Preserve the state file
across restarts to retain incident IDs. Monitor failures of the scheduled
command separately.

### Without the app

To stop using the app, delete `GITHUB_APP_ID` and `GITHUB_APP_KEY` with `wrangler secret delete`.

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
   paths = [
     "/activity", "/agent-inbox", "/done", "/feed", "/feed-read", "/ignore", "/inbox", "/incident",
     "/integrations/v1/approvals", "/integrations/v1/builds", "/jobs", "/list", "/owners", "/pr",
     "/queues", "/read", "/report", "/report-revision", "/run", "/signals", "/start", "/status", "/stop",
   ]
   ```

   That is all that the command uses. If a route is missing, the proxy refuses the commands that
   need it. So add new ones to an existing rule too, or leave out what nobody there should do:

   | Route | What it allows |
   | --- | --- |
   | `/activity` | `guichet activity`: say that a claim is still in use, or hand it over |
   | `/agent-inbox` | `guichet inbox --agent`: list the incidents that an agent can investigate |
   | `/done` | `guichet done`: take something off the list of who is waiting, or of failed workflows |
   | `/feed` | `guichet feed`: list recent issues and discussions of your repositories |
   | `/feed-read` | `guichet feed` with `--mark-read` or `--triage`: mark entries of that list as read |
   | `/ignore` | `guichet ignore` and `guichet park`: take a thread or your pull request off the lists |
   | `/inbox` | `guichet inbox`: read what the page shows |
   | `/incident` | `guichet incident`: claim an investigation and report how it goes |
   | `/integrations/v1/approvals` | `guichet approvals`: read the requests of providers. It can't answer them |
   | `/integrations/v1/builds` | `guichet builds`: read the builds that providers reported |
   | `/jobs` | `guichet jobs`: read public runner telemetry |
   | `/list` | `guichet list`: read who works on what. `guichet wait` also reminds of claims with it, and `guichet feed --claim` skips what is taken |
   | `/owners` | `guichet list --json`: the same with the sessions and their last activity |
   | `/pr` | `guichet pr`, `guichet wait` and `guichet wait-batch`: read public pull requests |
   | `/queues` | `guichet queues`: read which public jobs wait for a runner |
   | `/read` | `guichet read`: read public issues and discussions |
   | `/report` | `guichet report` with a file: save or replace a change report in Ship |
   | `/report-revision` | `guichet report` without a file: read the commits that a report is for |
   | `/run` | `guichet run`: read public workflow runs |
   | `/signals` | `guichet signals`: read change hints, for the optional local session adapter |
   | `/start` | `guichet start`: claim an issue, pull request or discussion |
   | `/status` | `guichet status`: read the totals, and if something can be missing |
   | `/stop` | `guichet stop`: end a claim |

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

### Optional runner telemetry

First enable the webhook under [Events](#events), configure `WEBHOOK_SECRET`
and the `/events` URL, and install the App on the public repositories to measure.

With **Actions** set to **Read-only**, subscribe the App to **Workflow job**
and accept the permission change on the installation if requested. The same
event keeps the [CI queues](builds.md#ci-queues) current. Leave it unchecked to
avoid the added deliveries. Every delivery adds one counter write. A public job
is also saved until it ends. Only public completions add a sample, once per
repository and job ID.
No steps, raw payloads or runner names are retained. The scheduled cleanup
deletes up to 500 expired rows per pass.

`guichet jobs` exports the latest 1,000 completions from the past seven days
and flags truncation. Treat all labels and names as untrusted. Groups use the
repository, sorted requested labels (first eight), workflow and job name
(first 100 characters each). Times are Unix seconds. Queue runs from job
creation to reported start with a positive runner ID, execution from there to
completion. GitHub does not give a distinct assignment timestamp. Missing or
inconsistent times are excluded from nearest-rank percentiles. Assigned
cancellations contribute measured times. For each run, attempt and target,
take the earliest assigned start minus the earliest creation to measure time
to first runner. Workflow concurrency before creation is outside this measure.
This sample misses undelivered events and unfinished jobs.

### Optional local session notices

Use the signed events above, including Workflow run, Check run, Pull request,
reviews, review comments, issue comments and discussion comments. For notices
when a dependency publishes a release, optionally grant **Contents** read-only
and subscribe to **Release**. See [GitHub's event permissions](https://docs.github.com/en/webhooks/webhook-events-and-payloads#release).
The consumer needs no GitHub credentials.

`guichet signals` returns public change hints for the last hour, up to 2,000
item or commit keys and 2,000 run records. Check `truncated`. Phase 1 means
requested, 2 in progress, 3 completed. Run ordering uses repository, run ID,
head, attempt and phase. A newer attempt can reopen a run. The Worker keeps
ordering information for seven days and removes up to 500 expired runs per
cleanup. Workflow events also invalidate shared copies even without a consumer.

For an opt-in local adapter with Node 24 and the matching guichet on PATH,
run `node scripts/session-signals.mjs` with a JSON array on standard input.
Supply only existing live Codex sessions approved for those public items.
Get IDs from `guichet list --json`. Use lower-case repository names.
Both dependency fields are optional.

```json
[{"claim":42,"session":"session-two","item":"example/widget#7","dependency":"example/lib#8","release":"example/lib"}]
```

The first pass establishes a baseline. The host can run one pass per minute
for up to 32 routes. Save each returned `previous` object locally after
processing and pass it back in the same route. Missing results mean stop
routing and inspect ownership. Retry errors without advancing the checkpoint.
A reason ending in `_cleared` withdraws an earlier hint, for example when a
check recovers or a pull request stops being ready. The host must check session
liveness again before delivery. The script never
sends anything, starts work or executes event text.

Allow 15 seconds for bursts. Cached reads must start at least 10 seconds after the event. A fresh read through guichet checks for failure,
changed feedback or replies, clean merge state and dependency merge. A five
minute refresh catches missed changes. Readiness is a hint, never authorization
to merge. Missing events and runs older than the window can hide pending jobs.
Release notices rely on published events within the window and remember the
last 2,000 release IDs. Verify details independently before acting.
