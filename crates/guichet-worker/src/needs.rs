//! What a pull request may need from whoever works on it: a check that failed, a conflict, a
//! finding, or an answer to a person. `guichet wait --until-needed` ends when something is new
//! in here. When it isn't clear, something counts: a needless look is better than a missed finding.

use crate::look::People;
use crate::pulls::SAME_REVIEW;
use guichet_core::reviews::{announced, has_findings, hidden_lines, in_thread};
use guichet_core::{Check, Need, NeedKind, Post, PullCopy};

/// What GitHub says about it.
pub(crate) fn state(pull: &PullCopy, approval_check: &str) -> Vec<Need> {
    let conflict = (pull.mergeable == "CONFLICTING").then(|| Need {
        what: NeedKind::Conflict,
        // With another commit, someone has tried to solve it.
        name: format!(
            "{} at {}",
            pull.onto,
            pull.head.get(..7).unwrap_or(&pull.head)
        ),
        url: None,
        at: None,
    });
    conflict
        .into_iter()
        .chain(failed(pull, approval_check))
        .collect()
}

/// The checks that have failed.
pub(crate) fn failed(pull: &PullCopy, approval_check: &str) -> Vec<Need> {
    // That one waits for the user.
    let checks = (pull.checks.iter())
        .filter(|check| check.failed() && check.name != approval_check)
        .filter(|check| !is_replaced(check, &pull.checks));
    let checks = checks.map(|check| Need {
        what: NeedKind::Check,
        name: check.name.clone(),
        url: check.url.clone(),
        at: check.ended_at,
    });
    checks.collect()
}

/// It was cancelled, and the same check was started again. An older run can end later than this one.
fn is_replaced(old: &Check, checks: &[Check]) -> bool {
    old.state == "CANCELLED"
        && (checks.iter())
            .filter(|new| new.name == old.name && new.app == old.app)
            .any(|new| match (new.started_at, old.started_at) {
                (Some(new), Some(old)) if new != old => new > old,
                _ => !new.ended || old.ended_at.is_some() && new.ended_at > old.ended_at,
            })
}

/// What people and bots wrote. The texts have to be as GitHub has them, with what bots hide there.
pub(crate) fn written(pull: &PullCopy, people: &People<'_>) -> Vec<Need> {
    let mut needs = Vec::new();
    let mut add = |post: &Post, may_be_finding: bool| {
        let what = match who(post, people) {
            Who::Person => NeedKind::Person,
            Who::Machine if may_be_finding => NeedKind::Findings,
            Who::Machine | Who::User => return,
        };
        needs.push(Need {
            what,
            name: post.who().into(),
            url: Some(post.url.clone()),
            at: Some(post.changed_at()),
        });
    };
    for thread in &pull.threads {
        for (n, post) in thread.posts.iter().enumerate() {
            let is_last = n + 1 == thread.posts.len();
            add(post, is_last && !thread.resolved && !is_settled(post));
        }
    }
    for review in &pull.reviews {
        let (post, state) = (&review.post, &*review.state);
        // Every reply on the code is a review of its own, without a text.
        if state == "COMMENTED" && post.body.trim().is_empty() {
            continue;
        }
        add(
            post,
            state == "CHANGES_REQUESTED"
                || has_findings(&post.body, true)
                || lacks_threads(post, pull),
        );
    }
    for comment in &pull.comments {
        add(&comment.post, has_findings(&comment.post.body, false));
    }
    needs
}

/// What bots wrote that may still be an open finding. Nobody has to know the user's name for that.
pub(crate) fn findings(pull: &PullCopy, machines: &str) -> Vec<Need> {
    let mut needs = written(pull, &People::new("", machines));
    needs.retain(|need| need.what == NeedKind::Findings);
    needs
}

/// CodeRabbit announced another number of findings than its threads have, so one may be only in
/// the review. A thread that could be of two reviews is of none.
fn lacks_threads(review: &Post, pull: &PullCopy) -> bool {
    let count = announced(&review.body);
    let of = |thread: &Post, review: &Post| {
        thread.who() == review.who() && thread.at.duration_since(review.at).abs() <= SAME_REVIEW
    };
    let is_own = |thread: &&Post| {
        let announces = pull.reviews.iter().map(|review| &review.post);
        let announces = announces.filter(|review| announced(&review.body) > 0);
        of(thread, review) && announces.filter(|review| of(thread, review)).count() == 1
    };
    let threads = pull.threads.iter().filter_map(|t| t.posts.first());
    let own = threads.filter(is_own).map(|first| in_thread(&first.body));
    count > 0 && own.sum::<usize>() != count
}

enum Who {
    User,
    Machine,
    Person,
}

fn who(post: &Post, people: &People<'_>) -> Who {
    match &post.by {
        Some(by) if by.kind == "Bot" || people.is_machine(&by.name) => Who::Machine,
        Some(by) if people.is_my_name(&by.name) => Who::User,
        _ => Who::Person,
    }
}

/// CodeRabbit takes a finding back, or adds to it that it was fixed. It closes the thread too,
/// but a bit later.
fn is_settled(post: &Post) -> bool {
    let marks = [
        "<!-- <review_comment_addressed> -->",
        "<!-- <review_comment_withdrawn> -->",
    ];
    let last = post.body.trim_end().lines().last().unwrap_or_default();
    hidden_lines(&post.body).any(|line| marks.contains(&line))
        || post.edited_at.is_some() && last.starts_with("✅ Addressed in commit")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn pull(change: Value) -> PullCopy {
        let mut pull = json!({
            "read_at": "2027-01-15T08:00:00Z", "repo": "example/widget", "number": 7, "title": "",
            "url": "", "state": "OPEN", "draft": false, "mergeable": "MERGEABLE",
            "merge_state": "CLEAN", "review": null, "branch": "topic", "onto": "main",
            "head": "abcdef0123", "head_at": "2027-01-15T06:00:00Z",
            "updated_at": "2027-01-15T06:00:00Z", "checks": [], "threads": [], "reviews": [],
            "comments": [],
        });
        let change = change.as_object().unwrap().clone();
        pull.as_object_mut().unwrap().extend(change);
        serde_json::from_value(pull).unwrap()
    }

    fn post(by: &str, body: &str) -> Value {
        let kind = if by.ends_with("bot") { "Bot" } else { "User" };
        json!({ "id": 1, "by": { "name": by, "kind": kind }, "at": "2027-01-15T07:00:00Z",
            "edited_at": null, "url": format!("https://example.com/{by}"), "body": body })
    }

    fn with(mut post: Value, more: Value) -> Value {
        let more = more.as_object().unwrap().clone();
        post.as_object_mut().unwrap().extend(more);
        post
    }

    /// Who wrote something that counts.
    fn who(change: Value) -> Vec<(NeedKind, String)> {
        let people = People::new("me", "robot");
        let needs = written(&pull(change), &people).into_iter();
        needs.map(|need| (need.what, need.name)).collect()
    }

    fn comment(post: Value) -> Vec<(NeedKind, String)> {
        who(json!({ "comments": [with(post, json!({ "hidden": false }))] }))
    }

    fn review(state: &str, post: Value) -> Vec<(NeedKind, String)> {
        who(json!({ "reviews": [with(post, json!({ "state": state, "commit": null }))] }))
    }

    fn thread(resolved: bool, posts: Value) -> Vec<(NeedKind, String)> {
        who(
            json!({ "threads": [{ "id": "T", "resolved": resolved, "outdated": false,
            "path": "a.rs", "line": 1, "posts": posts }] }),
        )
    }

    fn found(by: &str) -> Vec<(NeedKind, String)> {
        vec![(NeedKind::Findings, by.into())]
    }

    fn person(by: &str) -> Vec<(NeedKind, String)> {
        vec![(NeedKind::Person, by.into())]
    }

    #[test]
    fn a_failed_check_and_a_conflict_count() {
        let check = |name: &str, state: &str, ended_at: Option<&str>| {
            json!({ "name": name, "state": state, "ended": ended_at.is_some(), "required": false,
                "url": null, "ended_at": ended_at })
        };
        let names = |checks: Value| -> Vec<String> {
            let pull = pull(json!({ "checks": checks }));
            let needs = state(&pull, "approval").into_iter();
            needs.map(|need| need.name).collect()
        };
        let (early, late) = (Some("2027-01-15T07:00:00Z"), Some("2027-01-15T07:10:00Z"));
        assert_eq!(
            names(json!([
                check("test", "FAILURE", early),
                check("slow", "TIMED_OUT", early),
                check("lint", "SUCCESS", early),
                check("docs", "SKIPPED", early),
                check("deploy", "IN_PROGRESS", None),
                check("approval", "FAILURE", early),
            ])),
            ["test", "slow"]
        );
        // A second run has cancelled the first one.
        let cancelled = || check("test", "CANCELLED", early);
        assert_eq!(names(json!([cancelled()])), ["test"]);
        for (new, expected) in [
            (check("test", "QUEUED", None), 0),
            (check("test", "SUCCESS", late), 0),
            (check("test", "FAILURE", late), 1),
            (check("test", "SUCCESS", early), 1),
            (check("other", "SUCCESS", late), 1),
        ] {
            assert_eq!(names(json!([cancelled(), new])).len(), expected);
        }
        // An older run doesn't replace it, whenever that ends.
        let started = |check: Value, at: &str| with(check, json!({ "started_at": at }));
        let (first, second) = ("2027-01-15T06:00:00Z", "2027-01-15T06:30:00Z");
        for new in [
            check("test", "IN_PROGRESS", None),
            check("test", "SUCCESS", late),
        ] {
            let pair = |old, other| json!([started(cancelled(), old), started(new.clone(), other)]);
            assert_eq!(names(pair(second, first)), ["test"]);
            assert!(names(pair(first, second)).is_empty());
        }
        let mut other_app = check("test", "QUEUED", None);
        other_app["app"] = "other".into();
        assert_eq!(names(json!([cancelled(), other_app])), ["test"]);

        let conflict = |mergeable: &str| state(&pull(json!({ "mergeable": mergeable })), "");
        assert_eq!(conflict("CONFLICTING")[0].name, "main at abcdef0");
        assert!(conflict("UNKNOWN").is_empty());
    }

    #[test]
    fn what_a_person_writes_counts() {
        assert_eq!(comment(post("ann", "Hi")), person("ann"));
        assert_eq!(comment(post("me", "Hi")), []);
        assert_eq!(comment(post("ROBOT", "Hi")), []);
        // The account was deleted.
        assert_eq!(
            comment(with(post("", "Hi"), json!({ "by": null }))),
            person("ghost")
        );
        assert_eq!(review("APPROVED", post("ann", "")), person("ann"));
        assert_eq!(review("COMMENTED", post("ann", "")), []);
        // Also in the middle of a thread that is closed.
        let posts = json!([post("me", "Done"), post("ann", "No"), post("me", "Now")]);
        assert_eq!(thread(true, posts), person("ann"));
        // An edit is something new.
        let edited = with(
            post("ann", "Hi"),
            json!({ "hidden": false, "edited_at": "2027-01-15T07:30:00Z" }),
        );
        let needs = written(
            &pull(json!({ "comments": [edited] })),
            &People::new("me", ""),
        );
        assert_eq!(needs[0].at.unwrap().to_string(), "2027-01-15T07:30:00Z");
    }

    #[test]
    fn a_bot_counts_only_with_findings() {
        // It has started, is at its limit, or shows how far it is.
        for body in [
            "<!-- coderabbit-ai-generated:v1 -->\nCurrently processing new changes",
            "Review limit reached",
            "### Deploy preview\nReady",
        ] {
            assert_eq!(comment(post("bot", body)), [], "{body}");
        }
        let outside = "<!-- coderabbit-ai-generated -->\nOutside diff range comments (1)";
        assert_eq!(comment(post("bot", outside)), found("bot"));
        assert_eq!(review("COMMENTED", post("bot", outside)), found("bot"));
        // A review that nobody knows may be one.
        assert_eq!(review("COMMENTED", post("bot", "Look")), found("bot"));
        assert_eq!(review("CHANGES_REQUESTED", post("bot", "")), found("bot"));
        for body in [
            "",
            "<!-- BUGBOT_REVIEW -->\nFound no issues",
            "<!-- BUGBOT_REVIEW -->\n<!-- BUGBOT_REVIEW_STALE -->\nStale",
        ] {
            assert_eq!(review("COMMENTED", post("bot", body)), [], "{body}");
        }
    }

    #[test]
    fn a_review_that_repeats_its_threads_counts_only_if_one_is_missing() {
        let with = |announced: usize, marks: usize, by: &str, at: &str| {
            let body = "<!-- cr-indicator-types:potential_issue -->\n<!-- cr-comment:v1:0a -->\n"
                .repeat(marks);
            let first = with(post(by, &body), json!({ "at": at }));
            let review = post("bot", &crate::pulls::tests::repeating(announced));
            who(json!({
                "reviews": [with(review, json!({ "state": "COMMENTED", "commit": null }))],
                "threads": [{ "id": "T", "resolved": true, "outdated": false, "path": "a.rs",
                    "line": 1, "posts": [first] }],
            }))
        };
        let (same, later) = ("2027-01-15T07:00:01Z", "2027-01-15T07:10:00Z");
        assert_eq!(with(1, 1, "bot", same), []);
        assert_eq!(with(2, 2, "bot", same), []);
        assert_eq!(with(2, 1, "bot", same), found("bot"));
        assert_eq!(with(1, 1, "bot", later), found("bot"));
        assert_eq!(with(1, 1, "other-bot", same), found("bot"));
    }

    #[test]
    fn a_bots_thread_counts_until_it_is_settled() {
        let finding = || post("bot", "This is wrong");
        assert_eq!(thread(false, json!([finding()])), found("bot"));
        assert_eq!(thread(true, json!([finding()])), []);
        let me = post("me", "Fixed");
        assert_eq!(thread(false, json!([finding(), me])), []);
        // It doesn't agree.
        let posts = json!([finding(), me, post("bot", "Still wrong")]);
        assert_eq!(thread(false, posts), found("bot"));
        let pull = pull(
            json!({ "threads": [{ "id": "T", "resolved": false, "outdated": false,
            "path": "a.rs", "line": 1, "posts": [post("robot", "Wrong")] },
            { "id": "U", "resolved": false, "outdated": false, "path": "a.rs", "line": 1,
            "posts": [finding(), me] }] }),
        );
        let names: Vec<_> = findings(&pull, "robot")
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(names, ["robot"], "it needs no name of the user");
        let withdrawn = post("bot", "Right.\n<!-- <review_comment_withdrawn> -->");
        assert_eq!(thread(false, json!([finding(), me, withdrawn])), []);
        for quote in [
            "`<review_comment_addressed>` is a mark",
            "```\n<!-- <review_comment_addressed> -->\n```",
            "~~~\n```\n~~~~ a\n<!-- <review_comment_addressed> -->\n~~~",
        ] {
            assert_eq!(thread(false, json!([post("bot", quote)])), found("bot"));
        }
        let body = "This is wrong\n\n✅ Addressed in commit abcdef0\n";
        let edited = json!({ "edited_at": "2027-01-15T07:30:00Z" });
        let addressed = post("bot", body);
        assert_eq!(thread(false, json!([addressed])), found("bot"));
        assert_eq!(thread(false, json!([with(addressed, edited)])), []);
    }
}
