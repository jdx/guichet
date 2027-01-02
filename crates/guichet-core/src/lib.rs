//! Types shared by the guichet crates.

pub mod action;
mod change;
mod copy;
mod deploys;
pub mod feed;
mod links;
mod needs;
mod pulls;
pub mod reviews;
mod runs;
mod topic;
mod work;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

pub use change::{ChangeReport, Submission};
pub use copy::{
    Author, Check, Comment, LASTS_IF_FRESH, Post, PullCopy, READ_PAUSE, ReadAnswer, ReadRequest,
    Review, Rung, Thread, beginning, is_commit, is_hidden, visible_line,
};
pub use deploys::{Approval, DeployedPull, Deployment, Deployments, PullAnswer};
pub use links::Links;
pub use needs::{Findings, Need, NeedKind};
pub use pulls::{
    Around, Blocker, CHANGE_SETTLES, COMMIT_SETTLES, CheckCounts, Facts, PullState, Size, Stack,
    Talk, is_only_ci, is_only_unreviewed, is_stuck, judge,
};
pub use runs::{RunCheck, WorkflowRun, WorkflowRuns, replaced, workflow_runs_of};
pub use topic::{TopicAnswer, TopicComment, TopicCopy, TopicKind, TopicRequest};
pub use work::{
    Activity, Claim, Done, DoneRequest, IgnoreRequest, Ignored, InProgress, Item, Link,
    ParkRequest, Parked, RunLink, Start, StartRequest, Started, StopRequest, Stopped, Subject,
    Worker,
};

/// How often the whole list is read.
pub const FULL_EVERY: SignedDuration = SignedDuration::from_mins(15);
/// A longer pause between successful checks counts as a gap.
pub const GAP: SignedDuration = SignedDuration::from_mins(5);

/// Without a complete read of the list for this long, guichet isn't sure.
pub const LONGEST_WITHOUT_LIST: SignedDuration = SignedDuration::from_mins(45);
/// The independent check runs a few times a day. After this long, something is
/// wrong with it.
pub const LONGEST_WITHOUT_COMPARISON: SignedDuration = SignedDuration::from_hours(12);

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
    /// What the independent check found, if it ever ran.
    pub comparison: Option<Comparison>,
    /// What GitHub sent by itself. `None` if nothing arrived in the last seven days.
    #[serde(default)]
    pub events: Option<Events>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feeds: Option<FeedStatus>,
}

/// The events that arrived in the last 24 hours.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Events {
    /// The most frequent kind comes first.
    pub counts: Vec<EventCount>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventCount {
    /// GitHub's name for this kind of event.
    pub name: String,
    pub arrived: i64,
    /// How many of them guichet didn't understand.
    pub unreadable: i64,
    /// Latest delivery in the retained seven days, including unreadable events.
    pub last_delivery: Option<Timestamp>,
}

/// What `scripts/independent-check` found when it compared guichet with GitHub.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Comparison {
    /// When it last read GitHub's list.
    pub at: Timestamp,
    /// Threads, mentions, assignments and review requests that aren't saved.
    pub missing: u32,
    /// What was saved, but too late.
    pub late: u32,
    /// What it couldn't read on GitHub, so something may be missing there.
    pub unread: u32,
    /// Some of what is missing, such as `example/widget#7`. An older check sends none.
    #[serde(default)]
    pub names: Vec<String>,
}

impl Comparison {
    pub fn is_overdue(&self, now: Timestamp) -> bool {
        now.duration_since(self.at) > LONGEST_WITHOUT_COMPARISON
    }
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
    /// Seconds after which the independent check is overdue.
    pub longest_without_comparison: i64,
}

impl Report {
    pub fn new(status: Status) -> Self {
        Self {
            status,
            longest_without_check: GAP.as_secs(),
            longest_without_list: LONGEST_WITHOUT_LIST.as_secs(),
            longest_without_comparison: LONGEST_WITHOUT_COMPARISON.as_secs(),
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

/// The last successful feed check that cleared a webhook wake.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct WebhookRefresh {
    pub delivered: Timestamp,
    pub refreshed: Timestamp,
    pub latency_ms: i64,
}

/// Public repository activity is independent of personal notification coverage.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub struct FeedStatus {
    pub repositories: i64,
    /// Both lists have completed at least one full scan.
    pub backfilled: i64,
    /// Includes first scans, outstanding refreshes, overdue lists and failures.
    pub pending: i64,
    pub failed: i64,
    pub catalog_checked: Option<Timestamp>,
    pub catalog_overdue: bool,
    pub login_failed_since: Option<Timestamp>,
    pub oldest_scan_started: Option<Timestamp>,
    pub last_checked: Option<Timestamp>,
    pub last_reconciled: Option<Timestamp>,
    /// Start of the latest UTC hour with an issue or discussion event.
    pub last_event_hour: Option<Timestamp>,
    pub webhook_refresh: Option<WebhookRefresh>,
    /// Whether the Worker has the producer binding. Delivery is independent.
    pub queue_bound: bool,
}
