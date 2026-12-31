//! Reminds agents to link what they work on in their pull request.

use guichet_core::Started;

/// What to print after a claim, if a pull request can resolve the item.
///
/// Every agent reads this each time, so it has to stay short. It doesn't say that the line closes
/// the item: for discussions, that takes an action in the repository.
pub fn after_start(answer: &Started) -> Option<String> {
    let (Started::Started { item } | Started::AlreadyYours { item }) = answer else {
        return None;
    };
    // GitHub shows a linked pull request on an issue by itself, but not on a discussion.
    let reply = match item.kind.as_str() {
        "Issue" => "",
        "Discussion" => "\n  - then reply there with a link to the pull request",
        _ => return None,
    };
    Some(format!(
        "When you open a pull request that resolves it:
  - put this on its own line in the description (`Refs` instead of `Fixes` if it does only a part):
    Fixes {}{reply}",
        item.url()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use guichet_core::{Claim, Item, Worker};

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
}
