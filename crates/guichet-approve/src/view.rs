//! What the pages show, all of it read from GitHub.

use crate::desk::{Desk, Target};
use crate::github::{ChangedFile, Checks, Conclusion, Pull, Reviews};
use crate::risk::{Risk, risks};
use crate::{journal, parallel};
use jdx_err::{Result, ensure};
use jiff::{SignedDuration, Timestamp};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard};

/// Loading the page again within this time doesn't ask GitHub again.
const FRESH: SignedDuration = SignedDuration::from_secs(15);
/// The list reads the files of this many pull requests of each repository, the
/// newest ones. The others can be approved on a page of their own.
const MAX_READ: usize = 30;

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
    /// Only read if it waits for an approval.
    pub files: Files,
}

impl Row {
    pub fn approved(&self) -> bool {
        (self.state.checks.as_ref()).is_ok_and(|c| c.mark == Some(Conclusion::Success))
    }

    /// Waiting for an approval, and able to get one.
    pub fn waiting(&self) -> bool {
        !self.approved() && self.pull.problem().is_none()
    }

    /// What one tap on the list approves. Only there if the list can show what
    /// it changes.
    pub fn target(&self, repository: &str) -> Option<Target> {
        let known = matches!(&self.files, Files::Read(changes) if changes.complete);
        (self.waiting() && known).then(|| target(repository, &self.pull))
    }
}

pub enum Files {
    NotRead,
    Failed(String),
    Read(Changes),
}

/// The files that a pull request changes.
pub struct Changes {
    /// Those that deserve a closer look are first.
    pub files: Vec<(ChangedFile, Vec<Risk>)>,
    /// Whether that is all of them.
    pub complete: bool,
}

impl Changes {
    pub fn risks(&self) -> BTreeSet<Risk> {
        self.files.iter().flat_map(|(_, r)| r).copied().collect()
    }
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
    pub changes: Changes,
    pub state: State,
}

#[derive(Default)]
pub struct Cache {
    /// Held while GitHub is asked.
    reading: Mutex<()>,
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    /// How often it was cleared.
    cleared: u64,
    listing: Option<(Timestamp, Arc<Listing>)>,
}

impl Cache {
    /// Only one reader asks GitHub at a time. The others wait for its answer.
    pub fn get(&self, desk: &Desk, now: Timestamp) -> Arc<Listing> {
        let _reading = self.reading.lock().unwrap_or_else(|e| e.into_inner());
        let cleared = {
            let kept = self.kept();
            if let Some((at, listing)) = &kept.listing
                && now.duration_since(*at).abs() < FRESH
            {
                return listing.clone();
            }
            kept.cleared
        };
        let listing = Arc::new(list(desk));
        let mut kept = self.kept();
        // Otherwise something was approved meanwhile, and this may not show it.
        if kept.cleared == cleared {
            kept.listing = Some((now, listing.clone()));
        }
        listing
    }

    /// Doesn't wait for a reader, so that the answer to an approval doesn't either.
    pub fn clear(&self) {
        let mut kept = self.kept();
        kept.cleared += 1;
        kept.listing = None;
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn list(desk: &Desk) -> Listing {
    // The list is still useful without it.
    let (approved, log_problem) = match journal::approved(&desk.config.dir) {
        Ok(approved) => (approved, None),
        Err(e) => (Default::default(), Some(format!("{e:#}"))),
    };
    let repositories = parallel(&desk.config.repositories, |repository| {
        let section = desk
            .github
            .open_pulls(repository)
            .map(|(pulls, complete)| {
                let pulls: Vec<_> = pulls.into_iter().enumerate().collect();
                let rows = parallel(&pulls, |(i, pull)| {
                    let commits = approved.get(&(repository.clone(), pull.number));
                    row(desk, repository, pull, commits, *i < MAX_READ)
                });
                Section { rows, complete }
            })
            .map_err(|e| format!("{e:#}"));
        (repository.clone(), section)
    });
    Listing {
        log_problem,
        repositories,
    }
}

fn row(
    desk: &Desk,
    repository: &str,
    pull: &Pull,
    approved: Option<&BTreeSet<String>>,
    read: bool,
) -> Row {
    let mut row = Row {
        pull: pull.clone(),
        state: state(desk, repository, pull),
        approved_before: approved.is_some_and(|c| c.iter().any(|c| *c != pull.head.sha)),
        files: Files::NotRead,
    };
    if read && row.waiting() {
        row.files = match changes(desk, repository, pull.number) {
            // CI and the title above belong to the commit in the list.
            Ok((new, _)) if new.head.sha != pull.head.sha => {
                Files::Failed("it has a new commit. Load the page again".into())
            }
            Ok((new, changes)) => {
                row.pull = new;
                Files::Read(changes)
            }
            Err(e) => Files::Failed(format!("{e:#}")),
        };
    }
    row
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
    let (pull, changes) = changes(desk, repository, number)?;
    Ok(Details {
        target: target(repository, &pull),
        state: state(desk, repository, &pull),
        pull,
        changes,
    })
}

fn target(repository: &str, pull: &Pull) -> Target {
    Target {
        repository: repository.to_string(),
        number: pull.number,
        commit: pull.head.sha.clone(),
    }
}

/// A pull request as it is now, and what it changes.
fn changes(desk: &Desk, repository: &str, number: u64) -> Result<(Pull, Changes)> {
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
    Ok((pull, Changes { files, complete }))
}
