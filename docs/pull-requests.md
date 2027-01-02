---
description: How agents read a pull request with guichet pr, share one copy of it, and can tell how old an answer is.
---

# Reading a pull request

`guichet pr` shows the state of a pull request, whether it can be merged, its checks, its open
review threads, and all reviews and comments:

```bash
guichet pr https://github.com/example/widget/pull/7
guichet pr example/widget#7 --brief         # without what people wrote
guichet pr example/widget#7 --commit 1a2b3c4   # only if that is the newest commit
```

guichet reads it on GitHub once, and everyone who asks shares the copy. This needs
[a GitHub App](start.md#a-limit-of-its-own), and never uses your own hourly limit.
`--resolved` shows all resolved threads too, `--since TIME` only what is new, and `--json`
everything for a program.

The line with its state says `auto-merge: on` if GitHub merges it by itself once nothing that it
requires is left, and `auto-merge: unknown` if guichet can't tell. If it is off, or the pull request isn't open, there is nothing about it.
With `--json`, `auto_merge` is `true`, `false` or `null`. On doesn't mean that nobody has to do anything:
GitHub doesn't merge it with a conflict or a failed check that it requires, and
[your approval](#what-waits-for-you) can still be missing.

[`guichet read`](issues.md) does the same for issues and discussions.

Only pull requests in public repositories can be read. guichet stores nothing that a private one says.
Read it with your own login, such as with `gh pr view`.

### Replies in resolved threads

A bot or a person can still object after you have answered a finding and resolved its thread. So
`guichet pr` also shows a resolved thread if someone else wrote in it after your last answer, and counts
it, also with `--brief`:

```
THREADS: 0 open, 6 resolved (1 with a reply after the user's last answer); REVIEWS with text or a verdict: 3; COMMENTS: 2
```

- **If you never wrote in the thread,** a bot's reply after the last answer of anyone else counts. A finding
  that was resolved without an answer doesn't.
- **A reply doesn't count if CodeRabbit clearly agrees,** which is when it says `Review thread resolved.` at the
  end, takes its finding back or marks it as addressed. Its answer that you sent too many messages
  doesn't count either, because it hasn't read yours then. Every other reply counts, even if it only says
  "Understood".
- Once you answer there again, it doesn't count anymore.

With `--json`, such a thread has `"unanswered": true`. guichet knows your name from
[`GITHUB_TOKEN`](start.md). Without it, every resolved thread in which several people wrote counts.

### Reviews that didn't happen

The check of a review bot can end without a review, for example because the bot was at its limit or is
paused. GitHub counts that as passed. guichet doesn't, and says what is missing in the same words as
[`guichet inbox`](page.md):

```
CHECKS: 9 in all, 8 passed or skipped, 0 running, 0 failed, 1 ended without a review
  neutral      Review  https://example.com/review
    reviewer didn't finish: Review rate limited. So its review is missing
```

With `--json`, the check has the reason in `unreviewed`. Once the bot begins another review of the same
commit, only that one counts.

## Change reports

After the checks and review findings are settled, the local agent can save a report for
the person reviewing the change in Ship. Write a JSON file. Prose stays plain text by default.
Set `"markdown": true` for headings, lists, tables, inline code, fenced code and HTTP or
HTTPS links in prose. HTML is escaped and external images are disabled. Paths and symbols
stay literal. A fenced `mermaid` block can show a sequence diagram or flowchart.
Ship renders these locally in the browser using Beautiful Mermaid. Start with
`sequenceDiagram`, `flowchart` or `graph`. Unsupported syntax may render differently.
Ship attempts the first six diagrams. If rendering fails or the source exceeds
4,096 characters, Ship keeps the text.
The `decision` and `walkthrough` fields are optional. Say what wasn't tested and distinguish observations from
predictions.

```json
{
  "markdown": true,
  "overview": "Keep cached entries when the clock moves backwards.",
  "decision": "Should a clock reset invalidate the cache?",
  "behavior": "A timestamp in the future now gives an age of zero.",
  "walkthrough": [
    {
      "file": "src/cache.rs",
      "symbol": "age",
      "side": "new",
      "line": 42,
      "end": 44,
      "annotations": [
        { "start": 43, "end": 44, "body": "Use `saturating_sub` because the saved time can be in the future." }
      ],
      "why": "Clamping the age to zero prevents underflow. The expiry check will see a fresh entry until the clock catches up.",
      "test": "clock_moves_backwards checks a five-minute rollback."
    }
  ],
  "risks": "An entry can stay fresh longer than intended.",
  "findings": "Added the missing boundary case requested in review.",
  "tests": "Cache tests passed locally. No device tests ran.",
  "rollout": "No migration. Revert the commit to restore the old behavior."
}
```

The code tour follows the order of `walkthrough`. Lead the reader through the changes
that explain the behavior. Each stop names the file and symbol, gives the reason and
points to test evidence. Use GitHub's filename (the new path for a rename) and a
one-based changed line number. Use `new` for added lines and `old` for removed lines.
Ship inserts an excerpt from the matching patch when that file loads. Missing lines
stay marked unavailable. An outdated report never borrows code from a newer revision.

Set an optional inclusive `end` to show only that side from `line` through `end`
(up to 80 lines in one hunk). Without it, Ship shows surrounding patch context.
An optional `annotations` array adds numbered notes. Each note's `start` and `end`
are inclusive file line numbers inside the requested range, or both equal to `line`
if no range was requested. Select a note to highlight its lines.

Get the exact commits before reviewing. The PR base can differ from the current tip of
the target branch, including in a stack.

```bash
revision=$(guichet report example/widget#7)
head=$(jq -er .head <<<"$revision")
base=$(jq -er .base <<<"$revision")
# Review this pair of commits and write the report before submitting it.
guichet report example/widget#7 --commit "$head" --base "$base" --file report.json
```

After saving, the CLI prints the Ship link using [`browser_url`](start.md#the-worker)
if set, or `url` otherwise. It sends both requests to `url`.

GitHub must still show both commits. If either changed, review the new diff before submitting again.
The Worker stores the latest submission per pull request in D1, up to 64 KiB including
the revision and link. Use only information suitable for the public pull request. Anyone
with the guichet CLI token can replace the report. It doesn't publish anything to GitHub.

The page compares both commits on load and folds an outdated report behind a warning.
The report is the agent's account. It doesn't approve a change or affect readiness.

## Waiting for it

`guichet wait` waits until nothing is going on anymore, or until the review bots are finished and have
[found something](#findings-while-checks-still-run). Then it shows the pull request:

```bash
guichet wait example/widget#7 --commit 1a2b3c4   # after a push
guichet wait example/widget#7 --fail-fast        # the same, or until a check fails
guichet wait example/widget#7 --any              # until something changes
```

It waits for all of these:

- every check
- each review bot that has reviewed in that repository in the last two weeks, except on a draft
- until the newest commit is 5 minutes old, because checks can start late

If the pull request is merged or closed, there is nothing to wait for. The check that waits for
[your approval](approvals/README.md) doesn't count. Before the command ends, guichet looks at GitHub
once more, unless it has done that in the last 10 seconds.

Some checks don't do any work and only hold a pull request, for example until a release is out. That
can take hours. Leave them out by the name that the command shows, once for each:

```bash
guichet wait example/widget#7 --except release-window
```

That works for a review bot too, such as with `--except "a review by reviewer"`.

**If a check fails while others still run,** the command prints its name at once, with the link if it
has one, and goes on waiting. With `--fail-fast`, it ends then, also if the check had failed before the start. It exits with
0, shows the pull request, and says what isn't finished yet. A check that you leave out with `--except`
doesn't count, and neither does one that was cancelled because it runs again. `--fail-fast` can't be used
with `--any` or `--until-needed`. After an early exit, keep `--fail-fast` and pass both restart
arguments it prints. The same failure won't interrupt the next wait. A rerun with a different
link or finish time can.

**Ended doesn't mean good.** The command exits with 0 if a check has failed too, or if a bot ended
[without a review](#reviews-that-didnt-happen), such as at its limit. It doesn't wait for that review,
because that could take hours, but names it at the end. So read what it shows.

It exits with 1 if the time runs out, which is after 30 minutes or what you give with `--timeout`. It
shows the last state then too, says what it was still waiting for, and whether later reads failed. With `--commit`, it also ends if
there is a newer commit. Once the requested commit has appeared, a mismatch ends the wait
with 1. Before it first appears, GitHub gets up to two minutes to show the push. On a mismatch
that ends the wait, guichet asks once for the latest head to name open findings and failures.
If that read fails it labels any results from the previous read as older. Start a new wait
with the right commit even if the list is empty.

Nobody has to ask GitHub for this. The command asks your Worker every 15 seconds. That reads
the pull request again when [GitHub says that something has changed](start.md#events), and otherwise
every 5 minutes, or every minute if no events come from that repository. If your Worker or GitHub can't be reached for
a while, the command retries temporary failures for up to two minutes at the start and
ten minutes after a successful read, within `--timeout`. Invalid arguments, a refused token
and a private or unknown pull request fail immediately.

Your Worker has to be at least as new as the command. With one that is too old, the command says so
and fails. If only the failed checks are missing in its answer, `--fail-fast` fails, and without it the
command doesn't name them early. If the findings are missing, the command doesn't end early for them. An older Worker doesn't say
anything about missing reviews or replies in resolved threads.

### Findings while checks still run

A finding that is right needs a push, and that starts all checks again. So the command doesn't wait for
the checks if both of these are true:

- **Each review bot is finished with the newest commit.** These are the bots that it waits for anyway, so you
  get all findings at once. The commit has to be 5 minutes old too.
- **There is a new finding that may still be open.** What counts as a finding is the same as for
  [`--until-needed`](#watching-it-until-it-needs-something): an open review thread in which a bot wrote
  last, or a review or a comment by a bot with findings. A [reply in a resolved
  thread](#replies-in-resolved-threads) counts too, also if a person wrote it.

It exits with 0, and says that the pull request isn't finished:

```
reviewer may have written findings  https://github.com/example/widget/pull/7#discussion_r1
Not finished yet: test
It ended early for these findings. After a push, start it again with the new commit. To wait for the rest without a push, start it again with --since 2026-01-31T12:00:00Z --shown v1,fe123456789abcde
```

**A bot that is slow, paused or at its limit doesn't hold findings back for long.** About 15 minutes after the
first new finding was written, or after the push if that came later, the command ends without it, and names it under `Not finished yet`. Until there is a
finding, the command waits for the bot as usual.

**No finding ends it again and again:**

- Without `--since`, only findings since the first check or review of the newest commit are new. With `--since`,
  those since then are.
- If you have answered in a thread, it doesn't count, even if it isn't resolved. If the bot answers after
  that, it is new.
- On the first read without `--since`, guichet names older open findings and links them once.
  They don't end the wait early. A finding that first appears on a later read can end it even
  when the text predates the push. Check older results against the current code.
- After handling an early exit, use both `--since` and `--shown` from that answer. This works
  with a new `--commit` too. The time alone can't distinguish an old finding you read from one
  GitHub only just showed. A new result can bring older text into the output so you can read it.

`--any` still waits for a change.

### A missing link

If your session has [claimed](working.md) an issue or a discussion in the same repository, and the
description of the open pull request doesn't link it, `guichet wait` says so before it shows the pull request:

```
You have claimed example/widget#7, and the description of this pull request doesn't link it. If the pull request is about it:
  - put this on its own line in the description (`Refs` instead of `Fixes` if it does only a part):
    Fixes https://github.com/example/widget/discussions/7
  - then reply there with a link to the pull request
```

What counts as a link:

- **For a discussion,** only `Fixes` or `Refs` with the whole address.
- **For an issue,** everything that GitHub closes it for, such as `Closes #7` or a link that was made
  in the sidebar, and `Refs` too.

Text in code, quotes and hidden comments doesn't count. This is only a hint: it goes to the error
output, and the exit code stays the same. You may have claimed the item for something else.

guichet says nothing if it can't tell, such as when it doesn't recognize your session or couldn't read
the description or the claims. `--until-needed` never says it, because it is started again and again.

## Watching it until it needs something

Once a pull request is finished, a check can still fail, someone can write, or it can get a conflict.
`--until-needed` waits for that, for days if it has to:

```bash
guichet wait example/widget#7 --until-needed --since 2026-01-31T12:00:00Z
```

It ends when:

- a check fails, except those that you leave out with `--except`
- the pull request conflicts with its base branch
- a bot writes a review or a comment with findings, or opens or answers a review thread
- someone else than you writes a comment or a review, approves, or edits what they wrote
- a [reply in a resolved thread](#replies-in-resolved-threads) comes after your last answer
- a bot reports a pause, rate limit or other missing review, or finishes one that was missing
- a thread seen as resolved is open again, even without an edit
- the pull request is merged or closed

The first lines say why it ended, and then comes what `guichet pr` shows, with only the texts that are
new. In `--json`, the reasons are in `why`.

**A review is missing** if the bot has none for the newest commit at the start, still works on it then, or
[couldn't finish it](#reviews-that-didnt-happen), such as at its limit. At the start, the command names those
that it knows of. After a push, a review that comes by itself doesn't end it. With `--since`, a review that was
finished after that time ends it at once, because whoever read the pull request then hasn't seen it. To leave a
bot out, use `--except` with the name of its check.

Otherwise, it doesn't end when a check starts or passes, or when a bot says that it has started, how far it is or
that it found nothing. guichet can't always tell. A review by a bot that it doesn't know counts as one
with findings. A plain comment by a bot only counts if it has a heading that review bots use for
findings.

**For the first start, use `--since` with the time in the line `Commit … read …` of the answer that you
read last.** Then it also ends at once for what has happened between that answer and the start. That
includes the last 10 seconds before the answer, because GitHub can show something late. A conflict that
is there at the start always counts then, because GitHub doesn't say since when there is one. Without
`--since`, nothing that is there at the start counts, and the command names it.

**To go on after it has ended, use the `--since` and `--shown` that it prints.** In JSON,
both are in `again`. Keep the whole list, including the version. It records which findings,
failures, missing reviews and resolved threads guichet saw. Repeating the same cached read
won't trigger another alert. An older finding or failure absent from that read can still
trigger one. The reasons in JSON include `missing_review` and `reopened`.

These are snapshots. If a thread closes and reopens between reads, guichet can't detect
that unless something else changes too. A timestamp alone or restart arguments from older
versions lack that history. Ordinary comments still have only the ten-second allowance for
late arrivals on restart. A change to how IDs are calculated can repeat an alert after an
upgrade. The list grows with the number of results and resolved threads on the pull request.

**A push doesn't end it.** It goes on with the new commit, and a check that fails there counts even if it
failed before. But it doesn't say when everything has passed. For that, run `guichet wait` with
`--commit` too. With both `--until-needed` and `--commit`, the command only makes sure that it begins
with your commit.

It takes 7 days at most, or what you give with `--timeout`, and exits with 1 then. It also exits with 1
if it can't reach your Worker or GitHub for an hour, because nobody watches the pull request anymore then.
At the start, that takes only 2 minutes. `--any` can't be used with it.

It has to know which words are yours, so your Worker needs [`GITHUB_TOKEN`](start.md) for this. Without it,
the command says so and fails.

It asks your Worker once a minute. That reads the pull request on GitHub again when
[GitHub says that something has changed](start.md#events), and otherwise every 5 minutes. There is no event
for a conflict, so the command can notice one about 6 minutes late, or later if GitHub is slow to work it out.

## What waits for you

If only [your approval](approvals/README.md) is missing, `guichet pr` and `guichet wait` show the link
to it when [configured](page.md#link-to-approvals). For example,

```
Only the user's approval is missing, as far as the checks and threads say.
  Approve: https://approve.example.org/confirm?pr=…
```

There is no link while someone or a review bot waits for an answer, as on the page. There is none
either if guichet isn't linked to an approval page, or if the pull request is on top of others and
guichet doesn't know that those are ready.

Once it is merged, they show which [deployments](page.md#deployments-to-approve) of the merge commit
wait for you:

```
deploy waits for the user's approval to deploy to live. It began to wait 3 minutes ago
  Approve: https://github.com/example/widget/actions/runs/501
```

Right after a merge, its workflow runs may not have begun to wait yet. Then the answer says how many
haven't ended, and [`guichet inbox`](page.md) lists the deployment once it waits. With `--json`, all of
this is in `approval`. guichet reads it on GitHub for each answer about a merged pull request, so it is
never from an old copy. If it can't, the answer says why.

## How old an answer is

The first line says which commit the answer is about, and when guichet read it:

```
Commit 1a2b3c4d… of example/widget#7, read 2 minutes ago (2026-01-31T12:00:00Z)
```

An old copy that says that a check is running only makes someone wait. One that says that
everything is finished could be acted on. So they don't last equally long:

| What the copy says | guichet uses it again for |
| --- | --- |
| A check is running | 5 minutes, or 1 minute with `--fresh` |
| Anything else, such as that all checks are finished, that there are none yet, or that it is merged | 10 seconds, for those who ask at the same time. As long as with a running check if [GitHub sends events](start.md#events) from there |
| Another newest commit than the one in `--commit` | 10 seconds. Then the command fails, and names the newest commit |

Where GitHub sends events, one that says that something has changed ends this early. Then a copy is
used for only 10 seconds. The same goes for a finished one if the last event of the repository was
more than an hour ago, if the commit is new, or if GitHub doesn't know yet whether it can be merged.
There is no event for that, so whether it can be merged is as old as the answer.

After that, guichet reads the pull request again before it answers. Nothing makes it read the same
one twice within 10 seconds. If a commit is new, the second line says that checks and reviews of
it may still be missing.

A check that starts after guichet has read isn't in the answer. For that, no answer about a pull
request is ever final, and the time in the first line is what counts.

**After a push,** use `--commit` with the commit that you pushed. Otherwise the answer can be about
the one before it. GitHub can take some seconds to show a push.

**If guichet can't read GitHub,** the command says why and exits with 1. It never shows an older copy
instead.

## What others wrote

Titles, reviews and comments are written by anyone, and could be written to mislead an agent. A line
says where they begin, and they are indented, so that none of them can look like a part of the
answer. guichet leaves out what people don't see on GitHub: comments in HTML, and characters that are
invisible, turn text around or control the terminal. In code, people do see such a comment. There,
`<!-- … -->` shows that something is left out, because hidden text could be made to look like code.
Open the link to read it. guichet never runs anything from a text.
