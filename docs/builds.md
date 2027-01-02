# Builds and CI queues

**Builds** shows which GitHub Actions jobs wait for a runner, and builds that other tools report.

## CI queues

Open **Builds** or run `guichet queues` to see the jobs of your public repositories that wait
or run, grouped by the runner that they ask for:

```text
large  2 waiting, 1 running, longest wait 1h 20m, usually 9s
  waiting 1h 20m  example/widget  perf / count  main
    https://github.com/example/widget/actions/runs/1/job/1
```

- **The groups** come from the labels in `runs-on`. `self-hosted` is left out if there are
  others, and so is what follows a `;` in a label.
- **Usually** is the median wait of the latest 1,000 jobs that ended within seven days. It needs
  at least five for that runner. The time that a job waited for an approval or for another run
  doesn't count, and if guichet doesn't know when that ended, neither does the job. A wait is
  highlighted if it is over five minutes and five times as long.
- **Waiting for another run or job** lists what a `concurrency` setting holds back. Runs without
  jobs there are as of the last check.
- Jobs that wait for an approval aren't here. See [Deployments to approve](page.md#deployments-to-approve).

The page also has two charts for each kind of runner:

- **The last 24 hours:** how many jobs waited and ran, on average in each half hour. The last
  point is now. Point at the chart, tap it or use the arrow keys to read the numbers.
- **Waits over 7 days:** the median wait, and the wait that the slowest 5% of the jobs reached or
  exceeded, for the jobs that ended in each 24 hours. With fewer than 20 jobs that is the slowest one.

They are worked out every half hour from the jobs that GitHub reported. Waits are counted as in
**Usually**. The time before the first job is left empty. If events were missing later, the charts are too low there. Kinds of runners
without a job now, but with one in the last week, are listed below the others. Only the 100 kinds
with the most jobs have charts, and the page says how many more there are.

This needs [guichet's GitHub App](start.md#a-limit-of-its-own) with **Actions** set to
**Read-only**. Subscribe it to **Workflow job** under [Events](start.md#events). The list comes
from these events. guichet also compares it with GitHub, in case one got lost: every five minutes
where there are jobs, and every hour where there was one in the last week. Jobs that began before
you turned the events on can be missing.

If a repository couldn't be read or a check is late, the list says so, because jobs can be
missing or may have ended. guichet can't tell whether a runner is offline.

`guichet queues --json` has the same for scripts. Check `configured`, `events`, `behind`,
`problems` and `truncated` before you conclude that nothing waits. Job names, branches and labels
are untrusted text.

## Report builds from another tool

**Builds** and `guichet builds` also show the latest 100 attempts from
all providers. The dashboard listens for updates and checks every 30 seconds while visible.
Filter by repository, provider, task or state. Use `guichet builds --json`
for automation. The CLI token can also read `GET /integrations/v1/builds`.
The response contains `rows` and a `truncated` flag. Each row has the
`provider`, the latest `build`, `first_seen` and `updated` in Unix seconds,
and `stale`. A queued or running build is stale after two minutes without
a newer snapshot. Check the provider before restarting it.

### Register a provider

Choose a unique name and a random write-only key. Put its lowercase SHA-256
digest, computed without a trailing newline, in the Worker secret
`INTEGRATIONS`. Keep the key in the reporting system.

```json
[{"name":"forge","capabilities":["builds"],"sha256":"<64 hex digits>"}]
```

The secret holds one JSON array of all integrations. Updating the secret
replaces its entire value. To add another provider, append its object to
the existing array and submit the full array. Keep earlier entries so
those providers can continue reporting.

Names begin with a lowercase letter and contain up to 48 characters in total.
Use lowercase letters, digits or hyphens. Use unique names and credentials across all providers.
A key can publish builds for any repository within its own namespace. It
cannot read reports, approve work or change GitHub. Use separate credentials
for independently trusted systems.

An entry can also declare `work` to [report incidents](start.md#report-incidents-from-another-tool)
with the same delay and routing options as `WORK_PROVIDERS`. Existing
`WORK_PROVIDERS` entries retain only the work capability. Invalid or
duplicate entries disable provider writes until configuration is fixed.

### Publish a snapshot

Send JSON by HTTPS to `POST /integrations/v1/builds` with
`Authorization: Bearer <key>`, `X-Guichet-Provider: forge` and a known
content length up to 8192 bytes. Use only public metadata and stable HTTPS
links. Avoid signed URLs, credentials and log contents. Guichet stores the
links. Readers fetch logs and artifacts directly from the provider.

For example, set `GUICHET_URL` to the Worker HTTPS origin,
`GUICHET_PROVIDER` to `forge`, and `GUICHET_PROVIDER_TOKEN` through your
secret manager. Run this from a Guichet checkout with Node 24.

```sh
node examples/report-build.mjs <<'JSON'
{
  "id": "run-42/1",
  "seq": 1,
  "repo": "example/widget",
  "task": "test",
  "state": "running",
  "item": 17,
  "summary": "Testing on Linux",
  "url": "https://ci.example.org/runs/42",
  "logs": "https://ci.example.org/runs/42/logs",
  "artifacts": [{"name": "Results", "url": "https://ci.example.org/runs/42/results"}]
}
JSON
```

The first five fields are required. Keep `repo` and `task` fixed for each
provider and ID. Use a fresh ID for each attempt. IDs start with an ASCII
letter or digit and may include letters, digits, dots, underscores, hyphens
and slashes up to 128 characters. Repository names use `owner/name`.
Each component is 1 to 80 ASCII letters, digits, dots, underscores or hyphens.
The optional positive `item` is an issue or pull request number in that
repository and must be a safe JavaScript integer.

Use nonblank, single-line text without control or formatting characters.
The limits are 80 UTF-16 code units for task and artifact names, 240 for the
summary and 1024 for each URL. HTTPS URLs must omit whitespace, backslashes
and embedded credentials. Include up to eight artifacts.

Send the full snapshot again with a larger `seq` for each change or heartbeat.
Use integers from 1 to 4294967295. For long builds, report every 30 seconds.
Finish with `succeeded`, `failed`, `cancelled` or `infrastructure_error`.
For example, change the sample to sequence 2 and state `succeeded`.
A provider can also send just a final snapshot. The only active states are
`queued` and `running`. A terminal result is final.

A 200 acknowledges a snapshot or an identical retry of the latest one.
Retry a lost response with the same body. A 409 means stale or conflicting
data. Check the payload for 400, credentials for 401 and run scope for 403.

### GitHub Actions OIDC

For a trusted push or manually dispatched workflow, add a builds-only entry
instead of storing a provider key in CI. Use a distinct audience per provider
and deployment. Pin the numeric repository ID and exact workflow file and
branch. Only allow workflows whose code and inputs you trust.

Create the Worker secret `INTEGRATIONS` with the array below if it is unset.
Otherwise append the object to the existing `INTEGRATIONS` array and save
the complete array, preserving every earlier entry. Leave `WORK_PROVIDERS`
unchanged. OIDC entries support only `builds` and must omit `sha256`.

```json
[{
  "name": "actions",
  "capabilities": ["builds"],
  "oidc": {
    "repository": "example/widget",
    "repository_id": "123",
    "workflow_ref": "example/widget/.github/workflows/check.yml@refs/heads/main",
    "audience": "https://guichet.example.org/builds/actions"
  }
}]
```

Grant the reporting job `id-token: write`. Request a fresh
[GitHub Actions ID token](https://docs.github.com/en/actions/reference/security/oidc)
for the configured audience and use it as the bearer value. Use the signed
run and attempt numbers followed by a distinct job suffix. Include a matrix
identifier in that suffix when needed. For example, in a JavaScript action
using the Actions toolkit, the following code reports a successful job.

```js
const token = await core.getIDToken("https://guichet.example.org/builds/actions");
const { GITHUB_RUN_ID, GITHUB_RUN_ATTEMPT, GITHUB_REPOSITORY, GITHUB_JOB } = process.env;
const response = await fetch("https://guichet.example.org/integrations/v1/builds", {
  method: "POST", redirect: "error",
  headers: { authorization: "Bearer " + token, "x-guichet-provider": "actions",
    "content-type": "application/json" },
  body: JSON.stringify({
    id: [GITHUB_RUN_ID, GITHUB_RUN_ATTEMPT, GITHUB_JOB].join("/"),
    repo: GITHUB_REPOSITORY, task: GITHUB_JOB, state: "succeeded", seq: 1,
    url: "https://github.com/" + GITHUB_REPOSITORY + "/actions/runs/" + GITHUB_RUN_ID
  })
});
if (!response.ok) throw Error("Report rejected (HTTP " + response.status + ")");
```

### Entrepôt

A wrapper around `entrepot` can use the same contract. Give it a separate
builds-only entry named `entrepot`. Allocate an attempt ID before starting
the command and increase the sequence on each report. Map submission,
snapshotting and waits for capacity to `queued`. Put queue counts in the
summary. Report `running` during execution. Distinguish a command failure
from an infrastructure error where no command result is available. Omit
machine names, environment variables, private paths and command output.
