//! What the pages show, all of it read from GitHub.

use crate::desk::{Desk, Target};
use crate::github::{ChangedFile, Checks, Conclusion, Pull, Reviews};
use crate::risk::{Risk, risks};
use crate::{journal, parallel};
use eyre::{Result, ensure};
use jiff::{SignedDuration, Timestamp};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

/// Loading the page again within this time doesn't ask GitHub again.
const FRESH: SignedDuration = SignedDuration::from_secs(15);

/// The open pull requests of every configured repository.
pub struct Listing {
    /// Why approvals of older commits aren't known.
    pub log_problem: Option<String>,
    pub repositories: Vec<(String, Result<Section, String>)>,
}

pub struct Section {
    pub rows: Vec<Row>,
    pub complete: bool,
}

pub struct Row {
    pub pull: Pull,
    pub state: State,
    /// Whether an older commit still has an approval.
    pub approved_before: bool,
}

/// CI and reviews. Either can be missing without hiding the other.
pub struct State {
    pub checks: Result<Checks, String>,
    pub reviews: Result<Reviews, String>,
}

/// Everything about one pull request that its approval is about.
pub struct Details {
    pub target: Target,
    pub pull: Pull,
    pub files: Vec<(ChangedFile, Vec<Risk>)>,
    pub complete: bool,
    pub state: State,
}

impl Details {
    pub fn risks(&self) -> BTreeSet<Risk> {
        self.files.iter().flat_map(|(_, r)| r).copied().collect()
    }
}

#[derive(Default)]
pub struct Cache(Mutex<Option<(Timestamp, Arc<Listing>)>>);

impl Cache {
    /// Only one reader asks GitHub at a time. The others wait for its answer.
    pub fn get(&self, desk: &Desk, now: Timestamp) -> Arc<Listing> {
        let mut cached = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, listing)) = &*cached
            && now.duration_since(*at).abs() < FRESH
        {
            return listing.clone();
        }
        let listing = Arc::new(list(desk));
        *cached = Some((now, listing.clone()));
        listing
    }

    pub fn clear(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn list(desk: &Desk) -> Listing {
    // The list is still useful without it.
    let (approved, log_problem) = match journal::approved(&desk.config.dir) {
        Ok(approved) => (approved, None),
        Err(e) => (Default::default(), Some(format!("{e:#}"))),
    };
    let repositories = desk
        .config
        .repositories
        .iter()
        .map(|repository| {
            let section = desk
                .github
                .open_pulls(repository)
                .map(|(pulls, complete)| Section {
                    rows: parallel(&pulls, |pull| Row {
                        approved_before: approved
                            .get(&(repository.clone(), pull.number))
                            .is_some_and(|commits| commits.iter().any(|c| *c != pull.head.sha)),
                        pull: pull.clone(),
                        state: state(desk, repository, pull),
                    }),
                    complete,
                })
                .map_err(|e| format!("{e:#}"));
            (repository.clone(), section)
        })
        .collect();
    Listing {
        log_problem,
        repositories,
    }
}

fn state(desk: &Desk, repository: &str, pull: &Pull) -> State {
    State {
        checks: (desk.github.checks(repository, &pull.head.sha)).map_err(|e| format!("{e:#}")),
        reviews: (desk.github.reviews(repository, pull.number)).map_err(|e| format!("{e:#}")),
    }
}

/// The commits of a pull request that have an approval to take back.
pub struct Approvals {
    pub pull: Pull,
    pub targets: Vec<Target>,
}

/// GitHub is asked about the newest commit, and the log knows older ones.
pub fn approvals(desk: &Desk, repository: &str, number: u64) -> Result<Approvals> {
    let pull = desk.github.pull(repository, number)?;
    ensure!(
        pull.state == "open" && pull.merged_at.is_none(),
        "it is already merged or closed"
    );
    let mut commits = journal::approved(&desk.config.dir)?
        .remove(&(repository.to_string(), number))
        .unwrap_or_default();
    // If GitHub doesn't say, it is offered too. Taking back an approval that isn't
    // there does no harm.
    let checks = desk.github.checks(repository, &pull.head.sha);
    if checks.map_or(true, |c| c.mark == Some(Conclusion::Success)) {
        commits.insert(pull.head.sha.clone());
    }
    ensure!(!commits.is_empty(), "it has no approval");
    // The newest commit first, because it can be merged right now.
    let mut commits: Vec<_> = commits.into_iter().collect();
    commits.sort_by_key(|commit| *commit != pull.head.sha);
    let target = |commit| Target {
        repository: repository.to_string(),
        number,
        commit,
    };
    Ok(Approvals {
        targets: commits.into_iter().map(target).collect(),
        pull,
    })
}

/// Read one pull request. Its files have to be known, or it can't be approved.
pub fn details(desk: &Desk, repository: &str, number: u64) -> Result<Details> {
    let pull = desk.github.pull(repository, number)?;
    let (files, complete) = desk.github.files(repository, &pull)?;
    let mut files: Vec<_> = files
        .into_iter()
        .map(|file| {
            let mut found = risks(&file.filename);
            found.extend(file.previous_filename.iter().flat_map(|name| risks(name)));
            found.sort();
            found.dedup();
            (file, found)
        })
        .collect();
    files.sort_by_key(|(_, risks)| risks.is_empty());
    Ok(Details {
        target: Target {
            repository: repository.to_string(),
            number,
            commit: pull.head.sha.clone(),
        },
        state: state(desk, repository, &pull),
        pull,
        files,
        complete,
    })
}
