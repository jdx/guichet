//! What the user can approve about a pull request that someone reads. It is the same as on the
//! page, but as new as the copy.

use crate::deploys::{Asked, Site, of_merge};
use crate::pulls::{Settings, is_unanswered};
use guichet_core::{Approval, DeployedPull, PullCopy, ReadAnswer};
use guichet_github::GitHub;
use guichet_store::{Pull, Store};
use jdx_err::Result;
use jiff::{SignedDuration, Timestamp};

/// The page's lists depend on it, but not what is used of them here.
const STUCK_AFTER: SignedDuration = SignedDuration::from_hours(4);

pub async fn of(
    answer: &ReadAnswer,
    github: &impl GitHub,
    store: &Store,
    site: &Asked<impl Site>,
    settings: &Settings<'_>,
    now: Timestamp,
) -> Result<Approval> {
    let ReadAnswer::Read { pull, .. } = answer else {
        return Ok(Approval::default());
    };
    if pull.state == "MERGED" {
        let by = DeployedPull {
            number: pull.number,
            title: pull.title.clone(),
        };
        let commit = pull.merge_commit.as_deref();
        let deployments = of_merge(github, store, site, &pull.repo, commit, by, now).await;
        return Ok(Approval {
            deployments: Some(deployments),
            ..Approval::default()
        });
    }
    let check = settings.approval_check;
    if !pull.lacks_only_approval(check) && !pull.can_approve_below(check) {
        return Ok(Approval::default());
    }
    // The page doesn't list it as ready then either.
    let is_missing = pull.checks.iter().any(|check| check.unreviewed.is_some());
    if is_missing || pull.threads.iter().any(|thread| thread.unanswered) {
        return Ok(Approval::default());
    }
    let reviewers = store.reviewers(pull.repo_id, now).await?;
    if !pull.waiting_for(&reviewers, check, now).is_empty() {
        return Ok(Approval::default());
    }
    // Without the user's name, their own words can't be told from others.
    let me = store.me().await?;
    if me.is_none_or(|(me, _)| is_unanswered(pull, &me, settings, now)) {
        return Ok(Approval::default());
    }
    Ok(Approval {
        unapproved: unapproved(pull, store, now, check).await?,
        ..Approval::default()
    })
}

/// The pull requests to approve for this one. If it is on top of others, they go along, but only
/// if all of them are ready.
async fn unapproved(
    pull: &PullCopy,
    store: &Store,
    now: Timestamp,
    check: &str,
) -> Result<Vec<String>> {
    let lists = store.pulls(STUCK_AFTER, now).await?;
    // A required check can be withdrawn without pushing a new commit.
    let required = pull
        .checks
        .iter()
        .any(|c| c.name == check && c.required && !c.passed());
    let matches = |known: &&Pull| known.url.eq_ignore_ascii_case(&pull.url);
    // Even a PR into the default branch can be the bottom of a linked stack.
    if lists
        .rest
        .iter()
        .chain(&lists.ci)
        .chain(&lists.unreviewed)
        .chain(&lists.stuck)
        .chain(&lists.parked)
        .filter(matches)
        .any(|p| p.stack.is_some() || p.stack_changed)
    {
        return Ok(Vec::new());
    }
    if pull.into_default {
        if let Some(known) = lists.ready.iter().find(matches)
            && ((!required && known.needs_approval == Some(false))
                || known.onto.is_some()
                || known.head.as_ref() != Some(&pull.head))
        {
            return Ok(Vec::new());
        }
        return Ok(vec![pull.url.clone()]);
    }
    // The last look at it can be older than the copy, and what is below may have changed.
    let is_it = |known: &&Pull| {
        known.url.eq_ignore_ascii_case(&pull.url) && known.onto.as_ref() == Some(&pull.onto)
    };
    if let Some(known) = lists.ready.iter().find(is_it) {
        let include_top = pull.merge_state != "CLEAN"
            && (required || (known.needs_approval != Some(false) && !known.approved));
        if known.head.as_ref() != Some(&pull.head)
            || (pull.merge_state == "CLEAN" && known.stack.is_none())
        {
            return Ok(Vec::new());
        }
        let below = known
            .below
            .iter()
            .rev()
            .filter(|lower| lower.needs_approval == Some(true) && !lower.approved);
        let below = below.map(|lower| lower.url.clone());
        return Ok(below.chain(include_top.then(|| pull.url.clone())).collect());
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploys::tests::{Fake, Pages, list, workflow_run};
    use guichet_store::ready;
    use serde_json::{Value, json};

    const LINK: &str = "https://github.com/me/widget/pull/7";

    fn time(minute: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + 60 * minute).unwrap()
    }

    fn approval(store: &Store, github: &Pages, change: Value) -> Approval {
        let mut pull = json!({ "read_at": time(0), "repo": "me/widget", "repo_id": 1, "number": 7,
            "title": "Add a lever", "url": LINK, "state": "OPEN", "draft": false,
            "mergeable": "MERGEABLE", "merge_state": "BLOCKED", "review": null, "branch": "topic",
            "onto": "main", "into_default": true, "head": "def", "head_at": time(-60), "updated_at": time(-60),
            "checks": [{ "name": "test", "state": "SUCCESS", "ended": true, "required": true, "url": null }],
            "threads": [], "reviews": [], "comments": [] });
        let change = change.as_object().unwrap().clone();
        pull.as_object_mut().unwrap().extend(change);
        let answer = ReadAnswer::Read {
            pull: serde_json::from_value(pull).unwrap(),
            waiting_for: None,
            failed: None,
            findings: None,
            needs: None,
        };
        let site = Fake::default();
        ready(of(
            &answer,
            github,
            store,
            &Asked::new(&site),
            &Settings {
                machines: "",
                reviewers: "reviewer",
                approval_check: "approval",
            },
            time(0),
        ))
        .unwrap()
    }

    #[test]
    fn there_is_no_link_while_a_review_is_missing_or_a_reply_waits() {
        let store = Store::in_memory().unwrap();
        ready(store.save_me("me", time(0))).unwrap();
        let links = |change| approval(&store, &Pages::default(), change).unapproved;
        let check = |why: Value| {
            json!({ "checks": [{ "name": "Review", "state": "NEUTRAL", "ended": true,
                "required": false, "url": null, "app": "reviewer", "unreviewed": why }] })
        };
        assert_eq!(links(check(Value::Null)), [LINK]);
        assert!(links(check("Review rate limited".into())).is_empty());
        let thread = |unanswered: bool| {
            json!({ "threads": [{ "id": "T", "resolved": true, "outdated": false, "path": "a.rs",
                "line": 1, "unanswered": unanswered, "posts": [] }] })
        };
        assert_eq!(links(thread(false)), [LINK]);
        assert!(links(thread(true)).is_empty());
    }

    #[test]
    fn the_link_is_there_once_only_the_approval_is_missing() {
        let store = Store::in_memory().unwrap();
        let github = Pages::default();
        let links = |change| approval(&store, &github, change).unapproved;
        assert!(links(json!({})).is_empty(), "whose words are whose?");
        ready(store.save_me("me", time(0))).unwrap();
        assert_eq!(links(json!({})), [LINK]);
        // The same words as on the page need an answer.
        let said = |by: &str, kind: &str, minute, body: &str| {
            json!({ "id": 1, "by": { "name": by, "kind": kind }, "body": body, "url": "",
                "at": time(minute), "edited_at": null, "hidden": false })
        };
        let person = said("ann", "User", -20, "Why?");
        assert!(links(json!({ "comments": [person] })).is_empty());
        let answer = said("me", "User", -10, "Because.");
        assert_eq!(links(json!({ "comments": [person, answer] })), [LINK]);
        assert!(links(json!({ "draft": true })).is_empty());
        // A review bot hasn't begun.
        ready(store.saw_reviewer(1, "reviewer", time(0))).unwrap();
        assert!(links(json!({})).is_empty());
        assert!(github.requests.borrow().is_empty());
    }

    #[test]
    fn a_clean_top_still_offers_the_required_lower_approval() {
        let store = Store::in_memory().unwrap();
        ready(store.save_me("me", time(0))).unwrap();
        let found = [6, 7].map(|number| guichet_store::Found {
            repo: "me/widget".into(),
            number,
            title: String::new(),
            created_at: None,
            updated_at: time(-60),
        });
        ready(store.searched(&found, false, time(0), time(5))).unwrap();
        for due in ready(store.due_pulls(time(0), 2)).unwrap() {
            let top = due.number == 7;
            let facts = json!({ "repo_id":1, "head": if top {"def"} else {"abc"}, "base": if top {"abc"} else {"base"},
                "head_at":time(-60), "looked_at":time(0), "updated_at":time(-60),
                "stack":{"number":1,"size":2,"position":due.number-5}, "below": if top {vec![6]} else {vec![]},
                "onto": top.then_some("split"), "finished":true, "approved":top, "needs_approval":!top,
                "auto_merge":true, "release":false, "reviewers":{}, "checks":[],
                "talk":{"read_at":time(0),"blockers":[],"reviewers":{},"threads":0}});
            ready(store.looked_at_pull(&due, &serde_json::from_value(facts).unwrap(), time(5)))
                .unwrap();
        }
        let change = json!({"onto":"split","into_default":false,"merge_state":"CLEAN"});
        assert_eq!(
            approval(&store, &Pages::default(), change).unapproved,
            ["https://github.com/me/widget/pull/6"]
        );
    }

    #[test]
    fn one_on_top_of_another_isnt_approved_alone() {
        let store = Store::in_memory().unwrap();
        let found = guichet_store::Found {
            repo: "me/widget".into(),
            number: 7,
            title: String::new(),
            created_at: None,
            updated_at: time(-60),
        };
        ready(store.searched(&[found], false, time(0), time(5))).unwrap();
        ready(store.save_me("me", time(0))).unwrap();
        let links_onto = |branch| {
            let onto = json!({ "onto": branch, "into_default": false });
            approval(&store, &Pages::default(), onto).unapproved
        };
        let links = || links_onto("split");
        assert!(links().is_empty(), "guichet hasn't looked at what is below");
        let mut facts = json!({ "repo_id": 1, "head": "def", "head_at": time(-60), "looked_at": time(0),
            "updated_at": time(-60), "below": [6], "onto": "split", "finished": true, "approved": false, "release": false, "reviewers": {},
            "checks": [], "talk": { "read_at": time(0), "blockers": [], "reviewers": {}, "threads": 0 } });
        let looked = |facts: &Value, minute| {
            let due = ready(store.due_pulls(time(minute), 1)).unwrap().remove(0);
            let facts = serde_json::from_value(facts.clone()).unwrap();
            ready(store.looked_at_pull(&due, &facts, time(minute + 30))).unwrap();
        };
        looked(&facts, 0);
        assert!(links().is_empty(), "the lower one isn't ready");
        facts["below"] = json!([]);
        looked(&facts, 30);
        assert_eq!(links(), [LINK]);
        facts["needs_approval"] = json!(false);
        facts["approved"] = json!(true);
        looked(&facts, 60);
        let withdrawn = json!({"onto":"split","into_default":false,"checks":[
            {"name":"test","state":"SUCCESS","ended":true,"required":true,"url":null},
            {"name":"approval","state":"FAILURE","ended":true,"required":true,"url":null}]});
        assert_eq!(
            approval(&store, &Pages::default(), withdrawn).unapproved,
            [LINK]
        );
        assert!(
            links_onto("other").is_empty(),
            "it is on top of another one now"
        );
    }

    #[test]
    fn a_merged_one_has_deployments_instead() {
        let store = Store::in_memory().unwrap();
        ready(store.save_me("me", time(0))).unwrap();
        let github = Pages::default();
        github.set(
            "repos/me/widget/actions/runs?head_sha=abc&per_page=100",
            list(&[workflow_run(1, "abc", "queued")]),
        );
        let merged = json!({ "state": "MERGED", "merge_commit": "abc" });
        let approval = approval(&store, &github, merged);
        assert!(approval.unapproved.is_empty());
        assert_eq!(approval.deployments.unwrap().running, 1);
    }
}
