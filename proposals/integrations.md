# Connecting your own tools to guichet

**Proposal.** The interfaces below are for discussion. They aren't available yet.

An agent is waiting for a build on `example/widget#7`. You can see its place in
the queue. Later, a release needs your approval. It appears in Inbox with a link
to the right release. You should be able to get both with your own build and
release tools, without changing or redeploying guichet.

## What each tool does

| Role | Example | What it can do |
| --- | --- | --- |
| Source | GitHub | Introduce work, such as an issue that needs an answer |
| Provider | A build runner or release site | Report what is happening to work guichet can identify |
| Consumer | A script for a coding agent | Read what changed and decide whether to notify a session |

Start with **providers**. GitHub stays the source of [work items](../docs/design-work-items.md).
guichet identifies the work, tracks who owns it and decides what needs you.
Providers run elsewhere and speak HTTP and JSON. Communiqué, Entrepôt and a
script you write would all use the same public interfaces.

## Connect a provider

In Settings, the owner gives the provider a name, selects public repositories
by ID and chooses one purpose, either release approvals or builds. guichet
assigns the connection an ID. Rotating a key preserves its reports. Disabling
the connection stops delivery and removes its reports from the active lists.

- For approvals, the owner sets a public HTTPS endpoint and a read-only key from
  the provider. guichet sends that key only to that endpoint, rejects private
  network destinations and follows no redirects.
- For builds, guichet issues a key that can only report builds for that connection.
  It grants no read access.

The owner also chooses which HTTPS origins to allow for links. Approval
connections start with the endpoint's origin. Build connections start with
none. For example, allow `https://builds.example.org` to link to the run below.

Discard a malformed, non-HTTPS or credential-bearing `url` and flag the report.
Keep a valid optional URL with its report. Check its exact origin on each read.
If blocked, omit the URL from both page and CLI and show a warning. Adding or
removing an origin takes effect on the next read, even for a finished build.
No retry is needed. guichet never fetches a report link or sends it credentials.

Use HTTPS and bearer authentication in both directions. Never share GitHub or
guichet CLI credentials with a provider. Keep secrets out of reports, links and logs.
Only accept public metadata. Check repository IDs against the installation's
public catalog and the connection's scope before storing or displaying reports.
Stop showing them if access changes.

Bound request time, bytes, report count and write rate per connection so a slow
or busy tool can't hold up [notification checks](../docs/design-catching.md).

## A release site lists what waits

On each scheduled check, guichet would `GET` the configured endpoint once.
The site returns a snapshot for the whole connection.

```json
{
  "version": 1,
  "complete": true,
  "waiting": [
    {
      "id": "release-17",
      "repo_id": 42,
      "run_id": 813,
      "attempt": 2,
      "url": "https://releases.example.org/release/17"
    }
  ]
}
```

The site knows which releases need you. guichet checks the run on GitHub,
including when another job is still running. Link directly to the release only
when exactly one approval matches the repository, run and current attempt.
Never infer the run from the URL. If the match is uncertain or the link is
unavailable, offer **Look** on the verified run. Sign-in and approval stay on
the release site.

Only a valid, complete response from the latest poll can replace that provider's
list. An empty list then clears its waits. If a poll fails, is overdue or returns
incomplete or invalid data, keep the last good answer with a warning and disable
direct approval links. A missing release says nothing about other providers or
GitHub's own deployment reviews.

## A build runner sends progress

A script would `POST /integrations/v1/builds` as a build changes. Each message
describes one build in full, so it can recover from a missed update.

```json
{
  "id": "build-482",
  "attempt": 2,
  "seq": 3,
  "repo_id": 42,
  "item": 7,
  "task": "Integration tests",
  "state": "queued",
  "ahead": 2,
  "url": "https://builds.example.org/runs/482"
}
```

Here `item` is the GitHub number in that repository. Attach the build to the
item even if its claim changes hands. Reject an unknown item without creating
work or a claim. A build on a dirty worktree is no proof that a commit passed CI.

- The key identifies the connection. Within it, `id` stays bound to one build
  and item. Each rerun keeps the ID and increments `attempt`, starting at 1.
  Only the highest attempt appears on the page and in `guichet inbox --json`.
  Ignore earlier attempts regardless of their sequence numbers or arrival order.
- Within an attempt, `seq` starts at 1 and increases with each update. The first
  report received may already be final. Ignore older updates and acknowledge
  identical retries without refreshing the clock. Reject conflicting reuse of
  the current sequence number. A finished attempt stays finished.
- While `queued` or `running`, send a higher sequence number at least once a minute.
  After three minutes without one, show **Stale** until a new update arrives.
  The final states are `succeeded`, `failed`, `cancelled` and `infrastructure_error`.
  A machine going away doesn't mean the tests failed.

## What the user sees

Inbox lists approvals that need the user. The Agents view shows progress beside
the claimed item. `guichet inbox --json` carries the same provider, subject, state,
last update and optional link as the page. guichet supplies the layout and
action labels. Display provider text as untrusted plain text. Providers can't
supply scripts, transfer claims, mark work done or change merge readiness.

Show the last successful poll or report and any problem per connection in
`guichet status` and on the page. Count unknown report types and retain bounded,
safe metadata for inspection. If a poll is overdue or failed, say what may be
missing. A push-only runner can tell us about known builds but can't prove we
heard about every build. Keep both separate from GitHub notification coverage.

## How we'd try it

1. Have Communiqué expose the run and attempt explicitly. Keep the
   [existing release site](../docs/page.md#link-to-your-site-for-deployments)
   working while switching one connection at a time. Compare the two lists
   without showing duplicate approvals.
2. Have an Entrepôt adapter report build progress. If attempt 2 fails and a
   success for attempt 1 arrives later, the page and CLI must still show the
   failure of attempt 2. Keep historical runner timings separate from live progress.
3. Give someone the protocol and a key for a test repository. Can they show a
   build from a Python script, retry an update and see it go stale, without
   installing an SDK or changing guichet? Reuse the build ID on a second
   connection and verify that the first build is untouched.

Before calling v1 stable, use these trials to settle limits, retention and
retry responses.

## What can wait

Give consumers a separate, read-only key scoped to selected public items.
Start with a local script that reads change hints, refreshes the item and
rechecks ownership before notifying a live session. If a hint is missed, a
periodic refresh should catch it. A change never authorizes starting work.

Adding a second source needs a separate design for identity, claims and
coverage. A provider can already help with an issue without having to decide
whether two trackers describe the same work.
