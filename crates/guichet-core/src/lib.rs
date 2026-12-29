//! Types shared by the guichet crates.

mod work;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

pub use work::{
    Claim, InProgress, Item, Link, Start, StartRequest, Started, StopRequest, Stopped, Subject,
    Worker,
};

/// How often the whole list is read.
pub const FULL_EVERY: SignedDuration = SignedDuration::from_mins(15);
/// A longer pause between successful checks counts as a gap.
pub const GAP: SignedDuration = SignedDuration::from_mins(5);

/// Without a complete read of the list for this long, guichet isn't sure.
pub const LONGEST_WITHOUT_LIST: SignedDuration = SignedDuration::from_mins(45);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Quick,
    Full,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Quick => "quick",
            Kind::Full => "full",
        }
    }
}

/// How a check ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It read everything it was meant to.
    Ok,
    /// GitHub's list moved during a full read, so the read may have a hole.
    Uneven,
    Failed(String),
}

/// What a full read counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Totals {
    /// Different threads in the pages.
    pub read: i64,
    /// Threads in the list according to GitHub.
    pub counted: i64,
    /// GitHub gave the same total before and after the read.
    pub steady: bool,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Status {
    pub sure: bool,
    /// Why guichet isn't sure, in words. Empty when it is.
    pub doubts: Vec<String>,
    pub list: Option<List>,
    pub saved: Saved,
    pub gaps: Vec<Gap>,
    pub first_check: Option<Timestamp>,
    pub last_check: Option<Timestamp>,
    /// The latest check, if it failed.
    pub error: Option<String>,
}

/// GitHub's list at the last complete full read.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct List {
    pub at: Timestamp,
    /// Threads in the list according to GitHub.
    pub counted: i64,
    /// Threads in the list that are in the database.
    pub saved: i64,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Saved {
    pub arrivals: i64,
    pub threads: i64,
    pub subjects: i64,
    /// Threads whose type or number guichet doesn't recognize.
    pub unrecognized: i64,
    /// Threads GitHub no longer lists.
    pub unlisted: i64,
    pub items: i64,
}

/// A time without a successful check.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct Gap {
    pub from: Timestamp,
    pub to: Timestamp,
    /// A later full read reached back to before the gap.
    pub covered: bool,
    /// Threads that disappeared from GitHub's list around this time, for
    /// example because they were marked done. Others that arrived during the
    /// gap may have disappeared with them.
    pub removed: i64,
}

/// The status for someone who reads it later, when parts of it may be too old.
#[derive(Debug, Serialize)]
pub struct Report {
    pub status: Status,
    /// Seconds after which guichet isn't sure anymore without a successful check.
    pub longest_without_check: i64,
    /// The same without a complete read of the list.
    pub longest_without_list: i64,
}

impl Report {
    pub fn new(status: Status) -> Self {
        Self {
            status,
            longest_without_check: GAP.as_secs(),
            longest_without_list: LONGEST_WITHOUT_LIST.as_secs(),
        }
    }
}

pub fn ago(then: Timestamp, now: Timestamp) -> String {
    let secs = now.duration_since(then).max(SignedDuration::ZERO).as_secs();
    let (n, unit) = match secs {
        0..60 => (secs, "second"),
        60..3600 => (secs / 60, "minute"),
        3600..86400 => (secs / 3600, "hour"),
        _ => (secs / 86400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}
