//! What a pull request links in its own repository, so that something happens there when it is
//! merged.

use crate::topic::visible_body;
use crate::{Item, Link};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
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
        for line in plain_lines(&visible_body(body)) {
            let words: Vec<_> = line.text.split_whitespace().collect();
            for pair in words.windows(2) {
                let word = pair[0].trim_start_matches(|c: char| !c.is_alphanumeric());
                let word = word.strip_suffix(':').unwrap_or(word).to_lowercase();
                if word != "refs" && !CLOSING.contains(&&*word) {
                    continue;
                }
                let to = pair[1].trim_end_matches(|c: char| !c.is_alphanumeric());
                let address = to.strip_prefix('<').unwrap_or(to);
                let link = match address.starts_with('#') {
                    true => Link::parse(&format!("{repo}{address}")),
                    false => Link::parse(address),
                };
                // The action takes an indented line for code, also in a list. It doesn't know
                // addresses in angle brackets.
                let is_enough = |link: &Link| {
                    !link.discussion
                        || address == to && !line.is_indented && matches!(&*word, "refs" | "fixes")
                };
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

/// Whether a block of HTML is one whose text isn't read as such.
fn is_html_code(block: &str) -> bool {
    let block = block.trim_start().to_ascii_lowercase();
    let tags = ["<pre", "<script", "<style", "<textarea"];
    tags.iter().any(|tag| block.starts_with(tag))
}

/// A line of plain text in Markdown.
#[derive(Default)]
struct Line {
    text: String,
    /// It begins as code does. In a list, it can be text all the same.
    is_indented: bool,
}

/// What Markdown shows as plain text: no code or quotes. A mark is in place of whatever else is
/// within a line, so that the words around it don't look like neighbors.
fn plain_lines(markdown: &str) -> Vec<Line> {
    let mut lines = vec![Line::default()];
    let mut hidden = 0;
    let mut in_code = false;
    let mut end = 0;
    // A wrong range from the parser may cost a link, but never the whole pull request.
    let part = |from, to| markdown.get(from..to).unwrap_or_default();
    for (event, range) in Parser::new(markdown).into_offset_iter() {
        match event {
            Event::Start(Tag::BlockQuote(_) | Tag::CodeBlock(_)) => hidden += 1,
            Event::End(TagEnd::BlockQuote(_) | TagEnd::CodeBlock) => hidden -= 1,
            // Text between tags is still shown, except as code.
            Event::Start(Tag::HtmlBlock) => in_code = is_html_code(part(range.start, range.end)),
            Event::End(TagEnd::HtmlBlock) => in_code = false,
            Event::Text(_) | Event::Html(_) if hidden == 0 && !in_code => {
                let is_new = lines.last().is_none_or(|line| line.text.is_empty());
                if is_new || part(end, range.start).contains('\n') || part(0, end).ends_with('\n') {
                    let begin = part(0, range.start).rfind('\n').map_or(0, |at| at + 1);
                    let start = part(begin, range.end);
                    lines.push(Line {
                        text: String::new(),
                        is_indented: start.starts_with("    ") || start.starts_with('\t'),
                    });
                }
                if let Some(line) = lines.last_mut() {
                    if range.start > end {
                        // An address can be in angle brackets.
                        line.text.push_str(match part(end, range.start) {
                            "<" => "<",
                            _ => " ` ",
                        });
                    }
                    line.text.push_str(part(range.start, range.end));
                }
                end = range.end;
            }
            _ => {}
        }
    }
    lines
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
            "A `\n\nRefs #7\n\nB `".into(),
            "- Work:\n    - Refs #7".into(),
            "```a``` is code. Refs #7".into(),
            "~~~\na\n~~~~\nRefs #7".into(),
            "    ```\n\nRefs #7".into(),
            "- ```sh\n  a\n  ```\n\nRefs #7".into(),
            "# Summary `\nRefs #7\n`".into(),
            "A `\n- Refs #7\n- `".into(),
            "Text\n    `a\nb` refs #7".into(),
            "<!-- a form --> Refs #7".into(),
            format!("Refs <{ISSUE}>"),
            "<details>\nRefs #7\n</details>".into(),
            "Refs Example/widget#7 and `a_b`".into(),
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
            format!("<details>\n<summary>More</summary>\nFixes {DISCUSSION}\n</details>"),
            format!("`a` Fixes {DISCUSSION}#discussioncomment-1"),
        ] {
            assert!(has("Discussion", &body), "{body}");
            assert!(!has("Issue", &body), "{body}");
        }
        for body in [
            format!("Requested in {DISCUSSION}"),
            format!("Closes {DISCUSSION}"),
            format!("Fixes <{DISCUSSION}>"),
            format!("- Work:\n    - Refs {DISCUSSION}"),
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
                format!("``Fixes {link}``"),
                format!("``a ` Fixes {link}``"),
                format!("`a\nFixes {link}\nb`"),
                format!("````\n```\nFixes {link}\n````"),
                format!("```\n~~~\nFixes {link}\n```"),
                format!("```\n``` a\nFixes {link}\n```"),
                format!("> Fixes {link}"),
                format!("    Fixes {link}"),
                format!("    - Fixes {link}"),
                format!("- ```\n  Fixes {link}\n  ```"),
                format!("> Like:\nFixes {link}"),
                format!("<pre>\nFixes {link}\n</pre>"),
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
