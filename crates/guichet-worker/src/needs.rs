//! What a pull request may need from whoever works on it: a check that failed, a conflict, a
//! finding, or an answer to a person. `guichet wait --until-needed` ends when something is new
//! in here. When it isn't clear, something counts: a needless look is better than a missed finding.

use crate::look::People;
use crate::pulls::SAME_REVIEW;
use guichet_core::reviews::{agrees, announced, has_findings, hidden_lines, in_thread, is_unread};
use guichet_core::{Check, Need, NeedKind, Post, PullCopy, Thread};
use std::collections::BTreeSet;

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
    written_by(pull, people, Some(people))
}

/// The same. `known` is `None` if `people` doesn't have the user's name.
fn written_by(pull: &PullCopy, people: &People<'_>, known: Option<&People<'_>>) -> Vec<Need> {
    let mut needs = Vec::new();
    let mut add = |post: &Post, may_be_finding: bool| {
        let what = match who(post, people) {
            Who::Person => NeedKind::Person,
            Who::Machine if may_be_finding => NeedKind::Findings,
            Who::Machine | Who::User => return,
        };
        needs.push(need(what, post));
    };
    for thread in &pull.threads {
        let open = match thread.resolved {
            true => unanswered(thread, known),
            // Whoever answered there, it is for the bots to agree.
            false => {
                let posts = said(thread);
                let answer =
                    (posts.iter()).rposition(|post| !matches!(who(post, people), Who::Machine));
                last_words(&posts, answer.map_or(0, |answer| answer + 1))
            }
        };
        for post in &thread.posts {
            add(post, open.iter().any(|open| std::ptr::eq(*open, post)));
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

fn need(what: NeedKind, post: &Post) -> Need {
    Need {
        what,
        name: post.who().into(),
        url: Some(post.url.clone()),
        at: Some(post.changed_at()),
    }
}

/// What may still be an open finding: what bots wrote, and what a person replied in a thread that is
/// resolved. Only the latter depends on the user's name.
pub(crate) fn findings(pull: &PullCopy, me: Option<&str>, machines: &str) -> Vec<Need> {
    let people = People::new(me.unwrap_or_default(), machines);
    let known = me.map(|_| &people);
    let mut needs = written_by(pull, &people, known);
    needs.retain(|need| need.what == NeedKind::Findings);
    for thread in pull.threads.iter().filter(|thread| thread.resolved) {
        let posts = unanswered(thread, known).into_iter();
        let persons = posts.filter(|post| matches!(who(post, &people), Who::Person));
        needs.extend(persons.map(|post| need(NeedKind::Person, post)));
    }
    needs
}

/// Mark the resolved threads in which someone wrote after the user's last answer.
pub(crate) fn mark_unanswered(pull: &mut PullCopy, me: Option<&str>, machines: &str) {
    let people = me.map(|me| People::new(me, machines));
    for thread in &mut pull.threads {
        thread.unanswered = thread.resolved && !unanswered(thread, people.as_ref()).is_empty();
    }
}

/// Whether the user's name makes a difference for [`unanswered`]. If only one account that isn't a
/// bot's wrote in a thread, bots answer that one, whoever it is.
pub(crate) fn depends_on_name(pull: &PullCopy) -> bool {
    let several = |thread: &Thread| {
        let persons = thread.posts.iter().filter(|post| !is_bot(post));
        let names: BTreeSet<_> = persons.map(|post| post.who().to_lowercase()).collect();
        names.len() > 1
    };
    (pull.threads.iter()).any(|thread| thread.resolved && several(thread))
}

/// What others wrote in a thread after the user's last answer, unless they agree: the last words of
/// each. If the user wrote nothing there, this is what bots wrote after the last answer of anyone
/// else. Without `people`, nobody knows who of several persons is the user, so all may be others.
fn unanswered<'a>(thread: &'a Thread, people: Option<&People<'_>>) -> Vec<&'a Post> {
    let posts = said(thread);
    let mine = people.and_then(|people| {
        posts
            .iter()
            .rposition(|post| matches!(who(post, people), Who::User))
    });
    let from = match (mine, people) {
        (Some(mine), _) => Some(mine),
        (None, Some(_)) => posts.iter().rposition(|post| !is_bot(post)),
        (None, None) => {
            let first = posts.iter().position(|post| !is_bot(post));
            let several = first.is_some_and(|first| {
                let mut later = posts[first..].iter().filter(|post| !is_bot(post));
                later.any(|post| !is_by_same(post, posts[first]))
            });
            match several {
                true => first,
                false => posts.iter().rposition(|post| !is_bot(post)),
            }
        }
    };
    from.map_or_else(Vec::new, |from| last_words(&posts, from + 1))
}

/// The last words of everyone who wrote after that many posts, unless they agree with it.
fn last_words<'a>(posts: &[&'a Post], from: usize) -> Vec<&'a Post> {
    let later = &posts[from..];
    let is_last = |n: usize| !later[n + 1..].iter().any(|post| is_by_same(post, later[n]));
    // A bot can also settle it with an edit of what it wrote first.
    let is_open = |last: &Post| {
        let mut own = posts.iter().filter(|post| is_by_same(post, last));
        // Nothing of the same author comes after it, so only an edit can be newer.
        let is_newer = |post: &Post| post.changed_at() > last.changed_at();
        !is_settled(last) && !own.any(|post| is_newer(post) && is_settled(post))
    };
    let last = later.iter().enumerate().filter(|(n, _)| is_last(*n));
    last.map(|(_, post)| *post)
        .filter(|post| is_open(post))
        .collect()
}

/// GitHub says so. A machine in the settings can have the account of a person.
fn is_bot(post: &Post) -> bool {
    post.by.as_ref().is_some_and(|by| by.kind == "Bot")
}

fn is_by_same(one: &Post, other: &Post) -> bool {
    let kind = |post: &Post| post.by.as_ref().map(|by| by.kind.clone());
    one.who().eq_ignore_ascii_case(other.who()) && kind(one) == kind(other)
}

/// What was written in a thread, without a bot's answer that it hasn't read the one before.
fn said(thread: &Thread) -> Vec<&Post> {
    let posts = thread.posts.iter();
    posts
        .filter(|post| !(is_bot(post) && is_unread(&post.body)))
        .collect()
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

/// CodeRabbit agrees, takes a finding back, or adds to it that it was fixed. It closes the thread
/// too, but a bit later. What a person writes never counts as that.
fn is_settled(post: &Post) -> bool {
    if !is_bot(post) {
        return false;
    }
    let marks = [
        "<!-- <review_comment_addressed> -->",
        "<!-- <review_comment_withdrawn> -->",
    ];
    let last = post.body.trim_end().lines().last().unwrap_or_default();
    agrees(&post.body)
        || hidden_lines(&post.body).any(|line| marks.contains(&line))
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
        let names: Vec<_> = findings(&pull, None, "robot")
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

    /// CodeRabbit agrees.
    const AGREED: &str = "<!-- coderabbit-ai-generated:v1 -->\nThanks.\n\nReview thread resolved.";
    const UNREAD: &str = "<!-- coderabbit-ai-generated:v1 -->\n### Rate Limit Exceeded\n\n\
        CodeRabbit didn't process this message and won't process it later.";

    fn at(post: Value, minute: u32) -> Value {
        with(
            post,
            json!({ "at": format!("2027-01-15T07:{minute:02}:00Z") }),
        )
    }

    /// Whose replies in a resolved thread end a `guichet wait`, and whether it is marked.
    fn replies(me: Option<&str>, posts: Value) -> Vec<String> {
        let mut pull = pull(
            json!({ "threads": [{ "id": "T", "resolved": true, "outdated": false,
            "path": "a.rs", "line": 1, "posts": posts }] }),
        );
        let names: Vec<_> = (findings(&pull, me, "robot").into_iter())
            .map(|need| need.name)
            .collect();
        mark_unanswered(&mut pull, me, "robot");
        assert_eq!(pull.threads[0].unanswered, !names.is_empty(), "{names:?}");
        names
    }

    #[test]
    fn a_reply_in_a_resolved_thread_counts_until_it_is_answered() {
        let finding = || post("bot", "This is wrong");
        let mine = || post("me", "Fixed");
        let no = || post("bot", "Still wrong");
        // With and without the name, because only one person wrote there.
        for me in [Some("me"), None] {
            let replies = |posts| replies(me, posts);
            assert_eq!(replies(json!([finding(), mine(), no()])), ["bot"]);
            assert_eq!(replies(json!([finding(), mine()])), [""; 0]);
            assert_eq!(replies(json!([finding(), mine(), no(), mine()])), [""; 0]);
            // Nobody has answered the finding. It can be fixed anyway.
            assert_eq!(replies(json!([finding()])), [""; 0]);
            assert_eq!(replies(json!([finding(), no()])), [""; 0]);
            for settled in [AGREED, UNREAD] {
                let posts = json!([finding(), mine(), post("bot", settled)]);
                assert_eq!(replies(posts), [""; 0], "{settled}");
            }
            // That it hasn't read something takes nothing back. That it agrees does.
            let unread = json!([finding(), mine(), no(), post("bot", UNREAD)]);
            assert_eq!(replies(unread), ["bot"]);
            let agreed = json!([finding(), mine(), no(), post("bot", AGREED)]);
            assert_eq!(replies(agreed), [""; 0]);
            // The agreement of one bot says nothing about what another one wrote.
            let other = json!([finding(), mine(), no(), post("otherbot", AGREED)]);
            assert_eq!(replies(other), ["bot"]);
        }
        // It marks its finding as fixed later.
        let body = "This is wrong\n<!-- <review_comment_addressed> -->";
        let marked = |minute: u32| {
            let edited = json!({ "edited_at": format!("2027-01-15T07:{minute:02}:00Z") });
            with(post("bot", body), edited)
        };
        let posts = |minute| json!([marked(minute), at(mine(), 10), at(no(), 20)]);
        assert_eq!(replies(Some("me"), posts(30)), [""; 0]);
        for before in [15, 20] {
            assert_eq!(replies(Some("me"), posts(before)), ["bot"]);
        }
        // A program with an account of a person has answered.
        let by = json!({ "by": { "name": "robot", "kind": "User" } });
        let program = json!([finding(), with(post("robot", "Fixed"), by), no()]);
        assert_eq!(replies(Some("me"), program), ["bot"]);
    }

    #[test]
    fn a_persons_reply_in_a_resolved_thread_needs_the_users_name() {
        let ann = || post("ann", "I don't think so");
        let finding = || post("bot", "This is wrong");
        let mine = || post("me", "Fixed");
        let posts = || json!([finding(), mine(), ann()]);
        assert_eq!(replies(Some("me"), posts()), ["ann"]);
        assert_eq!(
            replies(Some("ME"), json!([finding(), ann(), mine()])),
            [""; 0]
        );
        // What a person writes isn't taken for agreement, whatever it is.
        let quoted = json!([finding(), mine(), post("ann", AGREED)]);
        assert_eq!(replies(Some("me"), quoted), ["ann"]);
        // Someone else's pull request. A bot answers the last person.
        let others = json!([finding(), ann()]);
        assert_eq!(replies(Some("me"), others), [""; 0]);
        let others = json!([finding(), ann(), post("bot", "No")]);
        assert_eq!(replies(Some("me"), others), ["bot"]);
        // Nobody knows who of them is the user.
        assert_eq!(replies(None, posts()), ["ann"]);

        let depends = |resolved, posts| {
            let pull = pull(json!({ "threads": [{ "id": "T", "resolved": resolved,
                "outdated": false, "path": "a.rs", "line": 1, "posts": posts }] }));
            depends_on_name(&pull)
        };
        assert!(depends(true, posts()));
        assert!(!depends(false, posts()));
        assert!(!depends(true, json!([finding(), mine(), post("ME", "Hi")])));
        // A program with an account of a person can be the last one, or the user.
        let by = json!({ "by": { "name": "robot", "kind": "User" } });
        let robot = || with(post("robot", "Rebased"), by.clone());
        let last = json!([finding(), mine(), post("bot", "No"), robot()]);
        assert!(depends(true, last.clone()));
        for me in [Some("me"), None] {
            assert_eq!(replies(me, last.clone()), ["bot", "robot"]);
        }
        let last = json!([finding(), robot(), mine()]);
        assert!(depends(true, last.clone()));
        assert_eq!(replies(Some("me"), last), [""; 0]);
    }

    #[test]
    fn an_open_thread_goes_by_the_same_rules() {
        let (finding, mine) = (|| post("bot", "Wrong"), || post("me", "Fixed"));
        for settled in [AGREED, UNREAD] {
            let posts = json!([finding(), mine(), post("bot", settled)]);
            assert_eq!(thread(false, posts.clone()), [], "{settled}");
            assert_eq!(thread(true, posts), [], "{settled}");
        }
        let posts = json!([finding(), mine(), post("bot", "No")]);
        assert_eq!(thread(true, posts), found("bot"));
        // Another bot agrees, with and without an answer before it.
        let other = || post("otherbot", AGREED);
        let posts = json!([finding(), mine(), post("bot", "No"), other()]);
        assert_eq!(thread(false, posts), found("bot"));
        assert_eq!(thread(false, json!([finding(), other()])), found("bot"));
        // A program with an account of a person has found something.
        let by = json!({ "by": { "name": "robot", "kind": "User" } });
        let posts = json!([with(post("robot", "Wrong"), by)]);
        assert_eq!(thread(false, posts), found("robot"));
    }
}
