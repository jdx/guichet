---
description: How guichet reads GitHub's notification list, what it saves, and how it can tell that nothing is missing.
---

# Catching every notification

guichet saves every GitHub notification its user gets and
can show that none is missing. The notification check only reads from GitHub.
It never marks a notification as read or done, unsubscribes, comments or
changes anything.

## What GitHub's list does

`GET /notifications?all=true` holds one entry per thread, not one per event.
These points were measured, and some of them contradict what the API's fields
suggest:

- **The order isn't `updated_at`.** The list is ordered by a time that isn't in
  the response: roughly, when GitHub last notified you. An entry's `updated_at`
  can be days later than its neighbours', and sometimes it is earlier.
- **`since` and `before` use that hidden time too.** Asking for entries since a
  time leaves out entries whose `updated_at` is after it. A collector that
  remembers the newest `updated_at` and asks for what came `since` loses
  entries without noticing.
- **An entry can change without moving.** `updated_at` can change deep in the
  list, so watching the first page isn't enough either.
- **Old entries drop off.** How far back the list goes isn't documented, and the
  times in it can't show it, so guichet never assumes it.
- **An unchanged page is free.** A request with a matching `ETag` returns 304
  and doesn't count against the rate limit.

guichet therefore never uses `since`.

## How it reads

A Cloudflare Worker starts a check every minute. There are two kinds:

| Check | How often | What it reads |
| --- | --- | --- |
| Quick | Every minute, or slower if GitHub asks | From the first page until a page holds nothing new |
| Full | Every 15 minutes, at first and after a gap | Every page, and GitHub's own count of the list before and after |

Each page is saved in one transaction as soon as it is read, before anything is
interpreted. Both kinds send the `ETag` from the last read of that page. If a
check fails, the next one is a full read, because the failed one may have saved
only the front of the list.

Each check may run on another machine, so what one check leaves for the next is
a row in the database: the `ETag` and thread numbers of each page, the rate
limit, and whether the last check failed. The row also says that a check is
running, for at most three and a half minutes, so two never run at once. A check
gives up before that. If the row still says so afterwards, the check was cut
off, which counts as a failure. Without the row, or if it can't be read, the
next check is a full one.

A full read counts only if GitHub's count was the same before and after it, and
equals the number of different threads read. Otherwise the list moved, and the
read is repeated. This matters when a thread is marked done during the read:
the first thread of the next page moves back a page and is skipped.

One case remains. If a thread is added and another removed within the same few
seconds, the counts can agree although a thread was skipped. The next full read
finds it.

The user's rate limit is shared with their other programs. guichet postpones full reads when
less than a fifth of the hourly limit is left, and stops until the limit resets
when less than a twentieth is left. It obeys `Retry-After`, and waits longer
after each failure, up to 15 minutes.

## What is stored

Everything is in a [Cloudflare D1](https://developers.cloudflare.com/d1/)
database, including notifications from private repositories. See
[Access to the database](#access-to-the-database) for who can open it.

| Table | One row for |
| --- | --- |
| `arrivals` | Each distinct state of a thread that was seen, with GitHub's JSON unchanged |
| `threads` | Each notification thread |
| `subjects` | Each issue, pull request, discussion and so on: repository, type and number |
| `states` | Each issue, pull request and discussion: who had the last word there. See [Work items](design-work-items.md#who-is-waiting) |
| `pulls`, `pull_search`, `reviewers` | The user's open pull requests, the last search for them, and which bots review where. See [Work items](design-work-items.md#the-users-pull-requests) |
| `items`, `claims` | Each piece of work, and who works on it. See [Work items](design-work-items.md) |
| `checks` | Each check: when, what kind, how it ended and what it counted |
| `reports` | The status after the last complete full read, for the status page |
| `lists` | The last complete full read: every thread it found, in GitHub's order |
| `catcher` | What the last check left for the next one. Only one row |
| `queued_jobs`, `queue_checks`, `queue_usual`, `queue_charts`, `held_jobs` | Each public job that hasn't ended, the last check of each repository for them, how long jobs usually wait, what the charts show, and when jobs that were held began to wait for a runner. See [CI queues](builds.md#ci-queues) |
| `app_login` | Whether [the app for lookups](#the-app-for-lookups) can log in, and the user's name on GitHub. Only one row, and never a token |

Seeing the same state twice adds nothing. Two threads about the same issue
share a subject. A type guichet doesn't know, or an entry without a number, is
kept and counted as unrecognized.

D1 limits the size and number of statements and counts every row read or
written, so:

- A whole page is one JSON parameter, and three statements unpack it.
- The last list is one row and not a mark on every thread.
- Unchanged pages aren't saved again.

The result of a full read, its comparison with the list before and the new list
are saved in one transaction. The comparison can't be repeated once the old list
is replaced, so a crash in between would lose a doubt.

## How completeness is proved

`guichet status` compares two numbers that come from different places: how many
threads GitHub said it lists, and how many of the threads it listed are saved.

It says it is sure only if all of these hold:

1. The last complete full read is recent, and everything it listed is saved.
2. The last successful check is recent.
3. Every gap is covered, and no known thread was removed from the list around
   it.

A **gap** is any time longer than five minutes between two successful checks,
whether the Worker was stopped or the network, GitHub or the database was down.
While the database is down, guichet doesn't read from GitHub, because it couldn't
save the answer. Gaps
are worked out from the `checks` table and not reported by the code that
failed, so a crash can't hide one. A gap runs from the start of one check to the
start of the next, because that is the time between two looks at the front of the
list. It is covered if the next full read reached back to before it began. The
proof is that the list still ends with unchanged entries from the last full read
before the gap. Otherwise guichet names the time it can't be
sure about, permanently.

### Threads that leave the list

A thread that is marked done disappears from GitHub's list, whether that happens
on GitHub or through another program. So a thread that isn't in the list may
still have been there earlier. guichet handles this in four ways:

- **Saved is permanent.** A thread that leaves the list stays in the database.
  `guichet status` counts it as "not listed" and never as an error.
- **While the Worker runs, there is little time to lose one.** A thread has to
  arrive and be marked done between two checks, about a minute apart.
- **Removals during a gap raise a doubt.** Old threads only drop off the end of
  the list. If a known thread is gone while an unchanged one behind it is still
  listed, something removed it. The same goes for a thread that arrived after
  the last full read. When that happens around a gap, threads that
  arrived in the gap may have been removed too, so guichet says that it isn't
  sure, permanently.
- **The second check doesn't use the list.** It searches for mentions,
  assignments and review requests, which stay on the thread when its
  notification is marked done.

What remains is a thread that arrived and was marked done within one gap, when
no other known thread was removed and nobody mentioned, assigned or asked the
user in it. Nothing left on GitHub shows this, so `guichet status` prints a
reminder next to every gap.

### What it can't see

- **Several events between two checks look like one.** GitHub keeps one entry
  per thread. The saved arrivals give the time range, so the comments in it can
  be read later.
- **A thread that arrives and is marked done between two checks** never shows
  up in a read. See [above](#threads-that-leave-the-list).
- **Anything GitHub doesn't notify about**, such as some mentions added by
  editing.

The second check below looks for threads that were done too soon. It dates a
mention by its post, so one that was added later by editing can go unnoticed. So
can an assignment or a review request that someone took back: no search finds it.

### Checking guichet itself

A test of guichet that uses its own records proves little. The acceptance test
is a separate script, `scripts/independent-check`, that shares no code with it.

A few times a day, `record` saves GitHub's whole list. It also searches for recent
mentions, assignments and review requests, which is the second check. `compare`
then asks the Worker what it saved and when, and counts, for each day, what is
missing, was saved late or couldn't be checked. All of these should be zero.
GitHub sends nothing about a repository that the user ignores, so calls there are only
counted as ignored. If GitHub doesn't say that it is ignored, they count as missing.

It also tells the Worker how many different things that were, and the names of up to 20
that are missing, such as `example/widget#7`. If anything isn't saved, guichet isn't sure
anymore, and the page and `guichet status` name it. guichet's own checks don't depend on this one, so
if it is overdue, the page and `guichet status` only say so.

It is optional. If you stop running it, run `scripts/independent-check stop ~/.config/guichet`
once, with the directory of your `config.toml`. guichet then forgets its last result, which would
otherwise stay a doubt or be overdue for good. The page follows with the next full read, as it does
for each result.

`stop` needs the `token` file. Run it before you delete that file to
[keep the token on another computer](start.md#keep-the-token-on-another-computer).

## Access to GitHub

GitHub only lets classic tokens read notifications. The `notifications` scope is
enough. It can't read code, but it could mark notifications as read, so guichet
has to make sure that it doesn't:

- `guichet-github` has one operation for it, which reads a path.
- `worker/src/host.js` sends the request, and only with `GET`. It is the
  only code that uses this token. It sends it to GitHub and doesn't follow
  redirects.

The token is a secret of the Worker. Cloudflare doesn't show it again, but code
deployed to the Worker can use it.

### The app for lookups

GitHub allows a user 5,000 requests an hour, for all their programs together. A
[GitHub App of your own](start.md#a-limit-of-its-own) has another limit of at least the same
size. With one, guichet uses it for everything that it looks up. These were tried with an
installation token without any permissions:

| Request | Whose login |
| --- | --- |
| The notification list | The user's. GitHub refuses it to apps |
| `/user`, for the user's name | The user's. guichet asks once an hour |
| Whether the user may push to a repository | The user's. An app only hears about its own permissions. guichet asks only if the user isn't the owner, and nothing else is left to do |
| Issues, pull requests, discussions, comments and reviews | The app's |
| Checks, commit statuses, workflow runs, rules and branches | The app's |
| [Whole pull requests](design-work-items.md#a-copy-for-everyone), with GraphQL | The app's. GraphQL has a limit of its own too |
| The search for the user's pull requests | The app's. Searches have a limit of their own, also with the user's login |

- **The token for lookups can only read what is public,** also where the app isn't installed. guichet asks
  for a token that can read metadata and nothing else, even if the app may do more. So it sees as much as
  the token for notifications, which can't read private repositories either. Separate repository tokens cover
  [who waits in a private repository](#private-repositories) and the
  [open issue inventory](design-work-items.md#open-inventory).
- **Its token isn't saved.** It lasts for an hour. The Worker gets one from the app's key when it
  needs one, and keeps it in memory until 5 minutes before the end. Cloudflare can remove the
  Worker from memory earlier, and then it gets another one.
- **GitHub ties an `ETag` to the token,** so after a change of tokens the first answer counts
  as new. `Last-Modified` isn't tied to it. With an app, guichet sends that instead for issues
  and pull requests, once it is 2 minutes old. Discussions don't have one. It is less exact:
  if GitHub doesn't count something as a change of the issue, guichet doesn't see it until the
  next one.
- **The two limits have separate budgets.** If one is used up, what needs the other goes on.
  Lookups run after a check, but if catching only waits for the user's limit to reset, they run
  without one. Every other wait is for lookups too, such as the one after a failed check, because
  GitHub may have trouble.
- **If the app can't log in, guichet looks at nothing** and tries again every minute. The page
  says since when, and why. It never uses the user's limit instead. Catching goes on, because it
  doesn't need the app.

`worker/src/app.js` is the only code that uses the app's key, and asks for a token with a `POST`.
GraphQL takes only `POST` too. `worker/src/host.js` sends it nothing but queries, and only with the
app's token, which couldn't change anything anyway. Without an app, everything else
is read with the user's token, and `guichet pr` and `guichet read` say that they need one.

### Private repositories

A notification about something private says that it exists, but not whether someone still waits there.
If the app [may read it](start.md#private-repositories), guichet looks, with another token than for
everything else:

- **It is for one repository,** by its ID, and can only read metadata, issues, pull requests and
  discussions. It never has more than the app, and never may write. It ends within an hour, and stays
  in memory like the other one.
- **It is for one question:** who had the last word, and is it closed? `worker/src/host.js` lets it read
  only an issue, pull request or discussion with its comments and reviews.
- **It is asked for last.** guichet first tries the token that can only read what is public. If that can read
  the item, it isn't private. Otherwise guichet asks GitHub whether the repository is private now,
  because what the notification said can be outdated.
- **No text is saved.** guichet keeps who wrote last and when, whether the user has written there, whether they
  opened it and whether it is closed. The page and `guichet inbox` say that the text is private. The
  title is from the notification, as before.
- **Nothing else sees more.** `guichet pr`, `guichet read`, the feed and Ship use the token that can only
  read what is public, and refuse what is private.

If the app has no access, the item is listed under "can't look into" with what to do about it. guichet looks
again after 6 hours, or right after GitHub sends an event about the app's installation. If it can't tell,
such as after a rate limit, the look has failed.

### Events

[Events](start.md#events) are the only thing that GitHub sends by itself, to `POST /events`. Everyone
can send something there, so guichet checks GitHub's signature first, with a secret that only the app
and the Worker have. Without a secret, it takes no events.

Guichet counts each kind of event by hour. If it is about a
pull request in a public repository, guichet also keeps its
name and number and the time, for about an hour, to know which
[copies](design-work-items.md#a-copy-for-everyone) are old. A check doesn't always name its pull
request, such as one from a fork, so for checks guichet keeps the commit too. If auto-merge was turned
on or off, guichet also [looks at that pull request](design-work-items.md#auto-merge) again soon. Catching
doesn't use events, because GitHub sends none for notifications and doesn't repeat one that failed.

Public workflow transitions also invalidate copies by commit. The latest
attempt and phase of each run expire after seven days. Published release IDs
are change hints for one hour. [Optional job samples](start.md#optional-runner-telemetry)
keep public timing and workload fields for seven days. No raw payload is saved.

### Security advisories

[Advisories that aren't published](start.md#security-advisories) are the one thing that guichet
reads with more rights. `worker/src/advisories.js` does that for `GET /advisories`, apart from
everything else:

- **It has a token of its own,** which can read metadata and security advisories, and ends within an
  hour. The app gets one for each account of each request and doesn't keep it. Lookups still use the
  one that can only read what is public.
- **Everything about them takes a key of its own.** The key opens nothing else, so an agent that runs without anyone there
  doesn't need the token, which shows everything. The token doesn't open what advisories say either.
  Without a key, the address is closed.
- **Nothing is saved or logged.** The Worker reads the advisories on GitHub for each request, and
  passes them on. It leaves out who reported them.
- **The page shows only which are open:** repository, state, severity, since when, and the link to GitHub. It
  never has the title, the text or who reported it, because whoever has the token could then read more
  than they can now. It reads them only in repositories that sent a notification about one, and only when
  someone loads the page or runs `guichet inbox`. The Worker keeps the answer in memory for 10 minutes, or
  for 2 if something couldn't be read. The permission turns this on. It takes no key.
- **An empty list means that there is nothing.** Without the permission, GitHub lists only published
  advisories and no error. So guichet checks that the token has it. What it can't read is
  in the answer, with the reason. If it could read nothing at all, the answer is an error.

## Access to the database

The database is bound to the Worker, and there is no other way in. The `guichet`
command asks the Worker, which has one address for each command.

- The token for that is made on the computer that uses it. The Worker only gets
  its SHA-256, so nothing that can be read in Cloudflare opens it.
- A [proxy](start.md#keep-the-token-on-another-computer) can keep the token on another
  computer. The command then only has a placeholder.
- guichet refuses a token file that other users can read, an address without
  HTTPS, and redirects.
- The Worker logs nothing about requests.

The key for [security advisories](#security-advisories) opens only those, and not the database.

The token shows the status, who works on what, and [what is on the page](page.md), with
titles, names and the beginning of comments. That includes titles and names from private repositories, but
not the comments there. For the independent check, it shows
when each update was saved and which repository, type and number it is about. It doesn't open
the database or GitHub's JSON. All it can change is who works on what, what is done,
ignored or parked, and the result of the independent check. So it can take items off the list of who
is waiting: with a claim until that ends, with `guichet done` until someone writes again or the workflow fails again,
and with `guichet ignore` for good. It can also park any of your listed pull requests.

### The status page

The Worker shows the page only if Cloudflare Access passes it a signed-in person.
Its `workers.dev` address has no login in front, so the page is closed there, and
signing in doesn't open the database. All that the page can change is what is on
[the list of who is waiting](design-work-items.md#who-is-waiting). The Worker takes that
only from the page itself and not from a form on another site.

Whether guichet can be sure is worked out in one place, in `guichet-store`.
guichet saves the result after every complete full read, and the page shows it. A
gap always ends with a full read, so no gap is missing from the report. The page
adds what depends on the time of looking: it says that it isn't sure if the last
successful check or full read is too old, or if the report isn't from the latest
full read. What the independent check found is part of the report, so it can take
until the next full read to show.

Who is waiting, how far along pull requests are and what is being worked on is read each
time. The Worker first makes a plain list of all that the page says, and then HTML from it.
`guichet inbox` gets that list, so it can't differ from the page. These two are the only
places that show who is waiting with titles and the beginning of comments.

A small script in the page loads it again every minute and changes only what is different, so
nothing closes or moves while someone reads. An update waits until the page hasn't been
touched for some seconds, and so does the answer to a tap if something else was touched
since. If an update fails, the page stops saying that nothing was missed and says how old it
is. It also stops saying that if there was no update for two minutes. If the lists can't be
read at all, there is an error page and never an empty list.

Everything on the page is made by the Worker, and all text from GitHub is escaped. The script
comes from the Worker too. The content security policy allows no other script, and connections
and forms only to the page's own address.

### Deploying

A merge to `main` that changes the Worker's code deploys it. The deploy token is in
a GitHub environment that only `main` can use, and can edit this Worker and
nothing else. The Rust code is compiled in a step before, without the token,
because a build runs code from every dependency.

The Worker adds missing tables before it uses the database. A new version can be
live a little before the old one stops, so it can't change a table that the old one
uses in a way that breaks it.

### JavaScript and Rust

Cloudflare starts JavaScript, which passes everything on to the Rust code as
WebAssembly. The database and GitHub are lent to it as two functions that take
and return JSON. That keeps the border small, and the Rust code can be tested
without Cloudflare: with SQLite in memory and a made-up GitHub.

`mise run test-worker` tests all of it together: the real Worker with a local D1
database and a server that behaves like GitHub's list.

## Crates

| Crate | What it holds |
| --- | --- |
| `guichet` | The command |
| `guichet-worker` | Deciding what to read and when, and the border to JavaScript |
| `guichet-core` | Types the others share |
| `guichet-github` | Reading from GitHub |
| `guichet-store` | The database, and whether it can be complete |

`guichet-github` and `guichet-store` don't depend on each other.
