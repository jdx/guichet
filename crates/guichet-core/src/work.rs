//! Work items: what they are about, and who works on them.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// A link to an issue, pull request or discussion on GitHub.
///
/// The three share their numbers within a repository, so a link of the wrong
/// kind still means one thing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub repo: String,
    pub number: u64,
    pub discussion: bool,
}

impl Link {
    /// Read a link from the address bar or a comment, or `owner/repository#7`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let link = |owner: &str, name: &str, number: &str, discussion| {
            let digits = number.bytes().all(|b| b.is_ascii_digit());
            Some(Self {
                repo: (is_name(owner) && is_name(name)).then(|| format!("{owner}/{name}"))?,
                number: number.parse().ok().filter(|n| digits && *n > 0)?,
                discussion,
            })
        };
        let Some((_, path)) = text.split_once("://") else {
            let (repo, number) = text.split_once('#')?;
            let (owner, name) = repo.split_once('/')?;
            return link(owner, name, number, false);
        };
        let path = path.split(['?', '#']).next()?;
        let mut parts = path.split('/');
        let host = parts.next()?.to_ascii_lowercase();
        if !matches!(host.as_str(), "github.com" | "www.github.com") {
            return None;
        }
        let (owner, name) = (parts.next()?, parts.next()?);
        match parts.next()? {
            "issues" | "pull" => link(owner, name, parts.next()?, false),
            "discussions" => link(owner, name, parts.next()?, true),
            _ => None,
        }
    }
}

/// A link to a workflow run on GitHub, or to one attempt of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunLink {
    pub repo: String,
    pub run: u64,
    pub attempt: Option<u64>,
}

impl RunLink {
    pub fn parse(text: &str) -> Option<Self> {
        let (_, path) = text.trim().split_once("://")?;
        let path = path.split(['?', '#']).next()?;
        let parts: Vec<_> = path.strip_suffix('/').unwrap_or(path).split('/').collect();
        let (host, owner, name, run, attempt) = match parts[..] {
            [host, owner, name, "actions", "runs", run] => (host, owner, name, run, None),
            [
                host,
                owner,
                name,
                "actions",
                "runs",
                run,
                "attempts",
                attempt,
            ] => (host, owner, name, run, Some(attempt)),
            _ => return None,
        };
        let host = host.to_ascii_lowercase();
        if !matches!(host.as_str(), "github.com" | "www.github.com") {
            return None;
        }
        // The database and JavaScript can't hold more.
        let number = |text: &str| {
            let digits = text.bytes().all(|b| b.is_ascii_digit());
            let number = text.parse().ok()?;
            (digits && (1..=9_007_199_254_740_991).contains(&number)).then_some(number)
        };
        Some(Self {
            repo: (is_name(owner) && is_name(name)).then(|| format!("{owner}/{name}"))?,
            run: number(run)?,
            attempt: match attempt {
                Some(attempt) => Some(number(attempt)?),
                None => None,
            },
        })
    }
}

/// Only what GitHub allows, because it becomes part of a request's path.
pub(crate) fn is_name(text: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
    !matches!(text, "" | "." | "..") && text.bytes().all(allowed)
}

/// An issue, pull request or discussion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subject {
    pub repo_id: i64,
    pub repo: String,
    pub private: bool,
    /// The type, by GitHub's name for it in notifications.
    pub kind: String,
    pub number: u64,
}

/// A work item that is about something on GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub id: i64,
    pub repo: String,
    pub kind: String,
    pub number: u64,
}

impl Item {
    pub fn url(&self) -> String {
        let path = match self.kind.as_str() {
            "PullRequest" => "pull",
            "Discussion" => "discussions",
            _ => "issues",
        };
        format!("https://github.com/{}/{path}/{}", self.repo, self.number)
    }
}

impl std::fmt::Display for Item {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}#{}", self.repo, self.number)
    }
}

/// Who works on something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Worker {
    pub agent: String,
    /// Tells two sessions of the same agent apart. Empty if it isn't known.
    pub session: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    pub by: Worker,
    pub since: Timestamp,
}

/// What came of claiming an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    Started,
    /// The same session claimed it before.
    AlreadyYours,
    Taken(Claim),
}

/// `guichet start`, as the Worker gets it.
#[derive(Debug, Serialize, Deserialize)]
pub struct StartRequest {
    /// As it was typed. The Worker reads it again, because it becomes part of a
    /// request to GitHub.
    pub link: String,
    pub by: Worker,
    /// End someone else's claim first.
    pub take: bool,
}

/// `guichet stop`, as the Worker gets it.
#[derive(Debug, Serialize, Deserialize)]
pub struct StopRequest {
    pub link: String,
    /// Only a claim of this worker is ended. `None` ends anyone's.
    pub by: Option<Worker>,
}

/// `guichet ignore`, as the Worker gets it.
#[derive(Debug, Serialize, Deserialize)]
pub struct IgnoreRequest {
    pub link: String,
    /// Take it back instead.
    pub undo: bool,
}

/// The Worker's answer to an [`IgnoreRequest`].
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Ignored {
    Ignored {
        item: Item,
    },
    NotIgnored {
        item: Item,
    },
    /// GitHub has no such thing, or doesn't show it to guichet.
    Unknown,
}

/// `guichet park`, as the Worker gets it. It is sent to the same address as an [`IgnoreRequest`]. An
/// older Worker must not take it for one, because ignoring also silences people. So it has no
/// `link`, which makes that Worker refuse it.
#[derive(Debug, Serialize, Deserialize)]
pub struct ParkRequest {
    pub park: String,
    /// Take it back instead.
    pub undo: bool,
}

/// The Worker's answer to a [`ParkRequest`].
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Parked {
    Parked {
        name: String,
    },
    NotParked {
        name: String,
    },
    /// guichet doesn't know it as an open pull request of the user, or hasn't looked at it yet.
    Unknown,
}

/// What came of ending a claim. Also the Worker's answer to a [`StopRequest`].
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Stopped {
    Stopped {
        claim: Claim,
    },
    /// Someone else has it, and keeps it.
    NotYours {
        claim: Claim,
    },
    /// Nobody was working on it.
    Nobody,
}

/// `guichet done`, as the Worker gets it.
#[derive(Debug, Serialize, Deserialize)]
pub struct DoneRequest {
    /// To an issue, pull request or discussion, or to a failed workflow run on main.
    pub link: String,
    /// When the last word that the user knows about was written, or the run failed. `None` stands for
    /// whatever guichet knows about.
    pub seen: Option<Timestamp>,
    /// Take it back instead.
    pub undo: bool,
}

/// The Worker's answer to a [`DoneRequest`].
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Done {
    /// It is off the list. This is who had the last word there.
    Done { by: String, since: Timestamp },
    /// This was written after what the user has seen, so it stays on the list.
    Newer { by: String, since: Timestamp },
    /// This attempt of a workflow is off the list of failures.
    FailureDone {
        name: String,
        attempt: u64,
        since: Timestamp,
    },
    /// Another attempt of that run is on the list, or it failed after what the user has seen.
    OtherFailure {
        name: String,
        attempt: u64,
        since: Timestamp,
    },
    /// Nobody waits for the user there, or that run isn't on the list of failures.
    NotWaiting,
    /// It isn't done anymore.
    Undone,
    /// It wasn't done, so there was nothing to take back.
    NotDone,
}

/// The Worker's answer to a [`StartRequest`].
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Started {
    Started {
        item: Item,
    },
    AlreadyYours {
        item: Item,
    },
    Taken {
        item: Item,
        claim: Claim,
    },
    /// GitHub has no such thing, or doesn't show it to guichet.
    Unknown,
}

/// A claim that is still held, and what it is on.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InProgress {
    pub item: Item,
    pub claim: Claim,
}

/// A heartbeat or explicit transfer from a known session.
#[derive(Debug, Serialize, Deserialize)]
pub struct Activity {
    pub claim: i64,
    pub by: Worker,
    pub waiting: Option<String>,
    pub to: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_links_people_paste() {
        for (text, number, discussion) in [
            ("https://github.com/example/widget/issues/7", 7, false),
            (
                " https://github.com/example/widget/pull/8/files#r1 ",
                8,
                false,
            ),
            (
                "https://github.com/example/widget/issues/7?x=1#issuecomment-9",
                7,
                false,
            ),
            (
                "http://www.github.com/example/widget/discussions/9",
                9,
                true,
            ),
            ("example/widget#10", 10, false),
        ] {
            let link = Link::parse(text).unwrap();
            assert_eq!(
                (link.repo.as_str(), link.number, link.discussion),
                ("example/widget", number, discussion),
                "{text}"
            );
        }
    }

    #[test]
    fn reads_links_to_runs_and_attempts() {
        let run = "https://github.com/example/widget/actions/runs/42";
        for (text, attempt) in [
            (run.to_string(), None),
            (format!(" {run}/?pr=7 "), None),
            (format!("{run}/attempts/3"), Some(3)),
            (format!("{run}/attempts/3#summary"), Some(3)),
        ] {
            let link = RunLink::parse(&text).unwrap();
            assert_eq!(
                (link.repo.as_str(), link.run, link.attempt),
                ("example/widget", 42, attempt),
                "{text}"
            );
            assert_eq!(Link::parse(&text), None);
        }
        for text in [
            "example/widget#42".to_string(),
            run.replace("42", "0"),
            run.replace("42", "+4"),
            run.replace("42", "9007199254740992"),
            run.replace("example/", "../"),
            run.replace("github.com", "github.com.example.com"),
            format!("{run}/job/9"),
            format!("{run}/attempts"),
            format!("{run}/attempts/x"),
        ] {
            assert_eq!(RunLink::parse(&text), None, "{text}");
        }
    }

    #[test]
    fn refuses_everything_else() {
        for text in [
            "",
            "7",
            "#7",
            "widget#7",
            "example/widget#0",
            "example/widget#+7",
            "example/widget/more#7",
            "example/..#7",
            "exa%2fmple/widget#7",
            "https://github.com/example/widget",
            "https://github.com/example/widget/issues",
            "https://github.com/example/widget/issues/new",
            "https://github.com/example/widget/releases/7",
            "https://github.com.example.com/example/widget/issues/7",
            "https://gitlab.com/example/widget/issues/7",
        ] {
            assert_eq!(Link::parse(text), None, "{text}");
        }
    }
}
