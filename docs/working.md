---
description: How agents claim an issue, pull request or discussion with guichet start, so that two don't do the same work.
---

# Working on something

Claim an issue, pull request or discussion before working on it, so that two
agents don't do the same work:

```bash
guichet start https://github.com/example/widget/issues/7
guichet list    # what is being worked on, and by whom
guichet stop https://github.com/example/widget/issues/7
```

`guichet start` exits with 1 if someone else has it, and `guichet stop` only ends
your own claim. None of this changes anything on GitHub.

Sessions of Claude Code and Codex are recognized. Anyone else uses `--agent NAME`,
and `stop --force`, because guichet can't tell two of the same name apart.

Closing the issue, pull request or discussion ends the claim too. guichet sees that within
about 30 minutes, or within a minute or two with [events](start.md#events).

A claim also ends by itself a day after its work is finished: you, or an agent with your account, have answered there,
and every pull request linked in the answer is merged or closed. The day begins again when someone
writes. [Work items](design-work-items.md#when-work-is-finished) has the details. If there is
more to do after an answer, run `guichet start` again, so that the claim stays. With `--agent NAME`, run
`stop --force` for your own claim first.

## Link it in the pull request

After you claim an issue or a discussion, `guichet start` prints the line that links it, ready
to copy into the description of your pull request:

```
Started example/widget#7. It is yours: https://github.com/example/widget/discussions/7
When you open a pull request that resolves it:
  - put this on its own line in the description (`Refs` instead of `Fixes` if it does only a part):
    Fixes https://github.com/example/widget/discussions/7
  - then reply there with a link to the pull request
```

For an issue, it leaves out the reply, because GitHub shows a linked pull request there by itself.

GitHub closes an issue when a pull request with `Fixes` is merged into the default branch, unless
the repository has turned that off. It never does that for a discussion: someone has to close it, or
an action in the repository that reads the line.

If the line is missing, [`guichet wait`](pull-requests.md#a-missing-link) says so.

## If the other work has stopped

Take it over with `start --take`, or end the claim with `stop --force`.
[Age alone doesn't end a claim](design-work-items.md#claims), because guichet can't see whether
a session still runs.

## Let agents do it

To make agents claim what you paste a link to, add this to their instructions, such as
`AGENTS.md`:

```markdown
When you are asked to work on a GitHub issue, pull request or
discussion, run `guichet start <link>` first. If it says that the
item is taken, stop and tell me who has it. If the command fails for
another reason, say so and go on. Run `guichet stop <link>` when the
work is finished or given up.
```

### Codex

Codex runs commands in a sandbox without a network, so there `guichet` can't reach
the Worker. This rule in `~/.codex/rules/guichet.rules` lets it out:

```python
prefix_rule(pattern = ["guichet", ["start", "stop", "list", "pr", "status"]], decision = "allow")
```

## Follow a public workflow run

Once you have the run URL, use [guichet run](cli/run.md) to read its latest
attempt. This also works for a release workflow without a pull request.

```bash
guichet run https://github.com/example/widget/actions/runs/42
guichet run https://github.com/example/widget/actions/runs/42 --wait --release v1.2.3
guichet run https://github.com/example/widget/actions/runs/42 --wait --attempt 2 --timeout 2h
```

With `--wait` the command prints changes as the run starts, queues and runs.
It stops at `waiting`, `action_required` or `completed`. A wait can be a timer
or a protection rule. When reviewers are listed, the link goes to GitHub.
An exact match on the configured deployment site gives a direct approval link.
Check who may approve there. Run the command again after approval.

The command exits with 0 even for failure, cancellation or GitHub's `timed_out`.
Read the conclusion. An unreadable run or a local timeout (30 minutes by
default) exits with 1. For a rerun use the next attempt number so that the
previous conclusion cannot end the wait. `--json` prints one object per change.

`--release TAG` checks the public GitHub Release independently. Only a matching
non-draft release with a publication time confirms publication. It could have
been published by another run. A workflow can succeed without publishing, or
fail after publication. The command ends on the workflow state even if the
release is still unconfirmed. Check again later if needed.

The Worker uses the existing GitHub App and shares each run and each tag
lookup for 30 seconds, even after completion. It cannot start, approve, cancel
or rerun workflows.
