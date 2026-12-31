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
about 30 minutes.

A claim also ends by itself a day after its work is finished: you, or an agent with your account, have answered there,
and every pull request linked in the answer is merged or closed. The day begins again when someone
writes. [Work items](design-work-items.md#when-work-is-finished) has the details. If there is
more to do after an answer, run `guichet start` again, so that the claim stays. With `--agent NAME`, run
`stop --force` for your own claim first.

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
