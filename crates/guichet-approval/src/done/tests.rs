use super::*;

const OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// Minutes after the go-ahead.
fn at(minute: i64) -> Timestamp {
    Timestamp::from_second(1_800_000_000 + minute * 60).unwrap()
}

fn rules() -> Rules {
    Rules {
        owner: "owner".into(),
        ci: vec!["github-actions:final".into()],
        reviewers: vec!["coderabbitai".into(), "cursor".into()],
        quiet_bots: vec!["counter".into()],
        careful: vec!["crates/vault/".into()],
        lasts: SignedDuration::from_hours(72),
        patience: SignedDuration::from_hours(2),
    }
}

fn person(login: &str) -> Option<Account> {
    Some(Account {
        login: login.into(),
        bot: false,
    })
}

fn bot(login: &str) -> Option<Account> {
    Some(Account {
        login: login.into(),
        bot: true,
    })
}

fn change(path: &str, patch: &str) -> Change {
    Change {
        path: path.into(),
        previous: None,
        status: "modified".into(),
        blob: patch.into(),
        patch: Some(patch.into()),
    }
}

fn post(number: u64, author: Option<Account>, minute: i64, body: &str) -> Post {
    Post {
        anchor: format!("issuecomment-{number}"),
        author,
        at: at(minute),
        edited_at: None,
        edited_by_other: false,
        body: body.into(),
        commit: None,
        review: false,
        part_of: None,
    }
}

fn review(number: u64, author: Option<Account>, minute: i64, commit: &str, body: &str) -> Post {
    Post {
        anchor: format!("pullrequestreview-{number}"),
        commit: Some(commit.into()),
        review: true,
        ..post(number, author, minute, body)
    }
}

/// A review thread about `commit`, resolved by the owner's account.
fn thread(author: Option<Account>, commit: &str, answer: &str) -> Thread {
    let remark = |number: u64, author, body| Post {
        anchor: format!("discussion_r{number}"),
        commit: Some(commit.into()),
        ..post(number, author, 13 + number as i64, body)
    };
    Thread {
        id: "thread".into(),
        resolved: true,
        resolved_by: person("owner"),
        posts: vec![
            remark(1, author, "This can fail."),
            remark(2, person("owner"), answer),
        ],
    }
}

fn check(app: &str, name: &str, conclusion: Option<&str>) -> Check {
    Check {
        app: (!app.is_empty()).then(|| app.into()),
        name: name.into(),
        conclusion: conclusion.map(Into::into),
        title: String::new(),
        summary: String::new(),
        finished_at: conclusion.map(|_| at(20)),
    }
}

fn vouch(commit: &str) -> Post {
    let body = format!("guichet: {commit} is covered by the go-ahead\nIt handles an empty list.");
    post(90, person("owner"), 12, &body)
}

/// A pull request that got a harmless fix after its go-ahead, and is done.
fn world() -> (GoAhead, Seen) {
    let go = GoAhead {
        at: at(0),
        commit: OLD.into(),
        changes: vec![
            change(
                "src/list.rs",
                "@@ -1,2 +1,3 @@ fn list()\n one\n+two\n three",
            ),
            change("src/other.rs", "@@ -9 +9 @@\n-a\n+b"),
            change("Cargo.toml", "@@ -5 +5 @@\n-a\n+b"),
        ],
        posts: BTreeSet::from([post(1, person("someone"), -10, "Nice!").key()]),
        resolved: BTreeSet::new(),
        for_others: false,
    };
    let mut changes = go.changes.clone();
    changes[0] = change(
        "src/list.rs",
        "@@ -1,2 +1,4 @@ fn list()\n one\n+two\n+fix\n three",
    );
    let seen = Seen {
        now: at(30),
        unread: vec![],
        commit: NEW.into(),
        commit_since: at(10),
        updated_at: at(20),
        draft: false,
        auto_merge: true,
        mergeable: Some(true),
        into_default: true,
        threads_block: true,
        for_others: false,
        changes,
        checks: vec![
            check("github-actions", "final", Some("success")),
            check("github-actions", "docs", Some("skipped")),
            check("coderabbitai", "CodeRabbit", Some("success")),
            check("cursor", "Cursor Bugbot", Some("success")),
        ],
        posts: vec![post(1, person("someone"), -10, "Nice!"), vouch(NEW)],
        threads: vec![],
    };
    (go, seen)
}

/// What happens after `change`.
fn after(change: impl FnOnce(&mut GoAhead, &mut Seen)) -> Verdict {
    let (mut go, mut seen) = world();
    change(&mut go, &mut seen);
    judge(&go, &seen, &rules())
}

#[track_caller]
fn asks(why: &str, change: impl FnOnce(&mut GoAhead, &mut Seen)) {
    match after(change) {
        Verdict::Ask(reasons) => {
            assert!(reasons.iter().any(|r| r.contains(why)), "{reasons:?}");
        }
        other => panic!("{other:?} instead of asking: {why}"),
    }
}

#[track_caller]
fn waits(why: &str, change: impl FnOnce(&mut GoAhead, &mut Seen)) {
    match after(change) {
        Verdict::Wait(reasons) => {
            assert!(reasons.iter().any(|r| r.contains(why)), "{reasons:?}");
        }
        other => panic!("{other:?} instead of waiting: {why}"),
    }
}

/// Back to exactly what the owner confirmed, without an agent's word.
fn unchanged(go: &GoAhead, seen: &mut Seen) {
    seen.changes = go.changes.clone();
    seen.posts.truncate(1);
}

#[test]
fn a_harmless_fix_is_covered() {
    assert_eq!(after(|_, _| {}), Verdict::Mark);
    // Files with tests and text may be new.
    for path in [
        "tests/list.rs",
        "docs/list.md",
        "web/list.test.js",
        "src/list/tests.rs",
    ] {
        let verdict = after(|_, seen| seen.changes.push(change(path, "@@ -0,0 +1 @@\n+a")));
        assert_eq!(verdict, Verdict::Mark, "{path}");
    }
}

#[test]
fn a_go_ahead_covers_what_was_there() {
    let (_, mut seen) = world();
    seen.changes
        .push(change(".github/workflows/ci.yml", "@@\n+a"));
    seen.posts.push(post(2, person("someone"), 15, "Wait."));
    seen.threads
        .push(thread(bot("cursor"), OLD, "Not changing this."));
    seen.for_others = true;
    let go = GoAhead::new(&seen);
    assert_eq!(judge(&go, &seen, &rules()), Verdict::Mark);
    // It isn't a go-ahead for what is still open.
    seen.threads[0].resolved = false;
    let go = GoAhead::new(&seen);
    let open = Verdict::Wait(vec!["review threads that aren't resolved: 1".into()]);
    assert_eq!(judge(&go, &seen, &rules()), open);
}

#[test]
fn a_go_ahead_says_what_it_excuses() {
    let (_, mut seen) = world();
    seen.posts.clear();
    assert!(excused(&seen, &rules()).is_empty());
    seen.posts.push(post(2, person("someone"), 15, "Wait."));
    seen.posts.push(post(3, person("someone"), 16, "Really."));
    let found = "<!-- coderabbit-ai-generated:v1 -->\nOutside diff";
    seen.posts
        .push(review(7, bot("coderabbitai"), 5, OLD, found));
    seen.threads
        .push(thread(bot("cursor"), OLD, "Not changing this."));
    seen.threads.push(thread(bot("cursor"), OLD, "Fixed."));
    // It doesn't excuse this one.
    let mut open = thread(bot("cursor"), OLD, "Not changing this.");
    open.resolved = false;
    seen.threads.push(open);
    let expected = [
        "someone wrote something (2 times)",
        "a review thread was closed without a fix or the reviewer's agreement",
        "coderabbitai wrote findings without a thread",
    ];
    assert_eq!(excused(&seen, &rules()), expected);
}

#[test]
fn a_persons_word_asks_the_owner() {
    asks("someone wrote", |_, s| {
        s.posts.push(post(2, person("someone"), 15, "Wait."))
    });
    asks("someone wrote", |_, s| {
        s.posts.push(review(3, person("someone"), 15, NEW, ""));
    });
    asks("someone wrote", |_, s| {
        s.threads.push(thread(person("someone"), OLD, "Fixed."));
    });
    // Also if nothing else has changed, and if it isn't quiet.
    asks("someone wrote", |go, s| {
        unchanged(go, s);
        s.posts.push(post(2, person("someone"), 30, "Wait."));
    });
    // An old comment that says something else now.
    asks("someone wrote", |_, s| s.posts[0].edited_at = Some(at(15)));
    asks("account is gone", |_, s| {
        s.posts.push(post(2, None, 15, "Wait."))
    });
    // A person with the name of a bot, and a bot that nobody named.
    asks("cursor wrote", |_, s| {
        s.posts.push(post(2, person("cursor"), 15, "Fine."))
    });
    asks("unknown bot", |_, s| {
        s.posts.push(post(2, bot("other"), 15, "Bad."))
    });
    asks("changed what cursor wrote", |_, s| {
        let mut changed = post(2, bot("cursor"), 15, "Fine.");
        changed.edited_by_other = true;
        s.posts.push(changed);
    });
    let quiet = after(|_, s| s.posts.push(post(2, bot("counter"), 15, "12% more.")));
    assert_eq!(quiet, Verdict::Mark);
}

#[test]
fn a_later_change_of_a_careful_file_asks_the_owner() {
    for path in [
        ".github/workflows/ci.yml",
        ".buildkite/pipeline.yml",
        "scripts/release.sh",
        "Cargo.lock",
        "tests/package.json",
        "mise.toml",
        ".coderabbit.yaml",
        ".cursor/rules/review.md",
        "AGENTS.md",
        "docs/CLAUDE.md",
        ".claude/settings.json",
        "renovate.json",
        "hk.pkl",
        "SECURITY.md",
        "crates/vault/tests/open.rs",
        "Crates/Vault/tests/open.rs",
    ] {
        asks(path, |_, s| s.changes.push(change(path, "@@ -1 +1 @@\n+a")));
    }
    // One that was changed before, changes again or doesn't change anymore.
    asks("Cargo.toml", |_, s| {
        s.changes[2] = change("Cargo.toml", "@@ -5 +5 @@\n-a\n+c")
    });
    asks("Cargo.toml", |_, s| {
        s.changes.remove(2);
    });
    // Renamed to something harmless.
    asks("a later change touches docs/ci.md", |_, s| {
        let mut renamed = change("docs/ci.md", "@@ -1 +1 @@\n+a");
        renamed.previous = Some(".github/workflows/ci.yml".into());
        s.changes.push(renamed);
    });
    asks("a later change touches tests/widget", |_, s| {
        let patch = "@@ -1 +1 @@\n-Subproject commit a\n+Subproject commit b";
        s.changes.push(change("tests/widget", patch));
    });
}

#[test]
fn a_new_ordinary_file_asks_the_owner() {
    asks("src/new.rs wasn't changed before", |_, s| {
        s.changes.push(change("src/new.rs", "@@ -0,0 +1 @@\n+a"));
    });
    // Tests can only be known by their place or name.
    asks("docs/build.js", |_, s| {
        s.changes.push(change("docs/build.js", "@@\n+a"))
    });
    asks("src/latest.rs", |_, s| {
        s.changes.push(change("src/latest.rs", "@@\n+a"))
    });
    asks(
        "doesn't show the later change to tests/image.png",
        |_, s| {
            let mut image = change("tests/image.png", "");
            image.patch = None;
            s.changes.push(image);
        },
    );
}

#[test]
fn a_go_ahead_expires() {
    let old = |minute| {
        after(|_, s| {
            s.now = at(minute);
            s.commit_since = at(minute - 10);
        })
    };
    assert_eq!(old(72 * 60 - 1), Verdict::Mark);
    let expired = Verdict::Ask(vec!["the go-ahead has expired".into()]);
    assert_eq!(old(72 * 60), expired);
    // The clock was set back, so its age isn't known.
    asks("expired", |_, s| s.now = at(-1));
}

#[test]
fn what_stays_the_same_needs_no_word() {
    assert_eq!(after(|go, s| unchanged(go, s)), Verdict::Mark);
    // A rebase moves it.
    let moved = after(|go, s| {
        unchanged(go, s);
        s.changes[0].patch = Some("@@ -51,2 +61,3 @@ fn renamed()\n one\n+two\n three".into());
        s.changes[0].blob = "other".into();
        s.for_others = true;
    });
    assert_eq!(moved, Verdict::Mark);
    // Not if a line around it is different, or if a line looks like a position.
    for patch in [
        "@@ -1,2 +1,3 @@\n uno\n+two\n three",
        "@@ -1,2 +1,3 @@\n one\n+@@\n three",
        "@@ -1,2 +1,3 @@\n one\n-two\n three",
    ] {
        waits("no agent has said", |go, s| {
            unchanged(go, s);
            s.changes[0].patch = Some(patch.into());
        });
    }
    // Without the text, it has to be the same content.
    let binary = |blob: &'static str| {
        move |go: &mut GoAhead, s: &mut Seen| {
            go.changes[1].patch = None;
            unchanged(go, s);
            s.changes[1].blob = blob.into();
        }
    };
    assert_eq!(after(binary("@@ -9 +9 @@\n-a\n+b")), Verdict::Mark);
    asks("src/other.rs", binary("else"));
}

#[test]
fn someone_elses_work_asks_the_owner_if_anything_changed() {
    asks("someone else's", |_, s| s.for_others = true);
    // Its description doesn't say so anymore.
    asks("someone else's", |go, _| go.for_others = true);
    let same = after(|go, s| {
        unchanged(go, s);
        s.for_others = true;
    });
    assert_eq!(same, Verdict::Mark);
}

#[test]
fn a_later_change_needs_the_word_of_an_agent() {
    let says = |body: &str| {
        let body = body.to_string();
        move |_: &mut GoAhead, s: &mut Seen| s.posts[1].body = body
    };
    waits("no agent has said", |_, s| s.posts.truncate(1));
    // About another commit, without a reason, or not in the form.
    waits("no agent has said", |_, s| s.posts[1] = vouch(OLD));
    waits(
        "no agent has said",
        says(&format!("guichet: {NEW} is covered by the go-ahead\n ")),
    );
    waits(
        "no agent has said",
        says(&format!("guichet: {NEW} is covered\nIt is small.")),
    );
    waits(
        "no agent has said",
        says(&format!("> guichet: {NEW} is covered by the go-ahead\nNo.")),
    );
    waits("no agent has said", |_, s| s.posts[1].review = true);
    // From before the go-ahead.
    waits("no agent has said", |go, s| {
        go.posts.insert(s.posts[1].key());
    });
    asks("someone wrote", |_, s| {
        s.posts[1].author = person("someone")
    });
    // Windows writes lines like this.
    let body = format!("guichet: {NEW} is covered by the go-ahead\r\n\r\nA typo.");
    assert_eq!(after(says(&body)), Verdict::Mark);

    let needs = format!("guichet: {OLD} needs a new go-ahead\nIt adds an option.");
    asks("an agent says", says(&needs));
    // Another agent can't overrule it.
    asks("an agent says", |_, s| {
        s.posts.insert(1, post(80, person("owner"), 11, &needs));
    });
    asks("an agent says", |go, s| {
        unchanged(go, s);
        s.posts.push(post(80, person("owner"), 11, &needs));
    });
    asks("no agent has said", |_, s| {
        s.posts.truncate(1);
        s.now = at(130);
    });
}

#[test]
fn an_open_thread_waits() {
    waits("aren't resolved: 1", |_, s| {
        let mut open = thread(bot("cursor"), OLD, "Fixed in b.");
        open.resolved = false;
        s.threads.push(open);
    });
    // Also one that was open at the go-ahead.
    waits("aren't resolved: 1", |go, s| {
        let mut open = thread(bot("cursor"), OLD, "Fixed in b.");
        go.posts.extend(open.posts.iter().map(Post::key));
        open.resolved = false;
        s.threads.push(open);
    });
}

#[test]
fn a_declined_finding_asks_the_owner() {
    let rabbit = || bot("coderabbitai");
    let with = |thread: Thread| after(|_, s| s.threads.push(thread));
    assert_eq!(
        with(thread(rabbit(), OLD, "Fixed in b, with a test.")),
        Verdict::Mark
    );

    let declined = "closed without a fix";
    for answer in [
        "Not changing this.",
        "Not fixed: it can't happen.",
        "Unfixed",
        "",
    ] {
        asks(declined, |_, s| {
            s.threads.push(thread(rabbit(), OLD, answer))
        });
    }
    // Nothing came after the finding that could fix it.
    asks(declined, |_, s| {
        s.threads.push(thread(rabbit(), NEW, "Fixed."))
    });
    asks(declined, |_, s| {
        let mut unknown = thread(rabbit(), OLD, "Fixed.");
        unknown.posts[0].commit = None;
        s.threads.push(unknown);
    });
    // The bot had the last word.
    asks(declined, |_, s| {
        let mut thread = thread(rabbit(), OLD, "Fixed.");
        let mut last = thread.posts[0].clone();
        last.anchor = "discussion_r3".into();
        last.body = "This is still open.".into();
        last.at = at(16);
        thread.posts.push(last);
        s.threads.push(thread);
    });

    // The bot agrees, in one of its ways.
    let mut closed = thread(rabbit(), OLD, "Not changing this.");
    closed.resolved_by = rabbit();
    assert_eq!(with(closed), Verdict::Mark);
    let mut withdrawn = thread(rabbit(), OLD, "Not changing this.");
    withdrawn.posts[0].body += "<review_comment_withdrawn>";
    assert_eq!(with(withdrawn.clone()), Verdict::Mark);
    // Someone else can write that too.
    withdrawn.posts[0].edited_by_other = true;
    withdrawn.posts[0].edited_at = Some(at(16));
    asks("changed what coderabbitai wrote", |_, s| {
        s.threads.push(withdrawn)
    });
    asks(declined, |_, s| {
        let answer = "Not changing this. <review_comment_withdrawn>";
        s.threads.push(thread(rabbit(), OLD, answer));
    });
    asks(declined, |_, s| {
        let mut other = thread(rabbit(), OLD, "Not changing this.");
        other.resolved_by = bot("cursor");
        s.threads.push(other);
    });

    // The owner saw it when they gave the go-ahead.
    let known = |go: &mut GoAhead, s: &mut Seen| {
        let declined = thread(rabbit(), OLD, "Not changing this.");
        go.posts.extend(declined.posts.iter().map(Post::key));
        go.resolved.insert(declined.id.clone());
        s.threads.push(declined);
    };
    assert_eq!(after(known), Verdict::Mark);
    asks(declined, |go, s| {
        known(go, s);
        let mut last = s.threads[0].posts[0].clone();
        last.anchor = "discussion_r3".into();
        s.threads[0].posts.push(last);
    });
}

#[test]
fn findings_without_a_thread_count() {
    const CLEAN: &str =
        "<!-- coderabbit-ai-generated:v1 -->\n## Review comments\n#### Inline Comments\nOne.";
    let outside = format!("{CLEAN}\n<img alt=\"Outside diff\">\nMake it explicit.");
    let found = |body: &str| review(7, bot("coderabbitai"), 5, OLD, body);
    let answer = |body: &str| post(91, person("owner"), 13, body);
    let link = "https://github.com/example/widget/pull/7#pullrequestreview-7";

    assert_eq!(after(|_, s| s.posts.push(found(CLEAN))), Verdict::Mark);
    assert_eq!(after(|_, s| s.posts.push(found(""))), Verdict::Mark);
    for body in [
        &*outside,
        "<!-- coderabbit-ai-generated:v1 -->\n#### Architecture Findings",
        "<!-- coderabbit-ai-generated:v1 -->\n## Something new",
        "A layout that nobody knows.",
    ] {
        waits("findings without a thread", |_, s| {
            s.posts.push(found(body))
        });
    }
    // The bot adds them to a comment that it wrote before.
    waits("findings without a thread", |go, s| {
        let mut comment = post(8, bot("coderabbitai"), -5, "Nitpick comments: one");
        go.posts.insert(comment.key());
        comment.edited_at = Some(at(15));
        s.posts.push(comment);
    });

    let both = |body: String| {
        let outside = outside.clone();
        move |_: &mut GoAhead, s: &mut Seen| s.posts.extend([found(&outside), answer(&body)])
    };
    assert_eq!(after(both(format!("Fixed in b: {link}"))), Verdict::Mark);
    asks("weren't fixed", both(format!("Not changing this: {link}")));
    // Another one.
    waits(
        "findings without a thread",
        both(format!("Fixed in b: {link}1")),
    );
    waits(
        "findings without a thread",
        both("Fixed all findings.".into()),
    );
    asks("weren't fixed", |_, s| {
        let mut new = found(&outside);
        new.commit = Some(NEW.into());
        s.posts.extend([new, answer(&format!("Fixed: {link}"))]);
    });
    // The owner saw them.
    let known = after(|go, s| {
        go.posts.insert(found(&outside).key());
        s.posts.push(found(&outside));
    });
    assert_eq!(known, Verdict::Mark);
}

#[test]
fn every_review_bot_has_to_finish() {
    let ends = |conclusion: Option<&str>, title: &str, summary: &str| {
        let mut run = check("coderabbitai", "CodeRabbit", conclusion);
        (run.title, run.summary) = (title.into(), summary.into());
        move |_: &mut GoAhead, s: &mut Seen| s.checks[2] = run
    };
    waits("hasn't reviewed", |_, s| {
        s.checks.remove(2);
    });
    waits("hasn't finished", ends(None, "", ""));
    waits(
        "hasn't finished",
        ends(Some("neutral"), "Review rate limited", ""),
    );
    waits(
        "hasn't finished",
        ends(Some("skipped"), "Review paused", ""),
    );
    waits("hasn't finished", ends(Some("cancelled"), "", ""));
    let found = "Bugbot completed review and found 1 potential issue";
    assert_eq!(after(ends(Some("neutral"), "", found)), Verdict::Mark);
    assert_eq!(
        after(ends(Some("skipped"), "No files to review", "")),
        Verdict::Mark
    );
    // Anyone who can write can add a status with this name.
    waits("hasn't reviewed", |_, s| s.checks[2].app = None);
    // One finished, and one more is running.
    waits("hasn't finished", |_, s| {
        s.checks.push(check("cursor", "Cursor Bugbot", None));
    });

    // After two hours, it is the owner's turn. Those begin with the go-ahead.
    let silent = |now| {
        move |_: &mut GoAhead, s: &mut Seen| {
            s.checks.remove(2);
            (s.now, s.commit_since) = (at(now), at(-600));
        }
    };
    waits("hasn't reviewed", silent(119));
    asks("hasn't reviewed", silent(120));
}

#[test]
fn ci_has_to_be_there_and_pass() {
    waits("github-actions:final hasn't begun", |_, s| {
        s.checks.remove(0);
    });
    // The same name from somewhere else.
    waits("final hasn't begun", |_, s| {
        s.checks[0].app = Some("other".into())
    });
    waits("final hasn't begun", |_, s| s.checks[0].app = None);
    waits("still running", |_, s| s.checks[0].conclusion = None);
    for conclusion in [
        "failure",
        "cancelled",
        "timed_out",
        "neutral",
        "skipped",
        "new",
    ] {
        waits("final hasn't passed", |_, s| {
            s.checks[0].conclusion = Some(conclusion.into());
        });
    }
    // Others may be left out, but not fail.
    waits("docs hasn't passed", |_, s| {
        s.checks[1].conclusion = Some("failure".into())
    });
    waits("deploy still", |_, s| {
        s.checks.push(check("", "deploy still", None))
    });
    // It takes as long as it takes.
    waits("still running", |_, s| {
        s.checks[0].conclusion = None;
        s.now = at(600);
    });
}

#[test]
fn the_pull_request_has_to_be_ready() {
    waits("draft", |_, s| s.draft = true);
    waits("auto-merge is off", |_, s| s.auto_merge = false);
    waits("conflict", |_, s| s.mergeable = Some(false));
    waits("doesn't know yet", |_, s| s.mergeable = None);
    asks("default branch", |_, s| s.into_default = false);
    asks("review threads", |_, s| s.threads_block = false);
    asks("the list of files", |_, s| {
        s.unread.push("the list of files".into())
    });
}

#[test]
fn nothing_is_marked_until_it_is_quiet() {
    let now = |now| after(move |_, s| s.now = now);
    assert_eq!(now(at(22)), Verdict::Mark);
    waits("just changed", |_, s| s.now = at(21));
    waits("just changed", |_, s| s.updated_at = at(29));
    waits("just changed", |_, s| s.commit_since = at(29));
    waits("just changed", |_, s| {
        s.checks[2].finished_at = Some(at(29))
    });
    waits("just changed", |_, s| s.posts[1].at = at(29));
}

#[test]
fn a_reason_to_ask_comes_before_waiting() {
    asks("someone wrote", |_, s| {
        s.checks[0].conclusion = None;
        s.draft = true;
        s.now = at(15);
        s.posts.push(post(2, person("someone"), 15, "Wait."));
    });
}

#[test]
fn an_edit_counts_as_the_last_word() {
    let fixed = || thread(bot("cursor"), OLD, "Fixed.");
    let settled = |thread: &Thread| is_settled(thread, &world().1, &rules());
    assert!(settled(&fixed()));
    // In the same second, nobody knows which one was last.
    let mut same = fixed();
    same.posts[0].edited_at = Some(at(15));
    same.posts[1].at = at(15);
    assert!(!settled(&same));
    // The bot changes what it found after the answer.
    let mut later = fixed();
    later.posts[0].edited_at = Some(at(16));
    assert!(!settled(&later));
    later.posts[1].edited_at = Some(at(17));
    assert!(settled(&later));

    let found = "<!-- coderabbit-ai-generated:v1 -->\nOutside diff";
    let link = "https://github.com/example/widget/pull/7#pullrequestreview-7";
    let answers = |seen: &mut Seen| {
        seen.posts
            .push(review(7, bot("coderabbitai"), 5, OLD, found));
        let declined = format!("Not changing this: {link}");
        seen.posts.push(post(8, person("owner"), 6, &declined));
        seen.posts
            .push(post(9, person("owner"), 7, &format!("Fixed: {link}")));
    };
    assert_eq!(after(|_, seen| answers(seen)), Verdict::Mark);
    asks("without a thread weren't fixed", |_, seen| {
        answers(seen);
        let declined = seen.posts.iter_mut().find(|p| p.anchor.ends_with("-8"));
        declined.unwrap().edited_at = Some(at(8));
    });
    asks("without a thread weren't fixed", |_, seen| {
        answers(seen);
        let declined = seen.posts.iter_mut().find(|p| p.anchor.ends_with("-8"));
        declined.unwrap().edited_at = Some(at(7));
    });
    // An answer from before the finding counts once it is edited.
    let early = |edited_at| {
        after(|_, seen| {
            seen.posts
                .push(review(7, bot("coderabbitai"), 5, OLD, found));
            let mut answer = post(9, person("owner"), 4, &format!("Fixed: {link}"));
            answer.edited_at = edited_at;
            seen.posts.push(answer);
        })
    };
    assert!(matches!(early(None), Verdict::Wait(_)));
    assert_eq!(early(Some(at(6))), Verdict::Mark);
    // In the same second, only the first text is known to be the one it is about.
    assert_eq!(early(Some(at(5))), Verdict::Mark);
    waits("findings without a thread", |_, seen| {
        let mut review = review(7, bot("coderabbitai"), 3, OLD, found);
        review.edited_at = Some(at(5));
        seen.posts.push(review);
        let answer = format!("Fixed: {link}");
        seen.posts.push(post(9, person("owner"), 5, &answer));
    });
}

#[test]
fn a_second_edit_in_the_same_second_is_new() {
    asks("someone wrote something", |_, seen| {
        seen.posts[0].body = "Not so nice.".into();
    });
    let mut edited = post(1, person("someone"), -10, "One.");
    edited.edited_at = Some(at(-5));
    let known = edited.key();
    edited.body = "Two.".into();
    assert_ne!(edited.key(), known);
}

#[test]
fn a_bot_can_change_its_mind() {
    let settled = |thread: &Thread| is_settled(thread, &world().1, &rules());
    let mut agreed = thread(bot("coderabbitai"), OLD, "Not changing this.");
    agreed.posts[0].body += "<review_comment_withdrawn>";
    assert!(settled(&agreed));
    let mut again = agreed.posts[0].clone();
    again.anchor = "discussion_r3".into();
    again.body = "This is still broken.".into();
    // Later, or nobody knows.
    for minute in [14, 16] {
        again.at = at(minute);
        let mut thread = agreed.clone();
        thread.posts.push(again.clone());
        assert!(!settled(&thread), "{minute}");
    }
}

#[test]
fn a_finding_in_the_newest_commit_is_not_fixed_yet() {
    let settled = |thread: &Thread| is_settled(thread, &world().1, &rules());
    let mut fixed = thread(bot("cursor"), OLD, "Fixed.");
    assert!(settled(&fixed));
    let mut second = fixed.posts[0].clone();
    second.commit = Some(NEW.into());
    fixed.posts.insert(1, second);
    assert!(!settled(&fixed));
}

#[test]
fn a_low_score_is_a_finished_review_and_a_failed_check() {
    let (go, mut seen) = world();
    let mut rules = rules();
    rules.reviewers.push("greptile-apps".into());
    let mut check = seen.checks[3].clone();
    check.app = Some("greptile-apps".into());
    check.name = "Greptile Review".into();
    check.conclusion = Some("failure".into());
    assert!(!is_reviewed(&check));
    check.title = "Base review: Confidence 3/5 — below your required 4/5".into();
    assert!(is_reviewed(&check));
    seen.checks.push(check);
    let blocked = Verdict::Wait(vec!["Greptile Review hasn't passed".into()]);
    assert_eq!(judge(&go, &seen, &rules), blocked);
    rules.ci.push("greptile-apps:Greptile Review".into());
    assert_eq!(judge(&go, &seen, &rules), blocked);
}

#[test]
fn a_required_check_can_be_from_a_review_bot() {
    let judge = |conclusion: &str| {
        let (go, mut seen) = world();
        seen.checks[3].conclusion = Some(conclusion.into());
        seen.checks[3].summary = "Bugbot completed review and found 1 potential issue".into();
        let mut rules = rules();
        rules.ci.push("cursor:Cursor Bugbot".into());
        judge(&go, &seen, &rules)
    };
    assert_eq!(judge("success"), Verdict::Mark);
    // That is a finished review, but a required check has to pass.
    let not_passed = vec!["Cursor Bugbot hasn't passed".to_string()];
    assert_eq!(judge("neutral"), Verdict::Wait(not_passed));
}

#[test]
fn a_finding_in_the_thread_of_someone_else_counts() {
    let settled = |thread: &Thread| is_settled(thread, &world().1, &rules());
    // `thread` has an answer of the owner at the end.
    let finding = thread(bot("cursor"), OLD, "Not changing this.").posts[0].clone();
    for by in [person("owner"), bot("coderabbitai")] {
        let mut mixed = thread(by.clone(), OLD, "Fixed.");
        assert!(settled(&mixed), "{by:?}");
        mixed.posts.push(Post {
            anchor: "discussion_r9".into(),
            at: at(30),
            ..finding.clone()
        });
        assert!(!settled(&mixed), "{by:?}");
        // The one that began it can't answer for the other.
        mixed.resolved_by = by;
        assert!(!settled(&mixed));
        mixed.resolved_by = bot("cursor");
        assert_eq!(settled(&mixed), mixed.posts[0].author == person("owner"));
    }
}

#[test]
fn a_reply_that_does_not_matter_leaves_the_thread_of_the_owner_settled() {
    let mut own = thread(person("owner"), OLD, "Never mind.");
    own.posts.push(post(9, bot("some-quiet-bot"), 30, "Noted."));
    assert!(is_settled(&own, &world().1, &rules()));
    // One that began it has to agree.
    own.posts.rotate_right(1);
    assert!(!is_settled(&own, &world().1, &rules()));
}

#[test]
fn capital_letters_in_a_login_do_not_matter() {
    let (go, seen) = world();
    let judge = |owner: &str| {
        let mut rules = rules();
        rules.owner = owner.into();
        judge(&go, &seen, &rules)
    };
    assert_eq!(judge("owner"), Verdict::Mark);
    assert_eq!(judge("Owner"), Verdict::Mark);
    assert!(matches!(judge("own"), Verdict::Ask(_)));
    // Not even with the same name.
    assert!(!rules().is_owner(&bot("owner").unwrap()));
}

#[test]
fn a_review_that_repeats_its_threads_has_no_findings_of_its_own() {
    const REVIEW: &str = include_str!("../../../guichet-core/src/reviews/review.md");
    const MARK: &str = "\n<!-- cr-indicator-types:potential_issue -->\n<!-- cr-comment:v1:0a -->";
    let without = "coderabbitai wrote findings without a thread";
    let link = "https://github.com/example/widget/pull/7#pullrequestreview-7";
    let rabbit = || bot("coderabbitai");
    let repeats = |body: &str| review(7, rabbit(), 14, OLD, body);
    // One with that many findings, which began with that review.
    let began = |review: &str, marks: usize| {
        let mut thread = thread(rabbit(), OLD, "Fixed in b.");
        thread.posts[0].body += &MARK.repeat(marks);
        thread.posts[0].part_of = Some(review.into());
        thread
    };
    let own = |marks| began("pullrequestreview-7", marks);
    let with = |body: &str, threads: Vec<Thread>| {
        after(|_, seen| {
            seen.posts.push(repeats(body));
            seen.threads = threads;
        })
    };
    let two = REVIEW
        .replace("posted: [1]", "posted: [2]")
        .replace("0a1b -->", "0a1b -->\n<!-- actionable-inline:0c -->")
        .replace("nothing.\n", "nothing.\n- Line 9: Rename it.\n");
    assert_eq!(with(REVIEW, vec![own(1)]), Verdict::Mark);
    // Two findings about the same lines share a thread.
    assert_eq!(with(&two, vec![own(2)]), Verdict::Mark);
    assert_eq!(with(&two, vec![own(1), own(1)]), Verdict::Mark);

    // A thread is missing, or isn't known to be from this review.
    let mut unknown = own(1);
    unknown.posts[0].part_of = None;
    let mut other = own(1);
    other.posts[0].author = bot("cursor");
    // An answer in a thread is part of a review too, but didn't begin it.
    let mut answer = began("pullrequestreview-5", 1);
    answer.posts[1].part_of = Some("pullrequestreview-7".into());
    answer.posts[1].body += MARK;
    for (body, threads) in [
        (REVIEW, vec![]),
        (REVIEW, vec![own(0)]),
        (REVIEW, vec![own(2)]),
        (&two, vec![own(1)]),
        (REVIEW, vec![began("pullrequestreview-70", 1)]),
        (REVIEW, vec![unknown]),
        (REVIEW, vec![other]),
        (REVIEW, vec![answer]),
    ] {
        waits(without, |_, seen| {
            seen.posts.push(repeats(body));
            seen.threads = threads;
        });
    }
    // Also in the older layout.
    let old = "<!-- coderabbit-ai-generated:v1 -->\n## Review comments\n\
               <li>One<!-- actionable-inline:0a --></li>";
    assert_eq!(with(old, vec![own(1)]), Verdict::Mark);
    waits(without, |_, seen| seen.posts.push(repeats(old)));
    // Only a review has threads. A comment can quote the mark.
    let quoted = after(|_, seen| {
        let body = "Like `<!-- actionable-inline:0a -->`.";
        seen.posts.push(post(8, rabbit(), 14, body));
    });
    assert_eq!(quoted, Verdict::Mark);
    // An answer that links to the review counts as for others.
    let answered = after(|_, seen| {
        let fixed = post(8, person("owner"), 15, &format!("Fixed in b: {link}"));
        seen.posts.extend([repeats(REVIEW), fixed]);
    });
    assert_eq!(answered, Verdict::Mark);

    // Its threads don't cover what has none.
    for kind in [
        "Outside diff comments:",
        "Nitpick comments:",
        "Architecture findings:",
        "Additional comments:",
        "Something new:",
    ] {
        let more = format!("\n{kind}\nReview comments at @b.rs:\n- Line 1: Fix.\n\nAfter");
        let more = REVIEW.replace("\nAfter", &more);
        assert!(more.contains(kind));
        waits(without, |_, seen| {
            seen.posts.push(repeats(&more));
            seen.threads = vec![own(1)];
        });
    }

    // The threads themselves still count.
    waits("aren't resolved: 1", |_, seen| {
        seen.posts.push(repeats(REVIEW));
        seen.threads = vec![own(1)];
        seen.threads[0].resolved = false;
    });
    asks("closed without a fix", |_, seen| {
        seen.posts.push(repeats(REVIEW));
        seen.threads = vec![own(1)];
        seen.threads[0].posts[1].body = "Not changing this.".into();
    });

    // A go-ahead doesn't excuse a finding that has an open thread.
    let (_, mut seen) = world();
    seen.posts = vec![repeats(REVIEW)];
    assert_eq!(excused(&seen, &rules()), [without]);
    seen.threads = vec![own(1)];
    seen.threads[0].resolved = false;
    assert!(excused(&seen, &rules()).is_empty());
}
