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

## Events

If [GitHub sends events](start.md#events), `guichet status` counts those of the last 24 hours, up
to an hour more or less:

```text
Events          1280 in the last 24 hours
  check_run                   1104
  issue_comment               97
  pull_request                79
```

They only say that a pull request has changed. No notification depends on them, so they don't count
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
