//! What the pages show, all of it read from GitHub, and what can be approved together.

use crate::desk::{MAX_TARGETS, Target};
use crate::github::{
    Api, Behind, ChangedFile, Checks, Conclusion, Host, Pull, Reviews, UNAVAILABLE,
};
use crate::journal::{self, Entry, Event};
use crate::pending::Pending;
use crate::risk::{Risk, risks};
use futures_util::stream::{self, StreamExt};
use jdx_err::{Report, Result, ensure, err};
use jiff::{SignedDuration, Timestamp};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// How many are read at the same time. A Worker can't have more than six connections
/// open, and lets the others wait.
const AT_ONCE: usize = 8;

/// What only the program knows about a pull request, for "merge it when it's done".
#[derive(Default)]
pub struct Own {
    /// Whether a go-ahead can be given.
    pub can_wait: bool,
    /// An earlier go-ahead that doesn't cover it anymore.
    pub asks: Option<Asks>,
}

/// An earlier go-ahead that is over.
#[derive(Debug, Clone)]
pub struct Asks {
    pub why: Vec<String>,
    /// The commit that it was given for.
    pub commit: String,
}

/// Why a go-ahead needs the owner again, unless it is over altogether.
pub fn asks(pending: Pending) -> Option<Asks> {
    (!pending.asks.is_empty() && !pending.over).then_some(Asks {
        why: pending.asks,
        commit: pending.go.commit,
    })
}

/// What was merged with a go-ahead in the last week, the newest one first.
pub fn merged(entries: Vec<Entry>, now: Timestamp) -> Vec<Merged> {
    let mut given = HashMap::new();
    let mut found = Vec::new();
    for entry in entries {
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
    found
}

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
    pub asks: Option<Asks>,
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
    /// Set if it only has to be updated after a push below. Nothing is wrong then.
    pub behind: Option<Behind>,
    /// Why an earlier go-ahead is over, with the commit that is the newest now.
    pub asks: Option<(Target, Asks)>,
}

impl Refused {
    pub fn new(repository: &str, number: u64, reason: &Report) -> Self {
        Self {
            what: format!("{repository} #{number}"),
            reason: format!("{reason:#}"),
            pull: Some((repository.to_string(), number)),
            standing: None,
            unavailable: reason.has_code(UNAVAILABLE),
            behind: reason.downcast_ref().cloned(),
            asks: None,
        }
    }
}

impl Stopped {
    /// A go-ahead that needs the owner, or left a mark, if it is one.
    pub fn of(one: Pending) -> Option<Self> {
        let stopped = match one.over {
            true => one.marked.is_some(),
            false => !one.asks.is_empty(),
        };
        stopped.then(|| Self {
            repository: one.repository,
            number: one.number,
            why: match one.over {
                true => "it was withdrawn or replaced".into(),
                false => one.asks.join(", "),
            },
            marked: one.marked.is_some(),
        })
    }
}

/// The commits of a pull request that have an approval to take back.
pub struct Approvals {
    pub pull: Pull,
    pub targets: Vec<Target>,
    /// Those below that were asked for, if this one wasn't.
    pub on: Vec<u64>,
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
        (self.checks.as_ref())
            .is_ok_and(|c| c.failed.is_empty() && c.running == 0 && c.unread.is_none())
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

/// Sort out what can be approved, given what is approved already. Nothing can be
/// without what it is on top of.
pub fn choices(found: Vec<Details>, approved: &[Target]) -> (Vec<Choice>, Vec<Refused>) {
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
pub fn stacked<T>(rows: Vec<T>, pull: impl Fn(&T) -> &Pull) -> Vec<T> {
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

/// Read what a link asks for, and what that is on top of.
///
/// `own` is what the program itself knows about a pull request.
pub async fn asked<H: Host>(
    api: Api<'_, H>,
    pulls: &[(String, u64)],
    mut refused: Vec<Refused>,
    own: impl Fn(&str, &Pull) -> Result<Own>,
) -> Asked {
    let look = async |repository: &str, number| look(api, repository, number, &own).await;
    let mut found = Vec::new();
    let mut approved = Vec::new();
    for one in read(pulls, &mut refused, look).await {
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
    for one in read(&more, &mut refused, look).await {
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
async fn look<H: Host>(
    api: Api<'_, H>,
    repository: &str,
    number: u64,
    own: impl Fn(&str, &Pull) -> Result<Own>,
) -> Result<Result<Details, Target>> {
    let pull = api.pull(repository, number).await?;
    if let Some(problem) = pull.problem() {
        return Err(err!(problem));
    }
    let state = state(api, repository, &pull).await;
    let target = Target::of(repository, &pull);
    if state.approved() {
        return Ok(Err(target));
    }
    let (below, changes) = changes(api, repository, &pull).await?;
    let Own { can_wait, asks } = own(repository, &pull)?;
    Ok(Ok(Details {
        target,
        can_wait,
        asks,
        pull,
        below,
        changes,
        state,
        // Only the list says so, because it is where approvals are taken back.
        approved_before: false,
    }))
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
pub async fn read<T>(
    pulls: &[(String, u64)],
    refused: &mut Vec<Refused>,
    f: impl AsyncFn(&str, u64) -> Result<T>,
) -> Vec<T> {
    let results = together(pulls, async |(repository, number)| {
        (f(repository, *number).await).map_err(|e| Refused::new(repository, *number, &e))
    });
    let mut found = Vec::new();
    for result in results.await {
        match result {
            Ok(one) => found.push(one),
            Err(reason) => refused.push(reason),
        }
    }
    found
}

/// Run `f` for every item, a few at a time, and keep the order.
pub async fn together<T, R>(items: &[T], f: impl AsyncFn(&T) -> R) -> Vec<R> {
    stream::iter(items)
        .map(|item| f(item))
        .buffered(AT_ONCE)
        .collect()
        .await
}

pub async fn state<H: Host>(api: Api<'_, H>, repository: &str, pull: &Pull) -> State {
    let checks = api.checks(repository, &pull.head.sha).await;
    let reviews = api.reviews(repository, pull.number).await;
    State {
        checks: checks.map_err(|e| format!("{e:#}")),
        reviews: reviews.map_err(|e| format!("{e:#}")),
    }
}

/// Everything that a link asks to take back.
pub struct Withdrawable {
    pub approvals: Vec<Approvals>,
    /// How many approvals don't fit in one confirmation.
    pub left: usize,
    pub refused: Vec<Refused>,
}

/// Read what can be taken back. Approvals of what was on top cover these changes too, so
/// they are included. Others of the same pull requests aren't.
pub async fn withdrawable<H: Host>(
    api: Api<'_, H>,
    entries: Result<Vec<Entry>>,
    pulls: &[(String, u64)],
    mut refused: Vec<Refused>,
    has_go_ahead: impl Fn(&str, u64) -> bool,
) -> Withdrawable {
    let mut pulls = pulls.to_vec();
    let mut above: BTreeMap<_, (BTreeSet<_>, Vec<_>)> = BTreeMap::new();
    for (repository, number) in &pulls {
        let on_top = match &entries {
            Ok(entries) => journal::on_top(entries, repository, *number),
            Err(e) => {
                refused.push(Refused {
                    what: format!("What is on top of {repository} #{number}"),
                    reason: format!("{e:#}"),
                    ..Default::default()
                });
                continue;
            }
        };
        for (upper, commits) in on_top {
            let pull = (repository.clone(), upper);
            if !pulls.contains(&pull) {
                let (all, on) = above.entry(pull).or_default();
                all.extend(commits);
                on.push(*number);
            }
        }
    }
    pulls.extend(above.keys().cloned());
    let approved = entries.as_ref().map(|entries| journal::approved(entries));
    let mut found = read(&pulls, &mut refused, async |repository, number| {
        let key = (repository.to_string(), number);
        let has_go_ahead = has_go_ahead(repository, number);
        let commits = match &approved {
            Ok(approved) => approved.get(&key).cloned().unwrap_or_default(),
            // Ending the go-ahead doesn't need the log.
            Err(_) if has_go_ahead => BTreeSet::new(),
            Err(e) => return Err(err!("{e:#}")),
        };
        let mut approvals = approvals(api, repository, number, commits, has_go_ahead).await?;
        if let Some((commits, on)) = above.get(&key) {
            (approvals.targets).retain(|target| commits.contains(&target.commit));
            approvals.on = on.clone();
        }
        Ok(approvals)
    })
    .await;
    let mut room = MAX_TARGETS;
    let mut left = 0;
    for approvals in &mut found {
        left += approvals.targets.len().saturating_sub(room);
        approvals.targets.truncate(room);
        room -= approvals.targets.len();
    }
    Withdrawable {
        approvals: found,
        left,
        refused,
    }
}

/// GitHub is asked about the newest commit. `commits` are those that the log knows.
async fn approvals<H: Host>(
    api: Api<'_, H>,
    repository: &str,
    number: u64,
    mut commits: BTreeSet<String>,
    has_go_ahead: bool,
) -> Result<Approvals> {
    let pull = api.pull(repository, number).await?;
    ensure!(
        pull.state == "open" && pull.merged_at.is_none(),
        "it is already merged or closed"
    );
    // If GitHub doesn't say, it is offered too. Taking back an approval that isn't
    // there does no harm.
    let checks = api.checks(repository, &pull.head.sha).await;
    if checks.map_or(true, |c| c.mark == Some(Conclusion::Success)) {
        commits.insert(pull.head.sha.clone());
    }
    // Withdrawing ends its go-ahead too.
    if has_go_ahead {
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
pub async fn changes<H: Host>(
    api: Api<'_, H>,
    repository: &str,
    pull: &Pull,
) -> Result<(Vec<Pull>, Changes)> {
    let below = api.below(repository, pull).await?;
    let (files, complete) = api.files(repository, pull, &below, false).await?;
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
