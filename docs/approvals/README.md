---
description: guichet-approve marks commits as approved after a passkey confirms them, for people whose agents share their GitHub account.
---

# Approving pull requests

`guichet-approve` is a separate program that marks commits as approved after a
passkey (Face ID, Touch ID or a security key with a PIN) confirms them. GitHub then
merges by itself. It is for people whose agents work with the same GitHub account as
they do: GitHub can't tell the two apart, so the approval has to come from somewhere
that agents can't reach.

This guide covers the standalone server. You can also
[self-host a single-owner approval Worker on Cloudflare](cloudflare.md).

## How it works

1. The page lists the open pull requests of the configured repositories, with the
   folders they change, their size and commit, and what CI and reviews have against them.
   What changes workflows, release setup or dependencies is apart and not ticked.
   Everything else is.
2. **Approve** asks for your passkey, which confirms exactly the commits that are ticked.
   The button says how many that are.
3. The program adds a successful check run called `owner-approval` to those commits, as a
   GitHub App. A rule on the default branch requires that check from that app, and
   auto-merge does the rest.

**Approve just this one** approves a single pull request without changing what is ticked.
Afterwards the page says what was approved, what wasn't and why, where GitHub gave no
clear answer, and what you left out.

Some can't be ticked, or are behind a line:

- What can't be read completely can't be approved, and a yellow box says why. GitHub
  lists at most 3000 files of a pull request, so a larger one has to be split.
- Those with failed or running CI, and drafts, are behind a line. They can already be
  approved one by one.
- The page reads the files of the 30 newest pull requests of each repository. Older ones
  have a link to a page of their own.

Other pages can link to `/confirm?pr=LINK&pr=LINK`, which shows only those pull requests
and what they are on top of. If a link asks for exactly one, there is nothing to tick.

It can take an approval back while a pull request is open, with a failed check run. That
includes approvals of earlier commits, which would count again if the commit came back,
and of pull requests on top.
It never merges, pushes or changes code, and the app has no permission to.

### Stacks

[Stacked pull requests](https://docs.github.com/en/pull-requests/get-started/about-stacked-prs)
go together, because a commit contains everything it was made on top of. Ticking one ticks
everything below that isn't approved yet, and unticking one unticks what is on top. If
one of them changes files that need a closer look, those on top aren't ticked either.

If GitHub's [stack auto-merge](https://docs.github.com/en/pull-requests/reference/stacked-pull-requests#auto-merge) is unavailable, someone has to merge an approved stack.
Let the agent that made it do that, with the number of the highest approved pull
request. This merges it and everything below at once, or nothing:

```bash
gh stack merge NUMBER --yes --squash
```

Approve and merge the whole stack if you can. If only the lower part is merged, GitHub
rebases the rest. That makes new commits, which need a new approval.

Pull requests that go into each other's branches only count as a stack if GitHub knows
it. `gh stack link NUMBER NUMBER`, the lowest one first, turns them into one.

## What protects an approval

- **The passkey confirms one list.** The challenge is random, works once and for two
  minutes, and belongs on the server to the exact repositories, numbers and commits.
  The passkey has to verify you, on this page's address.
- **An approval belongs to one commit.** Right before marking, the program asks GitHub
  again. A pull request with a newer commit is refused, and the others go on.
- **Links are only links.** All that is taken from a link to `/confirm` is which pull
  requests are meant, and only configured repositories count. Whoever makes the link can
  leave something out, but can't tick anything that needs a closer look, unless it is
  the only one asked for. Then the page shows all of its files.
  [guichet's CLI](../page.md#link-to-approvals) can link here this way.
- **Text from others stays text.** Titles, branches and file names are escaped, and
  invisible characters are spelled out.
- **Only pull requests into the default branch.** A check run counts for every pull
  request with the same commit. One into another branch could show a harmless
  difference there, and its commit could then go into the default branch.
- **In a stack, nothing is approved without what is below.** A commit contains
  everything it was made on top of. So each pull request below has to be in the same
  confirmation or be approved already, and each one has to be made on top of the newest
  commit of the one below. If it isn't, the stack has to be rebased first. The lowest one
  is marked first, and if that doesn't work, nothing on top of it is approved.
- **Other sites can't use the page.** It answers only to its own host name, takes
  changes only from its own origin, and can't be put in a frame.
- **If anything is unclear beforehand, nothing is sent.** That includes GitHub being down,
  an unexpected answer and a log that can't be written. If the answer to the approval
  itself gets lost, GitHub may have taken it. The page then says that it isn't
  confirmed, and the approval can be withdrawn.

### What it can't protect against

- **A browser that an agent controls** can show you something else than what you
  confirm. Approve on a device where no agent runs, such as your phone.
- **Whoever can reach the page can look at it,** including titles in private
  repositories. Limit who can reach it, as described below.
- **Files are pointed out by their names.** A build script with an ordinary name isn't.
- **Administrators can change the rule on GitHub.** An agent with a token that may do
  that doesn't need an approval.

## Setting it up

You need a Mac or a Linux machine that no agent can sign in to, and something that
serves HTTPS under a fixed name on a private network. These steps use macOS and
[Tailscale](https://tailscale.com). Sign in as an administrator of the machine.

### 1. An account for the program

It gets an account without a password, so that nothing else can read its key:

```bash
sudo sysadminctl -addUser _approve -fullName "guichet approvals" -UID 460 -roleAccount
```

```bash
sudo install -d -o _approve -m 700 /var/guichet-approve
```

If the first command says that the UID is taken, use another one from 450 to 499.

### 2. The GitHub App

[Register an app](https://github.com/settings/apps/new) in a browser on this machine:

- **Webhook:** off.
- **Repository permissions:** Checks: read and write. Commit statuses: read-only. Pull
  requests: read-only. Nothing else.
- **Where can this app be installed:** only on this account.

Then generate a private key on the app's page, and install the app on only the
repositories you want to approve in. Move the key to the program's account and delete
the download, with the name of your file:

```bash
sudo install -o _approve -m 600 ~/Downloads/NAME.private-key.pem /var/guichet-approve/app-key.pem && rm ~/Downloads/NAME.private-key.pem
```

### 3. The configuration

Save this as `config.toml`. `url` is the name of the machine in your tailnet, and
`app_id` is on the app's page:

```toml
url = "https://machine.example.ts.net"
app_id = 123456
repositories = ["example/widget"]
# Optional: guichet's own page. After an approval, a button leads back there.
# guichet = "https://guichet.example.workers.dev"
# These are the defaults:
# listen = "127.0.0.1:8765"
# check_name = "owner-approval"
```

```bash
sudo install -o _approve -m 600 config.toml /var/guichet-approve/config.toml
```

Everything the program needs is in that directory, unless `GUICHET_APPROVE_DIR` names
another one. Passkeys belong to the host name in `url`. If it changes, they have to be added again.

### 4. The program

Build it from a commit that you have looked at, on a computer you trust. Building runs
code of its dependencies.

```bash
cargo build --release --locked -p guichet-approve
```

Copy `target/release/guichet-approve` and [`launchd.plist`](https://github.com/jdx/guichet/blob/main/docs/approvals/launchd.plist) to the
machine, and install both:

```bash
sudo install -d /usr/local/bin && sudo install -o root -g wheel -m 755 guichet-approve /usr/local/bin/guichet-approve
```

```bash
sudo install -o root -g wheel -m 644 launchd.plist /Library/LaunchDaemons/guichet-approve.plist && sudo launchctl bootstrap system /Library/LaunchDaemons/guichet-approve.plist
```

It writes to `/var/guichet-approve/output.log` if it can't start. To update it, install the new
program the same way and restart it. Don't automate that: whoever can change this
program can approve anything.

```bash
sudo launchctl kickstart -k system/guichet-approve
```

### 5. HTTPS on the private network

Turn on HTTPS certificates in Tailscale's admin console. The machine's name then
appears in public certificate logs. Then run:

```bash
tailscale serve --bg 8765
```

Never use `tailscale funnel`, which opens it to the internet. The program refuses
requests that come through it. If another service of the machine already uses port 443,
add `--https=8443` and put the port in `url` too.

Allow only your own devices to reach this port in Tailscale's access rules, not the
machines that agents work on.

### 6. Passkeys

A passkey can only be added with a code that this command prints on the machine:

```bash
sudo -u _approve guichet-approve add-passkey phone
```

Open the address it shows on the device, and enter the code. `guichet-approve passkeys`
lists them, and `remove-passkey NAME` removes one, run the same way.

After the first one, let the system enforce that the log is only added to:

```bash
sudo chflags sappnd /var/guichet-approve/approvals.jsonl
```

### 7. Check it, then require the approval

```bash
sudo -u _approve guichet-approve check
```

This also reports permissions the app has but doesn't need.

Then add a ruleset for the default branch on GitHub that requires a pull request and
the status check `owner-approval`, with **the app chosen as its source**. Without that,
anyone who can write to the repository can add a check with the same name. Leave the
bypass list empty, and allow auto-merge in the repository's settings.

Auto-merge also has to be turned on for each pull request. Let your agents do that when
they open one, with `gh pr merge --auto --squash LINK`. If the repository or its rules
don't allow squash merges, use `--merge` or `--rebase` instead. Without auto-merge, an
approved pull request stays open until someone merges it.

## Merge when it's done

Without this, every new commit needs a new approval. This part is off until you turn it
on for a repository. You then give your go-ahead once, with the passkey, before the
reviews and fixes are finished.

The rule on the default branch has to require that conversations are resolved. The app
also needs the permission **Issues: read-only**, to see whether a pull request is for
someone else's issue. After you add it, GitHub asks you to accept it for the installation.

Then add this to the installed `config.toml` and restart the program, because it reads
the file only when it starts:

```toml
[when_done]
owner = "example"
# These are the defaults:
# lasts_hours = 72
# patience_hours = 2

[when_done.repositories."example/widget"]
ci = ["github-actions:final"]
reviewers = ["coderabbitai", "cursor"]
```

- `owner` is the GitHub account that you and your agents use.
- `ci` has the checks that must pass, as `APP:NAME`. `reviewers` has the review bots that
  must finish. Both can be empty, but not left out.
- `quiet_bots` has bots whose comments don't matter. `careful` has the starts of paths
  whose later changes always need you.
- `lasts_hours` is how long a go-ahead counts, and `patience_hours` how long to wait for a
  review bot.

**Merge when it's done** is then next to **Approve**, except for stacks. If something
would need you afterwards, such as a comment that is already there, the page lists it
first, because your go-ahead covers it. A go-ahead is only about what was there when you
pressed the button. **Withdraw** ends it, and so does an approval.

### What happens then

The program looks at the pull request about once a minute. As soon as nothing is left to
wait for, it looks once more, adds the check run, and GitHub merges within seconds. So
nothing has to be taken back if something comes up earlier.

It waits for CI, for the review bots, for open review threads and for findings without a
thread. It also waits for auto-merge, and until nothing has changed for two minutes.

CodeRabbit repeats in each review what it wrote into threads. That alone doesn't count as
findings without a thread, if the review has nothing else and all the findings that it
announces are in threads that began with it. Anything that the program doesn't know counts.

It comes back to you, and stays that way, if

- someone other than you or the listed bots writes something,
- a later change touches a file that wasn't in the pull request before, unless it is a
  test or text, or a file that needs a closer look,
- an agent closes a finding without a fix, and the bot doesn't agree,
- it changes and is someone else's work, or for someone else's issue,
- the go-ahead expires, its passkey is removed, or a review bot stays silent,
- GitHub can't be read for a while, or doesn't merge within a minute after the check run.

It is then under **Look closely** on the page, with the reason and a link to what changed.
The page also lists what was merged this way in the last week.

### What agents have to do

If the pull request changes after your go-ahead, an agent has to say that the change is
covered. That is a comment on the pull request, with the full commit and a reason:

```text
guichet: 0123456789abcdef0123456789abcdef01234567 is covered by the go-ahead
It fixes the empty list that the review found.
```

If it isn't covered, the first line is `guichet: COMMIT needs a new go-ahead`. An answer to
a finding has to start with "Fixed" if it is fixed. If the finding has no thread, the
answer has to link to the review.

### What can still slip through

- **A comment in the last seconds.** GitHub doesn't merge with an open review thread, but
  it has no rule for other comments. After the check run, the program looks every second
  and takes it back if there is something new. If GitHub was faster, the page tells you
  under **Look at these again**.
- **A dishonest agent.** It uses your GitHub account, so the program can't tell its words
  from yours. It can get ordinary changes merged that you didn't see, in the files that
  the pull request already had. That is why your own comments don't stop a merge either:
  use **Withdraw**.
- **The program being stopped** right after the check run. It takes that back when it
  starts again, if GitHub hasn't merged by then.

This shows what a go-ahead that is given now would wait for, and changes nothing:

```bash
sudo -u _approve guichet-approve look https://github.com/example/widget/pull/7
```

## Looking back

```bash
sudo -u _approve guichet-approve log
```

It shows what was approved or withdrawn, when and with which passkey. `Approving`
without a result after it means that the program was stopped in between, and
`Unconfirmed` that GitHub gave no clear answer. Look at the pull request then.

## Decisions

- **The key is a file, not in the Keychain.** The program runs without anyone signed in.
  An account like that has no unlocked keychain, and the system's keychain would trust
  the program by its signature, which changes with every build. The file is readable
  only by the program's account. Turn on FileVault to protect it while the machine is
  off.
- **Passkeys may sync between your devices,** for example with iCloud Keychain. Whoever
  gets into your synced passkeys still has to reach the page, so keep it on a private
  network. Passkeys that don't sync work too, such as those on a hardware security key.
- **Files, not a database.** There is one server and few entries. Challenges are only in
  memory, so a restart makes them all invalid.
- **It has its own access to GitHub.** `guichet-github` can only read, and it stays that
  way.

## Not there yet

- A merge queue makes commits of its own, which nobody can approve here.
