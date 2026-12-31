//! Repository feeds are independent of the personal notification list.
use crate::TopicKind;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FeedRequest {
    pub repo: Option<String>,
    pub owner: Option<String>,
    pub open: bool,
    pub unanswered: bool,
    pub search: Option<String>,
    pub since: Option<Timestamp>,
    pub after: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Feed {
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
    pub kind: TopicKind,
    pub number: u64,
    pub title: String,
    pub closed: bool,
    pub updated: Timestamp,
    /// Unknown for entries indexed before we began fetching comment counts.
    pub comments: Option<u64>,
}
