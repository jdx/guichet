---
description: What guichet status prints, and how guichet tells whether it can have missed a notification.
---

# Is anything missing?

`guichet status` shows the totals, and whether guichet knows of anything that it could have
missed:

```text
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

| Line | What it counts |
| --- | --- |
| GitHub lists | The threads in your notification list, as GitHub counts them |
| Arrivals | Each different state of a thread that was saved |
| Threads | The notification threads that were saved |
| Work items | The [pieces of work](design-work-items.md) they are about |
| Unrecognized | Threads about something guichet doesn't know. They are kept too |
| Not listed | Saved threads that have left GitHub's list. They stay saved |
| Gaps | Times longer than five minutes without a successful check |

[The page](page.md) shows this without a command, except for the number of work items.

## Repository feeds

With a GitHub App, `guichet status` also shows how far the Worker has read through
the issues and discussions of the public repositories in its saved catalog.
`guichet status --json` puts these numbers and timestamps under `feeds`.

- **Backfilled** counts repositories where both lists have had a complete scan.
- **Pending** counts each repository once if it still needs a first scan, has a
  refresh waiting or underway, had a failure, or has a list due for its 12-hour
  check. A backfilled repository can be pending again. The failed count is part
  of this total. **Oldest scan** dates the oldest unfinished scan that has started.
- **Catalog** shows the last successful repository discovery. It's overdue after
  20 minutes or if it hasn't succeeded yet. An ongoing App login failure is shown
  separately.
- **Last check** dates the latest successful page read. **Last full** shows the
  most recent point through which both lists of any one repository were scanned.
  Other repositories can be further behind.
- **Last event** gives the UTC hour of the latest recorded issue, discussion or
  related comment event. This includes comments on pull requests.
- **Webhook lag** measures milliseconds from the latest delivery in a group
  of changes to the successful feed refresh that cleared it. It includes the
  ten-second wait for GitHub and any retries. The queue or the scheduled check
  can do the refresh. This measures a saved check, not when GitHub first
  returned a particular edit. JSON gives the latest sample under
  `feeds.webhook_refresh` as `delivered`, `refreshed` and `latency_ms`.
- **Queue** says whether the Worker has a producer binding. It can't tell whether
  a consumer is running or messages are being delivered. Scheduled checks also
  pick up pending refreshes.

`Sure` and the exit code still refer only to personal notifications.

## Events

If [GitHub sends events](start.md#events), `guichet status` counts those of the last 24 hours, up
to an hour more or less:

```text
Events          1280 in the last 24 hours
  check_run                   1104  last 2026-01-01T09:15:00Z
  issue_comment               97  last 2026-01-01T09:10:12Z
  pull_request                79  last 2026-01-01T09:02:15Z
```

The last delivery time for each event type includes unreadable events and
goes back seven days, even when the day's count is zero. In JSON this is
`events.counts[].last_delivery`. Older counts recorded before the Worker began
tracking exact times have no timestamp until another event arrives.

Events can trigger refreshes of pull requests, issues and discussions.
No notification depends on them, so they don't count
for `Sure`. An unreadable event is one that guichet didn't understand. GitHub shows it as failed on
the app's page, under **Advanced**.

## When it isn't sure

If guichet knows of a reason why it could have missed something, `guichet status` says
`Sure: NO` with the reason, and exits with 1. These are the most common ones:

- **The last check or complete read is too old.** This goes away by itself once the Worker
  reads the list again. If a check failed, the error is shown.
- **A gap isn't covered,** because no later read reached back that far. guichet names the
  time it can't be sure about. That stays, so look at GitHub's own list for that time.
- **Threads left the list around a gap.** Others may have left with them before guichet
  saw them. That stays too.
- **The independent check found something that isn't saved.** guichet names it, so look at it
  on GitHub. It can also be something that GitHub never sent a notification about, such as a
  review request to a team. In a repository that you ignore on GitHub, only what is in
  GitHub's own list counts. This goes away once the item is saved and the check has run
  again. If it never is, it stays until the check's records of it are removed, and the check
  has run again.

## What `Sure: yes` can't promise

A thread that arrives and is marked done between two checks can be gone without a trace, and
guichet still says `Sure: yes`. Checks are usually about a minute apart. In a gap that time
is longer, and `guichet status` says next to the gap that such a thread may not show.

[What it can't see](design-catching.md#what-it-cant-see) has the other limits, and
[How completeness is proved](design-catching.md#how-completeness-is-proved) describes the
design.

## For scripts

`guichet status --json` prints all of this as JSON.
