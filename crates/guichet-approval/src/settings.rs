//! What the owner sets for "merge it when it's done". It is off for every repository that
//! isn't named.

use crate::done::Rules;
use jdx_err::{Result, ensure};
use jiff::SignedDuration;
use serde::Deserialize;
use std::collections::BTreeMap;

/// Where this is on, and with which rules.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhenDone {
    /// The login of the owner, which their agents use too.
    pub owner: String,
    #[serde(default = "default_lasts")]
    lasts_hours: u16,
    #[serde(default = "default_patience")]
    patience_hours: u16,
    repositories: BTreeMap<String, Done>,
}

/// `ci` and `reviewers` can be empty, but not left out: nothing would be waited for.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Done {
    ci: Vec<String>,
    reviewers: Vec<String>,
    #[serde(default)]
    quiet_bots: Vec<String>,
    #[serde(default)]
    careful: Vec<String>,
}

fn default_lasts() -> u16 {
    72
}

fn default_patience() -> u16 {
    2
}

impl WhenDone {
    /// Refuse what can't be meant. The reason doesn't quote the settings, because a page can
    /// show it. `repositories` are those that can be approved at all.
    pub fn check(&self, repositories: &[String]) -> Result<()> {
        ensure!(!self.owner.is_empty(), "the owner of when_done is empty");
        ensure!(
            (1..=24 * 30).contains(&self.lasts_hours)
                && (1..=self.lasts_hours).contains(&self.patience_hours),
            "lasts_hours can be up to 720, and patience_hours can't be longer than that"
        );
        for (name, done) in &self.repositories {
            ensure!(
                repositories.contains(name),
                "when_done has a repository that isn't in repositories"
            );
            for check in &done.ci {
                ensure!(
                    check
                        .split_once(':')
                        .is_some_and(|(app, name)| !app.is_empty() && !name.is_empty()),
                    "a check in ci isn't like github-actions:final"
                );
            }
        }
        Ok(())
    }

    /// The rules for a repository, if this is on for it.
    pub fn rules(&self, repository: &str) -> Option<Rules> {
        let done = self.repositories.get(repository)?.clone();
        Some(Rules {
            owner: self.owner.clone(),
            ci: done.ci,
            reviewers: done.reviewers,
            quiet_bots: done.quiet_bots,
            careful: done.careful,
            lasts: SignedDuration::from_hours(self.lasts_hours.into()),
            patience: SignedDuration::from_hours(self.patience_hours.into()),
        })
    }
}
