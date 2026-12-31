//! Repository feeds are independent of the personal notification list.
use crate::TopicKind;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FeedRequest {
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

#[derive(Debug, Serialize, Deserialize)]
pub struct Entry {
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
