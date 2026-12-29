---
layout: home
titleTemplate: One list of what needs you
hero:
  text: One list of what needs you, instead of GitHub notifications
  tagline: guichet saves every GitHub notification you get, shows who is waiting for you, and says so when it can't be sure that it has everything.
  actions:
    - text: Set it up
      link: /start
    - text: How it works
      link: /design-catching
      theme: alt
early: <strong>This is an early experiment.</strong> Nothing is released yet, and everything may change.
example: |
  $ guichet status
  GitHub lists    214 threads (3 minutes ago)
  Saved           214 of them
  Missing         0

  Since 2027-01-04T09:00:12Z
    Arrivals      361
    Threads       230
    Work items    219
    Unrecognized  2
    Not listed    16 (done, unsubscribed, deleted or too old)
    Gaps          0

  Sure: yes
features:
  - title: It only reads
    details: A Cloudflare Worker of your own checks your notifications every minute. It never marks, comments or changes anything on GitHub.
  - title: It says when it isn't sure
    details: If it was stopped, or GitHub was down, it tells you what may be missing.
  - title: Agents claim work
    details: <code>guichet start</code> says when another agent already has an issue, so that two don't do the same work.
---
