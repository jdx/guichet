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

## Text from strangers

Titles are written by anyone, and could be written to mislead an agent. The commands
that agents run print only the repository, number and link, never a title.

## Not there yet

- An item is about one subject. An issue and the pull request that fixes it
  have an item each.
- If an issue is moved while someone works on it, their claim follows as soon as
  anyone uses the old link. Until then, the new link doesn't show it: GitHub doesn't
  say where an issue came from.
- Items have no state besides being worked on or not. A closed issue still has one.
