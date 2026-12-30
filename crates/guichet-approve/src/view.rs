//! What the pages show, all of it read from GitHub.

use crate::desk::{Desk, Target};
use crate::github::{Api, Conclusion, Pull, wait};
use crate::journal::{self, Event};
use crate::parallel;
use crate::pending::{self, Pending};
use guichet_approval::view;
pub use guichet_approval::view::*;
use jdx_err::{Report, Result, ensure, err};
use jiff::{SignedDuration, Timestamp};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

/// Loading the page again within this time doesn't ask GitHub again.
const FRESH: SignedDuration = SignedDuration::from_secs(15);
/// The list reads the files of this many pull requests of each repository, the
/// newest ones. The others can be approved on a page of their own.
pub const MAX_READ: usize = 30;

/// What was merged in the last week. The log knows that.
fn merged(dir: &Path, now: Timestamp) -> Result<Vec<Merged>> {
    let mut given = HashMap::new();
    let mut found = Vec::new();
    for entry in journal::read(dir)?.into_iter().flatten() {
        let (Some(repository), Some(number), Some(commit)) =
            (entry.repository, entry.number, entry.commit)
        else {
            continue;
        };
        match entry.event {
            Event::GoAhead => {
                given.insert(entry.confirmation, commit);
            }
            Event::Merged if now.duration_since(entry.at) < SignedDuration::from_hours(7 * 24) => {
                found.push(Merged {
                    target: Target {
                        repository,
                        number,
                        commit,
                    },
                    at: entry.at,
                    since: given.get(&entry.confirmation).cloned(),
                    slipped: entry.detail,
                });
            }
            _ => {}
        }
    }
    found.reverse();
    Ok(found)
}

/// The go-ahead of a pull request, with everything that is known about why it is over.
fn go_ahead(desk: &Desk, repository: &str, number: u64) -> Result<Option<Pending>> {
    let found = pending::get(&desk.config.dir, repository, number)?;
    Ok(found.map(|pending| desk.with_reasons(pending)))
}

/// Whether nothing has looked at a go-ahead for a while.
fn stuck(desk: &Desk, pending: &Pending) -> bool {
    // A restart forgets the looks, and the first one may still be on its way.
    let since = (desk.progress.of(pending).looked_at).unwrap_or(pending.go.at.max(desk.started));
    (desk.clock)().duration_since(since) > SignedDuration::from_mins(10)
}

/// Those of one repository.
fn stopped(desk: &Desk, repository: &str) -> Result<Vec<Stopped>> {
    let all = pending::all(&desk.config.dir)?.into_iter().flatten();
    Ok(all
        .map(|one| desk.with_reasons(one))
        .filter(|one| one.repository == repository)
        .filter(|one| {
            if one.over {
                one.marked.is_some()
            } else {
                !one.asks.is_empty()
            }
        })
        .map(|one| Stopped {
            repository: one.repository,
            number: one.number,
            why: match one.over {
                true => "it was withdrawn or replaced".into(),
                false => one.asks.join(", "),
            },
            marked: one.marked.is_some(),
        })
        .collect())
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
        // Otherwise something was approved meanwhile, and this may not show it. What
        // didn't work is tried again right away.
        let failed = !listing.incomplete.is_empty() || !listing.refused.is_empty();
        if kept.cleared == cleared && !failed {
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

/// What the list says about one open pull request.
enum Row {
    Open(Box<Details>),
    Approved(Box<Approved>),
    Going(Box<Going>),
    Refused(Refused),
    Unread(Refused),
    Elsewhere(Refused),
}

/// Read what a link asks for, and what that is on top of.
pub fn asked(desk: &Desk, pulls: &[(String, u64)], refused: Vec<Refused>) -> Asked {
    let own = |repository: &str, pull: &Pull| {
        Ok(Own {
            can_wait: can_wait(desk, repository, pull),
            asks: go_ahead(desk, repository, pull.number)?.and_then(asks),
        })
    };
    wait(view::asked(Api(&desk.github), pulls, refused, own))
}

/// Why it needs the owner again, unless it is over altogether.
fn asks(pending: Pending) -> Option<Asks> {
    (!pending.asks.is_empty() && !pending.over).then_some(Asks {
        why: pending.asks,
        commit: pending.go.commit,
    })
}

fn list(desk: &Desk) -> Listing {
    // The list is still useful without it.
    let (approved, log_problem) = match journal::approved(&desk.config.dir) {
        Ok(approved) => (approved, None),
        Err(e) => (Default::default(), Some(format!("{e:#}"))),
    };
    let repositories = parallel(&desk.config.repositories, |repository| {
        let (pulls, complete) = desk.github.open_pulls(repository)?;
        let pulls = stacked(pulls.into_iter().enumerate().collect(), |(_, pull)| pull);
        let rows = parallel(&pulls, |(i, pull)| {
            let commits = approved.get(&(repository.clone(), pull.number));
            row(desk, repository, pull, commits, *i < MAX_READ)
        });
        Ok::<_, Report>((rows, complete))
    });
    let mut listing = Listing {
        log_problem,
        // If the log can't be read, that is said already.
        merged: merged(&desk.config.dir, (desk.clock)()).unwrap_or_default(),
        down: repositories.iter().all(Result::is_err),
        ..Default::default()
    };
    for (repository, result) in desk.config.repositories.iter().zip(repositories) {
        let mut incomplete = |reason: String| {
            listing.incomplete.push(Refused {
                what: repository.clone(),
                reason,
                ..Default::default()
            });
        };
        let rows = match result {
            Ok((rows, complete)) => {
                if !complete {
                    incomplete("There are more open pull requests than this page shows".into());
                }
                rows
            }
            Err(e) => {
                incomplete(format!("Could not read this repository: {e:#}"));
                match stopped(desk, repository) {
                    Ok(stopped) => listing.stopped.extend(stopped),
                    Err(e) => incomplete(format!("Could not read its go-aheads: {e:#}")),
                }
                continue;
            }
        };
        let mut found: Vec<Details> = Vec::new();
        let mut approved = Vec::new();
        let mut unread = Vec::new();
        for row in rows {
            match row {
                Row::Open(details) => found.push(*details),
                Row::Approved(one) => {
                    approved.push(one.target.clone());
                    listing.approved.push(*one);
                }
                Row::Going(one) => listing.going.push(*one),
                Row::Refused(refused) => listing.refused.push(refused),
                Row::Unread(refused) => {
                    unread.extend(refused.pull.as_ref().map(|(_, number)| *number));
                    listing.unread.push(refused);
                }
                Row::Elsewhere(refused) => listing.elsewhere.push(refused),
            }
        }
        let (above, found): (Vec<_>, Vec<_>) = (found.into_iter())
            .partition(|d| d.below.iter().any(|lower| unread.contains(&lower.number)));
        for details in above {
            let reason = err!("it is on top of one that wasn't read for this page");
            listing.unread.push(Refused {
                standing: details.state.standing(details.approved_before),
                ..Refused::new(repository, details.target.number, &reason)
            });
        }
        let (choices, refused) = choices(found, &approved);
        listing.choices.extend(choices);
        listing.refused.extend(refused);
    }
    listing
}

fn row(
    desk: &Desk,
    repository: &str,
    pull: &Pull,
    approved: Option<&BTreeSet<String>>,
    read: bool,
) -> Row {
    let state = wait(view::state(Api(&desk.github), repository, pull));
    let approved_before = approved.is_some_and(|c| c.iter().any(|c| *c != pull.head.sha));
    let refused = |reason: Report| Refused {
        standing: state.standing(approved_before),
        ..Refused::new(repository, pull.number, &reason)
    };
    if state.approved() {
        let pending = go_ahead(desk, repository, pull.number);
        let (ended, stuck) = match pending.map(|found| found.filter(|pending| !pending.over)) {
            Ok(Some(pending)) if pending.asks.is_empty() => (None, stuck(desk, &pending)),
            Ok(Some(pending)) => (Some(pending.asks.join(", ")), false),
            Ok(None) => (None, false),
            Err(e) => (Some(format!("it can't be read: {e:#}")), false),
        };
        return Row::Approved(Box::new(Approved {
            target: Target::of(repository, pull),
            pull: pull.clone(),
            state,
            ended,
            stuck,
        }));
    }
    let asks = match go_ahead(desk, repository, pull.number) {
        Ok(Some(pending)) if pending.asks.is_empty() && !pending.over => {
            let known = desk.progress.of(&pending);
            let stuck = stuck(desk, &pending);
            let standing = state.standing(approved_before);
            return Row::Going(Box::new(Going {
                one: Approved {
                    target: Target::of(repository, pull),
                    pull: pull.clone(),
                    state,
                    ended: None,
                    stuck,
                },
                marked: pending.marked.is_some(),
                since: pending.go.commit,
                waits: known.waits,
                standing,
            }));
        }
        Ok(pending) => pending.and_then(asks),
        Err(e) => {
            let mut refused = refused(e);
            // Withdrawing removes it.
            (refused.standing).get_or_insert("It may have a go-ahead");
            return Row::Refused(refused);
        }
    };
    if let Some(problem) = pull.problem() {
        return Row::Elsewhere(refused(err!(problem)));
    }
    if !read {
        return Row::Unread(refused(err!("its files weren't read for this page")));
    }
    let read = (desk.github.pull(repository, pull.number)).and_then(|new| {
        // CI and the title belong to the commit in the list.
        ensure!(
            new.head.sha == pull.head.sha,
            "it has a new commit. Load the page again"
        );
        // It can go somewhere else by now, and its files are what is new there.
        if let Some(problem) = new.problem() {
            return Err(err!(problem));
        }
        let (below, changes) = wait(view::changes(Api(&desk.github), repository, &new))?;
        Ok((new, below, changes))
    });
    match read {
        Ok((pull, below, changes)) => Row::Open(Box::new(Details {
            target: Target::of(repository, &pull),
            can_wait: can_wait(desk, repository, &pull),
            asks,
            pull,
            below,
            changes,
            state,
            approved_before,
        })),
        Err(e) => Row::Refused(refused(e)),
    }
}

/// GitHub has no auto-merge for a stack.
fn can_wait(desk: &Desk, repository: &str, pull: &Pull) -> bool {
    desk.config.rules(repository).is_some() && pull.stack.is_none()
}

/// GitHub is asked about the newest commit, and the log knows older ones.
pub async fn approvals(desk: &Desk, repository: &str, number: u64) -> Result<Approvals> {
    let api = Api(&desk.github);
    let pull = api.pull(repository, number).await?;
    ensure!(
        pull.state == "open" && pull.merged_at.is_none(),
        "it is already merged or closed"
    );
    // Withdrawing ends its go-ahead too. If that can't be read, it may have one.
    let going = !matches!(go_ahead(desk, repository, number), Ok(None));
    let mut commits = match journal::approved(&desk.config.dir) {
        Ok(mut all) => (all.remove(&(repository.to_string(), number))).unwrap_or_default(),
        // Ending the go-ahead doesn't need the log.
        Err(_) if going => BTreeSet::new(),
        Err(e) => return Err(e),
    };
    if going {
        commits.insert(pull.head.sha.clone());
    }
    // If GitHub doesn't say, it is offered too. Taking back an approval that isn't
    // there does no harm.
    let checks = api.checks(repository, &pull.head.sha).await;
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
        on: Vec::new(),
        pull,
    })
}
