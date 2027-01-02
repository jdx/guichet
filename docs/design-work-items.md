---
description: What a work item is, how agents claim one, and how guichet decides who is waiting for its user.
---

# Work items

guichet's unit is a piece of work, not a notification. A work item says what the
work is about and who is doing it.

## Every notification belongs to an item

| What was saved | Its item |
| --- | --- |
| A thread about an issue, pull request, discussion, release or commit | The item of that subject. All its threads share it |
| A thread that guichet doesn't recognize | An item of its own |

An item is created in the same transaction that saves the notification, so there
is no moment in which one exists without the other. An older version of the Worker
can still save a thread without one while a new version is deployed, so each full
read adds what is missing. `guichet status` isn't sure while there is any.

`guichet start` creates an item too, when it gets a link that never sent a
notification.

## Standalone incidents

A [provider](start.md#report-incidents-from-another-tool) can report work about
a machine or another resource without a GitHub subject. Its name and incident ID
identify one item. The resource and kind stay fixed. Use a new ID each time a
problem recurs.

The first report sets the deadline using the configured delay. Subsequent
updates cannot postpone it. The page and `guichet inbox` list only open incidents
whose deadline has passed, oldest deadline first. They warn if more than 100 are
due. A cancellation or resolution is final, even when it arrives before the
first open report. Every accepted change stays in history.

An unreachable provider never clears work. The notification coverage check
only measures GitHub. It cannot tell whether a monitor missed a change.
An optional [dispatch rule](start.md#route-incidents-to-agents) offers a bounded
investigation to a session. The provider alone owns resolution. The first report
fixes both the attention delay and the investigation window. Repeated observations
cannot postpone escalation. A single conditional database update checks the open
state, deadline and session for each write. A claim retains the latest note and
outcome on the incident. History lists provider events with that current context.
As with other claims, clients share the CLI token and declare their session honestly.

A failed workflow on main has such an incident for each failed attempt, under the reserved
name `@main`. [Done](page.md#failed-workflows-on-main) is saved there as a time:

- **The next failure is always listed,** because it has an incident of its own. This also holds
  if an older version of the Worker saves it.
- **Done doesn't resolve the incident.** The workflow still fails, and only its runs on GitHub tell when
  that ends. guichet goes on checking for newer runs, in case an event never arrived.
- **It withdraws the investigation.** Nobody can claim it, and every write by the session that has it is
  refused. The claim, its note and its deadline stay, so Undo brings back exactly what was there. It can't
  extend a deadline.
- **Activity still lists it,** because that shows what happened and not what needs the user.

## Claims

A claim says that an agent works on an item. It has a start and, once the work
stops, an end, so the history stays.

- **An item has at most one open claim.** An index in the database enforces it, so
  two agents that start at the same moment can't both get it.
- **A claim belongs to a session,** not to a kind of agent. Two Claude Code sessions
  are two workers. If guichet can't tell the session, it warns even if the name is
  the same.
- **Closing ends a claim.** What is closed counts as done, so nobody has to run
  `guichet stop` for it. If someone writes there afterwards, [they wait](#who-is-waiting) like
  anyone else. A claim that began after the closing stays, because it is about what was
  written since.
- **Finished work ends a claim.** That is [a rule](#when-work-is-finished) about what is on GitHub.
- **Age alone doesn't end a claim.** guichet can't see whether a session still runs. It shows how old
  the claim is, and `--take` hands the item over.
- **Starting again begins a new claim.** If a session that guichet can tell apart runs `guichet start` for what it already has, there
  is more to do. So guichet ends its claim and begins another one in the same moment. What was
  finished before then doesn't end the new one.
- **Otherwise, only its own session ends a claim,** unless `--force` is used. So a session that
  didn't get the item, or doesn't know if it did, can't end someone else's claim.
  If guichet can't tell the session, it always takes `--force`.

### When work is finished

Agents often stop without running `guichet stop`. So a claim ends once the user has answered in the
thread since it began, every pull request linked in the answer is merged or closed, and nothing of
that has happened for a day.

- **The day begins again** whenever a person writes in the thread, whoever it is, and when a linked pull
  request is merged or closed. Machines don't count.
- **All answers since the claim began count,** with the pull requests and `#7` in them. Links
  to issues and discussions make no difference.
- **An older answer counts too** if it is still the last word, and a pull request linked in it was merged or
  closed after the claim began. Then the claim was there to finish that pull request.
- **What guichet can't tell keeps the claim:** if GitHub doesn't answer about a linked pull request or doesn't
  show it, if it doesn't show what is linked in another repository, which could be one, if the
  answers have more than 10 links, or if there are so many comments that it hasn't read all since the
  claim began.
- **A claim on a pull request** only ends this way when the pull request is closed.

Two agents on the same work are worse than a claim that stays for too long. That is why it waits
for a day: agents often answer first, and then work on the pull request for some more hours. An
agent that works for longer than that after its answer, without a link to an open pull request and
without starting again, loses its claim.

The claim stays in the database with the time at which guichet ended it. If someone has written after the
answer, the item stays on the list of [who is waiting](#who-is-waiting), without the name of the agent.

## Links

Issues, pull requests and discussions share their numbers within a repository. So
`example/widget#7` is enough, and a link of the wrong kind still finds the item.

guichet asks GitHub where a link leads now, because a repository may have been
renamed or an issue moved. So the old and the new link are the same item. If it
sees that an issue it has was moved, it remembers that. It only relies on its own
database if GitHub doesn't show the link, or can't be reached. A link that isn't in
there can't be claimed then.

The Worker asks with [the login for lookups](design-catching.md#the-app-for-lookups), which can't
read private repositories, also where the app may. So what is private can only be claimed once a notification
about it has arrived.

## Who is waiting

The status page lists the issues, pull requests and discussions where someone waits for
the user. No AI is involved:

- **Someone else had the last word,** in a comment, reply or review, or by opening it.
  The user is whoever the token for notifications belongs to. An agent that answers with the
  user's account answers for them.
- **Machines don't count.** These are GitHub Apps, and accounts named in the `MACHINES`
  setting. A new name applies to everything on the list within about 10 minutes. After
  a name is removed, something shows up again with its next notification.
- **Closing is an answer.** Something closed is only on the list if someone wrote
  afterwards. GitHub doesn't say when a discussion was closed. So guichet compares with
  its last look, and shows the discussion if that doesn't tell.
- **A claim takes it off the list,** until the claim ends. But an agent can stop without
  ending its claim, or not see what is written meanwhile. So if someone writes after the claim
  began, the item is back on the list once the claim is 4 hours old, with the name of
  whoever has it.
- **An open pull request of the user's that will close an issue takes it off the list,** because GitHub
  shows it on the issue. This needs a link that closes the issue, such as `Fixes #7`, and not just a
  mention. If someone writes after the pull request was opened, the issue is back. It is also back after the next search if the
  pull request was closed without a merge or the link was removed. Guichet knows this from its search for
  [open work](page.md#open-work), which covers public repositories of the user's own. If that failed or is over 15
  minutes old, nothing is hidden. Open work still lists the issue, with the pull request.
- **"Done" takes it off the list,** until someone writes again. The button on the page
  and `guichet done` are for a last word that needs no answer, such as "thanks". The button
  covers only what the page showed, and the command the latest that guichet knows about.
  With `--seen`, the command does nothing if guichet knows of something later than that time.
  If someone has written since, the item stays, or is back as soon as guichet has seen that
  on GitHub. The page offers Undo for 10 minutes, behind a line below the lists, and the command without
  a limit. This only changes guichet's own database.
- **"Ignore" takes it off the list for good.** New notifications are saved and looked at as
  before, but nothing brings it back until the user stops ignoring it. The page has the
  number of ignored items and lists them behind it, so they aren't dropped silently. It
  belongs to the item, so a moved issue stays ignored. If guichet can't look into it, that
  doesn't make the page unsure, because nobody waits for the user there. It has no
  effect on the lists of the user's pull requests.
- **Ignore repository** filters the waiting list, inaccessible items and their coverage counts
  by GitHub repository ID. A rename keeps the setting. Guichet still looks at the items so that
  stopping the ignore restores the current list. Individual ignores are independent.

For each item on the list in a public repository, guichet saves how the last word begins, at most 280 characters. It
gets that in the same answer from GitHub that says who wrote, so it takes no more requests. When
it sees that the user has answered or closed the item, it removes that text. An item that is
marked as done keeps it until something changes there.

Guichet saves every notification before deciding which conversations to check.
It follows all notified issues, discussions and pull requests in the user's own repositories
and those in the lookup app's installation catalog. Elsewhere, a subscription or CI notification
alone doesn't start a conversation check. Authorship, participation, a claim, an open pull request
of the user's, or a notification such as an assignment, review request, mention or reply keeps
that item in scope. Guichet keeps unknown reasons too. It can only tell about participation
from notifications and what it has already seen. A later mention wakes just that item. Installing the app also wakes skipped conversations in that repository.
A complete author search retires missing pull requests from CI checks, including retries.
A partial search keeps them until GitHub can confirm the result.

A notification doesn't say who wrote, so the Worker looks at what it is about, right
after the check that found it, and once more two minutes later. GitHub can take some
seconds to show a review. The user's own answers send no notification, but [events](#events-and-the-list)
can tell. For what no event tells, it looks
at everything on the list again every 10 minutes, and at what is claimed every 30 minutes,
to see if it was closed or [finished](#when-work-is-finished). That is free while nothing changed. Once a
claim is a day old, it takes about two requests, and one more for each linked pull request after a day
without a new comment. GitHub doesn't say when a
discussion was closed. So a claim that began after the last look, but also after the closing,
ends too.

Looking never gets in the way of catching. It takes at most about 50 requests a minute, and
less if little of the hourly limit is left. [What it costs](#what-it-costs) has the
details. What is new and what has waited longest take turns. After the first start, it can
take some hours to go through everything.

The page isn't sure while items are overdue for a look, or a look has failed, which is tried
again after half an hour. What the Worker can't see, such as items in private repositories where the app
isn't installed, is listed apart with the reason, because that doesn't change by waiting. While there is any, the page says
"Nothing needs you that guichet can see" at most.

**In a private repository,** guichet needs [an app that may read it](design-catching.md#private-repositories).
It then looks as it does anywhere else, but saves no text. Without access, GitHub answers 404 or 403.
guichet counts a 403 as "can't see" only if GitHub says that the resource isn't accessible, and the
repository is private when guichet asks. A 403 or 429 because of a limit, a suspended app or anything in a
public repository is a look that has failed.

### Events and the list

With [events](start.md#events), the list follows an answer or a closing within about a minute. An event
makes the item due 10 seconds later, and the next run looks at it. Two minutes after that look, guichet
looks once more, even if someone still seems to wait, because GitHub may not have shown the change yet.

- **An event only leads to a look.** It never decides who is waiting. So a late, repeated or wrong one
  costs a look and changes nothing else. The regular looks stay, for events that never arrive.
- **Only what can change the list counts:** a new, changed or deleted comment, a review, a comment on
  the code, and closing, reopening, editing, deleting, moving or answering the item itself. Labels,
  pushes and checks don't.
- **Comments and reviews by GitHub Apps don't count.** The event has the same type of account that the look
  goes by. guichet looks after those of an account in `MACHINES`, and then leaves them out. If an
  App closes something, that counts.
- **Only what guichet has looked at or was told about before.** An event puts nothing on the list that
  never sent a notification. The item is found by the repository's number, so a new name doesn't matter.
  All places of a moved issue are looked at.
- **Many events lead to one look.** What is due already keeps its time, so a busy thread can't put its
  look off, or get ahead of what has waited longer. If an event arrives during a look, guichet saves what it found and looks
  again soon. So a busy thread is looked at once a minute at most.
- **After a look that has failed, events don't bring the next one forward.** A look that fails ends the run, so a
  busy thread could hold up all the others.

**The end of a claim counts like an event,** because the item goes back to the list with what guichet
knew. So `guichet stop` leads to a look within about a minute too, also where there are no events.

Most events are about checks, and cost nothing more by this. One that counts reads about 17 more rows
and writes 2 if guichet knows the item, and otherwise reads 10. The look takes two requests to GitHub, or three for a
pull request, and the one after it usually takes one that is free.

### Security reports

A private security report sends a notification without a link, a number or a state. So guichet asks GitHub
which ones are open in each repository that sent one, if the app
[has the permission](start.md#security-advisories). Each one in triage or draft is listed until it is
published, closed or withdrawn, [without what it says](design-catching.md#security-advisories). A state that guichet
doesn't know counts as open.

If guichet can't read those of a repository, it counts the notifications from there, as it can't tell
which reports are closed or published, and says why. It never takes an empty answer for "nothing is
open" without having checked the permission and that the app is installed there.

## Open inventory

The scheduled Worker uses the cached user login as owner and the metadata-only app for two
public GitHub searches. It reads up to ten pages of 100 results each for issues and pull
requests, repeating multi-page searches once to compare identities. Each result must belong to that owner and a public, unarchived repository. Labels
and closing links are hints from the first 20 labels and first 10 closing references per PR.
Only links within the inventory owner are kept.

In the same search each public issue asks for up to five
`closedByPullRequestsReferences` including closed PRs. This adds no requests or
D1 reads. A truncated list, a missing node or any open closer rules out a hint.
For an open issue without a state reason, keep only the latest merged closer's
public owner-scoped name and merge time, and only if the issue predates the
merge and has had no updates since. This deliberately misses some comments to
avoid flagging deliberate reopens. Mentions and closed unmerged PRs cannot
supply evidence.

The page and inbox require a successful snapshot no older than 15 minutes,
taken at least 15 minutes after the merge. A conflicting open PR in the
inventory takes precedence. The hint shares the issue's **Needs you** row
with any reply or due reminder. It never creates a notification or changes
the waiting list, claims, or GitHub state.

Every five minutes the Worker also pages through the owner's installation with a metadata
token. Each attempt starts at the next repository in ID order so a slow read can't
repeatedly crowd out later repositories. For each active private repository it asks for a read-only Issues token scoped to
that repository ID. A fixed GraphQL query verifies the repository, pages through open
issues and requests only numbers and update times from them. No issue text or labels are
requested. The Worker saves identifiers, timestamps and coverage separately in the same row.
A failed page drops that repository's results. A failed catalog or private snapshot over
150 KB clears private results. Results older than 15 minutes are hidden. A partial installation
or failed repository leaves the private total unknown. A matching private identifier takes
precedence over an older public result.

The single `inventory` row records the attempt before reading. Only the latest attempt for
that owner can replace the public snapshot. A bad response, duplicate, changing or mismatched count,
search cap, low rate limit or snapshot above 1.8 MB leaves the previous answer with a warning.
A missing or 15-minute-old snapshot and disagreements with the public action lists also
warn readers. For a fresh, successful scan, GitHub's creation time from a public issue
or PR lookup, PR webhook or PR search can prove that an item opened after the snapshot.
Such names remain in `missing` and also appear in `pending` until the next scan. A new
comment, edit or reopen leaves the creation time unchanged. Search can lag behind GitHub
and cannot prove that a change was indexed.
The notification proof is independent.

## The user's pull requests

guichet knows how far along each open pull request of the user is. Drafts don't count.
The notification check decides the state without AI and never triggers a merge.

| State | Meaning |
| --- | --- |
| **Working** | Nothing is known to be finished yet, or it is claimed and its newest commit is less than 30 minutes old |
| **Settling** | A review isn't finished, a finding is open, or a person waits for an answer |
| **Settled** | Only CI, a conflict or a rule on GitHub is left |
| **Ready** | None of that. The user can merge it |

One that is shown as ready too early is much worse than one that is missing. So anything
that guichet can't read, doesn't know or saw too long ago keeps a pull request from being
ready. After a new commit, it waits for five minutes, because checks need some time to show
up. GitHub's own times tell how old a commit is at least, so an older pull request doesn't
have to wait. Before it calls one ready, it asks GitHub once more if anything has changed.

One that needs work is **stuck** if nobody has claimed it and nothing has changed for 4
hours, or as many as the `STUCK_HOURS` setting says. A pull
request needs work if CI has failed or it has a conflict or open findings.

**Only CI is left** if one is settled and checks that are still running are the only reason. A failed check,
a conflict or a rule on GitHub is another reason, so it isn't in this list then. One on top of
others is in it if each of them is ready or in it too. After 45 minutes without a look, it leaves the list, because
a check can have failed since.

**Only a review is missing** if the one thing in the way is a review that a bot has given up on, because it is
paused or has used up its limit. Such a pull request would wait forever without anyone seeing it. It isn't
ready: it stays **settling** and has a list of its own, because nobody should take it for one that is fully
reviewed. The reason says which bots did review the newest commit, or that none did. The user decides if
that is enough, or asks the bot for a review.

- **Only a final result counts.** A review that is running, hasn't started, was cancelled or ended in a way that
  guichet doesn't know still holds the pull request back behind the line.
- **Nothing else may be left.** That includes open findings, checks that are running, conflicts and rules on
  GitHub, which guichet reads as thoroughly as for a ready one.
- One on top of others is in it if each of them is ready or in it too. After 45 minutes without a look, it leaves
  the list, as with CI.

**One that merges by itself** is in none of the lists of those that are ready, have only CI left or only lack a review,
because it needs nothing from the user. [Auto-merge](#auto-merge) has the rules.

**"Park" moves any of the user's listed pull requests to the parked list** until another person
writes there or the user chooses **Unpark**.

- Changes to checks, conflicts, commits and bot reviews leave it parked. This also holds when it
  becomes ready, has only CI left or merges by itself.
- **It has no effect on [who is waiting](#who-is-waiting).** When a look there finds that another person had
  the last word, and wrote it after the user parked the pull request, it unparks automatically. If the user has
  answered before that look, it stays parked, because they have seen it.
- **It belongs to the repository's number and the number of the pull request.** So it survives a new name of
  the repository, and a time as a draft. GitHub can't move a pull request, so there is nothing to follow.
- Parking leaves other pull requests based on the same branch alone unless GitHub
  links them in a stack. Parking a linked member removes the stack's top from
  **Ready to merge**. Unparking restores the top when every member is ready.
  Parking leaves an existing GitHub auto-merge request in place.

It is not the same as "Ignore", which silences people and has no effect here. `guichet park` uses the
address `/ignore` all the same, so that a [proxy](start.md#keep-the-token-on-another-computer) that lets
only known addresses through needs no change. An older Worker refuses the request.

The page lists the ready ones, those that only lack a review, those with only CI left and the stuck ones, with the others behind a line
and the parked ones under Settings, with the reasons why they are there. `guichet inbox --json` has the state of each.

One with the label `release` is in none of these lists. The page only counts them. guichet knows
the label after its first look, so a new one can be behind the line for some minutes.

### Finding them

The user's own pull requests often send no notification. So the Worker searches for the
open ones every five minutes, by author. A signed event can add a public pull request
sooner when it is opened, reopened or marked ready for review. Its author must match
the user's cached login from the last hour. The first look still waits two minutes
after the change. Until then, a search can miss it while GitHub indexes it.
Likewise, a signed `closed` or `converted_to_draft` event, or a confirmed merge from
Ship, removes the pull request from `pulls` immediately and keeps a short tombstone so
a lagging search doesn't re-add it before GitHub's index catches up.
After that, a complete search removes anything it no longer finds. The search shows the Worker only what its login
can see, so pull requests in private repositories are missing, also those that the app
[may look at](design-catching.md#private-repositories).

### CI and merging

Every check and commit status of the newest commit has to have passed, whether GitHub
requires it or not. Without any, a pull request can't be ready.

GitHub sometimes starts a workflow twice for a commit and cancels the first run, whose checks
stay. guichet leaves out a cancelled check if a newer run of the same workflow, for the same
event and commit, has a check with that name. The newer one then counts, whatever it says.
If it isn't known which workflow a check is from, it counts.

If GitHub says that merging is blocked, and at most checks that are running seem to be left, guichet
reads the rules of the branch. That is fine
if they require the check named `owner-approval`, which [the approval program](approvals/README.md)
adds, and nothing else in them could be the reason. A rule that guichet doesn't know could
be. The list is for what waits for this approval. Where the user may not push, nothing is
ready, because they can't merge.

While checks are running, these can be the reason too. A required check that isn't there yet
counts as CI then, because GitHub only shows some jobs once others have ended. When none is
running anymore, it is a reason of its own.

The older branch protection isn't part of these rules. GitHub shows every token which checks
it requires, so guichet compares them. It shows the rest only to an administrator's token,
which guichet doesn't have. With [an app](design-catching.md#the-app-for-lookups), GitHub says if a
review is still required, whatever requires it. Without one, guichet can't see a review that the older
protection requires next to `owner-approval` or to a check that is still running. Then a pull request may
be listed as ready, or with only CI left, too early. Require reviews with a ruleset there.

### Auto-merge

The answer with which each look begins also says whether GitHub's auto-merge is on. It takes no permission
and no further request. guichet takes a pull request off the lists only if it is sure of both:

- **Auto-merge is on.** If the answer doesn't say, that is unknown.
- **The user doesn't have to approve it anymore.** Agents turn on auto-merge for their own pull requests
  where the check `owner-approval` is required, and GitHub then waits for the user. So one stays in its
  list while that check is required and hasn't passed. The same goes for
  an approval that the user took back.

This only concerns pull requests that are ready or have only CI left. With anything else in the way,
GitHub won't finish it, so it is stuck or behind the line for the same reasons as without auto-merge.
One on top of a pull request that merges by itself isn't worse off for that.

GitHub doesn't count turning it on or off as an update of the pull request, so the search doesn't notice.
But it sends the event `pull_request`, and then guichet looks at that pull request again. Without events,
it notices at the next look.

If GitHub doesn't merge one although nothing is left, guichet doesn't notice. It stays behind the line.

### Review bots

A review bot has finished if its check run on the newest commit says so. guichet accepts
only results that it knows, because a rate-limited review ends as `neutral`, like one with
findings. So a review that was paused, rate-limited or cancelled isn't finished. If CodeRabbit is
paused or at its limit, it doesn't come back by itself, so [only a review can be missing](#the-users-pull-requests). A review
that the bot skips because of the title, or because there are no files to review, is.

A bot that has reviewed anything in the repository in the last two weeks is expected to
review each pull request there. While it has no check on the newest commit, the review is
missing. If a bot hasn't reviewed anything there yet, guichet can't miss it.

### Findings

With [an app](design-catching.md#the-app-for-lookups), a review thread is open until it is resolved
on GitHub. That is in [the copy](#a-copy-for-everyone) that guichet reads at each look.

Without one, guichet doesn't know that. GitHub's REST API doesn't say it, only the GraphQL API does.
That takes nothing but `POST`, and with the user's login,
[guichet only sends `GET`](design-catching.md#access-to-github). The same goes for a repository
that isn't public. There, a thread counts as open until one of these is true:

- The user had the last word in it. Agents write with the user's account.
- The bot that began it has marked it as addressed or withdrawn, as CodeRabbit does.

In about 2,400 threads of the user's pull requests, this was wrong in the dangerous
direction 8 times, mostly after the user had declined a finding. In the other direction,
about one in six resolved threads counts as open. An answer makes it count as closed.

Some findings have no thread, because a bot wrote them into the text of a review or a
comment. guichet recognizes them by their headings, and treats a layout that it doesn't
know in a review as findings too. They need a look until the user writes a comment about
them, which has to mention the bot or the word "finding". guichet can't tell if that comment
answers all of them. It also can't see findings that a bot writes into an ordinary comment
under a new heading.

CodeRabbit repeats in each review what it wrote into threads: how many findings, and a prompt with
all of them. That alone needs no look. But then every visible line has to belong to that
layout, the prompt may have no other kind of finding, and the threads that began with the review have to
contain as many findings as CodeRabbit announced. Two about the same lines share a thread, so guichet counts the
findings, not the threads.

### On top of another one

A pull request can go into the branch of another open one. Its commits contain those of the
other, so whoever approves or merges it takes the other one along. So it isn't ready while
anything below it isn't. If a pull request doesn't go into the default branch, guichet asks
GitHub which open ones that branch belongs to. Drafts and those of others are never ready.

### What it costs

This shares each run with [who is waiting](#who-is-waiting), which comes first but
starts nothing new after half of the requests or half of the time. With
[an app](design-catching.md#the-app-for-lookups), both use its hourly limit, and hardly any of the
user's. Without one, they share the user's limit with catching and with all other programs. In
both cases, a third of it stays free. The Worker spreads the rest over the
hour, up to about 100 requests a minute. If there is a lot to do at once, it may use
twice its even share, and gets less later.

With an app, a look takes about five requests, and up to three more to see if only CI or nothing is
left. One is for GraphQL, which has an hourly limit
of its own. Looks leave a third of that too, for those who [ask](pull-requests.md). Without an app,
it is about seven requests, and three if nothing was written since the last look. A
list of more than 300 checks or comments counts as unreadable then, so that one pull request can't
use up the budget.

With [events](start.md#events), each scheduled run checks for changes by pull request
number and by the commit it last saw. That covers reviews, comments, pushes, closing
and checks, including a commit status that names no pull request. After ten seconds
for GitHub to catch up, a burst of events takes one look. An event during a look
can lead to another. The Worker keeps the usual request budget and leaves the first
look and retries after errors on their existing schedules.

Without events, or if one goes missing, the next look depends on what guichet found:

| | Next look |
| --- | --- |
| Something changed | Once GitHub shows all of it: 2 minutes later, or 5 after a new commit |
| Something is running, or GitHub doesn't know yet if it can be merged | 5 to 30 minutes, longer if nothing has changed for a while |
| No check has finished | 5 minutes to 2 hours, in the same way |
| Ready, or only a review is missing | 10 minutes |
| Anything else | 30 minutes, or up to 2 hours if nothing has changed for a day |

`crates/guichet-worker/src/load.rs` simulates a hundred open pull requests with steady
changes, and checks that this keeps up.

## Waiting deployments

[The page](page.md#deployments-to-approve) lists the workflow runs that wait until the user approves a
deployment. guichet asks GitHub which runs of a repository have the status `waiting`, and for each of
them, what it waits for. At the first check and after an environment event, a release-site alert or a previous wait,
it also checks runs still in progress. One job can need approval while another runs. For public repositories, this takes no permission beyond the one for metadata
that [the app for lookups](design-catching.md#the-app-for-lookups) has.

**Which repositories?** An open pull request starts repository-wide checks only under the user's
GitHub login or in a public repository in the lookup app's installation catalog. Install the app
on a shared project to include it. These checks continue for a week after the last pull request
or environment activity, two weeks if a check fails.

An environment event can also start checks that continue while a timer or another reviewer
could give way to the user's approval. A known approval stays visible through failures until a
successful check clears it or six weeks pass without activity. That allows a week beyond
[GitHub's workflow lifetime](https://docs.github.com/en/actions/reference/limits). Outside the monitored repositories, the next scheduling pass
drops old pull-request scans and their errors, keeping pending approvals and outstanding signals.
Older versions stored a first environment event and a new pull request the same way. Outside
the catalog, guichet gives these ambiguous entries ten minutes from the last activity for a
retry during upgrades. A lone old event with no recorded approval can then expire with the old scans.

**When?** The event `check_run`, which [guichet gets already](start.md#events), says if a job uses an
environment. GitHub sends it when the job begins to wait and when it ends, so guichet looks within
about a minute. There is no such event right after an approval. So while something waits, guichet looks
again after 2 to 10 minutes, less often the longer it has waited. Otherwise it looks every 30 minutes, in case there are no
events. A look takes one request per status and one more for each run inspected. The first time, it takes
another one for the pull request that a commit is from. After a quarter of
[what a check may use](#what-it-costs), the other repositories have to wait for the next one.

**Who approves it?**

- If the reviewers of the environment include the user, they do, on the page of the run. If they have
  started it themselves, guichet also reads if the environment allows that.
- GitHub shows a rule of a GitHub App as a run that waits for nobody. If the setting `DEPLOYMENTS`
  names a site, guichet asks it once per scheduled check. Its list prompts an immediate check of
  public repositories in the installation catalog, even without an event. A site entry specific
  to the run and attempt can identify a gate even if GitHub lists no pending environments.
  Otherwise guichet looks for a release by commit when GitHub shows an App rule. If the run releases another
  commit, it can only guess, so the button is **Look**. It leads to the only release of that
  repository that no other run explains, or to the site's first page.
- A release preview is confirmed on guichet's own approvals site. The setting `PREVIEWS` names it, and
  guichet doesn't ask it anything. A release on the other site for the same commit can belong to another run, so
  guichet only links a preview there if that release names its run and attempt.
- Anything else is counted, but not listed. That includes a run that still has to wait for a time.
  guichet can't see who is in a team. If a run waits for another reviewer and for an App, GitHub only
  shows the reviewer, so it is counted here until they have approved.

**What if it can't be read?** Then the page isn't sure, names the repository, and still lists what
waited before. guichet tries again after 5 minutes. guichet reads the first page of up to 100 runs per status.
If a short page has no next page and its count disagrees with the list, guichet asks once more
while its share of requests and time lasts. If the counts still disagree, the warning gives both
counts and the status. A second page gets a separate warning. Of the runs it finds, guichet checks
at most 30 per repository, waiting runs first, and says how many it found if there are more. A failed site lookup gets its own warning even if GitHub lists no gates.

**It can't approve anything.** It never sends anything but `GET` to either, the key for the site can only
read, and the site's page takes the user's sign-in and passkey.

## A copy for everyone

[`guichet pr`](pull-requests.md) and the looks above read a pull request in the same way,
with GraphQL and the app's login, and store the whole copy. Usually that takes one request, also for
hundreds of comments.

- **A copy is whole, or there is none.** guichet reads every page of every list and compares the
  number of entries with what GitHub says. If a part is missing, GitHub reports any problem, a new
  commit arrives in between, or it takes more than 20 requests, the read has failed. So a finding
  can't be missing without a word.
- **Its age counts from the beginning of the read.** [How long it is used](pull-requests.md#how-old-an-answer-is)
  depends on what it says.
- **One read runs at a time.** Whoever asks meanwhile waits for it. Only a look can read at the same
  time. A copy never replaces a newer one, and a read that fails doesn't delete one.
- **A failed read deletes the copy,** also if it was a look that failed. Nothing that was read before
  that is saved anymore. After a failed `guichet pr`, nobody tries again for 10 seconds.
- **Nothing private is stored.** guichet asks for the text and whether the repository is private in
  one request, and drops all of it if it is. That also deletes a copy from before. Only the name and
  number that someone asked for and the time stay, so that a slower read can't bring the copy back.
  They are deleted when guichet saves a copy of any pull request that it began to read more than 5
  minutes later. Until then, they stay.
- **For a copy, an event only makes it old.** GitHub can send one when something changes. guichet
  notes the time for that number or commit, and reads the item itself when someone
  asks and the copy is older, or was read in the 10 seconds after the event, when GitHub may not have
  shown the change yet. So an event that
  is late, repeated or wrong does no harm, and one that never arrives means at most
  that a copy is used for 5 minutes.
- **Issues and discussions are shared in the same way,** for [`guichet read`](issues.md). They have the
  same numbers as pull requests, so each number has one copy, whatever it is. guichet asks for all
  kinds at once. If it finds a pull request, that one's copy stays. Nothing in an issue is ever
  finished, so there is no copy that could look finished too early, and each one is used for up to 5
  minutes.
- A copy that nobody has read again for two days is deleted, and one of more than 1.9 MB isn't kept.

The database keeps the text as GitHub sent it, because bots mark their comments with invisible text
that the rules above need. Whoever asks gets it without that.

## Text from strangers

Titles and comments are written by anyone, and could be written to mislead an agent. The commands
that agents run to claim something print only the repository, number and link, never such text. Only
the page, `guichet inbox`, which prints what is on it, [`guichet pr`](pull-requests.md#what-others-wrote),
`guichet wait` and [`guichet read`](issues.md#what-others-wrote) show it. The commands replace or leave out characters that could control the terminal or turn
text around.

## Not there yet

- An item is about one subject. An issue and the pull request that fixes it
  have an item each.
- If an issue is moved while someone works on it, their claim follows as soon as
  anyone uses the old link. Until then, the new link doesn't show it: GitHub doesn't
  say where an issue came from.
- A closed issue still has an item.
- Something that never sent a notification and was never claimed isn't on the list of who is
  waiting.
- guichet doesn't merge what is ready.

## Session ownership

`guichet list --json` (authenticated `GET /owners`) gives active claim IDs,
repository and number, session, a Codex link where available, start and
activity in Unix seconds, waiting reason and a numeric stale flag. Join by
repository and number. Four hours of silence warrants inspection. A reservation
with no session stays reserved too.

Run `guichet activity 42 --waiting review` from the owning session to record
activity without restarting work. Omit the reason when work resumes.
`guichet activity 42 --to session-two --waiting ci` transfers directly to
another known session of the same agent in one transaction. Read the new ID
after transfer. The reservation keeps its original start so earlier replies and
closures still count. The transfer updates activity. Starting again also creates a new interval and clears waiting.
This relies on clients sharing a trusted Worker token and declaring session
IDs honestly. End work with `stop`. If a session disappears, verify that it
ended and get explicit authorization before using the existing takeover
command. Age alone never grants ownership.
