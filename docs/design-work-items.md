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

## Claims

A claim says that an agent works on an item. It has a start and, once the work
stops, an end, so the history stays.

- **An item has at most one open claim.** An index in the database enforces it, so
  two agents that start at the same moment can't both get it.
- **A claim belongs to a session,** not to a kind of agent. Two Claude Code sessions
  are two workers. If guichet can't tell the session, it warns even if the name is
  the same.
- **A claim doesn't expire.** guichet can't see whether a session still runs. It shows
  how old the claim is, and `--take` hands the item over.
- **Only its own session ends a claim,** unless `--force` is used. So a session that
  didn't get the item, or doesn't know if it did, can't end someone else's claim.
  If guichet can't tell the session, it always takes `--force`.

## Links

Issues, pull requests and discussions share their numbers within a repository. So
`example/widget#7` is enough, and a link of the wrong kind still finds the item.

guichet asks GitHub where a link leads now, because a repository may have been
renamed or an issue moved. So the old and the new link are the same item. If it
sees that an issue it has was moved, it remembers that. It only relies on its own
database if GitHub doesn't show the link, or can't be reached. A link that isn't in
there can't be claimed then.

The Worker asks, with the token it reads notifications with. That token can't read
private repositories. So what is private can only be claimed once a notification
about it has arrived.

## Who is waiting

The status page lists the issues, pull requests and discussions where someone waits for
the user. No AI is involved:

- **Someone else had the last word,** in a comment, reply or review, or by opening it.
  The user is whoever the GitHub token belongs to. An agent that answers with the
  user's account answers for them.
- **Machines don't count.** These are GitHub Apps, and accounts named in the `MACHINES`
  setting. A new name applies to everything on the list within about 10 minutes. After
  a name is removed, something shows up again with its next notification.
- **Closing is an answer.** Something closed is only on the list if someone wrote
  afterwards. GitHub doesn't say when a discussion was closed. So guichet compares with
  its last look, and shows the discussion if that doesn't tell.
- **A claim takes it off the list,** until the claim ends.

A notification doesn't say who wrote, so the Worker looks at what it is about, right
after the check that found it, and once more two minutes later. GitHub can take some
seconds to show a review. The user's own answers send no notification. So it looks
at everything on the list again every 10 minutes. That is free while nothing changed.

Looking never gets in the way of catching. It takes at most about 30 requests a minute,
and stops when a third of GitHub's hourly limit is left, because other programs share
it. What is new and what has waited longest take turns. After the first start, it takes
a few hours to go through everything.

The page says how many items are overdue for a look, and how many the Worker can't see,
such as those in private repositories. A look that failed is tried again after half an
hour.

## Text from strangers

Titles are written by anyone, and could be written to mislead an agent. The commands
that agents run print only the repository, number and link, never a title. Only the
status page shows titles.

## Not there yet

- An item is about one subject. An issue and the pull request that fixes it
  have an item each.
- If an issue is moved while someone works on it, their claim follows as soon as
  anyone uses the old link. Until then, the new link doesn't show it: GitHub doesn't
  say where an issue came from.
- A closed issue still has an item.
- A last word like "thanks" needs no answer, but can't be taken off the list yet.
- Something that never sent a notification isn't on the list.
