//! Whether what an agent claimed is finished, although it never ran `guichet stop`.
//!
//! Two agents on the same work are worse than a claim that stays too long. So whatever this
//! can't tell keeps the claim.

use crate::look::{People, Word};
use crate::work::follow;
use guichet_core::Link;
use guichet_github::GitHub;
use guichet_store::Due;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde::de::IgnoredAny;

/// Nothing may have happened for so long. After an answer, agents still work on its pull
/// request for some hours.
const QUIET: SignedDuration = SignedDuration::from_hours(24);
/// Each one takes a request. An answer with more links keeps its claim.
const MOST_LINKS: usize = 10;

/// The claim is old enough to be over. Its comments have to be read then, even if nothing
/// has changed. A pull request is only finished once it is closed, which ends the claim too.
pub(crate) fn may_be(at: &Due, now: Timestamp) -> bool {
    let since = at.claimed_at();
    at.kind != "PullRequest" && since.is_some_and(|since| is_quiet(since, now))
}

fn is_quiet(since: Timestamp, now: Timestamp) -> bool {
    now.duration_since(since) >= QUIET
}

/// The user has answered, every pull request that they linked there is merged or closed, and
/// nothing of that happened in the last [`QUIET`].
///
/// `comments` are what people wrote below the opening post, and `all` says that none is missing.
/// `repo` is where it is now. If it was moved, `at` can still have the old place.
pub(crate) async fn is_over(
    github: &impl GitHub,
    at: &Due,
    repo: &str,
    people: &People<'_>,
    comments: &[Word],
    all: bool,
    now: Timestamp,
) -> bool {
    let (true, Some(since)) = (may_be(at, now), at.claimed_at()) else {
        return false;
    };
    let Some(last) = comments.iter().max_by_key(|word| word.at) else {
        return false;
    };
    // One that is missing could link a pull request that is still open.
    let knows_all = all || comments.iter().any(|word| word.at < since);
    if !is_quiet(last.at, now) || !knows_all {
        return false;
    }
    let mut answers: Vec<&Word> = comments
        .iter()
        .filter(|word| people.is_me(word) && word.at >= since)
        .collect();
    // A session can claim something once more to finish the pull request that it has already
    // linked. Only if that was the last word, or the claim could be about what came after it.
    let answered_before = answers.is_empty();
    if answered_before {
        if !people.is_me(last) {
            return false;
        }
        answers.push(last);
    }
    let mut links: Vec<Mention> = Vec::new();
    for mention in answers
        .iter()
        .flat_map(|word| mentions(word.text.as_deref().unwrap_or_default(), repo))
    {
        if !links.contains(&mention) {
            links.push(mention);
        }
    }
    if links.len() > MOST_LINKS {
        return false;
    }
    let mut finished_since = false;
    for link in &links {
        match look(github, link).await {
            Pull::Closed(closed) if is_quiet(closed, now) => finished_since |= closed >= since,
            Pull::Closed(_) | Pull::Open | Pull::Unknown => return false,
            Pull::Other => {}
        }
    }
    !answered_before || finished_since
}

#[derive(Debug, PartialEq, Eq)]
struct Mention {
    /// In lower case.
    repo: String,
    number: u64,
    /// If GitHub doesn't show it, it could still be an open pull request. A bare `#7` in the
    /// thread's own repository can't, because guichet can read that.
    can_hide: bool,
}

/// The issues and pull requests that a comment in `repo` links, in any way that GitHub does:
/// `#7`, `GH-7`, `owner/repository#7` or an address. It rather finds too many.
fn mentions(text: &str, repo: &str) -> Vec<Mention> {
    let mut found = Vec::new();
    let mut rest = 0;
    while let Some(start) = text[rest..].find(|c: char| c.is_ascii_digit()) {
        let start = rest + start;
        let digits = text[start..].bytes().take_while(u8::is_ascii_digit).count();
        rest = start + digits;
        if text[rest..].starts_with(|c: char| c.is_ascii_alphanumeric()) {
            continue;
        }
        let Some((place, can_hide)) = place(&text[..start]) else {
            continue;
        };
        let name = place.unwrap_or(repo);
        if let Some(link) = Link::parse(&format!("{name}#{}", &text[start..rest])) {
            found.push(Mention {
                can_hide: can_hide || !name.eq_ignore_ascii_case(repo),
                repo: link.repo.to_lowercase(),
                number: link.number,
            });
        }
    }
    found
}

/// What the text before a number says about it: the repository, if it names one, and whether
/// it says that this is a pull request. `None` if the number isn't a link.
fn place(before: &str) -> Option<(Option<&str>, bool)> {
    let last_word = |text: &'_ str| -> usize {
        let is_between = |c: char| !c.is_ascii_alphanumeric() && !"-_./".contains(c);
        let start = text.char_indices().rfind(|(_, c)| is_between(*c));
        let word = start.map_or(0, |(at, c)| at + c.len_utf8());
        // Such as `_` for italics, or the slashes of an address.
        let inner = text[word..].find(|c: char| c.is_ascii_alphanumeric());
        inner.map_or(text.len(), |inner| word + inner)
    };
    for (kind, is_pull) in [("/pull/", true), ("/issues/", false)] {
        if let Some(address) = before.strip_suffix(kind) {
            let address = &address[last_word(address)..];
            let (host, name) = address.split_once('/')?;
            let is_github = ["github.com", "www.github.com"]
                .iter()
                .any(|known| host.eq_ignore_ascii_case(known));
            return is_github.then_some((Some(name), is_pull));
        }
    }
    if let Some(name) = before.strip_suffix('#') {
        // `&#39;` is a character.
        if name.ends_with('&') {
            return None;
        }
        let name = &name[last_word(name)..];
        return match name.split('/').count() {
            1 => Some((None, false)),
            2 => Some((Some(name), false)),
            _ => None,
        };
    }
    let short = before
        .len()
        .checked_sub(3)
        .and_then(|at| before.get(at..))?;
    short.eq_ignore_ascii_case("gh-").then_some((None, false))
}

enum Pull {
    Open,
    /// Merged or not, at this time.
    Closed(Timestamp),
    /// GitHub doesn't show it to guichet, or doesn't answer.
    Unknown,
    /// Not a pull request.
    Other,
}

/// This never fails, because what the look has found in the thread has to be saved anyway.
async fn look(github: &impl GitHub, link: &Mention) -> Pull {
    #[derive(Deserialize)]
    struct Found {
        closed_at: Option<Timestamp>,
        pull_request: Option<IgnoredAny>,
    }
    // This tells what kind it is too.
    let path = format!("repos/{}/issues/{}", link.repo, link.number);
    let Ok(res) = follow(github, &path, None).await else {
        return Pull::Unknown;
    };
    match res.status {
        200 => match serde_json::from_str::<Found>(&res.body) {
            Ok(found) => match (found.pull_request, found.closed_at) {
                (None, _) => Pull::Other,
                (Some(_), Some(closed)) => Pull::Closed(closed),
                (Some(_), None) => Pull::Open,
            },
            Err(_) => Pull::Unknown,
        },
        // `#7` can be a discussion, or no link at all.
        404 | 410 if !link.can_hide => Pull::Other,
        _ => Pull::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_links_in_a_comment() {
        let own = |number, can_hide| Some(("example/widget", number, can_hide));
        for (text, expected) in [
            ("https://github.com/example/widget/pull/8, ", own(8, true)),
            (
                "[x](https://www.github.com/Example/Widget/pull/8/files#r1)",
                own(8, true),
            ),
            ("_https://github.com/example/widget/pull/8_", own(8, true)),
            (
                "See:https://github.com/example/widget/pull/8#issuecomment-9",
                own(8, true),
            ),
            ("https://github.com/example/widget/issues/8", own(8, false)),
            ("**#8**.", own(8, false)),
            ("fixed:#8", own(8, false)),
            ("Fixed in GH-8", own(8, false)),
            ("gh-8", own(8, false)),
            ("example/widget#8", own(8, false)),
            ("(_example/other#8_)", Some(("example/other", 8, true))),
            ("é#8é", own(8, false)),
            ("https://github.com/example/widget/discussions/8", None),
            ("https://example.com/example/widget/pull/8", None),
            ("https://example.com/a/b/c#8", None),
            ("&#39;", None),
            ("#8ff and # 8, 8 or v1.8", None),
            ("#99999999999999999999999", None),
        ] {
            let found: Vec<_> = mentions(text, "example/widget")
                .into_iter()
                .map(|m| (m.repo, m.number, m.can_hide))
                .collect();
            let expected: Vec<_> = expected
                .into_iter()
                .map(|(repo, number, hide)| (repo.to_string(), number, hide))
                .collect();
            assert_eq!(found, expected, "{text}");
        }
    }
}
