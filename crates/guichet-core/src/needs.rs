//! What a pull request may need from whoever works on it.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// Something that someone may have to act on. Two are equal only if nothing has happened to it in
/// between: a check that ran again and failed again is another one, and so is a text after an edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Need {
    pub what: NeedKind,
    /// The check, whoever wrote something, or the branch that it conflicts with.
    pub name: String,
    pub url: Option<String>,
    /// `None` if GitHub doesn't say it, such as for a conflict.
    pub at: Option<Timestamp>,
}

/// What review bots have found, and whether more can come soon.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Findings {
    /// Those that may still be open, also from before the newest commit.
    pub open: Vec<Need>,
    /// What to wait for until all bots have reviewed the newest commit, in the same words as in
    /// everything that isn't finished.
    pub reviewing: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedKind {
    /// A check has failed.
    Check,
    /// It can't be merged into its base branch.
    Conflict,
    /// A bot has written something that may be a finding.
    Findings,
    /// Someone else than the user has written something.
    Person,
    /// Something that only a newer guichet knows.
    #[serde(other)]
    Other,
}
