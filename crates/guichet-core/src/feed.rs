//! A repository feed is independent of the personal notification list.
use crate::TopicKind;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct FeedRequest {
    pub repo: String,
    pub open: bool,
    pub after: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Feed {
    pub checked: Option<Timestamp>,
    pub reconciled: Option<Timestamp>,
    pub scanning: bool,
    pub entries: Vec<Entry>,
    pub next: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Entry {
    pub kind: TopicKind,
    pub number: u64,
    pub title: String,
    pub closed: bool,
    pub updated: Timestamp,
}
