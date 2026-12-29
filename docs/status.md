---
description: What guichet status prints, and how guichet tells whether it can have missed a notification.
---

# Is anything missing?

`guichet status` shows the totals, and whether guichet can be sure that it has everything:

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

[The page](page.md) shows the same without a command.

## When it isn't sure

If the Worker was stopped, GitHub or the database was down or something else
could have made it miss a notification, `guichet status` says `Sure: NO` with the reasons,
and exits with 1.

- **The last check or complete read is too old.** This goes away by itself once the Worker
  reads the list again. If a check failed, the error is shown.
- **A gap isn't covered,** because no later read reached back that far. guichet names the
  time it can't be sure about. That stays, so look at GitHub's own list for that time.
- **Threads left the list around a gap.** Others may have left with them before guichet
  saw them. That stays too.

[How it can tell](design-catching.md#how-completeness-is-proved) describes the design and
[what it can't see](design-catching.md#what-it-cant-see).

## For scripts

`guichet status --json` prints all of this as JSON.
