//! What one look at a pull request finds, from GitHub's answers to the verdict.

use super::*;
use crate::github::{Api, wait};
use guichet_approval::done::{GoAhead, Rules, Verdict, judge};
use guichet_approval::look::{Look, look};
use jdx_err::Result;
use jiff::SignedDuration;

fn rules() -> Rules {
    Rules {
        owner: "octo-agent".into(),
        ci: vec!["github-actions:final".into()],
        reviewers: vec!["coderabbitai".into()],
        quiet_bots: vec![],
        careful: vec![],
        lasts: SignedDuration::from_hours(72),
        patience: SignedDuration::from_hours(2),
    }
}

pub fn check_run(app: Option<&str>, name: &str, conclusion: Option<&str>) -> Value {
    json!({
        "__typename": "CheckRun",
        "name": name,
        "status": if conclusion.is_some() { "COMPLETED" } else { "IN_PROGRESS" },
        "conclusion": conclusion,
        "title": null,
        "summary": null,
        "completedAt": conclusion.map(|_| "2026-01-01T00:00:00Z"),
        "checkSuite": { "app": app.map(|app| json!({ "slug": app })) },
    })
}

pub fn comment(number: u64, kind: &str, by: &str) -> Value {
    json!({
        "url": format!("https://github.com/{REPOSITORY}/pull/7#issuecomment-{number}"),
        "createdAt": "2026-01-01T00:00:00Z",
        "lastEditedAt": null,
        "body": "Hello.",
        "author": { "__typename": kind, "login": by },
        "editor": null,
    })
}

/// One pull request that is done.
fn setup() -> Setup {
    let setup = Setup::without_passkey();
    let mut world = setup.github.world();
    world.talk.insert(
        "checks",
        json!([
            check_run(Some("github-actions"), "final", Some("SUCCESS")),
            check_run(Some("coderabbitai"), "CodeRabbit", Some("SUCCESS")),
        ]),
    );
    drop(world);
    setup
}

impl Setup {
    fn look(&self, before: Option<&Look>, now: Timestamp) -> Result<Look> {
        let before = before.map(Look::before);
        wait(look(
            Api(&self.app.desk.github),
            REPOSITORY,
            7,
            "octo-agent",
            before.as_ref(),
            now,
        ))
    }

    pub fn talk(&self, name: &'static str, value: Value) {
        self.github.world().talk.insert(name, value);
    }

    /// What happens with a go-ahead from an hour ago, if this is all that is new.
    fn verdict(&self, before: &Look) -> Verdict {
        let now = before.seen.now + SignedDuration::from_hours(1);
        let seen = self.look(Some(before), now).unwrap().seen;
        judge(&GoAhead::new(&before.seen), &seen, &rules())
    }
}

#[test]
fn a_pull_request_that_is_done_can_be_marked() {
    let setup = setup();
    let first = setup.look(None, Timestamp::now()).unwrap();
    assert_eq!(first.seen.changes[0].path, "src/lib.rs");
    assert_eq!(setup.verdict(&first), Verdict::Mark);
    // Looking doesn't change anything, and takes a token that can't.
    let world = setup.github.world();
    assert!(world.posts.is_empty());
    assert!(
        world
            .tokens
            .iter()
            .all(|t| t["permissions"]["checks"] == "read")
    );
}

#[test]
fn a_later_look_notices_what_is_new() {
    let setup = setup();
    let first = setup.look(None, Timestamp::now()).unwrap();
    let asks = |why: &str| match setup.verdict(&first) {
        Verdict::Ask(reasons) => assert!(reasons.iter().any(|r| r.contains(why)), "{reasons:?}"),
        other => panic!("{other:?} instead of asking: {why}"),
    };
    let waits = |why: &str| match setup.verdict(&first) {
        Verdict::Wait(reasons) => assert!(reasons.iter().any(|r| r.contains(why)), "{reasons:?}"),
        other => panic!("{other:?} instead of waiting: {why}"),
    };
    let undo = |name| setup.github.world().talk.remove(name);

    setup.talk("comments", json!([comment(1, "User", "someone")]));
    asks("someone wrote");
    // A person can have the name of a bot, but not be one.
    setup.talk("comments", json!([comment(1, "User", "coderabbitai")]));
    asks("coderabbitai wrote");
    setup.talk("comments", json!([comment(1, "Bot", "coderabbitai")]));
    assert_eq!(setup.verdict(&first), Verdict::Mark);
    let mut edited = comment(1, "Bot", "coderabbitai");
    edited["lastEditedAt"] = "2026-01-01T00:00:05Z".into();
    setup.talk("comments", json!([edited]));
    asks("changed what coderabbitai wrote");
    edited["editor"] = json!({ "__typename": "User", "login": "octo-agent" });
    setup.talk("comments", json!([edited]));
    asks("changed what coderabbitai wrote");
    edited["editor"] = json!({ "__typename": "User", "login": "coderabbitai" });
    setup.talk("comments", json!([edited]));
    asks("changed what coderabbitai wrote");
    edited["editor"] = json!({ "__typename": "Bot", "login": "coderabbitai" });
    setup.talk("comments", json!([edited]));
    assert_eq!(setup.verdict(&first), Verdict::Mark);
    let mut gone = comment(1, "User", "");
    gone["author"] = Value::Null;
    setup.talk("comments", json!([gone]));
    asks("account is gone");
    undo("comments");

    let mut review = comment(2, "Bot", "coderabbitai");
    review["url"] = format!("https://github.com/{REPOSITORY}/pull/7#pullrequestreview-2").into();
    review["commit"] = json!({ "oid": commit('a') });
    review["body"] = "A layout that nobody knows.".into();
    setup.talk("reviews", json!([review]));
    waits("findings without a thread");
    // One that only repeats what has a thread.
    review["body"] = include_str!("../../../guichet-core/src/reviews/review.md").into();
    setup.talk("reviews", json!([review]));
    waits("findings without a thread");
    let mut remark = comment(3, "Bot", "coderabbitai");
    remark["body"] =
        "A bug.\n<!-- cr-indicator-types:potential_issue -->\n<!-- cr-comment:v1:0a -->".into();
    remark["originalCommit"] = json!({ "oid": commit('a') });
    remark["pullRequestReview"] = json!({ "url": review["url"] });
    let thread = json!({
        "id": "T", "isResolved": true, "resolvedBy": { "login": "coderabbitai[bot]" },
        "comments": { "totalCount": 1, "nodes": [remark] },
    });
    setup.talk("threads", json!([thread]));
    assert_eq!(setup.verdict(&first), Verdict::Mark);
    undo("threads");
    undo("reviews");

    let mut remark = comment(3, "Bot", "coderabbitai");
    remark["originalCommit"] = json!({ "oid": commit('a') });
    let mut thread = json!({
        "id": "T", "isResolved": false, "resolvedBy": null,
        "comments": { "totalCount": 1, "nodes": [remark] },
    });
    setup.talk("threads", json!([thread]));
    waits("aren't resolved");
    thread["isResolved"] = true.into();
    thread["resolvedBy"] = json!({ "login": "octo-agent" });
    setup.talk("threads", json!([thread]));
    asks("closed without a fix");
    thread["resolvedBy"] = json!({ "login": "coderabbitai[bot]" });
    setup.talk("threads", json!([thread]));
    assert_eq!(setup.verdict(&first), Verdict::Mark);
    thread["comments"]["totalCount"] = 2.into();
    setup.talk("threads", json!([thread]));
    asks("a long review thread");
    undo("threads");

    setup.talk("mergeable", "CONFLICTING".into());
    waits("conflict");
    setup.talk("mergeable", "UNKNOWN".into());
    waits("doesn't know yet");
    undo("mergeable");
    setup.talk("autoMergeRequest", Value::Null);
    waits("auto-merge is off");
    undo("autoMergeRequest");
    setup.github.world().threads_are_free = true;
    asks("review threads to be resolved");
    setup.github.world().threads_are_free = false;
    assert_eq!(setup.verdict(&first), Verdict::Mark);

    setup.github.push(7, &commit('b'));
    setup.github.files(7, &["src/lib.rs", "Cargo.lock"]);
    asks("a later change touches Cargo.lock");
}

#[test]
fn checks_are_read_as_they_are() {
    let setup = setup();
    let first = setup.look(None, Timestamp::now()).unwrap();
    let verdict = |more: Value| {
        let mut checks = vec![
            check_run(Some("github-actions"), "final", Some("SUCCESS")),
            check_run(Some("coderabbitai"), "CodeRabbit", Some("SUCCESS")),
        ];
        checks.push(more);
        setup.talk("checks", json!(checks));
        setup.verdict(&first)
    };
    let status = |state: &str| json!({ "__typename": "StatusContext", "context": "deploy", "state": state, "createdAt": "2026-01-01T00:00:00Z" });
    let wait = |why: &str| Verdict::Wait(vec![why.into()]);
    assert_eq!(
        verdict(check_run(None, "docs", None)),
        wait("docs is still running")
    );
    assert_eq!(
        verdict(check_run(None, "docs", Some("FAILURE"))),
        wait("docs hasn't passed")
    );
    assert_eq!(
        verdict(check_run(None, "docs", Some("SKIPPED"))),
        Verdict::Mark
    );
    let mut odd = check_run(None, "docs", Some("SUCCESS"));
    odd["conclusion"] = Value::Null;
    assert_eq!(verdict(odd), wait("docs hasn't passed"));
    assert_eq!(verdict(status("PENDING")), wait("deploy is still running"));
    assert_eq!(verdict(status("EXPECTED")), wait("deploy is still running"));
    assert_eq!(verdict(status("ERROR")), wait("deploy hasn't passed"));
    assert_eq!(verdict(status("SUCCESS")), Verdict::Mark);
    // The mark of this program isn't a reason to give it or not.
    let mark = |app: Value| {
        let mut run = check_run(None, "owner-approval", Some("FAILURE"));
        run["checkSuite"]["app"] = app;
        run
    };
    assert_eq!(verdict(mark(Value::Null)), Verdict::Mark);
    let ours = json!({ "slug": "approvals", "databaseId": APP });
    assert_eq!(verdict(mark(ours)), Verdict::Mark);
    // Another app can use the name too.
    let other = json!({ "slug": "other", "databaseId": APP + 1 });
    assert_eq!(verdict(mark(other)), wait("owner-approval hasn't passed"));
}

#[test]
fn long_lists_are_read_to_the_end() {
    let setup = setup();
    let first = setup.look(None, Timestamp::now()).unwrap();
    let mut comments: Vec<_> = (0..230)
        .map(|n| comment(n, "Bot", "coderabbitai"))
        .collect();
    setup.talk("comments", json!(comments));
    assert_eq!(setup.verdict(&first), Verdict::Mark);
    comments.push(comment(230, "User", "someone"));
    setup.talk("comments", json!(comments));
    assert_eq!(
        setup.verdict(&first),
        Verdict::Ask(vec!["someone wrote something".into()])
    );
    // Nothing is read twice, also if another list is longer.
    let seen = setup.look(None, Timestamp::now()).unwrap().seen;
    assert_eq!((seen.posts.len(), seen.checks.len()), (231, 2));

    let mut checks = vec![check_run(Some("github-actions"), "docs", Some("SUCCESS")); 150];
    checks.push(check_run(Some("github-actions"), "last", None));
    setup.talk("comments", json!([]));
    setup.talk("checks", json!(checks));
    let seen = setup.look(None, Timestamp::now()).unwrap().seen;
    assert_eq!(seen.checks.len(), 151);
    assert_eq!(seen.checks[150].conclusion, None);

    // More than it reads.
    comments.truncate(1);
    setup.talk("comments", json!(vec![comments[0].clone(); 501]));
    let seen = setup.look(None, Timestamp::now()).unwrap().seen;
    assert_eq!(seen.unread.len(), 1);
}

#[test]
fn nothing_is_known_if_it_changes_meanwhile() {
    let setup = setup();
    // Between the files and the rest, and between two pages.
    setup.github.world().push_after_files = Some(commit('b'));
    setup.look(None, Timestamp::now()).unwrap_err();
    setup.look(None, Timestamp::now()).unwrap();
    let comments = vec![comment(1, "Bot", "coderabbitai"); 150];
    setup.talk("comments", json!(comments));
    setup.github.world().push_after_query = Some(commit('c'));
    let e = setup.look(None, Timestamp::now()).unwrap_err();
    assert!(e.to_string().contains("changed while"), "{e}");
    for change in [
        ("base", json!({ "ref": "other", "sha": commit('0') })),
        ("merged_at", "2026-12-01T00:00:00Z".into()),
    ] {
        setup.look(None, Timestamp::now()).unwrap();
        let before = setup.github.world().pulls[&7].clone();
        setup.github.world().change_after_query = Some(change);
        let e = setup.look(None, Timestamp::now()).unwrap_err();
        assert!(e.to_string().contains("changed while"), "{e}");
        setup.github.change(7, |pull| *pull = before.clone());
    }
}

#[test]
fn capital_letters_in_a_login_do_not_matter() {
    let setup = setup();
    let github = &setup.app.desk.github;
    let seen = |owner| {
        let look = look(Api(github), REPOSITORY, 7, owner, None, Timestamp::now());
        wait(look).unwrap().seen
    };
    assert!(!seen("octo-agent").for_others);
    assert!(!seen("Octo-Agent").for_others);
    assert!(seen("octo").for_others);
}

#[test]
fn what_the_app_may_not_read_is_no_permission() {
    let setup = setup();
    let others = || {
        let look = setup.look(None, Timestamp::now());
        look.unwrap().seen.for_others
    };
    assert!(!others());
    let issues = |by: Value| {
        let url = format!("https://github.com/{REPOSITORY}/issues/3");
        json!({ "totalCount": 1, "nodes": [{ "url": url, "author": by }] })
    };
    setup.talk(
        "closingIssuesReferences",
        issues(json!({ "login": "octo-agent" })),
    );
    assert!(!others());
    setup.talk(
        "closingIssuesReferences",
        issues(json!({ "login": "someone" })),
    );
    assert!(others());

    // Without the permission, GitHub leaves it out and says so.
    let problem = |path: Value| json!({ "message": "Resource not accessible", "path": path });
    setup.talk("closingIssuesReferences", Value::Null);
    let path = json!(["repository", "pullRequest", "closingIssuesReferences"]);
    setup.github.world().query_errors = vec![problem(path.clone())];
    assert!(others());
    // Anything else that is missing is an error.
    let other = json!(["repository", "pullRequest", "comments", "nodes", 0]);
    setup.github.world().query_errors = vec![problem(path), problem(other)];
    setup.look(None, Timestamp::now()).unwrap_err();
    setup.github.world().query_errors = vec![json!({ "message": "rate limited" })];
    setup.look(None, Timestamp::now()).unwrap_err();
}

#[test]
fn files_are_only_read_again_if_they_can_be_different() {
    let setup = setup();
    let first = setup.look(None, Timestamp::now()).unwrap();
    let later = first.seen.now + SignedDuration::from_mins(9);
    // It would fail if it asked for them.
    setup.github.world().broken_files = Some(7);
    let again = setup.look(Some(&first), later).unwrap();
    assert_eq!(again.seen.changes, first.seen.changes);
    assert_eq!(again.seen.commit_since, first.seen.now);
    setup.look(None, later).unwrap_err();
    setup
        .github
        .change(7, |pull| pull["base"]["sha"] = "e".repeat(40).into());
    setup.look(Some(&first), later).unwrap_err();
    setup.github.world().broken_files = None;

    setup.github.push(7, &commit('b'));
    let next = setup.look(Some(&first), later).unwrap();
    assert_eq!(next.seen.commit_since, later);
    // If some are missing, that stays so.
    setup
        .github
        .change(7, |pull| pull["changed_files"] = 2.into());
    for before in [None, Some(&next)] {
        let look = setup.look(before, later).unwrap();
        let known = before.is_some();
        assert_eq!(look.seen.unread.is_empty(), known);
    }
}

#[test]
fn a_stack_or_another_branch_is_not_for_this() {
    let setup = setup();
    let into_default = || {
        let look = setup.look(None, Timestamp::now());
        look.unwrap().seen.into_default
    };
    assert!(into_default());
    setup.github.stack(&[7]);
    assert!(!into_default());
}

#[test]
fn a_closed_one_is_an_error() {
    let setup = setup();
    setup
        .github
        .change(7, |pull| pull["state"] = "closed".into());
    let e = setup.look(None, Timestamp::now()).unwrap_err();
    assert!(e.to_string().contains("already merged or closed"), "{e}");
}

#[test]
fn issues_are_only_believed_with_the_permission_to_read_them() {
    let setup = setup();
    setup.look(None, Timestamp::now()).unwrap();
    let asked: Vec<_> = (setup.github.world().tokens.iter())
        .map(|token| token["permissions"]["issues"].clone())
        .collect();
    // Only the token that asks for them has it.
    assert_eq!(asked, [Value::Null, json!("read")]);

    let setup = self::setup();
    setup.github.world().no_issues = true;
    let e = setup.look(None, Timestamp::now()).unwrap_err();
    assert!(
        format!("{e:#}").contains("permission to read issues"),
        "{e:#}"
    );
}

#[test]
fn a_file_without_an_id_is_not_compared() {
    let setup = setup();
    let module = json!({ "filename": "vendor/lib", "status": "modified", "sha": null });
    setup.github.world().files_of.insert(7, vec![module]);
    let first = setup.look(None, Timestamp::now()).unwrap();
    assert_eq!(first.seen.unread, ["what is in a file"]);
    // The next look doesn't forget that.
    let again = setup.look(Some(&first), Timestamp::now()).unwrap();
    assert_eq!(again.seen.unread, ["what is in a file"]);
}

#[test]
fn a_go_ahead_does_not_wait_for_a_cancelled_check_with_a_newer_one() {
    let setup = setup();
    let first = setup.look(None, Timestamp::now()).unwrap();
    let last = |suite: u64, conclusion: Option<&str>| {
        let mut check = check_run(Some("github-actions"), "final", conclusion);
        check["checkSuite"]["databaseId"] = suite.into();
        check
    };
    let verdict = |new: Option<&str>, workflows: Option<Vec<Value>>| {
        let rabbit = check_run(Some("coderabbitai"), "CodeRabbit", Some("SUCCESS"));
        let checks = json!([last(1, Some("CANCELLED")), last(2, new), rabbit]);
        setup.talk("checks", checks);
        setup.github.world().workflow_runs = workflows;
        setup.verdict(&first)
    };
    let both = || Some(vec![workflow_run(1, 5, 10), workflow_run(2, 5, 11)]);
    assert_eq!(verdict(Some("SUCCESS"), both()), Verdict::Mark);
    let waits = |verdict| matches!(verdict, Verdict::Wait(_));
    assert!(waits(verdict(Some("FAILURE"), both())));
    assert!(waits(verdict(None, both())));
    let others = vec![workflow_run(1, 5, 10), workflow_run(2, 6, 11)];
    assert!(waits(verdict(Some("SUCCESS"), Some(others))));
    assert!(waits(verdict(Some("SUCCESS"), None)));
    let rabbit = check_run(Some("coderabbitai"), "CodeRabbit", Some("SUCCESS"));
    setup.talk("checks", json!([last(1, Some("CANCELLED")), rabbit]));
    setup.github.world().workflow_runs = both();
    assert!(waits(setup.verdict(&first)));
}
