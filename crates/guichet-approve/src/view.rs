//! What the pages show, all of it read from GitHub.

use crate::desk::{Desk, Target};
use crate::github::{ChangedFile, Checks, Conclusion, Pull, Reviews, UNAVAILABLE};
use crate::journal::{self, Event};
use crate::parallel;
use crate::pending::{self, Pending};
use guichet_approval::risk::{Risk, risks};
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

/// The open pull requests of every configured repository.
#[derive(Default)]
pub struct Listing {
    /// Why approvals of older commits aren't known.
    pub log_problem: Option<String>,
    /// Repositories whose list is missing or incomplete.
    pub incomplete: Vec<Refused>,
    /// Go-aheads that are over and need the owner, in repositories that can't be read.
    pub stopped: Vec<Stopped>,
    /// Whether no repository could be read.
    pub down: bool,
    pub choices: Vec<Choice>,
    pub approved: Vec<Approved>,
    /// Those that merge when they are done.
    pub going: Vec<Going>,
    /// Those that were merged this way lately, the newest one first.
    pub merged: Vec<Merged>,
    /// What can't be shown completely, and so can't be approved.
    pub refused: Vec<Refused>,
    /// Those whose files weren't read, because many newer ones are open, and what is
    /// on top of them. Each can still be approved on its own page.
    pub unread: Vec<Refused>,
    /// Those that no approval here is for, whatever they change.
    pub elsewhere: Vec<Refused>,
}

/// What a link asked for.
#[derive(Default)]
pub struct Asked {
    pub choices: Vec<Choice>,
    /// Nothing is left to do for these.
    pub approved: Vec<Target>,
    pub refused: Vec<Refused>,
}

/// Everything about one pull request that its approval is about.
pub struct Details {
    pub target: Target,
    pub pull: Pull,
    /// The open pull requests that it is on top of, the lowest one first.
    pub below: Vec<Pull>,
    pub changes: Changes,
    pub state: State,
    /// Whether an older commit still has an approval.
    pub approved_before: bool,
    /// Whether a go-ahead can be given for "merge it when it's done".
    pub can_wait: bool,
    /// An earlier go-ahead that doesn't cover it anymore.
    pub asks: Option<Pending>,
}

/// A pull request that can be approved now.
pub struct Choice {
    pub details: Details,
    /// Those below that aren't approved, the lowest one first. They go together
    /// with this one, because its commit contains theirs.
    pub with: Vec<Target>,
    /// Whether this one or something in `with` changes files that deserve a closer
    /// look, or has a go-ahead that doesn't cover it anymore. It isn't included until someone ticks it.
    pub careful: bool,
    /// Whether nothing says that this one or something in `with` can't merge yet.
    pub ready: bool,
}

impl Choice {
    /// What approving just this one approves.
    pub fn targets(&self) -> Vec<Target> {
        let own = [self.details.target.clone()];
        self.with.iter().cloned().chain(own).collect()
    }
}

/// A pull request with a go-ahead that still counts.
pub struct Going {
    pub one: Approved,
    /// The commit that the go-ahead was given for.
    pub since: String,
    /// What it still waits for.
    pub waits: Vec<String>,
    /// Whether it may still count as approved because of an earlier look.
    pub marked: bool,
    /// Why it may have an approval to take back.
    pub standing: Option<&'static str>,
}

/// A pull request that GitHub merged because of a go-ahead.
pub struct Merged {
    pub target: Target,
    pub at: Timestamp,
    /// The commit that the go-ahead was given for.
    pub since: Option<String>,
    /// What came too late to stop it.
    pub slipped: Option<String>,
}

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

/// An approved pull request that isn't merged yet.
pub struct Approved {
    pub target: Target,
    pub pull: Pull,
    pub state: State,
    /// Why its go-ahead ended, although its mark is still there.
    pub ended: Option<String>,
    /// Whether nothing looks at its go-ahead anymore.
    pub stuck: bool,
}

/// A go-ahead that is over, as far as that is known without GitHub.
pub struct Stopped {
    pub repository: String,
    pub number: u64,
    pub why: String,
    /// Whether it may still count as approved.
    pub marked: bool,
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

/// Something that can't be approved, and why.
#[derive(Debug, Clone, Default)]
pub struct Refused {
    /// Such as `example/widget #7`, or the link that wasn't understood.
    pub what: String,
    pub reason: String,
    /// The pull request, if it is one.
    pub pull: Option<(String, u64)>,
    /// Why it may still have an approval to take back.
    pub standing: Option<&'static str>,
    /// Whether GitHub couldn't be reached.
    pub unavailable: bool,
}

impl Refused {
    pub fn new(repository: &str, number: u64, reason: &Report) -> Self {
        Self {
            what: format!("{repository} #{number}"),
            reason: format!("{reason:#}"),
            pull: Some((repository.to_string(), number)),
            standing: None,
            unavailable: reason.has_code(UNAVAILABLE),
        }
    }
}

/// Sort out what can be approved, given what is approved already. Nothing can be
/// without what it is on top of.
fn choices(found: Vec<Details>, approved: &[Target]) -> (Vec<Choice>, Vec<Refused>) {
    let below = |upper: &Details| -> Vec<Target> {
        (upper.below.iter())
            .map(|lower| Target::of(&upper.target.repository, lower))
            .collect()
    };
    // What the page shows about each one that can be approved.
    let known: Vec<_> = (found.iter())
        .map(|d| {
            let careful = !d.changes.risks().is_empty() || d.asks.is_some();
            // What needs the owner isn't put behind a line.
            let ready = d.asks.is_some() || (d.state.ready() && !d.pull.draft);
            (d.target.clone(), careful, ready)
        })
        .collect();
    let mut choices = Vec::new();
    let mut refused = Vec::new();
    for details in found {
        let with: Vec<_> = (below(&details).into_iter())
            .filter(|lower| !approved.contains(lower))
            .collect();
        let shown = |target: &Target| known.iter().find(|(known, ..)| known == target);
        if let Some(lower) = with.iter().find(|lower| shown(lower).is_none()) {
            let Target {
                repository, number, ..
            } = &details.target;
            let reason = err!("it is on top of #{}, which can't be included", lower.number);
            refused.push(Refused {
                standing: details.state.standing(details.approved_before),
                ..Refused::new(repository, *number, &reason)
            });
            continue;
        }
        let together: Vec<_> = (with.iter().chain([&details.target]))
            .filter_map(shown)
            .collect();
        choices.push(Choice {
            careful: together.iter().any(|(_, careful, _)| *careful),
            ready: together.iter().all(|(.., ready)| *ready),
            with,
            details,
        });
    }
    (choices, refused)
}

/// Put the pull requests of a stack together, the lowest one first.
fn stacked<T>(rows: Vec<T>, pull: impl Fn(&T) -> &Pull) -> Vec<T> {
    let mut first = HashMap::new();
    let mut rows: Vec<_> = (rows.into_iter().enumerate())
        .map(|(i, row)| {
            let place = match &pull(&row).stack {
                Some(stack) => (*first.entry(stack.number).or_insert(i), stack.position),
                None => (i, 0),
            };
            (place, row)
        })
        .collect();
    rows.sort_by_key(|(place, _)| *place);
    rows.into_iter().map(|(_, row)| row).collect()
}

/// All files that a pull request changes.
pub struct Changes {
    /// Those that deserve a closer look are first.
    pub files: Vec<(ChangedFile, Vec<Risk>)>,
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

impl State {
    /// Whether the commit is known to have an approval.
    pub fn approved(&self) -> bool {
        (self.checks.as_ref()).is_ok_and(|c| c.mark == Some(Conclusion::Success))
    }

    /// Whether CI is known to have nothing against it.
    fn ready(&self) -> bool {
        (self.checks.as_ref()).is_ok_and(|c| c.failed.is_empty() && c.running == 0)
    }

    /// Why it may have an approval to take back.
    pub fn standing(&self, approved_before: bool) -> Option<&'static str> {
        if approved_before {
            Some("An earlier commit is still approved")
        } else if self.checks.is_err() {
            Some("It may already be approved")
        } else {
            None
        }
    }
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
    let state = state(desk, repository, pull);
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
        Ok(asks) => asks.filter(|pending| !pending.over),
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
        let (below, changes) = changes(desk, repository, &new)?;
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

/// Read what a link asks for, and what that is on top of.
pub fn asked(desk: &Desk, pulls: &[(String, u64)], mut refused: Vec<Refused>) -> Asked {
    let look = |repository: &str, number| look(desk, repository, number);
    let mut found = Vec::new();
    let mut approved = Vec::new();
    for one in read(pulls, &mut refused, look) {
        match one {
            Ok(details) => found.push(details),
            Err(target) => approved.push(target),
        }
    }
    // An approval covers what is below too, so that is shown as well.
    let mut more = Vec::new();
    for upper in &found {
        for lower in &upper.below {
            let pull = (upper.target.repository.clone(), lower.number);
            if !pulls.contains(&pull) && !more.contains(&pull) {
                more.push(pull);
            }
        }
    }
    // It was only asked for what is on top of these.
    let mut below = approved.clone();
    for one in read(&more, &mut refused, look) {
        match one {
            Ok(details) => found.push(details),
            Err(target) => below.push(target),
        }
    }
    let (choices, gaps) = choices(lowest_first(found), &below);
    refused.extend(gaps);
    Asked {
        choices,
        approved,
        refused,
    }
}

/// Read one pull request. All of its files have to be known, or it can't be
/// approved. `Err` inside if it already is.
fn look(desk: &Desk, repository: &str, number: u64) -> Result<Result<Details, Target>> {
    let pull = desk.github.pull(repository, number)?;
    if let Some(problem) = pull.problem() {
        return Err(err!(problem));
    }
    let state = state(desk, repository, &pull);
    let target = Target::of(repository, &pull);
    if state.approved() {
        return Ok(Err(target));
    }
    let (below, changes) = changes(desk, repository, &pull)?;
    Ok(Ok(Details {
        target,
        can_wait: can_wait(desk, repository, &pull),
        asks: go_ahead(desk, repository, number)?
            .filter(|pending| !pending.asks.is_empty() && !pending.over),
        pull,
        below,
        changes,
        state,
        // Only the list says so, because it is where approvals are taken back.
        approved_before: false,
    }))
}

/// GitHub has no auto-merge for a stack.
fn can_wait(desk: &Desk, repository: &str, pull: &Pull) -> bool {
    desk.config.rules(repository).is_some() && pull.stack.is_none()
}

/// Put each one after those that it is on top of. Otherwise, the order stays.
fn lowest_first(mut rest: Vec<Details>) -> Vec<Details> {
    let mut sorted = Vec::new();
    while !rest.is_empty() {
        let is_below = |lower: &Details, upper: &Details| {
            lower.target.repository == upper.target.repository
                && (upper.below.iter()).any(|p| p.number == lower.target.number)
        };
        // Some may have changed in between, so that each seems to be on top.
        let next = (rest.iter())
            .position(|upper| !rest.iter().any(|lower| is_below(lower, upper)))
            .unwrap_or(0);
        sorted.push(rest.remove(next));
    }
    sorted
}

/// Read each pull request, and note why the others can't be included.
pub fn read<T: Send>(
    pulls: &[(String, u64)],
    refused: &mut Vec<Refused>,
    f: impl Fn(&str, u64) -> Result<T> + Sync,
) -> Vec<T> {
    let results = parallel(pulls, |(repository, number)| {
        f(repository, *number).map_err(|e| Refused::new(repository, *number, &e))
    });
    let mut found = Vec::new();
    for result in results {
        match result {
            Ok(one) => found.push(one),
            Err(reason) => refused.push(reason),
        }
    }
    found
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
    /// Those below that were asked for, if this one wasn't.
    pub on: Vec<u64>,
}

/// GitHub is asked about the newest commit, and the log knows older ones.
pub fn approvals(desk: &Desk, repository: &str, number: u64) -> Result<Approvals> {
    let pull = desk.github.pull(repository, number)?;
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
        on: Vec::new(),
        pull,
    })
}

/// Those that a pull request is on top of, and what it changes itself. It is an
/// error if that isn't everything.
fn changes(desk: &Desk, repository: &str, pull: &Pull) -> Result<(Vec<Pull>, Changes)> {
    let below = desk.github.below(repository, pull)?;
    let (files, complete) = desk.github.files(repository, pull, &below)?;
    ensure!(
        complete,
        "GitHub says that {} file{} changed, but lists {}. What is missing can be anything, \
         including workflows",
        pull.changed_files,
        if pull.changed_files == 1 { "" } else { "s" },
        files.len()
    );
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
    Ok((below, Changes { files }))
}
