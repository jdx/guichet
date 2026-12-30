//! What one confirmation is about.

use crate::github::Pull;
use serde::{Deserialize, Serialize};

/// Pull requests in one confirmation.
pub const MAX_TARGETS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Approve,
    Withdraw,
    /// Merge it when it's done.
    #[serde(rename = "when-done")]
    WhenDone,
}

/// One commit of one pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub repository: String,
    pub number: u64,
    pub commit: String,
}

impl Target {
    /// The newest commit of `pull`.
    pub fn of(repository: &str, pull: &Pull) -> Self {
        Self {
            repository: repository.to_string(),
            number: pull.number,
            commit: pull.head.sha.clone(),
        }
    }
}

/// What happened to one [`Target`].
#[derive(Debug, Serialize)]
pub struct Outcome {
    #[serde(flatten)]
    pub target: Target,
    pub done: bool,
    /// Whether GitHub gave no clear answer, so that it may be done.
    pub unclear: bool,
    /// Whether GitHub has the mark, also if something else is left to do.
    #[serde(skip)]
    pub marked: bool,
    pub message: String,
}
