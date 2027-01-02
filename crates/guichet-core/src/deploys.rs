//! Deployments that wait for the user, and the approval that a pull request waits for.

use crate::ReadAnswer;
use crate::copy::visible_line;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// A workflow run that waits until the user approves its deployment to an environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deployment {
    pub repo: String,
    pub workflow: String,
    pub environment: String,
    /// The commit that the workflow runs on.
    pub commit: String,
    /// The pull request that brought the commit, if that is what started the run.
    pub pull: Option<DeployedPull>,
    /// How it was started if no commit did it, as in "on a schedule" or "by ann". The commit is then
    /// only the newest one at that time, and its pull request says nothing about the run.
    #[serde(default)]
    pub started: Option<String>,
    /// What the release site calls the release that the run is for, such as its version.
    #[serde(default)]
    pub release: Option<String>,
    /// About when it began to wait.
    pub since: Timestamp,
    /// Where the user approves it.
    pub url: String,
    /// The run on GitHub, and its number there.
    pub run: String,
    pub run_id: u64,
    /// Why `url` isn't the page where exactly this one is approved.
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeployedPull {
    pub number: u64,
    pub title: String,
}

impl Deployment {
    /// Without anything in its names that people wouldn't see.
    pub fn cleaned(mut self) -> Self {
        let title = self.pull.as_mut().map(|pull| &mut pull.title);
        for line in [&mut self.workflow, &mut self.environment]
            .into_iter()
            .chain(title)
            .chain(&mut self.started)
            .chain(&mut self.release)
        {
            *line = visible_line(line);
        }
        self
    }
}

/// What is known about the deployments of a commit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Deployments {
    pub waiting: Vec<Deployment>,
    /// So many wait for something else, or for someone else, as far as guichet can tell.
    pub others: usize,
    /// So many workflow runs haven't ended and don't wait. One can still begin to wait.
    pub running: usize,
    /// Why something may be missing.
    pub error: Option<String>,
}

/// What the user can approve about a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Approval {
    /// The pull requests to approve if nothing else is missing, the lowest first. The Worker
    /// makes `approve` out of them, because it knows where that is.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unapproved: Vec<String>,
    /// Where the user approves it.
    pub approve: Option<String>,
    /// Those of the merge commit, once it is merged.
    pub deployments: Option<Deployments>,
}

/// The answer to someone who reads a pull request. An older Worker leaves out `approval`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullAnswer {
    #[serde(flatten)]
    pub answer: ReadAnswer,
    #[serde(default)]
    pub approval: Approval,
}
