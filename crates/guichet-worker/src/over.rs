//! Whether what an agent claimed is finished, although it never ran `guichet stop`.
//!
//! Two agents on the same work are worse than a claim that stays too long. So whatever this
//! can't tell keeps the claim.

use crate::look::{People, Word};
use crate::work::follow;
use guichet_core::Link;
use guichet_github::GitHub;
use guichet_store::Due;
use jdx_err::{Result, WrapErr};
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
pub(crate) async fn is_over(
    github: &impl GitHub,
    at: &Due,
    people: &People<'_>,
    comments: &[Word],
    all: bool,
    now: Timestamp,
) -> Result<bool> {
    let (true, Some(since)) = (may_be(at, now), at.claimed_at()) else {
        return Ok(false);
    };
    let Some(last) = comments.iter().max_by_key(|word| word.at) else {
        return Ok(false);
    };
    // One that is missing could link a pull request that is still open.
    let knows_all = all || comments.iter().any(|word| word.at < since);
    if !is_quiet(last.at, now) || !knows_all {
        return Ok(false);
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
            return Ok(false);
        }
        answers.push(last);
    }
    let mut links: Vec<Mention> = Vec::new();
    for mention in answers
        .iter()
        .flat_map(|word| mentions(word.text.as_deref().unwrap_or_default(), &at.repo))
    {
        let is_itself = mention.number == at.number && mention.repo == at.repo.to_lowercase();
        if !is_itself && !links.contains(&mention) {
            links.push(mention);
        }
    }
    if links.len() > MOST_LINKS {
        return Ok(false);
    }
    let mut finished_since = false;
    for link in &links {
        match look(github, link).await? {
            Pull::Closed(closed) if is_quiet(closed, now) => finished_since |= closed >= since,
            Pull::Closed(_) | Pull::Open | Pull::Unknown => return Ok(false),
            Pull::Other => {}
        }
    }
    Ok(!answered_before || finished_since)
}

#[derive(Debug, PartialEq, Eq)]
struct Mention {
    /// In lower case.
    repo: String,
    number: u64,
    /// The link says that it is a pull request.
    pull: bool,
}

/// The issues and pull requests that a comment in `repo` links, in any way that GitHub does.
fn mentions(text: &str, repo: &str) -> Vec<Mention> {
    let is_between = |c: char| c.is_whitespace() || "()[]{}<>\"'`,;*|\\".contains(c);
    let words = text.split(is_between).filter_map(|word| {
        let word = word.trim_start_matches(|c: char| c != '#' && !c.is_ascii_alphanumeric());
        let word = word.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        let link = match word.strip_prefix('#') {
            Some(number) => Link::parse(&format!("{repo}#{number}")),
            None => Link::parse(word),
        }?;
        (!link.discussion).then(|| Mention {
            repo: link.repo.to_lowercase(),
            number: link.number,
            pull: word.contains("/pull/"),
        })
    });
    words.collect()
}

enum Pull {
    Open,
    /// Merged or not, at this time.
    Closed(Timestamp),
    /// GitHub doesn't show it to guichet.
    Unknown,
    /// Not a pull request.
    Other,
}

async fn look(github: &impl GitHub, link: &Mention) -> Result<Pull> {
    #[derive(Deserialize)]
    struct Found {
        closed_at: Option<Timestamp>,
        pull_request: Option<IgnoredAny>,
    }
    // This tells what kind it is too.
    let path = format!("repos/{}/issues/{}", link.repo, link.number);
    let res = follow(github, &path, None).await?;
    Ok(match res.status {
        200 => {
            let found: Found =
                serde_json::from_str(&res.body).wrap_err("GitHub's answer is unreadable")?;
            match (found.pull_request, found.closed_at) {
                (None, _) => Pull::Other,
                (Some(_), Some(closed)) => Pull::Closed(closed),
                (Some(_), None) => Pull::Open,
            }
        }
        // `#7` can be a discussion, or no link at all.
        404 | 410 if !link.pull => Pull::Other,
        _ => Pull::Unknown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_links_in_a_comment() {
        let text = "See https://github.com/example/widget/pull/8, \
            [this](https://github.com/Example/Other/pull/9/files#r1) and **#10**.\n\
            _https://github.com/example/widget/pull/11_ (example/other#12) <https://github.com/example/widget/issues/13>\n\
            Not https://github.com/example/widget/discussions/14, #fff, # 15 or C#.";
        let found: Vec<_> = mentions(text, "example/widget")
            .into_iter()
            .map(|m| (m.repo, m.number, m.pull))
            .collect();
        let link = |name: &str, number, pull| (format!("example/{name}"), number, pull);
        assert_eq!(
            found,
            [
                link("widget", 8, true),
                link("other", 9, true),
                link("widget", 10, false),
                link("widget", 11, true),
                link("other", 12, false),
                link("widget", 13, false),
            ]
        );
    }
}
