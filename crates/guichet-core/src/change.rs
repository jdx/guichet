//! A local agent's account of one revision of a public pull request.

use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeReport {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub markdown: bool,
    pub overview: String,
    pub behavior: String,
    pub risks: String,
    pub findings: String,
    pub tests: String,
    pub rollout: String,
    pub decision: Option<String>,
    #[serde(default)]
    pub walkthrough: Vec<Step>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub file: String,
    pub symbol: String,
    pub side: Side,
    pub line: NonZeroU32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<NonZeroU32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<Annotation>,
    pub why: String,
    pub test: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Annotation {
    pub start: NonZeroU32,
    pub end: NonZeroU32,
    pub body: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Old,
    New,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    pub pull: String,
    pub head: String,
    pub base: String,
    pub report: ChangeReport,
}
