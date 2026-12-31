//! Repository feeds are independent of the personal notification list.
use crate::TopicKind;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FeedRequest {
    pub unread: bool,
    #[serde(flatten)]
    pub filters: Filters,
    pub repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub owner: Option<String>,
    pub open: bool,
    pub unanswered: bool,
    pub search: Option<String>,
    pub since: Option<Timestamp>,
    pub after: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Feed {
    #[serde(default)]
    pub tracks_reads: bool,
    /// Absent on Workers predating metadata filters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_metadata: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub checked: Option<Timestamp>,
    pub reconciled: Option<Timestamp>,
    pub scanning: bool,
    pub entries: Vec<Entry>,
    pub next: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
}

/// How many public repositories the app listed and how many passed freshness checks.
#[derive(Debug, Serialize, Deserialize)]
pub struct Coverage {
    pub repositories: usize,
    pub included: usize,
    /// Included repositories older than 15 minutes, kept for existing clients.
    pub stale: usize,
    /// Older Workers report age alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freshness: Option<Freshness>,
}

/// Overdue repositories are included. Each excluded repository has one reason.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Freshness {
    pub overdue: usize,
    pub failed: usize,
    pub expired: usize,
    pub unchecked: usize,
}

/// Only the displayed revision of this item in this repository can be marked.
#[derive(Debug, Serialize, Deserialize)]
pub struct Receipt {
    pub repo: String,
    pub id: u64,
    pub kind: EntryKind,
    pub number: u64,
    pub updated: i64,
    pub read: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Entry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Receipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Metadata>,
    pub repo: String,
    pub kind: EntryKind,
    pub number: u64,
    pub title: String,
    pub closed: bool,
    pub updated: Timestamp,
    /// Unknown for older entries and pull requests with new comments or reviews.
    pub comments: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Issue,
    Discussion,
    PullRequest,
    Workflow,
}

impl From<TopicKind> for EntryKind {
    fn from(kind: TopicKind) -> Self {
        match kind {
            TopicKind::Issue => Self::Issue,
            TopicKind::Discussion => Self::Discussion,
        }
    }
}

impl EntryKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Issue => "issue",
            Self::Discussion => "discussion",
            Self::PullRequest => "pull_request",
            Self::Workflow => "workflow",
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Filters {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
}

/// Missing fields are unknown, including lists that didn't fit on one page.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Metadata {
    pub author: Option<String>,
    pub bot: Option<bool>,
    pub labels: Option<Vec<String>>,
    pub assignees: Option<Vec<String>>,
}

impl Filters {
    /// A known mismatch wins over missing data from a different filter.
    pub fn matches(&self, repo: &str, metadata: Option<&Metadata>) -> Option<bool> {
        let test = |filter: Option<&str>, values: Option<&[String]>| {
            let Some(filter) = filter else {
                return Some(true);
            };
            let value = filter.strip_prefix('!').unwrap_or(filter);
            Some(values?.iter().any(|v| v.eq_ignore_ascii_case(value)) != filter.starts_with('!'))
        };
        let author = metadata
            .and_then(|m| m.author.as_ref())
            .map(std::slice::from_ref);
        let results = [
            self.repository.as_deref().map_or(Some(true), |f| {
                Some(
                    repo.eq_ignore_ascii_case(f.strip_prefix('!').unwrap_or(f))
                        != f.starts_with('!'),
                )
            }),
            test(self.author.as_deref(), author),
            test(
                self.label.as_deref(),
                metadata.and_then(|m| m.labels.as_deref()),
            ),
            test(
                self.assignee.as_deref(),
                metadata.and_then(|m| m.assignees.as_deref()),
            ),
            match self.bot.as_deref() {
                None | Some("all") => Some(true),
                filter => metadata
                    .and_then(|m| m.bot)
                    .map(|bot| bot == (filter == Some("only"))),
            },
        ];
        if results.contains(&Some(false)) {
            Some(false)
        } else if results.contains(&None) {
            None
        } else {
            Some(true)
        }
    }
}
