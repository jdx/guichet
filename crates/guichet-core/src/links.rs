//! What a pull request links in its own repository, so that something happens there when it is
//! merged.

use crate::copy::is_fence;
use crate::topic::visible_body;
use crate::{Item, Link};
use serde::{Deserialize, Serialize};

/// GitHub closes an issue with these.
const CLOSING: [&str; 9] = [
    "close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved",
];

/// The numbers of what it links.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Links {
    /// With a word that GitHub closes issues with, or `Refs`, or in any other way that GitHub
    /// knows of.
    pub issues: Vec<u64>,
    /// Only with `Fixes` or `Refs` and the whole address. GitHub does nothing with these, and an
    /// action in the repository that does can't be expected to know anything else.
    pub discussions: Vec<u64>,
}

impl Links {
    /// Read the description of a pull request in `repo`. `closes` are the addresses of the issues
    /// that GitHub closes with it.
    pub fn read<'a>(repo: &str, body: &str, closes: impl IntoIterator<Item = &'a str>) -> Self {
        let mut links = Self::default();
        for link in closes.into_iter().filter_map(Link::parse) {
            links.add(repo, link);
        }
        let body = visible_body(body);
        let mut in_block = false;
        for line in body.lines() {
            let is_edge = is_fence(line);
            in_block ^= is_edge;
            let is_code = in_block || is_edge || line.starts_with("    ") || line.starts_with('\t');
            if is_code || line.trim_start().starts_with('>') {
                continue;
            }
            let line = without_code(line);
            let words: Vec<_> = line.split_whitespace().collect();
            for pair in words.windows(2) {
                let word = pair[0].trim_start_matches(|c: char| !c.is_alphanumeric());
                let word = word.strip_suffix(':').unwrap_or(word).to_lowercase();
                if word != "refs" && !CLOSING.contains(&&*word) {
                    continue;
                }
                let to = pair[1].trim_end_matches(|c: char| !c.is_alphanumeric());
                let link = match to.starts_with('#') {
                    true => Link::parse(&format!("{repo}{to}")),
                    false => Link::parse(to),
                };
                let is_enough = |link: &Link| !link.discussion || word == "refs" || word == "fixes";
                if let Some(link) = link.filter(is_enough) {
                    links.add(repo, link);
                }
            }
        }
        links
    }

    fn add(&mut self, repo: &str, link: Link) {
        let numbers = match link.discussion {
            true => &mut self.discussions,
            false => &mut self.issues,
        };
        if link.repo.eq_ignore_ascii_case(repo) && !numbers.contains(&link.number) {
            numbers.push(link.number);
        }
    }

    /// Whether this issue or discussion of the same repository is linked.
    pub fn has(&self, item: &Item) -> bool {
        let numbers = match item.kind.as_str() {
            "Discussion" => &self.discussions,
            _ => &self.issues,
        };
        numbers.contains(&item.number)
    }
}

/// A line with a mark in place of each code in it.
fn without_code(line: &str) -> String {
    let parts: Vec<_> = line.split('`').collect();
    // Without a second one, the last mark begins no code.
    let is_open = parts.len() % 2 == 0;
    let last = parts.len() - 1;
    let is_text = |at: usize| at % 2 == 0 || is_open && at == last;
    let parts = parts.iter().enumerate();
    let text: Vec<_> = (parts.filter(|(at, _)| is_text(*at)))
        .map(|(_, part)| *part)
        .collect();
    text.join(" ` ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISSUE: &str = "https://github.com/example/widget/issues/7";
    const DISCUSSION: &str = "https://github.com/example/widget/discussions/7";

    fn has(kind: &str, body: &str) -> bool {
        let item = Item {
            id: 1,
            repo: "example/widget".into(),
            kind: kind.into(),
            number: 7,
        };
        Links::read("example/widget", body, []).has(&item)
    }

    #[test]
    fn an_issue_is_linked_with_what_github_takes_or_with_refs() {
        for body in [
            format!("Text.\r\n\r\nFixes {ISSUE}\r\n"),
            format!("- resolves: {ISSUE}."),
            format!("Refs {ISSUE}"),
            "This closes #7, #8".into(),
            "Fixed Example/Widget#7".into(),
            "refs #7".into(),
            "Not `code, but fixes #7".into(),
        ] {
            assert!(has("Issue", &body), "{body}");
            assert!(!has("Discussion", &body), "{body}");
        }
    }

    #[test]
    fn a_discussion_is_only_linked_with_its_address() {
        for body in [
            format!("Fixes {DISCUSSION}"),
            format!("Text.\n* refs: {DISCUSSION}."),
            format!("`a` Fixes {DISCUSSION}#discussioncomment-1"),
        ] {
            assert!(has("Discussion", &body), "{body}");
            assert!(!has("Issue", &body), "{body}");
        }
        for body in [
            format!("Requested in {DISCUSSION}"),
            format!("Closes {DISCUSSION}"),
            "Fixes #7".into(),
            "Refs example/widget#7".into(),
        ] {
            assert!(!has("Discussion", &body), "{body}");
        }
    }

    #[test]
    fn what_isnt_text_of_the_pull_request_links_nothing() {
        for link in [ISSUE, DISCUSSION] {
            for body in [
                String::new(),
                link.into(),
                format!("See {link}"),
                format!("Fixes {link}1"),
                format!("Fixes {}", link.replace("widget", "other")),
                format!("<!-- Fixes {link} -->"),
                format!("<!-- a form\nFixes {link}"),
                format!("```\nFixes {link}\n```"),
                format!("Write `Fixes {link}` there"),
                format!("Fixes `a` {link}"),
                format!("> Fixes {link}"),
                format!("    Fixes {link}"),
            ] {
                assert!(!has("Issue", &body) && !has("Discussion", &body), "{body}");
            }
        }
    }

    #[test]
    fn an_issue_can_be_linked_without_words() {
        let other = "https://github.com/example/other/issues/8";
        let links = Links::read("Example/widget", "", [ISSUE, other]);
        assert_eq!((links.issues, links.discussions), (vec![7], vec![]));
    }
}
