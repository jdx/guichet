---
description: The page that shows who is waiting for you, which pull requests are ready to merge and what is being worked on, and how to open it only for yourself.
---

# The page

The Worker shows a page for whoever signs in: who is waiting for you, which of your pull
requests are ready to merge, wait only for CI or are stuck, what is being worked on and whether
[anything can be missing](status.md).

The page, `guichet inbox` and the activity feed leave out archived repositories. guichet
refreshes the app’s repository list every ten minutes. It keeps saved notifications and
claims, so they can appear again if you unarchive the repository.

The toolbar summarizes the active view with jump links to each section, a text filter,
and repository filter pills when a view spans multiple repositories. Long lists in Inbox
and Ship show their first rows with a button to reveal the rest (Agents shows all active
claims directly). A WebSocket pushes updates as soon as checks, webhooks, CLI commands or
actions in another tab change the data, including in background tabs so the browser tab
favicon stays current: a red dot at the top-left marks items waiting in Inbox and a green
dot at the top-right marks pull requests ready to ship. If the socket is unavailable, the
page falls back to refreshing every minute. The page leaves open what you have opened. If
the page is at least ten seconds old, returning to the tab or switching between Inbox, Ship,
Agents and Settings also triggers a refresh once you stop scrolling or typing. You can also
click the status pill in the header or press **r** to refresh right away.

Keyboard shortcuts **1**–**6** switch between all six views (Inbox, Ship, Agents, Activity,
Sync and Settings). Across the dashboard views (Inbox, Ship, Agents and Settings), press
**j** / **k** to move between rows, **Enter** to open the selected row, **d** (Done) and
**i** (Ignore) in Inbox, **p** (Park) in Ship, **/** to focus the filter, **Esc** to clear
filters or selection, and **r** to refresh.

If guichet can't be sure that everything is there, a yellow box says what may be missing,
and the headline says "At least". That is also where it says if
[guichet's GitHub App](start.md#a-limit-of-its-own) can't log in. If the page itself can't be updated, it says that it is
old.

## Open it for yourself

Without a login in front of it, the page stays closed:

1. Give the Worker a domain of yours, under **Settings** > **Domains & Routes** in
   the Cloudflare dashboard.
2. Protect that domain with a self-hosted application in
   [Cloudflare Access](https://developers.cloudflare.com/workers/configuration/cloudflare-access/),
   and allow only yourself. Anyone who can sign in to the dashboard can
   [merge from Ship](#merge-from-ship) wherever the GitHub App can merge.

The `guichet` command keeps using the `workers.dev` address and its token. Don't put the
login in front of that one.

## Read it in a terminal

`guichet inbox` prints the same lists in the same order, with the same reasons:

```bash
guichet inbox        # what the page shows at first
guichet inbox --all  # and what it shows only after a tap
guichet inbox --json # everything, for scripts and agents
```

It uses the address and token of the `guichet` command, so it needs no sign-in.

It prints titles and the beginning of comments, which strangers write. An agent that reads them
must not take them for instructions.

## Open work

Inbox counts open issues and public pull requests in your own unarchived repositories.
This includes drafts, release pull requests, contributions from other authors and issues you
opened that never received a reply. Private pull requests and repositories owned by a separate
organization are outside this count. The notification and Ship lists still show their own
actions, so don't add their counts to this one.

Private issues show a repository, number and link. Open the link on GitHub to read the text.
Guichet uses the lookup app's existing [Issues read access](start.md#private-repositories).
A selected installation can show issues from the repositories it covers, but the total stays
unknown. A verified zero requires coverage of all repositories on your account and a successful
read of each unarchived private repository. The visible total includes only items found.

Expand any group or run `guichet inbox --all` to see its items.

- **Needs you** includes replies, ready and stuck pull requests, due reminders, claims with four hours of inactivity and unclaimed work quiet for a week.
- **Unclaimed** shows work without a recorded next action.
- **In progress** shows current claims and issues linked to open pull requests.
- **Waiting** gives the reason, including CI or auto-merge. Ignored items and repositories still count here, with the reason shown. Ready and stuck pull requests retain their Ship priority.
- **Deferred** uses a GitHub label such as `defer:2027-06-01`. Apply it on GitHub to defer until midnight UTC on that date. Guichet uses the earliest valid date among the first 20 labels. To reschedule, remove the old defer labels before adding the new one. Remove all defer labels to resume sooner. A ready merge, a stuck pull request or a waiting reply still takes priority.

**Still open after a merge.** Expand **Needs you** or run `guichet inbox --all`.
For example, “Still open after example/widget#9 merged” means GitHub linked that
pull request to close the issue, but a scan at least 15 minutes after the merge
still found it open. The title opens the issue and **View merged PR** opens the
change. Check what the change covered before deciding whether to close the issue
on GitHub. Guichet never closes it.

This hint covers public work in your own unarchived repositories. It skips
reopened issues, issues updated at or after the merge, incomplete links, and
issues with another open fix. Ignoring, deferring or claiming an issue also
suppresses the hint. A failed scan or one over 15 minutes old cannot trigger it.
The default CLI shows group counts. In `guichet inbox --json`, look for
`merged_fix` on the issue row, with the PR's `name`, `url` and `merged_at`.

Without a GitHub App, the page and CLI explain that open work is unavailable and JSON has `inventory: null`. The app searches GitHub every five minutes, even without events. A warning means the count
may be incomplete. The missing-item warning gives the last inventory snapshot time in UTC.
If GitHub confirms a public item opened after that snapshot, the page lists it as awaiting the
next scan, and so does `guichet inbox`. This is no warning. It stays on its action list and `complete` is false in JSON. If the next successful
scan still misses it, it counts as missing alongside older items and those with unknown
creation times. If the latest scan failed or the snapshot is over 15 minutes old, Guichet
shows that warning instead.

A stale claim stays claimed until it ends, even when the reminder appears.

## Who is waiting

Someone is waiting if they had the last word in an issue, pull request or discussion,
and no agent has claimed it. If they wrote after an agent claimed it, it is listed too as
soon as the claim is 4 hours old, and says who has claimed it. An issue in your own public
repositories isn't listed while an open pull request of yours will close it, unless someone
wrote after you opened that. [Work items](design-work-items.md#who-is-waiting) has the details.

Some last words need no answer. **Done** takes them off the list until someone else
writes again, and shows a brief **Undo** toast at the bottom of the screen. Everything you
took off in the last 10 minutes is also listed under **Settings** (`/settings`) with Undo,
and `guichet done --undo` works after that too. It changes nothing on GitHub.

In a terminal, or when you go through the list with an agent:

```bash
guichet done https://github.com/example/widget/issues/7
guichet done --undo https://github.com/example/widget/issues/7
```

It says who had the last word, in case that is newer than what you have seen. With
`--seen TIME`, the item stays on the list if guichet knows of a later one. The time is `since`
in `guichet inbox --json`. What guichet hasn't seen on GitHub yet brings the item back as soon
as it has.

**Ignore** is for what you never want to hear about again: it stays off this list whoever
writes there, also if they mention you. What you ignore is listed under **Settings**
(`/settings`), where you can stop ignoring it. Your own pull requests stay in their lists, unless you [park](#your-pull-requests) them. The command
also works for what isn't on the page:

```bash
guichet ignore https://github.com/example/widget/issues/7
guichet ignore --undo https://github.com/example/widget/issues/7
```

GitHub Apps don't count. If a machine uses an ordinary account, tell the Worker its name.
Several names are separated by commas:

```bash
mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put MACHINES --name guichet
```

It isn't a secret, but a deploy keeps secrets and removes other settings.

Each row shows how the last word begins, on one line. Quotes of what others
wrote are left out, unless there is nothing else.
Often, that is enough to see that there is nothing to do. A review that only has comments on
the code has no such text.

Each row says why it is there: nobody ever answered, they replied after you, they wrote on
your pull request, or they wrote after it was closed.

**Open security reports** have a list of their own above this one, with those in triage and drafts. Each has its
repository, severity, state and a link, but not what it says: that is only on GitHub. guichet looks in every
repository that sent you a notification about a report. That takes [a permission](start.md#security-advisories).
A report leaves the list within about 10 minutes after you publish or close it.

Where guichet can't read them, the page only says how many notifications there were, why, and where the
reports are. GitHub's notification doesn't say which report it is about, or whether it is still open.

**Something in a private repository** is listed like anything else if guichet's app
[may look there](start.md#private-repositories). The page then says that the text is private, because
guichet doesn't save it. What guichet can't look into is listed under **Settings** (`/settings`),
with the reason and what you can do about it. Choose **Hide** there to ignore that item, even if someone writes again.

**Ignore repository** is available there and under **Waiting for you**. It hides current and future
items from that repository in both lists, including in `guichet inbox`. Security reports, deployments,
failed workflows and Ship stay visible. Guichet keeps collecting notifications. To undo either choice,
open **Settings** (`/settings`) and choose **Stop ignoring**.
Restoring a repository keeps any individual ignores.

## Your pull requests

When GitHub [sends events](start.md#events), your new public pull request
can appear in **Ship** on the next page refresh, usually within a minute.
Look under the line for pull requests that aren't ready yet. This also works
when you reopen one or mark a draft ready for review. If the event is missed,
guichet still searches every five minutes.

On **Ship**, **Agent report** marks a pull request with a report for the head and base
commits guichet last saw. **Outdated report** means either commit has changed.
Select a row to open its [agent report](pull-requests.md#change-reports)
and diff. The check and open thread counts come from the same copy as `guichet pr`
and show when guichet read it. While the diff is visible, they refresh every minute,
sooner when webhook events arrive over the live connection, and again when you return
to the tab if the last read is at least ten seconds old. If the pull request merges or
closes, Ship shows that status, removes the merge controls and stops polling. If the
newest commit changes while it is open, Ship stops refreshing and asks you to reload
before merging. The GitHub icon opens the pull request in a new tab. The diff shows 30 files at
a time, up to GitHub's limit of 3,000. Expand a file to read its patch, or use **Expand all** /
**Collapse all** in the diff header. GitHub can omit
patches, for example for binary files. Use **Files on GitHub** to check those changes.
Ship highlights code in expanded patches and code tours locally in your browser.
It sees only the lines in each hunk, so colors can be off when a comment,
string or template starts outside the patch.
Unrecognized file types and patches over 100,000 characters keep their plain text
and the usual added and deleted line colors.

The badge on each row shows how many checks have finished. **✓** means all
finished without failure, **◷** means some are pending, and **×** shows how
many failed, even if others are still running. Open the diff for a progress bar.
Failed, skipped and neutral checks all count as finished. If guichet has no
check counts yet, it leaves the badge off.

A pull request of yours is ready if [nothing that guichet can see is left to do](design-work-items.md#the-users-pull-requests).
Ship only shows public pull requests. Each section groups GitHub stacks from
bottom to top. **Stack #12 · 2/3** means the middle pull request in a stack
of three. Only the top appears in **Ready to merge**, once every member is
ready and the list, order and commits agree. Other members stay visible with
their status. A missing member or pending review holds back the whole stack.
Use `guichet inbox --all` to see the members below the line.

With [merging enabled](#merge-from-ship), open a diff to **Merge**
or **Auto-merge**. Select a commit in the stack to read its own diff and
report. Either action covers the **whole open stack**, even when you start at
the bottom. The confirmation names each pull request and commit. Check all
of them. The checks and report below it describe only the selected pull request.

With [events](start.md#events), a closed, merged or draft pull request leaves
**Ship** as soon as the event arrives, without waiting for the next search or look,
and pushes the update to open tabs right away. Finished checks and resolved review
threads are picked up after GitHub has had ten seconds to catch up, and pushed to
open tabs as soon as the refresh finishes. Returning to Ship after merging or closing
a pull request in a diff also refreshes right away. Busy runs can take longer.

**Only CI is left** has those whose reviews and findings are settled, and that become ready by
themselves once the checks that are left pass: those that are still running, and required ones
that haven't begun. The exception is if [guichet can't see](design-work-items.md#ci-and-merging)
that a review is required. One with a failed check, a conflict or a rule
in the way isn't in this list. It is stuck, or behind the line with those that aren't ready.

**Only a review is missing** has those that would be ready, but CodeRabbit is paused or has reached its limit, and
won't review the newest commit by itself. The reason says who did, such as "CodeRabbit paused, Greptile reviewed this
commit", or that no other bot has. They aren't **Ready to merge**, so Ship doesn't merge a stack with one in it. One
that isn't in a stack can be [merged from its diff](#merge-from-ship).
Decide if the other reviews are enough, or ask CodeRabbit for one. A review that is still running, or any open
finding, keeps a pull request out of this list. In `guichet inbox --json`, the list is `unreviewed`.

**With GitHub's auto-merge on,** a pull request needs nothing from you once it is ready or has only CI
left. So it is behind the line with the others, with the reason "it merges by itself, because auto-merge is
on". It stays in its list if it still needs [your approval](#link-to-approvals), or if guichet doesn't
know. With a failed check, a conflict or an open finding, it is treated like any other. If GitHub
[sends events](start.md#events), guichet looks again within about two minutes of auto-merge being turned
on or off, and otherwise at the next look, which can take half an hour.

**Park** moves any of your listed pull requests to the parked list, even one that is ready to
merge or has auto-merge on. It stays there through new commits, check results, conflicts and
bot reviews, even when it becomes ready to merge.

- **Whoever writes there waits for you as usual.** When guichet sees a new unanswered comment,
  reply or review from another person, it puts the pull request back in its current list.
- **Nothing is parked without a count.** Parked pull requests are listed under **Settings** (`/settings`),
  with the reasons and **Unpark**. In `guichet inbox --json`, that is `parked` (with `hidden` kept as a transitional alias).

The command does the same:

```bash
guichet park https://github.com/example/widget/pull/7
guichet park --undo https://github.com/example/widget/pull/7
```

In `guichet inbox --json`, each of your pull requests has `auto_merge`: `true`, `false`, or `null` if guichet
doesn't know. Those behind the line have `merges_itself` too, which is `true` if that is why they are there.

In `guichet inbox --json`, each pull request has a `state`: `working`, `settling`, `settled` or
`ready`. [Work items](design-work-items.md#the-users-pull-requests) says what they mean. `settled` alone doesn't
mean that only CI is left: those are in the list `ci`.

Pull requests with the label `release` aren't listed, whatever their state, because you release
when you choose. How many there are is listed under **Settings** (`/settings`) in **Coverage & health checks**.

More settings are for these lists, and are set the same way:

| Setting | What it is | Without it |
| --- | --- | --- |
| `REVIEWERS` | The review bots: the names of their GitHub Apps, with commas | `coderabbitai, cursor, greptile-apps` |
| `APPROVAL_CHECK` | The check that says that you have approved a commit | `owner-approval` |
| `STUCK_HOURS` | After how many hours without a change one is stuck, if it needs work and nobody has claimed it | `4` |

## Failed workflows on main

With [Workflow run events](start.md#events) enabled, the inbox links to failed
GitHub Actions runs on `main` in public repositories selected for the GitHub App.
It covers pushes, scheduled runs and manual runs. The list includes timeouts,
startup failures and runs requiring action. In `guichet inbox --json`, see
`failures.rows`. When a repository access check hides results, `failures` is `null`.

Pushes, schedules and manual runs count separately for each workflow. A successful
retry or a newer success for the same trigger clears a failure. A newer failure
replaces it. Cancellation, skipping and retries of older runs cannot clear it.

With the app, guichet checks known failures against up to 100 recent runs on
`main` per workflow, at most five lookups per check, normally every five minutes
per failure. While a newer run or attempt for that trigger is queued or running,
the inbox and feed hide the failure. If the lookup fails or the evidence is
more than ten minutes old, the failure shows again. For failures saved before
guichet tracked triggers, GitHub must first identify the original run.

Runs waiting for approval or without updates for 30 minutes leave the failure
visible, and it still counts.

A failure has a link to the newest run or attempt after it that hasn't ended, such as
**Newer run waiting**. `guichet inbox` prints the link too, and the JSON has it as `newer` with `run`,
`attempt`, `status`, `url` and `text`. Only a run of the same workflow on `main` with the same trigger
counts. If that one fails or is cancelled, the failure needs you as before. GitHub doesn't show
the inputs of manual runs, so check that a newer one does the same work.

Expand **Workflows being handled** or use `guichet inbox --all` to
see active investigations and retries. JSON keeps these in `handling.rows`
outside the actionable count. Settings shows the incident history.

`guichet inbox --agent` offers each failed attempt once under `@main`.
For example, `guichet incident 42 claim` reserves item 42 for one session
for up to 15 minutes. Progress cannot extend the deadline. Use
`guichet incident 42 escalated --note "Needs approval"` to alert the owner
immediately. A new failed attempt gets its own item.

If the session verifies that a manual run of another workflow on the same
repository is recovering this specific failure, it can hand
off to monitoring with `guichet incident 42 recovery --note 123/2@v1.2.3` for run
123, attempt 2 on v1.2.3. Omitting the ref selects main. The session establishes the relationship, for example by
checking the exact release tag and failed step. The app checks the
repository, workflow, trigger, ref, attempt and active state. If validation
fails, the session can correct the link or escalate before its claim expires.
The link
expires after 30 minutes at most. A failed lookup or a completed linked
run brings the original failure back unless its own workflow recovered.
Publishing an artifact alone cannot confirm a successful merge back.

**Done** takes a failure that needs nothing more off the list. In a terminal, give
`guichet done` the link that `guichet inbox` prints:

```bash
guichet done https://github.com/example/widget/actions/runs/123/attempts/2
guichet done --undo https://github.com/example/widget/actions/runs/123/attempts/2
```

- It covers only that attempt. The next failed attempt or run of the workflow is listed again.
  If the link names another attempt than the listed one, the failure stays on the list and the
  command exits with 1. Without an attempt, the link stands for the one that is listed.
- It no longer counts in the headline or the icon, and isn't under **Workflows being handled**.
  Undo works as for [what waits for you](#who-is-waiting): in a brief toast, for 10 minutes under
  **Settings**, and with `--undo` for as long as the failure could be listed. It stays in
  [Activity](#repository-activity).
- `guichet inbox --agent` doesn't offer it. If an agent is investigating it, its next
  `guichet incident` command fails, so it stops. After Undo, the claim continues until its old deadline.
- The incident stays open in the history until a success or a newer failure closes it.
- Nothing changes on GitHub.

Failures disappear seven days after GitHub's update time for the run. This list relies on webhook deliveries
after guichet discovers the repository. A missed event can leave a failure
missing or out of date. Check GitHub Actions to confirm the current state.

## Deployments to approve

A workflow run on GitHub can wait until someone approves its deployment to an environment. The first
list has those that you can approve, each with its repository, workflow, environment and commit, what
started it, how long it has waited, and a button that leads to the place where you approve that one:

| What the run waits for | Where **Approve** leads |
| --- | --- |
| A review, and you are one of the reviewers | To the run on GitHub, with its button "Review deployments". GitHub has no address for the button itself |
| The App of a communique release site | To the page of that release on [your site](#link-to-your-site-for-deployments), if `DEPLOYMENTS` names it |
| The App for [release previews](approvals/cloudflare.md#optional-release-previews) | To **Release previews** on [your approvals site](#link-to-release-previews), if `PREVIEWS` names it |

Everything else isn't listed, because you can't approve it as far as guichet can tell: what waits for
another person, for a team, or for a time to pass. How many there are is at the end of the page. If
guichet can't read this for a repository, the page says so. It can't see private ones.

**What the run is for** depends on how it was started:

- **A push** shows the pull request that brought the commit.
- **A schedule, another workflow, or someone who started it** shows that instead, such as "started on a
  schedule", "started after another workflow" or "started by example-bot[bot]". Such a run uses the commit that its
  branch or tag was at when it was first started. The pull request of that commit says nothing about why it runs.
  If someone ran it again, that is added: "started on a schedule, and again by ann".
- **A release on [your site](#link-to-your-site-for-deployments)** also shows what the site calls it, such as
  "release wants to deploy 1.2.3 to live". guichet leaves that out if it isn't sure which release it is.

In `guichet inbox --json`, these are `pull`, `started` and `release`.

The `release-preview.yml` workflow's
`release-preview` App confirmation expires after 12 hours. After that, guichet counts it
with the other waits even if GitHub still says it is waiting.

[How guichet finds them](design-work-items.md#waiting-deployments) says how long it can take until one
is on the list, and leaves it.

### Link to your site for deployments

A [release site from communique](https://communique.jdx.dev/guide/release-site.html) lets a job go on
once you confirm it with a passkey. GitHub only knows that its App has to answer. So tell guichet
where the site is, and it links to the page of each release there:

1. On the site, set the secret `STATUS_KEY` as
   [its guide](https://communique.jdx.dev/guide/release-site.html#show-it-on-another-page) says. The key
   can only read what waits.
2. Give the same key to guichet's Worker. The command asks for it:

   ```bash
   mise run set-setting DEPLOYMENTS_KEY
   ```

3. Set `DEPLOYMENTS` to the address of the site, such as `https://releases.example.org`:

   ```bash
   mise run set-setting DEPLOYMENTS
   ```

Without this, only runs in your own repositories are listed, and the button is **Look** and leads to
the run. The same goes for the site's first page if guichet can't read the site. guichet only
asks what waits. It can't approve or refuse anything there.

### Link to release previews

[Release previews](approvals/cloudflare.md#optional-release-previews) are confirmed on guichet's own
approvals site, not on a release site. So they have a setting of their own. Set `PREVIEWS` to the address
of that site and the repository that its setting `PREVIEW` names, such as
`https://approve.example.org example/widget`:

```bash
mise run set-setting PREVIEWS
```

It needs no key, because guichet doesn't ask that site anything. The button leads to its page **Release
previews**. Choose **Check waiting runs** there. That site only takes the first attempt of a manual or
scheduled run on `main`, while the whole run waits. So for any other run the button is **Look** and leads to the run.

It only covers the environment `release-preview` of the workflow `release-preview.yml`. Without `PREVIEWS`,
guichet says that it is missing, also if `DEPLOYMENTS` is set.

## Merge from Ship

Ship uses your dashboard sign-in and the [existing GitHub App](start.md#a-limit-of-its-own).
Every public repository covered by a writable installation is eligible.
There is no separate Worker secret or list of repositories.

**Before granting write access**, restrict [Cloudflare Access](#open-it-for-yourself)
to yourself on every dashboard domain. Anyone signed in there can use the
app's permissions, even if their own GitHub account has no access.
If you used the old `MERGE` setting, it no longer restricts people or repositories.

1. In the app's **Permissions & events**, set **Contents** and **Pull requests**
   to **Read and write**. Approve the update on each installation.
2. Under **Install App**, choose **All repositories** to include new repositories
   automatically, or select the ones you want. Keep the app off bypass lists.
   Allow squash merging and, if wanted, auto-merge in each repository.
3. Open a pull request in Ship. Check the commits shown before confirming.
   To turn merging off, revoke the app's write permissions. Existing
   auto-merge requests on GitHub stay active.

Notification checks, the CLI and merge previews use read-only tokens.
On confirmation, Ship gets the repository ID from GitHub and requests a fresh
write token for that repository alone. Protect the app's private key, Worker
deployments and the signed-in browser.

Ship refreshes the action with the checks. For a standalone pull request,
Ship offers **Merge** when GitHub allows it, even with optional checks still
running. While waiting for branch rules, Ship can offer **Auto-merge** if the
repository allows it.

For a linked stack, both actions wait until the whole stack is ready in Ship.
Running checks, including optional ones, must finish. The configured approval
check can remain pending so you can approve the stack. Parking any member
holds back the stack action until that member is unparked. If the action or
revision changes during confirmation, review the new plan before proceeding.

**Merge** requests a squash into the default branch, one commit per PR. It
never bypasses branch rules. When GitHub accepts a merge asynchronously, Ship
waits several seconds for GitHub to finish, and if it is still pending or queued,
checks status automatically until it lands. Confirmed merges leave the Ship list
immediately.

**Auto-merge** requires GitHub auto-merge to be available to the app and
repository. GitHub waits for its own requirements, which can differ from
guichet's findings. For [linked stacks](https://docs.github.com/en/pull-requests/reference/stacked-pull-requests#auto-merge)
the app requests auto-merge once on the top PR for the whole group. It never
merges members one at a time. Drafts, forks and releases are excluded.

Ship reads the membership, order, base and heads again on confirmation.
A change means you have to reload. GitHub checks the top head when it
accepts the request. It doesn't take a separate expected commit for every
lower PR. **Later pushes can still merge** under GitHub's auto-merge rules.

## Link to approvals

For installations using [passkey approvals](approvals/README.md), the CLI
still supports `APPROVALS` on the notification Worker. Set the address
and repositories, for example `https://machine.example.org example/widget`.
For the Cloudflare version use `https://approve.example.org cloudflare example/widget`.
This controls the links in `guichet inbox`, `guichet pr` and `guichet wait`.
Ship has no passkey controls.

## Repository activity

Select **Activity** in the navigation bar or open `/activity` after signing in. This page
lists recently updated public issues and discussions from the GitHub App's
[repository feeds](start.md#repository-feeds), even when they never sent you
a notification. It shows how many repositories are included and warns about
incomplete scans and checks more than 15 minutes past the 12-hour refresh interval.
The oldest check stays visible even for quiet repositories.

Open **Filters** to select an owner, start date, repository, author, label, assignee or
bot authorship, or to save the current filter set in your browser. For example, use `!example/widget` to hide one repository.
Saved views remember these choices. The page counts entries skipped because
a [requested field](start.md#repository-feeds) is unknown.

Use the shortcuts for unanswered issues, discussions updated today or in the
previous six UTC days, and failed workflows. To save a combination, set the
filters, enter a name and choose **Save view**. The link always opens the
first page. A date you enter stays fixed. Use **×** to remove a saved view.

Filter names and values stay in this browser's local storage, including after
signing out. Anyone sharing this browser profile can read them. The shortcuts
work even when local storage is disabled.

Press **j** or **k** to move between titles. With a title focused, press
**o** to open GitHub, **m** to mark that update read or **p** to preview
the conversation. **Preview** reads a shared copy on demand. It shows the
latest visible conversation comment or reply and its author, or the
opening post on an issue or discussion with no comments. Escape closes it.
Pull request previews omit reviews and inline threads because the cache
does not record whether those posts are hidden. Previewing leaves read
status unchanged. Workflows have no conversation.

Choose **Unread only** to hide updates you have marked read. **Mark read**
applies to one item and **Mark page read** applies to the displayed results.
The page and CLI share read status on this Worker. New timestamps show up
as unread again. Opening a page or a link has no effect on GitHub notifications.

Choose a kind or leave **All activity** selected to include pull requests and
failed workflows on main in the same order. Those two sources rely on webhooks
from the past seven days. Guichet shows the last pull request summary received
and the latest [workflow result](#failed-workflows-on-main) if it failed.
Missed deliveries can leave entries missing or out of date.

The first page checks the cached feed every minute while the tab is visible.
It updates in place and keeps your draft filters. When you scroll down, focus
a result or select text, choose **Show updates** to see changes. Use **Pause**
to stop checking and **Resume** to check immediately. Older pages stay still.
If a check fails, the previous results stay visible with a warning.

Search by title, limit the results to an owner, or choose a start date in UTC.
**Open without comments** counts comments by anyone, including bots and the
author. Select a title to read the conversation on GitHub. **Older activity**
keeps the filters. Select **Apply** to see the latest matches again.

## Feed sync

Select **Sync** in the navigation bar or open `/sync` after signing in. The page
refreshes every minute while visible and shows progress since opening.
Use **Pause** to hold the snapshot or **Refresh** to reload immediately. It reads D1 without calling GitHub. All times are UTC.

- **Indexing** counts repositories after both initial scans finish. The estimate
  extrapolates from first completions in up to the last hour, starting after
  five minutes of measurements. Old scans from before the upgrade do not count
  toward the rate. A stale catalog, a stalled scheduler, failed checks or login
  problems prevent an estimate.
- **Queue** shows the producer binding and the last observed queue batch. A
  binding alone cannot confirm consumer health. Delivery to refresh measures the
  latest recorded webhook refresh, including the settling delay and any retries.
  A scheduled scan can also finish that refresh.
- **GitHub App** shows the last GraphQL budget reported to a background run.
  The points can change between observations. The sample expires at reset.
- **D1** counts rows reported by successful database calls in scheduled checks
  and queue batches in the current UTC hour and the previous 23 hours. This
  includes notification checks that share the scheduled run. It excludes HTTP
  requests, the writes that save these counters and runs that never reported
  them. Use Cloudflare for billing totals and queue depth.
