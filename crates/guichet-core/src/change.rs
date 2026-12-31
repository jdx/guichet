//! A local agent's account of one revision of a public pull request.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeReport {
    pub overview: String,
    pub behavior: String,
    pub risks: String,
    pub findings: String,
    pub tests: String,
    pub rollout: String,
    pub decision: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    pub pull: String,
    pub head: String,
    pub base: String,
    pub report: ChangeReport,
}
