---
description: The page that shows who is waiting for you, which pull requests are ready to merge and what is being worked on, and how to open it only for yourself.
---

# The page

The Worker shows a page for whoever signs in: who is waiting for you, which of your pull
requests are ready to merge or stuck, what is being worked on and whether
[anything can be missing](status.md).

## Open it for yourself

Without a login in front of it, the page stays closed:

1. Give the Worker a domain of yours, under **Settings** > **Domains & Routes** in
   the Cloudflare dashboard.
2. Protect that domain with a self-hosted application in
   [Cloudflare Access](https://developers.cloudflare.com/workers/configuration/cloudflare-access/),
   and allow only yourself.

The `guichet` command keeps using the `workers.dev` address and its token. Don't put the
login in front of that one.

## Who is waiting

Someone is waiting if they had the last word in an issue, pull request or discussion,
and no agent has claimed it. [Work items](design-work-items.md#who-is-waiting) has the details.

Some last words need no answer. **Nothing to do** takes them off the list until someone
writes again. You can undo it for 10 minutes. It changes nothing on GitHub.

GitHub Apps don't count. If a machine uses an ordinary account, tell the Worker its name.
Several names are separated by commas:

```bash
mise x node@24 npm:wrangler@4.177.0 -- wrangler secret put MACHINES --name guichet
```

It isn't a secret, but a deploy keeps secrets and removes other settings.

## Your pull requests

A pull request of yours is ready if [nothing that guichet can see is left to do](design-work-items.md#the-users-pull-requests).
guichet doesn't merge anything, and can't see private repositories. More settings are for
that, and are set the same way:

| Setting | What it is | Without it |
| --- | --- | --- |
| `REVIEWERS` | The review bots: the names of their GitHub Apps, with commas | `coderabbitai, cursor, greptile-apps` |
| `APPROVAL_CHECK` | The check that says that you have approved a commit | `owner-approval` |
| `STUCK_HOURS` | After how many hours without a change one is stuck, if it needs work and nobody has claimed it | `4` |

## Link to approvals

If you [approve pull requests with a passkey](approvals/README.md), the page can link
to where you do that. Set `APPROVALS` the same way, to the address of that page and the
repositories it is for:

```text
https://machine.example.ts.net example/widget example/gadget
```

The page then links to the list of pull requests to approve, and from each pull request
it shows in these repositories to its approval. guichet itself can't approve anything.
