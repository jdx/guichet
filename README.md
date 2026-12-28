# guichet

guichet collects work from any source, sorts it and shows only what needs you.
The name is French for a service counter, and sounds like "ghee-SHAY".

**This is an early experiment.** Only the first part exists: it saves every
GitHub notification you get and shows whether any can be missing. There are no
releases yet.

## Catching notifications

You need [mise](https://mise.jdx.dev) and a [`gh`](https://cli.github.com)
login that may read notifications.

```bash
mise install
mise run build
target/debug/guichet catch
```

`guichet catch` keeps running and reads the notification list about once a
minute. It only reads. It never marks a notification as read or done,
unsubscribes, comments or changes anything on GitHub.

Notifications are saved in `~/.local/state/guichet`, which only you can open.
Set `GUICHET_STATE_DIR` to use another directory. It can't be inside a Git
repository, because notifications can come from private repositories.

In another terminal, `guichet status` shows the totals:

```
GitHub lists    214 threads (3 minutes ago)
Saved           214 of them
Missing         0

Since 2027-01-04T09:00:12Z
  Arrivals      361
  Threads       230
  Unrecognized  2
  Not listed    16 (done, unsubscribed, deleted or too old)
  Gaps          0

Sure: yes
```

If guichet was stopped, GitHub was down or something else could have made it miss
a notification, it says so and exits with 1. [How it can tell](docs/design-catching.md)
describes the design and its limits.

## Development

```bash
mise run test
mise run lint
mise run render   # after changing the command line
```

## License

[MIT](LICENSE)
