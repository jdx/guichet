//! Reminds agents to link what they work on in their pull request.

use guichet_core::{InProgress, Item, Link, PullCopy, Started, Worker};

/// What to print after a claim, if a pull request can resolve the item.
///
/// Every agent reads this each time, so it has to stay short. It doesn't say that the line closes
/// the item: for discussions, that takes an action in the repository.
pub fn after_start(answer: &Started) -> Option<String> {
    let (Started::Started { item } | Started::AlreadyYours { item }) = answer else {
        return None;
    };
    let steps = steps(item)?;
    Some(format!(
        "When you open a pull request that resolves it:\n{steps}"
    ))
}

/// What to print after waiting for a pull request, for each item that `by` has claimed in its
/// repository and that it doesn't link. Nothing if guichet can't tell. `claims` are everyone's,
/// and only asked for if they matter.
pub fn after_wait(
    pull: &PullCopy,
    by: &Worker,
    claims: impl FnOnce() -> Option<Vec<InProgress>>,
) -> Vec<String> {
    // Once it is merged, nothing reads the line anymore.
    let links = pull.links.as_ref().filter(|_| pull.is_open());
    let (Some(links), Some(Link { repo, .. })) = (links, Link::parse(&pull.url)) else {
        return Vec::new();
    };
    if by.session.is_empty() {
        return Vec::new();
    }
    let claims = claims().unwrap_or_default().into_iter();
    let claims = claims.filter(|InProgress { item, claim }| {
        claim.by == *by && item.repo.eq_ignore_ascii_case(&repo) && !links.has(item)
    });
    // The session may have claimed it for something else.
    let hint = |InProgress { item, .. }| {
        let steps = steps(&item)?;
        Some(format!(
            "You have claimed {item}, and the description of this pull request doesn't link it. If \
             the pull request is about it:\n{steps}"
        ))
    };
    claims.filter_map(hint).collect()
}

/// How to link it. `None` if a pull request can't resolve it.
fn steps(item: &Item) -> Option<String> {
    // GitHub shows a linked pull request on an issue by itself, but not on a discussion.
    let reply = match item.kind.as_str() {
        "Issue" => "",
        "Discussion" => "\n  - then reply there with a link to the pull request",
        _ => return None,
    };
    Some(format!(
        "  - put this on its own line in the description (`Refs` instead of `Fixes` if it does only a part):
    Fixes {}{reply}",
        item.url()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use guichet_core::{Claim, Links};
    use serde_json::json;

    fn item(kind: &str) -> Item {
        Item {
            id: 1,
            repo: "example/widget".into(),
            kind: kind.into(),
            number: 7,
        }
    }

    #[test]
    fn an_issue_only_needs_the_line() {
        let answer = Started::Started {
            item: item("Issue"),
        };
        assert_eq!(
            after_start(&answer).unwrap(),
            "When you open a pull request that resolves it:
  - put this on its own line in the description (`Refs` instead of `Fixes` if it does only a part):
    Fixes https://github.com/example/widget/issues/7"
        );
    }

    #[test]
    fn a_discussion_also_needs_a_reply() {
        let answer = Started::Started {
            item: item("Discussion"),
        };
        assert_eq!(
            after_start(&answer).unwrap(),
            "When you open a pull request that resolves it:
  - put this on its own line in the description (`Refs` instead of `Fixes` if it does only a part):
    Fixes https://github.com/example/widget/discussions/7
  - then reply there with a link to the pull request"
        );
    }

    #[test]
    fn a_claim_that_was_yours_already_gets_it_too() {
        let answer = Started::AlreadyYours {
            item: item("Issue"),
        };
        assert!(after_start(&answer).is_some());
    }

    #[test]
    fn nothing_for_a_pull_request_or_an_unknown_kind() {
        for kind in ["PullRequest", "Release"] {
            for answer in [
                Started::Started { item: item(kind) },
                Started::AlreadyYours { item: item(kind) },
            ] {
                assert_eq!(after_start(&answer), None, "{kind}");
            }
        }
    }

    #[test]
    fn nothing_without_a_claim() {
        let taken = Started::Taken {
            item: item("Issue"),
            claim: Claim {
                by: Worker {
                    agent: "codex".into(),
                    session: "1".into(),
                },
                since: "2026-01-31T12:00:00Z".parse().unwrap(),
            },
        };
        assert_eq!(after_start(&taken), None);
        assert_eq!(after_start(&Started::Unknown), None);
    }

    fn by(session: &str) -> Worker {
        Worker {
            agent: "claude".into(),
            session: session.into(),
        }
    }

    fn claim(kind: &str, session: &str) -> InProgress {
        InProgress {
            item: item(kind),
            claim: Claim {
                by: by(session),
                since: "2027-01-15T06:00:00Z".parse().unwrap(),
            },
        }
    }

    fn pull(description: &str) -> PullCopy {
        let links = Links::read("example/widget", description, []);
        serde_json::from_value(json!({
            "read_at": "2027-01-15T06:00:00Z", "repo": "example/widget", "number": 8, "title": "",
            "url": "https://github.com/example/widget/pull/8", "state": "OPEN", "draft": false,
            "mergeable": "MERGEABLE", "merge_state": "CLEAN", "review": null, "branch": "topic",
            "onto": "main", "head": "abc", "head_at": "2027-01-15T06:00:00Z",
            "updated_at": "2027-01-15T06:00:00Z", "links": links, "checks": [], "threads": [],
            "reviews": [], "comments": [],
        }))
        .unwrap()
    }

    fn hints(pull: &PullCopy, claims: Vec<InProgress>) -> Vec<String> {
        after_wait(pull, &by("1"), || Some(claims))
    }

    #[test]
    fn a_claimed_item_that_isnt_linked_is_named() {
        assert_eq!(
            hints(&pull("Requested in #7"), vec![claim("Issue", "1")]),
            ["You have claimed example/widget#7, and the description of this pull request doesn't link it. If the pull request is about it:
  - put this on its own line in the description (`Refs` instead of `Fixes` if it does only a part):
    Fixes https://github.com/example/widget/issues/7"]
        );
        let found = hints(&pull("Fixes #7"), vec![claim("Discussion", "1")]);
        assert_eq!(found.len(), 1);
        assert!(
            found[0].ends_with(
                "
    Fixes https://github.com/example/widget/discussions/7
  - then reply there with a link to the pull request"
            ),
            "{}",
            found[0]
        );
    }

    #[test]
    fn nothing_for_a_linked_item() {
        for (kind, line) in [
            ("Issue", "Closes #7"),
            ("Issue", "Refs https://github.com/example/widget/issues/7"),
            (
                "Discussion",
                "Fixes https://github.com/example/widget/discussions/7",
            ),
            (
                "Discussion",
                "Refs https://github.com/example/widget/discussions/7",
            ),
        ] {
            assert!(
                hints(&pull(line), vec![claim(kind, "1")]).is_empty(),
                "{line}"
            );
        }
    }

    #[test]
    fn nothing_without_a_claim_that_matters() {
        let mut elsewhere = claim("Issue", "1");
        elsewhere.item.repo = "example/other".into();
        let mut other_agent = claim("Issue", "1");
        other_agent.claim.by.agent = "codex".into();
        let claims = vec![
            claim("Issue", "2"),
            claim("PullRequest", "1"),
            elsewhere,
            other_agent,
        ];
        assert!(hints(&pull(""), claims).is_empty());
        assert!(hints(&pull(""), vec![]).is_empty());
    }

    #[test]
    fn nothing_if_guichet_cant_tell() {
        // Everyone without a known session looks the same.
        let unasked = || panic!("nobody has to ask for the claims");
        assert!(after_wait(&pull(""), &by(""), unasked).is_empty());
        let mut unread = pull("");
        unread.links = None;
        assert!(after_wait(&unread, &by("1"), unasked).is_empty());
        let mut merged = pull("");
        merged.state = "MERGED".into();
        assert!(after_wait(&merged, &by("1"), unasked).is_empty());
        assert!(after_wait(&pull(""), &by("1"), || None).is_empty());
    }
}
