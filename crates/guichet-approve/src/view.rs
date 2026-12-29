//! What the pages show, all of it read from GitHub.

use crate::desk::{Desk, Target};
use crate::github::{ChangedFile, Checks, Pull, Reviews};
use crate::parallel;
use crate::risk::{Risk, risks};
use eyre::Result;
use jiff::{SignedDuration, Timestamp};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

/// Loading the page again within this time doesn't ask GitHub again.
const FRESH: SignedDuration = SignedDuration::from_secs(15);

/// The open pull requests of every configured repository.
pub struct Listing {
    pub repositories: Vec<(String, Result<Section, String>)>,
}

pub struct Section {
    pub rows: Vec<Row>,
    pub complete: bool,
}

pub struct Row {
    pub pull: Pull,
    pub state: State,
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
                        pull: pull.clone(),
                        state: state(desk, repository, pull),
                    }),
                    complete,
                })
                .map_err(|e| format!("{e:#}"));
            (repository.clone(), section)
        })
        .collect();
    Listing { repositories }
}

fn state(desk: &Desk, repository: &str, pull: &Pull) -> State {
    State {
        checks: (desk.github.checks(repository, &pull.head.sha)).map_err(|e| format!("{e:#}")),
        reviews: (desk.github.reviews(repository, pull.number)).map_err(|e| format!("{e:#}")),
    }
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
