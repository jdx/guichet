//! Everything that is open, for the first page of the hosted Worker.
//!
//! What is open is known after one request for each repository. Reading what each one
//! changes takes several more, so the page shows the first part already meanwhile.

use crate::desk::Target;
use crate::github::{Api, Host, Pull};
use crate::journal;
use crate::later::{can_wait, go_ahead};
use crate::pending::{Memory, Pending};
use crate::view::{
    Approved, Details, Going, Listing, Refused, Stopped, asks, changes, choices, merged, stacked,
    state, together,
};
use jdx_err::{Report, Result, ensure, err};
use jiff::SignedDuration;
use std::collections::BTreeSet;

/// The list reads this many pull requests, the newest ones of each repository. The others
/// can be approved on a page of their own.
const MAX_READ: usize = 30;

/// The open pull requests of a repository, and whether that is all of them.
type Found = Result<(Vec<Pull>, bool)>;

/// What is open in each repository, before anything else about it is known.
pub struct Opened {
    pub repositories: Vec<(String, Found)>,
}

impl Opened {
    /// Why nothing could be read, if every repository failed because of `code`.
    pub fn failed(&self, code: &str) -> Option<&Report> {
        let failed = |(_, result): &(String, Found)| {
            result.as_ref().is_err_and(|error| error.has_code(code))
        };
        let all = self.repositories.iter().all(failed);
        let first = self.repositories.first().filter(|_| all)?;
        first.1.as_ref().err()
    }

    /// Whether a pull request is known not to be open.
    pub fn is_closed(&self, repository: &str, number: u64) -> bool {
        (self.repositories.iter()).any(|(name, result)| {
            name == repository
                && (result.as_ref()).is_ok_and(|(pulls, complete)| {
                    *complete && !pulls.iter().any(|pull| pull.number == number)
                })
        })
    }

    /// How many of each repository can be read, so that a busy one doesn't use up the
    /// room of the others.
    fn share(&self) -> usize {
        let counts: Vec<_> = (self.repositories.iter())
            .filter_map(|(_, result)| Some(result.as_ref().ok()?.0.len()))
            .collect();
        (1..=MAX_READ)
            .rev()
            .find(|share| counts.iter().map(|n| n.min(share)).sum::<usize>() <= MAX_READ)
            .unwrap_or(1)
    }

    /// Every pull request with its repository, and whether to read it.
    fn pulls(&self) -> Vec<(&String, &Pull, bool)> {
        let share = self.share();
        let mut room = MAX_READ;
        let mut all = Vec::new();
        for (repository, result) in &self.repositories {
            let pulls = result.as_ref().map_or(&[][..], |(pulls, _)| pulls);
            for (i, pull) in pulls.iter().enumerate() {
                // With many repositories, there isn't even room for one of each.
                let read = i < share && room > 0;
                room -= usize::from(read);
                all.push((repository, pull, read));
            }
        }
        all
    }
}

pub async fn opened<H: Host>(api: Api<'_, H>, repositories: &[String]) -> Opened {
    let found = together(repositories, async |repository| {
        let result = (api.open_pulls(repository).await)
            // Those that are read come first: the newest, each with its stack from the lowest
            // one up. If the share ends within a stack, the upper ones are left out.
            .map(|(pulls, complete)| (stacked(pulls, |pull| pull), complete));
        (repository.clone(), result)
    });
    Opened {
        repositories: found.await,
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

/// Read everything about what is open. `given` are the pull requests that
/// have a go-ahead.
pub async fn list<H: Host, M: Memory>(
    api: Api<'_, H>,
    memory: &M,
    opened: &Opened,
    given: Result<Vec<(String, u64)>>,
) -> Listing {
    // The log knows every commit that was approved here. The list is still useful without.
    let (log, merged, log_problem) = match memory.entries() {
        Ok(entries) => {
            let approved = journal::approved(&entries);
            (Some(approved), merged(entries, memory.now()), None)
        }
        Err(e) => (None, Vec::new(), Some(format!("{e:#}"))),
    };
    let pulls = opened.pulls();
    // All in one line, because only a few connections can be open at a time.
    let rows = together(&pulls, async |(repository, pull, read)| {
        let marks = match &log {
            Some(log) => Marks::Known(log.get(&(repository.to_string(), pull.number))),
            None => Marks::Unknown,
        };
        row(api, memory, repository, pull, marks, *read).await
    });
    let mut rows = rows.await.into_iter();

    let mut listing = Listing {
        log_problem,
        merged,
        down: opened
            .repositories
            .iter()
            .all(|(_, result)| result.is_err()),
        ..Default::default()
    };
    for (repository, result) in &opened.repositories {
        let mut incomplete = |reason: String, unavailable| {
            listing.incomplete.push(Refused {
                what: repository.clone(),
                reason,
                unavailable,
                ..Default::default()
            });
        };
        let count = match result {
            Ok((pulls, complete)) => {
                if !complete {
                    let more = "There are more open pull requests than this page shows";
                    incomplete(more.into(), false);
                }
                pulls.len()
            }
            Err(e) => {
                let unavailable = e.has_code(crate::github::UNAVAILABLE);
                incomplete(
                    format!("Could not read this repository: {e:#}"),
                    unavailable,
                );
                continue;
            }
        };
        add(&mut listing, repository, rows.by_ref().take(count));
    }
    match given {
        Ok(given) => {
            for (repository, number) in given {
                if !is_shown(&listing, opened, memory, &repository, number) {
                    let stopped = stopped(memory, &repository, number);
                    listing.stopped.extend(stopped);
                }
            }
        }
        Err(e) => listing.incomplete.push(Refused {
            what: "Go-aheads".into(),
            reason: format!("Could not read which there are: {e:#}"),
            ..Default::default()
        }),
    }
    listing
}

/// Whether the rest of the page says what there is to say about a go-ahead. If not, its
/// reason is shown by itself, whatever it was that couldn't be read.
fn is_shown(
    listing: &Listing,
    opened: &Opened,
    memory: &impl Memory,
    repository: &str,
    number: u64,
) -> bool {
    let found = (opened.repositories.iter()).find(|(name, _)| name == repository);
    // Without a pull request here, it is either closed or wasn't listed.
    let Some((_, Ok((pulls, complete)))) = found else {
        // One of a repository that isn't configured anymore has no page.
        return found.is_none();
    };
    if !pulls.iter().any(|pull| pull.number == number) {
        return *complete;
    }
    match go_ahead(memory, repository, number) {
        Ok(Some(pending)) if !pending.asks.is_empty() && !pending.over => {}
        // It waits, is over, or can't be read. Its row says so.
        _ => return true,
    }
    let is = |target: &Target| target.repository == repository && target.number == number;
    let choices = listing.choices.iter().map(|choice| &choice.details);
    choices
        .into_iter()
        .any(|details| details.asks.is_some() && is(&details.target))
        || (listing.unread.iter().filter_map(|one| one.asks.as_ref())).any(|(target, _)| is(target))
        || (listing.approved.iter()).any(|one| one.ended.is_some() && is(&one.target))
}

/// What is known without GitHub about a go-ahead that needs the owner.
fn stopped(memory: &impl Memory, repository: &str, number: u64) -> Option<Stopped> {
    match go_ahead(memory, repository, number) {
        Ok(pending) => pending.and_then(Stopped::of),
        Err(e) => Some(Stopped {
            repository: repository.into(),
            number,
            why: format!("{e:#}"),
            // Nobody knows, so say so.
            marked: true,
        }),
    }
}

/// Sort out the rows of one repository.
fn add(listing: &mut Listing, repository: &str, rows: impl Iterator<Item = Row>) {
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
            asks: details.asks.map(|asks| (details.target.clone(), asks)),
            ..Refused::new(repository, details.target.number, &reason)
        });
    }
    let (choices, refused) = choices(found, &approved);
    listing.choices.extend(choices);
    listing.refused.extend(refused);
}

/// What the log says about a pull request.
enum Marks<'a> {
    /// The commits that have an approval, or may have one.
    Known(Option<&'a BTreeSet<String>>),
    Unknown,
}

/// Whether nothing has looked at a go-ahead for a while.
fn stuck(memory: &impl Memory, pending: &Pending) -> bool {
    let since = (memory.known(pending).looked_at).unwrap_or(pending.go.at);
    memory.now().duration_since(since) > SignedDuration::from_mins(10)
}

async fn row<H: Host, M: Memory>(
    api: Api<'_, H>,
    memory: &M,
    repository: &str,
    pull: &Pull,
    marks: Marks<'_>,
    read: bool,
) -> Row {
    let pending = go_ahead(memory, repository, pull.number);
    // Whatever needs the owner is read, however many newer ones there are.
    let read = read || matches!(&pending, Ok(Some(pending)) if !pending.asks.is_empty());
    let outside = |standing| {
        let refused = |reason: Report| Refused {
            standing,
            ..Refused::new(repository, pull.number, &reason)
        };
        match pull.problem() {
            Some(problem) => Some(Row::Elsewhere(refused(err!(problem)))),
            None if read => None,
            None => {
                let reason = err!("its files weren't read for this page");
                Some(Row::Unread(refused(reason)))
            }
        }
    };
    // Without an approval in the log, there is nothing to ask GitHub about these.
    let early = match marks {
        _ if !matches!(pending, Ok(None)) => None,
        Marks::Known(Some(_)) => None,
        Marks::Known(None) => outside(None),
        Marks::Unknown => outside(Some("It may already be approved")),
    };
    if let Some(row) = early {
        return row;
    }
    let state = state(api, repository, pull).await;
    if state.approved() {
        let (ended, stuck) = match pending.map(|found| found.filter(|pending| !pending.over)) {
            Ok(Some(pending)) if pending.asks.is_empty() => (None, stuck(memory, &pending)),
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
    let approved_before = matches!(
        marks,
        Marks::Known(Some(commits)) if commits.iter().any(|commit| *commit != pull.head.sha)
    );
    let standing = state.standing(approved_before);
    let asks = match pending {
        Ok(Some(pending)) if pending.asks.is_empty() && !pending.over => {
            return Row::Going(Box::new(Going {
                one: Approved {
                    target: Target::of(repository, pull),
                    pull: pull.clone(),
                    state,
                    ended: None,
                    stuck: stuck(memory, &pending),
                },
                marked: pending.marked.is_some(),
                waits: memory.known(&pending).waits,
                since: pending.go.commit,
                standing,
            }));
        }
        Ok(pending) => pending.and_then(asks),
        Err(e) => {
            return Row::Refused(Refused {
                // Withdrawing removes it.
                standing: Some(standing.unwrap_or("It may have a go-ahead")),
                ..Refused::new(repository, pull.number, &e)
            });
        }
    };
    if let Some(row) = outside(standing) {
        return row;
    }
    let read = async {
        let new = api.pull(repository, pull.number).await?;
        // CI and the title belong to the commit in the list.
        ensure!(
            new.head.sha == pull.head.sha,
            "it has a new commit. Load the page again"
        );
        // It can go somewhere else by now, and its files are what is new there.
        if let Some(problem) = new.problem() {
            return Err(err!(problem));
        }
        let (below, changes) = changes(api, repository, &new).await?;
        Ok((new, below, changes))
    };
    match read.await {
        Ok((pull, below, changes)) => Row::Open(Box::new(Details {
            target: Target::of(repository, &pull),
            can_wait: can_wait(memory, repository, &pull),
            asks,
            pull,
            below,
            changes,
            state,
            approved_before,
        })),
        Err(e) => Row::Refused(Refused {
            standing,
            ..Refused::new(repository, pull.number, &e)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn opened(counts: &[Option<usize>]) -> Opened {
        let pull = || -> Pull {
            let side = json!({ "ref": "main", "sha": "a".repeat(40), "repo": null });
            serde_json::from_value(json!({
                "number": 7, "title": "", "state": "open", "merged_at": null,
                "updated_at": "2026-01-02T03:04:05Z", "user": null,
                "head": side, "base": side, "stack": null,
            }))
            .unwrap()
        };
        let found = |count: &Option<usize>| match count {
            Some(count) => Ok(((0..*count).map(|_| pull()).collect(), true)),
            None => Err(err!("it is private").code("example::setup")),
        };
        Opened {
            repositories: (counts.iter())
                .map(|count| ("example/widget".to_string(), found(count)))
                .collect(),
        }
    }

    #[test]
    fn a_busy_repository_leaves_room_for_the_others() {
        assert_eq!(opened(&[Some(100)]).share(), 30);
        assert_eq!(opened(&[Some(100), Some(4), None]).share(), 26);
        assert_eq!(opened(&[Some(100), Some(100), Some(1)]).share(), 14);
    }

    #[test]
    fn never_more_are_read_than_fit() {
        for (counts, all) in [
            (vec![Some(100), None, Some(4)], 104),
            (vec![Some(9); 40], 360),
            (vec![Some(2)], 2),
        ] {
            let opened = opened(&counts);
            let pulls = opened.pulls();
            assert_eq!(pulls.len(), all);
            let read = pulls.iter().filter(|(.., read)| *read).count();
            assert_eq!(read, all.min(MAX_READ));
        }
    }

    #[test]
    fn a_step_of_the_setup_is_only_left_if_no_repository_works() {
        assert!(opened(&[None, None]).failed("example::setup").is_some());
        assert!(opened(&[None]).failed("example::other").is_none());
        assert!(opened(&[None, Some(0)]).failed("example::setup").is_none());
        assert!(opened(&[]).failed("example::setup").is_none());
    }
}
