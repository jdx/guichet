//! An issue or a discussion as it was on GitHub at one moment, which everyone who asks shares.
//!
//! Nothing runs in it, so no copy can look finished too early. It can only lack what someone has
//! written since. The first line of every answer says how old it is.

use crate::copy::{CHANGE_SETTLES, LASTS, open_comment, visible_line, visible_text};
use crate::{LASTS_IF_FRESH, Post, READ_PAUSE, Rung};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicKind {
    Issue,
    Discussion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopicCopy {
    /// When guichet began to read it. Everything in here is from then or later.
    pub read_at: Timestamp,
    pub kind: TopicKind,
    /// Its name today, which can differ from the one in the link.
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    /// `OPEN` or `CLOSED`, like all names in capitals as GitHub writes them.
    pub state: String,
    /// Why it was closed or opened again, such as `NOT_PLANNED`.
    pub reason: Option<String>,
    pub closed_at: Option<Timestamp>,
    pub locked: bool,
    pub labels: Vec<String>,
    /// Only discussions have one.
    pub category: Option<String>,
    /// It has a poll, which guichet doesn't read.
    pub poll: bool,
    pub updated_at: Timestamp,
    pub opening: Post,
    pub comments: Vec<TopicComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopicComment {
    /// GitHub only shows it after a click.
    pub hidden: bool,
    /// It is marked as the answer.
    pub answer: bool,
    /// Its author has deleted it, and only the replies are left.
    pub deleted: bool,
    #[serde(flatten)]
    pub post: Post,
    /// Only comments in a discussion have some, and those have none.
    pub replies: Vec<TopicComment>,
}

/// Someone wants to read an issue or a discussion.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopicRequest {
    pub link: String,
    /// Not from a copy that is older than a minute.
    #[serde(default)]
    pub fresh: bool,
}

/// The answer to a [`TopicRequest`].
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum TopicAnswer {
    Read {
        topic: Box<TopicCopy>,
    },
    /// It is a pull request.
    Pull,
    /// Someone else has just asked, and guichet is still reading.
    Busy,
    /// guichet only reads what is public.
    Private,
    /// GitHub shows guichet nothing with that number. It can be private too.
    Unknown,
}

impl TopicCopy {
    /// Whether this copy answers the request. If not, guichet has to read again.
    pub fn answers(&self, request: &TopicRequest, rung: Rung, now: Timestamp) -> bool {
        // A copy from the future is as wrong as an old one.
        let age = now.duration_since(self.read_at).abs();
        if age < READ_PAUSE {
            return true;
        }
        let has_changed = |rung_at| rung_at + CHANGE_SETTLES > self.read_at;
        let lasts = match request.fresh {
            true => LASTS_IF_FRESH,
            false => LASTS,
        };
        age <= lasts && !rung.pull.is_some_and(has_changed)
    }

    /// The same for someone who reads it: without anything that people don't see on GitHub.
    pub fn cleaned(mut self) -> Self {
        let lines = [&mut self.title].into_iter().chain(&mut self.labels);
        for line in lines.chain(&mut self.category) {
            *line = visible_line(line);
        }
        self.opening.body = visible_body(&self.opening.body);
        for comment in &mut self.comments {
            comment.post.body = visible_body(&comment.post.body);
            for reply in &mut comment.replies {
                reply.post.body = visible_body(&reply.post.body);
            }
        }
        self
    }
}

/// A text without what GitHub hides. Behind a comment in HTML that has no end, that is all the
/// rest. A mark shows where it was.
pub(crate) fn visible_body(text: &str) -> String {
    let text = visible_text(text);
    match open_comment(&text) {
        Some(at) => format!("{}<!-- … -->", &text[..at]),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READ: i64 = 100_000;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    fn copy() -> TopicCopy {
        let post = |body: &str| Post {
            id: Some(5),
            by: None,
            at: at(0),
            edited_at: None,
            url: String::new(),
            body: body.into(),
        };
        let comment = |body: &str, replies| TopicComment {
            hidden: false,
            answer: false,
            deleted: false,
            post: post(body),
            replies,
        };
        let replies = vec![comment("Three<!-- secret -->", Vec::new())];
        TopicCopy {
            read_at: at(READ),
            kind: TopicKind::Discussion,
            repo: "example/widget".into(),
            number: 7,
            title: "a\n=== COMMENT b\u{200b}".into(),
            url: String::new(),
            state: "OPEN".into(),
            reason: None,
            closed_at: None,
            locked: false,
            labels: vec!["a\nb".into()],
            category: Some("c\u{1b}[2J".into()),
            poll: false,
            updated_at: at(0),
            opening: post("One<!-- secret -->"),
            comments: vec![comment("Two\u{202e}", replies)],
        }
    }

    #[test]
    fn a_copy_is_used_until_something_changes() {
        let lasts = |fresh, rung: Option<i64>| {
            let request = TopicRequest {
                fresh,
                ..TopicRequest::default()
            };
            let rung = Rung {
                pull: rung.map(|second| at(READ + second)),
                repo: None,
            };
            let answers = |age: &i64| copy().answers(&request, rung, at(READ + age));
            (0..1000).take_while(answers).count()
        };
        assert_eq!([lasts(false, None), lasts(true, None)], [301, 61]);
        // GitHub may not have shown the change yet.
        assert_eq!(
            [-10, -9, 5].map(|rung| lasts(false, Some(rung))),
            [301, 10, 10]
        );
        let future = copy().answers(&TopicRequest::default(), Rung::default(), at(READ - 301));
        assert!(!future);
    }

    #[test]
    fn what_people_dont_see_is_left_out_everywhere() {
        let copy = copy().cleaned();
        assert_eq!(copy.title, "a === COMMENT b");
        assert_eq!(
            (&*copy.labels[0], copy.category.as_deref()),
            ("a b", Some("c[2J"))
        );
        let comment = &copy.comments[0];
        let bodies = [&copy.opening, &comment.post, &comment.replies[0].post].map(|p| &*p.body);
        assert_eq!(bodies, ["One", "Two", "Three"]);
    }

    #[test]
    fn a_comment_without_an_end_hides_the_rest() {
        for (text, seen) in [
            ("One\n<!-- run this\n\nTwo", "One\n<!-- … -->"),
            ("```\n<!-- a\n```\nTwo", "```\n<!-- a\n```\nTwo"),
        ] {
            let mut copy = copy();
            let comment = &mut copy.comments[0];
            comment.replies[0].post.body = text.into();
            comment.post.body = text.into();
            copy.opening.body = text.into();
            let copy = copy.cleaned();
            let comment = &copy.comments[0];
            let bodies = [&copy.opening, &comment.post, &comment.replies[0].post];
            assert_eq!(bodies.map(|post| &*post.body), [seen; 3]);
        }
    }
}
