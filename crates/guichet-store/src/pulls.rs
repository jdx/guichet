//! The user's open pull requests, and how far along they are.

use crate::database::sql;
use crate::{Statement, Store, deploys, one, parse};
use guichet_core::{
    Around, Blocker, CHANGE_SETTLES, Facts, Item, PullState, Size, is_only_ci, is_only_unreviewed,
    is_stuck, judge,
};
use jdx_err::Result;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

/// A review bot that hasn't been seen in a repository for this long isn't used there
/// anymore.
const FORGOTTEN: SignedDuration = SignedDuration::from_hours(24 * 14);
/// GitHub is searched every few minutes.
const LONGEST_WITHOUT_SEARCH: SignedDuration = SignedDuration::from_mins(20);
/// Looks can be late by this much.
const BEHIND: SignedDuration = SignedDuration::from_mins(5);

/// When to look again after a change during a look. The search can be ahead of what
/// GitHub shows, so this isn't right away.
const CHANGED: SignedDuration = SignedDuration::from_mins(2);

/// GitHub may not show a change yet when it sends the event.
pub(crate) const EVENT_SETTLES: SignedDuration = SignedDuration::from_secs(10);
/// How long a closed, merged or draft pull request is kept out of lagging search results.
const CLOSED_HOLDS: SignedDuration = SignedDuration::from_mins(15);

/// An open pull request of the user, as GitHub's search lists it.
#[derive(Debug, Clone, Serialize)]
pub struct Found {
    pub repo: String,
    pub number: u64,
    pub title: String,
    /// GitHub creation time in Unix seconds, when supplied.
    pub created_at: Option<i64>,
    #[serde(serialize_with = "seconds")]
    pub updated_at: Timestamp,
}

fn seconds<S: serde::Serializer>(at: &Timestamp, to: S) -> std::result::Result<S::Ok, S::Error> {
    to.serialize_i64(at.as_second())
}

/// A pull request to look at.
#[derive(Debug, Clone)]
pub struct DuePull {
    pub repo: String,
    pub number: u64,
    updated_at: i64,
    due_at: i64,
    /// What the last look found.
    pub facts: Option<Facts>,
}

/// For the page: how far along the user's pull requests are, and how sure that is.
#[derive(Debug, Serialize)]
pub struct Pulls {
    pub ready: Vec<Pull>,
    /// Only checks that are still running are left.
    pub ci: Vec<Pull>,
    /// Only the review of a bot is left that won't come by itself, because the bot is paused or
    /// has used up its limit. They aren't ready: the user decides if they can do without it.
    pub unreviewed: Vec<Pull>,
    pub stuck: Vec<Pull>,
    /// The user has parked these. They stay parked until another person writes there.
    pub parked: Vec<Pull>,
    /// All the others.
    pub rest: Vec<Pull>,
    /// When GitHub was last searched for them. Without a time, never.
    pub searched: Option<Timestamp>,
    /// That is too long ago, or GitHub couldn't list all.
    pub partial: bool,
    /// So many should have been looked at by now.
    pub behind: usize,
}

#[derive(Debug, Serialize)]
pub struct Pull {
    pub name: String,
    pub url: String,
    pub title: String,
    pub state: PullState,
    /// Why it isn't ready.
    pub why: Vec<String>,
    pub updated: Timestamp,
    pub created_at: Option<i64>,
    pub approved: bool,
    pub needs_approval: Option<bool>,
    pub head: Option<String>,
    pub base: Option<String>,
    /// GitHub's auto-merge is on. `None` if guichet doesn't know.
    pub auto_merge: Option<bool>,
    /// It would be ready or have only CI left, but it needs nothing from the user, because GitHub
    /// merges it. So it is with the others.
    pub merges_itself: bool,
    /// The branch it goes into, if that isn't the default branch.
    pub onto: Option<String>,
    /// Whether the saved agent report matches both commits. None if absent.
    pub report_current: Option<bool>,
    pub check_counts: Option<guichet_core::CheckCounts>,
    pub stack: Option<guichet_core::Stack>,
    /// Another member indicates this one belongs to a different stack.
    pub stack_changed: bool,
    /// The open pull requests that it is on top of, the nearest first. Its commits contain
    /// theirs.
    pub below: Vec<Lower>,
    pub size: Option<Size>,
    /// It releases a new version.
    pub release: bool,
    /// When the user parked this pull request.
    pub parked: Option<Timestamp>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Lower {
    pub number: u64,
    pub url: String,
    pub approved: bool,
    pub needs_approval: Option<bool>,
    pub head: Option<String>,
    pub base: Option<String>,
}

/// Which list a pull request belongs to.
#[derive(Clone, Copy, PartialEq)]
enum List {
    Ready,
    Ci,
    Unreviewed,
    Stuck,
    Parked,
    Rest,
}

/// A pull request, and which others it is on top of, if guichet has asked GitHub.
struct Placed {
    list: List,
    repo: String,
    number: u64,
    below: Option<Vec<u64>>,
    /// GitHub merges it once nothing else is left.
    is_automatic: bool,
    overdue: bool,
    merged_prefix: bool,
    pull: Pull,
}

/// Which list one belongs to because of what is below it, and why. `None` if that is ready.
type Unready = Option<(List, String)>;

/// The list for one that has the reasons of both. With CI and a review left, it isn't only one
/// of them.
fn both(one: List, other: List) -> List {
    match (one, other) {
        (List::Ready, list) | (list, List::Ready) => list,
        (one, other) if one == other => one,
        _ => List::Rest,
    }
}

/// Say what each pull request is on top of. One that is on top of something that isn't
/// known to be ready isn't ready either, because approving or merging it takes the other one
/// along. If only CI or only a review is left there, that is left here too. Drafts and those of others are
/// never in `pulls`.
fn stack(pulls: &mut [Placed]) {
    let stacks: Vec<(Vec<Lower>, Unready)> = {
        let known: HashMap<(&str, u64), &Placed> = pulls
            .iter()
            .map(|p| ((p.repo.as_str(), p.number), p))
            .collect();
        // The first reason stays, but anything else counts for more than only CI or a review.
        let add = |unready: &mut Unready, list, why| {
            let is_worse = |(before, _): &(List, String)| *before != List::Rest && *before != list;
            if unready.as_ref().is_none_or(is_worse) {
                let before = unready.as_ref().map(|(before, _)| *before);
                *unready = Some((both(before.unwrap_or(list), list), why));
            }
        };
        let stack = |upper: &Placed| {
            let mut below: Vec<Lower> = Vec::new();
            let mut unready: Unready = None;
            let mut next = VecDeque::from([upper]);
            while let Some(at) = next.pop_front() {
                let Some(numbers) = &at.below else {
                    let why = "guichet doesn't know everything that it is on top of";
                    add(&mut unready, List::Rest, why.into());
                    continue;
                };
                for number in numbers {
                    if *number == upper.number || below.iter().any(|l| l.number == *number) {
                        continue;
                    }
                    let lower = known.get(&(at.repo.as_str(), *number));
                    match lower.map(|lower| lower.list) {
                        Some(List::Ready) => {}
                        Some(List::Ci) => {
                            let why = format!("it is on top of #{number}, where only CI is left");
                            add(&mut unready, List::Ci, why);
                        }
                        Some(List::Unreviewed) => {
                            let why = format!(
                                "it is on top of #{number}, where only a review is missing"
                            );
                            add(&mut unready, List::Unreviewed, why);
                        }
                        _ => {
                            let why = format!("it is on top of #{number}, which isn't ready");
                            add(&mut unready, List::Rest, why);
                        }
                    }
                    let item = Item {
                        id: 0,
                        repo: at.repo.clone(),
                        kind: "PullRequest".into(),
                        number: *number,
                    };
                    below.push(Lower {
                        number: *number,
                        url: item.url(),
                        approved: lower.is_some_and(|lower| lower.pull.approved),
                        needs_approval: lower
                            .filter(|l| {
                                l.pull.stack.map(|s| s.number) == upper.pull.stack.map(|s| s.number)
                            })
                            .and_then(|l| l.pull.needs_approval),
                        head: lower.and_then(|l| l.pull.head.clone()),
                        base: lower.and_then(|l| l.pull.base.clone()),
                    });
                    next.extend(lower);
                }
            }
            (below, unready)
        };
        pulls.iter().map(stack).collect()
    };
    for (placed, (below, unready)) in pulls.iter_mut().zip(stacks) {
        placed.pull.below = below;
        let is_close = matches!(placed.list, List::Ready | List::Ci | List::Unreviewed);
        if let Some((list, why)) = unready.filter(|_| is_close) {
            placed.pull.state = match [placed.list, list].contains(&List::Unreviewed) {
                true => PullState::Settling,
                false => PullState::Settled,
            };
            placed.list = both(placed.list, list);
            placed.pull.why.push(why);
        }
    }
}

/// Only a complete GitHub stack has a merge target. Keep every other
/// member in its own list, including its own checks and review findings.
fn linked_stacks(pulls: &mut [Placed], partial: bool) {
    let mut groups = HashMap::new();
    let mut linked = HashMap::new();
    let mut membership = HashMap::new();
    for (i, p) in pulls.iter().enumerate() {
        if let Some(stack) = p.pull.stack {
            let repo = p.repo.to_ascii_lowercase();
            membership.insert((repo.clone(), p.number), stack);
            groups
                .entry((repo.clone(), stack.number))
                .or_insert_with(Vec::new)
                .push(i);
        }
    }
    // Several PRs can share a branch. When one is the known predecessor,
    // the others are independent. Otherwise any of them may have stale
    // membership, so withhold their actions until the next look.
    for p in pulls.iter() {
        let Some(stack) = p.pull.stack.filter(|s| s.position > 1) else {
            continue;
        };
        let repo = p.repo.to_ascii_lowercase();
        let candidates = p.below.as_deref().unwrap_or_default();
        if !candidates.iter().any(|&n| {
            membership
                .get(&(repo.clone(), n))
                .is_some_and(|s| s.number == stack.number && s.position == stack.position - 1)
        }) {
            // Consecutive stale looks can hide more than one member.
            for lower in &p.pull.below {
                linked.insert((repo.clone(), lower.number), stack.number);
            }
        }
    }
    let defer = |p: &mut Placed, why: String| {
        if p.list == List::Ready {
            p.list = List::Rest;
            p.pull.state = PullState::Settled;
            p.pull.why.push(why);
        }
    };
    // Only suspect an unlinked successor when the next position is
    // actually missing. Other PRs can target the same branch independently.
    let mut missing_next = HashMap::new();
    for ((repo, _), group) in &groups {
        // The former top may still report the old size during a refresh.
        let size = group
            .iter()
            .map(|&i| pulls[i].pull.stack.unwrap().size)
            .max()
            .unwrap();
        for &i in group {
            let layer = pulls[i].pull.stack.unwrap();
            if layer.position < size
                && !group
                    .iter()
                    .any(|&j| pulls[j].pull.stack.unwrap().position == layer.position + 1)
            {
                missing_next.insert((repo.clone(), pulls[i].number), layer.number);
            }
        }
    }
    for p in pulls.iter_mut() {
        let repo = p.repo.to_ascii_lowercase();
        if let Some(number) = linked.get(&(repo.clone(), p.number)).or_else(|| {
            p.pull
                .below
                .iter()
                .find_map(|l| missing_next.get(&(repo.clone(), l.number)))
        }) && p.pull.stack.is_none_or(|s| s.number != *number)
        {
            p.pull.stack_changed = true;
            defer(
                p,
                format!("waiting for updated membership of stack #{number}"),
            );
        }
    }
    for ((_, number), mut group) in groups {
        group.sort_by_key(|&i| pulls[i].pull.stack.unwrap().position);
        let top = pulls[*group.last().unwrap()].number;
        let first = &pulls[group[0]];
        let offset = if first.merged_prefix {
            first.pull.stack.unwrap().position.saturating_sub(1)
        } else {
            0
        };
        let complete = !partial
            && number > 0
            && group.iter().enumerate().all(|(position, &i)| {
                let p = &pulls[i];
                let layer = p.pull.stack.unwrap();
                !p.overdue
                    && !p.pull.stack_changed
                    && layer.size.checked_sub(offset) == Some(group.len())
                    && layer.position == offset + position + 1
                    && p.pull.head.as_ref().is_some_and(|h| !h.is_empty())
                    && p.pull.base.as_ref().is_some_and(|b| !b.is_empty())
                    && if position == 0 {
                        p.pull.onto.is_none() && p.pull.below.is_empty()
                    } else {
                        let lower = &pulls[group[position - 1]];
                        p.below.as_deref() == Some(&[lower.number][..])
                            && p.pull.base == lower.pull.head
                    }
            });
        // A fully automatic stack has no user action to group. Let
        // let_go record that on every member before parking any of them.
        if complete
            && group
                .iter()
                .all(|&i| pulls[i].list == List::Ready && pulls[i].is_automatic)
        {
            continue;
        }
        let blocked = group
            .iter()
            .map(|&i| &pulls[i])
            .find(|p| p.list != List::Ready || p.pull.release || p.pull.parked.is_some());
        let why = if !complete {
            format!("stack #{number} is incomplete or changing")
        } else if let Some(p) = blocked {
            format!(
                "stack #{number} waits for #{}: {}",
                p.number,
                p.pull
                    .why
                    .first()
                    .map(String::as_str)
                    .unwrap_or("not ready to merge")
            )
        } else {
            // Fully automatic stacks were handled above. If even one
            // member needs the user, keep the top as the single action.
            let target = group.pop().unwrap();
            pulls[target].is_automatic = false;
            format!("merge stack #{number} from #{top}")
        };
        for i in group {
            defer(&mut pulls[i], why.clone());
        }
    }
}

/// Take those off the lists that GitHub merges by itself. This is after [`stack`], because what is on
/// top of one isn't worse off for it.
fn let_go(pulls: &mut [Placed]) {
    for placed in pulls {
        if placed.is_automatic && matches!(placed.list, List::Ready | List::Ci | List::Unreviewed) {
            placed.list = List::Rest;
            placed.pull.merges_itself = true;
            let why = "it merges by itself, because auto-merge is on";
            placed.pull.why.push(why.into());
        }
    }
}

/// Apply parking last so the parked row keeps its auto-merge status.
fn park(pulls: &mut [Placed]) {
    for placed in pulls {
        if placed.pull.parked.is_some() {
            placed.list = List::Parked;
        }
    }
}

/// A repository ID alone, or facts from another version, still need a full look.
fn facts(text: Option<&str>) -> Option<Facts> {
    serde_json::from_str(text?).ok()
}

impl Store {
    /// The review bots that have reviewed in that repository lately.
    pub async fn reviewers(&self, repo_id: i64, now: Timestamp) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Reviewer {
            name: String,
        }
        let results = self
            .db
            .batch(&[sql!(
                "SELECT name FROM reviewers WHERE repo_id = ?1 AND seen_at > ?2 ORDER BY name",
                repo_id,
                (now - FORGOTTEN).as_second(),
            )])
            .await?;
        let name = |row| parse::<Reviewer>(row).map(|row| row.name);
        results[0].iter().map(name).collect()
    }

    /// Only for tests. Otherwise the looks save them.
    #[cfg(feature = "sqlite")]
    pub async fn saw_reviewer(&self, repo_id: i64, name: &str, at: Timestamp) -> Result<()> {
        let at = at.as_second();
        self.db
            .batch(&[sql!(
                "INSERT INTO reviewers VALUES (?1, ?2, ?3)",
                repo_id,
                name,
                at
            )])
            .await?;
        Ok(())
    }

    /// It is time to search for the user's pull requests.
    pub async fn should_search(&self, now: Timestamp) -> Result<bool> {
        let results = self
            .db
            .batch(&[sql!(
                "SELECT id FROM pull_search WHERE next_at <= ?1",
                now.as_second(),
            )])
            .await?;
        Ok(!results[0].is_empty())
    }

    /// A reopen can arrive while a look at the closed pull is in flight.
    /// Reset the old assessment and deadline only for a newer event.
    pub async fn pull_opened(&self, author: &str, pull: &Found, now: Timestamp) -> Result<()> {
        let due = pull.updated_at + CHANGE_SETTLES;
        if due <= now {
            return Ok(());
        }
        let updated = pull.updated_at.as_second();
        let cutoff = (now - SignedDuration::from_hours(1)).as_second();
        self.db
            .batch(&[
                sql!(
                    "DELETE FROM closed_pulls
                     WHERE repo = lower(?1) AND number = ?2 AND closed_at <= ?3
                       AND EXISTS (SELECT 1 FROM app_login WHERE me = ?4 COLLATE NOCASE AND me_at > ?5)",
                    pull.repo,
                    pull.number as i64,
                    updated,
                    author,
                    cutoff,
                ),
                sql!(
                    "INSERT INTO pulls (repo, number, title, updated_at, due_at, created_at)
                     SELECT ?1, ?2, ?3, ?4, ?5, ?9 FROM app_login
                     WHERE me = ?6 COLLATE NOCASE AND me_at > ?7
                       AND NOT EXISTS (
                         SELECT 1 FROM closed_pulls c
                         WHERE c.repo = lower(?1) AND c.number = ?2
                           AND c.closed_at > ?4 AND c.expires_at > ?8
                       )
                     ON CONFLICT (repo, number) DO UPDATE SET title = excluded.title,
                       updated_at = excluded.updated_at, due_at = excluded.due_at,
                       created_at = coalesce(excluded.created_at, pulls.created_at),
                       facts = NULL, error = NULL
                     WHERE excluded.updated_at > pulls.updated_at",
                    pull.repo,
                    pull.number,
                    pull.title,
                    updated,
                    due.as_second(),
                    author,
                    cutoff,
                    now.as_second(),
                    pull.created_at,
                ),
            ])
            .await?;
        Ok(())
    }

    /// A pull request was closed, merged or turned back into a draft. Drop it from Ship
    /// right away when this event is strictly newer than what is saved, and remember the
    /// close briefly so a lagging GitHub search doesn't put it back. If the saved row has
    /// the exact same second-level timestamp (e.g., an out-of-order close after a same-second
    /// reopen), pull its next look forward instead of deleting or tombstoning so GitHub's
    /// authoritative state decides.
    pub async fn pull_closed(
        &self,
        author: Option<&str>,
        repo: &str,
        number: u64,
        updated_at: Timestamp,
        now: Timestamp,
    ) -> Result<()> {
        let updated = updated_at.as_second();
        let mut statements = Vec::with_capacity(3);
        if updated_at + CLOSED_HOLDS > now {
            let expires = (now + CLOSED_HOLDS).as_second();
            let cutoff = (now - SignedDuration::from_hours(1)).as_second();
            statements.push(sql!(
                "INSERT INTO closed_pulls (repo, number, closed_at, expires_at)
                 SELECT lower(?1), ?2, ?3, ?4
                 WHERE EXISTS (
                     SELECT 1 FROM pulls
                     WHERE lower(repo) = lower(?1) AND number = ?2 AND updated_at < ?3
                   )
                   OR (?5 IS NOT NULL
                     AND EXISTS (SELECT 1 FROM app_login WHERE me = ?5 COLLATE NOCASE AND me_at > ?6)
                     AND NOT EXISTS (
                       SELECT 1 FROM pulls
                       WHERE lower(repo) = lower(?1) AND number = ?2 AND updated_at >= ?3
                     ))
                 ON CONFLICT (repo, number) DO UPDATE SET
                   closed_at = max(closed_at, excluded.closed_at),
                   expires_at = max(expires_at, excluded.expires_at)",
                repo,
                number as i64,
                updated,
                expires,
                author,
                cutoff,
            ));
        }
        statements.push(sql!(
            "DELETE FROM pulls
             WHERE lower(repo) = lower(?1) AND number = ?2 AND updated_at < ?3",
            repo,
            number as i64,
            updated,
        ));
        statements.push(sql!(
            "UPDATE pulls SET due_at = iif(due_at = ?4, ?4 + 1, ?4)
             WHERE lower(repo) = lower(?1) AND number = ?2 AND updated_at = ?3",
            repo,
            number as i64,
            updated,
            (now + EVENT_SETTLES).as_second(),
        ));
        self.db.batch(&statements).await?;
        Ok(())
    }

    /// Read the saved `(updated_at, due_at)` snapshot for a pull request before a live
    /// GitHub check, so a subsequent confirmation can tell whether an intervening reopen
    /// updated the row while the check was in flight.
    pub async fn pull_snapshot(&self, repo: &str, number: u64) -> Result<Option<(i64, i64)>> {
        #[derive(Deserialize)]
        struct SnapshotRow {
            updated_at: i64,
            due_at: i64,
        }
        let results = self
            .db
            .batch(&[sql!(
                "SELECT updated_at, due_at FROM pulls
                 WHERE lower(repo) = lower(?1) AND number = ?2",
                repo,
                number as i64,
            )])
            .await?;
        results[0]
            .first()
            .map(|row| {
                let row: SnapshotRow = parse(row)?;
                Ok((row.updated_at, row.due_at))
            })
            .transpose()
    }

    /// A live GitHub read confirmed this pull request is closed or a draft. Drop it from
    /// Ship immediately when strictly newer than saved, or when an equal-second row still
    /// matches the `before` snapshot captured before the read (protecting an intervening
    /// reopen from being discarded). If an equal-second row changed while the read was in
    /// flight, pull `due_at` forward so the next authoritative look settles the tie.
    pub async fn pull_closed_confirmed(
        &self,
        repo: &str,
        number: u64,
        updated_at: Timestamp,
        before: Option<(i64, i64)>,
        now: Timestamp,
    ) -> Result<()> {
        let updated = updated_at.as_second();
        let (before_updated, before_due) = before.unzip();
        let mut statements = Vec::with_capacity(3);
        if updated_at + CLOSED_HOLDS > now {
            let expires = (now + CLOSED_HOLDS).as_second();
            statements.push(sql!(
                "INSERT INTO closed_pulls (repo, number, closed_at, expires_at)
                 SELECT lower(?1), ?2, ?3, ?4
                 WHERE EXISTS (
                   SELECT 1 FROM pulls
                   WHERE lower(repo) = lower(?1) AND number = ?2
                     AND (updated_at < ?3
                       OR (updated_at = ?3 AND updated_at = ?5 AND due_at = ?6))
                 )
                 ON CONFLICT (repo, number) DO UPDATE SET
                   closed_at = max(closed_at, excluded.closed_at),
                   expires_at = max(expires_at, excluded.expires_at)",
                repo,
                number as i64,
                updated,
                expires,
                before_updated,
                before_due,
            ));
        }
        statements.push(sql!(
            "DELETE FROM pulls
             WHERE lower(repo) = lower(?1) AND number = ?2
               AND (updated_at < ?3
                 OR (updated_at = ?3 AND updated_at = ?4 AND due_at = ?5))",
            repo,
            number as i64,
            updated,
            before_updated,
            before_due,
        ));
        statements.push(sql!(
            "UPDATE pulls SET due_at = iif(due_at = ?4, ?4 + 1, ?4)
             WHERE lower(repo) = lower(?1) AND number = ?2 AND updated_at = ?3",
            repo,
            number as i64,
            updated,
            (now + EVENT_SETTLES).as_second(),
        ));
        self.db.batch(&statements).await?;
        Ok(())
    }

    /// Confirm that these pull requests merged on GitHub. Remove them from Ship,
    /// guard against a lagging search, and optionally invalidate cached copies immediately.
    pub async fn pulls_merged(
        &self,
        repo: &str,
        numbers: &[u64],
        invalidate_copies: bool,
        now: Timestamp,
    ) -> Result<()> {
        if numbers.is_empty() {
            return Ok(());
        }
        let list = serde_json::to_string(numbers)?;
        let repo = repo.to_ascii_lowercase();
        let closed_at = (now + crate::CLOCKS).as_second();
        let expires = (now + CLOSED_HOLDS).as_second();
        let now_ms = now.as_millisecond();
        let mut statements = vec![
            sql!(
                "DELETE FROM pulls
                 WHERE lower(repo) = ?1
                   AND number IN (SELECT value FROM json_each(?2))",
                repo,
                list,
            ),
            sql!(
                "INSERT INTO closed_pulls (repo, number, closed_at, expires_at)
                 SELECT ?1, value, ?3, ?4 FROM json_each(?2) WHERE true
                 ON CONFLICT (repo, number) DO UPDATE SET
                   closed_at = max(closed_at, excluded.closed_at),
                   expires_at = max(expires_at, excluded.expires_at)",
                repo,
                list,
                closed_at,
                expires,
            ),
        ];
        if invalidate_copies {
            statements.push(sql!(
                "INSERT INTO rings (repo, what, rung_at)
                 SELECT ?1, '#' || value, ?3 FROM json_each(?2) WHERE true
                 ON CONFLICT (repo, what) DO UPDATE SET rung_at = excluded.rung_at
                 WHERE excluded.rung_at > rung_at",
                repo,
                list,
                now_ms,
            ));
            statements.push(sql!(
                "INSERT INTO copies (repo, number, read_at)
                 SELECT ?1, value, ?3 FROM json_each(?2) WHERE true
                 ON CONFLICT (repo, number) DO UPDATE SET copy = NULL, error = NULL,
                   busy_until = 0, read_at = max(coalesce(read_at, 0), excluded.read_at)",
                repo,
                list,
                now_ms,
            ));
        }
        self.db.batch(&statements).await?;
        Ok(())
    }

    /// A complete search drops missing pulls once they have had time to appear.
    /// What changed is due once GitHub shows all of the change.
    pub async fn searched(
        &self,
        found: &[Found],
        partial: bool,
        now: Timestamp,
        next: Timestamp,
    ) -> Result<()> {
        let list = serde_json::to_string(found)?;
        self.db
            .batch(&[
                sql!(
                    "DELETE FROM closed_pulls WHERE expires_at <= ?1",
                    now.as_second(),
                ),
                sql!(
                    "DELETE FROM closed_pulls
                     WHERE EXISTS (
                       SELECT 1 FROM json_each(?1) e
                       WHERE closed_pulls.repo = lower(e.value ->> '$.repo')
                         AND closed_pulls.number = (e.value ->> '$.number')
                         AND (e.value ->> '$.updated_at') > closed_pulls.closed_at
                     )",
                    list,
                ),
                sql!(
                    "INSERT INTO pulls (repo, number, title, updated_at, due_at, created_at)
                     SELECT e.value ->> '$.repo', e.value ->> '$.number', e.value ->> '$.title',
                       e.value ->> '$.updated_at', max(?2, (e.value ->> '$.updated_at') + ?3),
                       e.value ->> '$.created_at'
                     FROM json_each(?1) e
                     WHERE NOT EXISTS (
                       SELECT 1 FROM closed_pulls c
                       WHERE c.repo = lower(e.value ->> '$.repo')
                         AND c.number = (e.value ->> '$.number')
                     )
                     ON CONFLICT (repo, number) DO UPDATE SET title = excluded.title,
                       created_at = coalesce(excluded.created_at, pulls.created_at),
                       updated_at = max(updated_at, excluded.updated_at),
                       due_at = iif(excluded.updated_at > updated_at,
                         min(due_at, excluded.due_at), due_at)
                     WHERE excluded.updated_at > updated_at
                        OR (excluded.updated_at = updated_at AND excluded.title <> title)
                        OR (pulls.created_at IS NULL AND excluded.created_at IS NOT NULL
                            AND excluded.updated_at = updated_at)",
                    list,
                    now.as_second(),
                    CHANGE_SETTLES.as_secs(),
                ),
                // A search can start before the event arrives or before GitHub
                // indexes it. Allow the first look its usual settling time.
                sql!(
                    "DELETE FROM pulls WHERE ?2 = 0 AND (facts IS NOT NULL OR updated_at <= ?3)
                     AND (repo, number) NOT IN
                       (SELECT e.value ->> '$.repo', e.value ->> '$.number' FROM json_each(?1) e)",
                    list,
                    i64::from(partial),
                    (now - CHANGE_SETTLES).as_second(),
                ),
                sql!(
                    "UPDATE pull_search SET found_at = ?1, partial = ?2, next_at = ?3, error = NULL",
                    now.as_second(),
                    i64::from(partial),
                    next.as_second(),
                ),
                deploys::seen(now),
                deploys::forget(now),
            ])
            .await?;
        Ok(())
    }

    /// A search failed. Try again at `next`.
    pub async fn search_failed(&self, error: &str, next: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE pull_search SET next_at = ?1, error = ?2",
                next.as_second(),
                error,
            )])
            .await?;
        Ok(())
    }

    /// The pull requests to look at now, at most `most`. What is due longest comes first,
    /// and then what changed last.
    pub async fn due_pulls(&self, now: Timestamp, most: usize) -> Result<Vec<DuePull>> {
        #[derive(Deserialize)]
        struct DueRow {
            repo: String,
            number: u64,
            updated_at: i64,
            due_at: i64,
            facts: Option<String>,
        }
        let results = self
            .db
            .batch(&[
                // Use the same indexed event records as the shared copy. A burst
                // costs one look. Leave first looks and failed-look backoff alone.
                // Compare with the start of the look so an event during it wins.
                sql!(
                    "UPDATE pulls SET due_at = ?1
                     WHERE due_at > ?1 AND error IS NULL AND facts IS NOT NULL
                       AND EXISTS (
                         SELECT 1 FROM rings r
                         WHERE r.repo = lower(pulls.repo)
                           AND r.what IN ('#' || pulls.number, pulls.facts ->> '$.head')
                           AND r.rung_at + ?2 > round(1000 * unixepoch(
                             pulls.facts ->> '$.looked_at', 'subsec'))
                           AND r.rung_at <= ?3
                       )",
                    now.as_second(),
                    EVENT_SETTLES.as_millis(),
                    (now - EVENT_SETTLES).as_millisecond(),
                ),
                sql!(
                    "SELECT repo, number, updated_at, due_at, facts FROM pulls
                     WHERE due_at <= ?1 ORDER BY due_at, updated_at DESC, repo, number LIMIT ?2",
                    now.as_second(),
                    most as i64,
                ),
            ])
            .await?;
        let due = |row| -> Result<DuePull> {
            let row: DueRow = parse(row)?;
            Ok(DuePull {
                repo: row.repo,
                number: row.number,
                updated_at: row.updated_at,
                due_at: row.due_at,
                facts: facts(row.facts.as_deref()),
            })
        };
        results[1].iter().map(due).collect()
    }

    /// Save what a look found, and when to look again. That is soon if something has
    /// changed meanwhile. This does nothing if another look was faster.
    pub async fn looked_at_pull(
        &self,
        at: &DuePull,
        facts: &Facts,
        again: Timestamp,
    ) -> Result<()> {
        // Reading an old review again doesn't make it newer.
        let mut seen: HashMap<&str, i64> = HashMap::new();
        for (name, at) in facts.reviewers.iter().chain(&facts.talk.reviewers) {
            let last = seen.entry(name).or_insert(i64::MIN);
            *last = at.as_second().max(*last);
        }
        self.db
            .batch(&[
                sql!(
                    "UPDATE pulls SET facts = ?3, error = NULL, updated_at = max(updated_at, ?4),
                       due_at = iif(updated_at > ?4, min(?6, ?7), ?6)
                     WHERE repo = ?1 AND number = ?2 AND due_at = ?5",
                    at.repo,
                    at.number as i64,
                    serde_json::to_string(facts)?,
                    facts.updated_at.as_second(),
                    at.due_at,
                    again.as_second(),
                    (facts.looked_at + CHANGED).as_second(),
                ),
                sql!(
                    "INSERT INTO reviewers (repo_id, name, seen_at)
                     SELECT ?1, e.key, e.value FROM json_each(?2) e WHERE true
                     ON CONFLICT (repo_id, name) DO UPDATE SET seen_at = excluded.seen_at
                     WHERE excluded.seen_at > seen_at",
                    facts.repo_id,
                    serde_json::to_string(&seen)?,
                ),
            ])
            .await?;
        Ok(())
    }

    /// Look at it again soon, because GitHub said that something has changed that doesn't count as an
    /// update there. Invalidate a look in progress, but let a new pull settle first.
    pub async fn look_again(&self, repo: &str, number: u64, now: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE pulls SET due_at = iif(facts IS NULL, max(?3, updated_at + ?4), ?3)
                 WHERE repo = ?1 AND number = ?2",
                repo,
                number as i64,
                (now + EVENT_SETTLES).as_second(),
                CHANGE_SETTLES.as_secs(),
            )])
            .await?;
        Ok(())
    }

    /// A look failed, so nothing is certain anymore. Try again at `again`.
    pub async fn pull_failed(&self, at: &DuePull, error: &str, again: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE pulls SET error = ?3, due_at = ?4
                 WHERE repo = ?1 AND number = ?2 AND due_at = ?5",
                at.repo,
                at.number as i64,
                error,
                again.as_second(),
                at.due_at,
            )])
            .await?;
        Ok(())
    }

    /// It is closed or a draft now. This does nothing if it changed after that look began,
    /// because it may be open again. Otherwise remove it and record a brief hold at the
    /// newer of the saved timestamp and the closed response's `closed_at` so a lagging
    /// GitHub search doesn't put it back.
    pub async fn forget_pull(
        &self,
        at: &DuePull,
        closed_at: Timestamp,
        now: Timestamp,
    ) -> Result<()> {
        let closed_at = closed_at.as_second();
        let expires = (now + CLOSED_HOLDS).as_second();
        self.db
            .batch(&[
                sql!(
                    "INSERT INTO closed_pulls (repo, number, closed_at, expires_at)
                     SELECT lower(repo), number, max(updated_at, ?5), ?6
                     FROM pulls
                     WHERE repo = ?1 AND number = ?2 AND due_at = ?3 AND updated_at = ?4
                     ON CONFLICT (repo, number) DO UPDATE SET
                       closed_at = max(closed_at, excluded.closed_at),
                       expires_at = max(expires_at, excluded.expires_at)",
                    at.repo,
                    at.number as i64,
                    at.due_at,
                    at.updated_at,
                    closed_at,
                    expires,
                ),
                sql!(
                    "DELETE FROM pulls
                     WHERE repo = ?1 AND number = ?2 AND due_at = ?3 AND updated_at = ?4",
                    at.repo,
                    at.number as i64,
                    at.due_at,
                    at.updated_at,
                ),
            ])
            .await?;
        Ok(())
    }

    /// A search can list a pull before its first successful look. Save just the ID
    /// from a link lookup so Park and Unpark work in the meantime. A concurrent
    /// full look wins, and the pull stays due for its normal refresh.
    pub async fn remember_pull_repo(&self, repo: &str, number: u64, repo_id: i64) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE pulls SET facts = json_object('repo_id', ?3)
                 WHERE lower(repo) = lower(?1) AND number = ?2 AND facts IS NULL",
                repo,
                number as i64,
                repo_id,
            )])
            .await?;
        Ok(())
    }

    /// Park one of the user's pull requests until another person writes there. Who
    /// waits for the user stays as it is. If it is parked already, what was written until `now`
    /// doesn't count anymore either. Returns its name, or `None` if guichet doesn't know it as
    /// an open pull request of the user, or doesn't know the repository ID yet.
    ///
    /// Stored in the existing `hidden_pulls` table to avoid a schema migration.
    pub async fn park_pull(
        &self,
        repo: &str,
        number: u64,
        now: Timestamp,
    ) -> Result<Option<String>> {
        let park = sql!(
            "INSERT INTO hidden_pulls (repo_id, number, hidden_at)
             SELECT facts ->> '$.repo_id', number, ?3 FROM pulls
             WHERE lower(repo) = lower(?1) AND number = ?2 AND facts ->> '$.repo_id' IS NOT NULL
             ON CONFLICT DO UPDATE SET hidden_at = excluded.hidden_at",
            repo,
            number as i64,
            now.as_second(),
        );
        self.change_parked(park, repo, number).await
    }

    /// Take [`Store::park_pull`] back.
    pub async fn unpark_pull(&self, repo: &str, number: u64) -> Result<Option<String>> {
        let unpark = sql!(
            "DELETE FROM hidden_pulls WHERE (repo_id, number) IN
               (SELECT facts ->> '$.repo_id', number FROM pulls
                WHERE lower(repo) = lower(?1) AND number = ?2)",
            repo,
            number as i64,
        );
        self.change_parked(unpark, repo, number).await
    }

    /// The same for one that [`Store::pulls`] doesn't have, such as a draft.
    pub async fn unpark_unlisted_pull(&self, repo_id: i64, number: u64) -> Result<()> {
        self.db
            .batch(&[sql!(
                "DELETE FROM hidden_pulls WHERE repo_id = ?1 AND number = ?2",
                repo_id,
                number as i64,
            )])
            .await?;
        Ok(())
    }

    async fn change_parked(
        &self,
        change: Statement,
        repo: &str,
        number: u64,
    ) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct Known {
            repo: String,
        }
        let known = sql!(
            "SELECT repo FROM pulls
             WHERE lower(repo) = lower(?1) AND number = ?2 AND facts ->> '$.repo_id' IS NOT NULL",
            repo,
            number as i64,
        );
        let results = self.db.batch(&[change, known]).await?;
        let known = results[1].first().map(parse::<Known>).transpose()?;
        Ok(known.map(|Known { repo }| format!("{repo}#{number}")))
    }

    /// How far along the user's pull requests are. One that needs work is stuck if nobody
    /// has claimed it and nothing has changed for `stuck_after`.
    pub async fn pulls(&self, stuck_after: SignedDuration, now: Timestamp) -> Result<Pulls> {
        #[derive(Deserialize)]
        struct PullRow {
            created_at: Option<i64>,
            repo: String,
            number: u64,
            title: String,
            updated_at: i64,
            due_at: i64,
            facts: Option<String>,
            error: Option<String>,
            report_current: Option<i64>,
            claimed: i64,
            hidden_at: Option<i64>,
        }
        #[derive(Deserialize)]
        struct Search {
            found_at: Option<i64>,
            partial: i64,
        }
        #[derive(Deserialize)]
        struct Reviewer {
            repo_id: i64,
            name: String,
        }
        let results = self
            .db
            .batch(&[
                sql!(
                    "SELECT p.repo, p.number, p.title, p.created_at, p.updated_at, p.due_at, p.facts, p.error,
                       EXISTS (SELECT 1 FROM subjects s JOIN items i ON i.subject_id = s.id
                           JOIN claims c ON c.item_id = coalesce(i.moved_to, i.id)
                         WHERE s.repo_id = p.facts ->> '$.repo_id' AND s.type = 'PullRequest'
                           AND s.ref = CAST(p.number AS TEXT) AND c.ended_at IS NULL) AS claimed,
                       h.hidden_at,
                       (r.submission ->> '$.head' = p.facts ->> '$.head'
                        AND r.submission ->> '$.base' = p.facts ->> '$.base') AS report_current
                     FROM pulls p LEFT JOIN hidden_pulls h
                       ON h.repo_id = p.facts ->> '$.repo_id' AND h.number = p.number
                     LEFT JOIN change_reports r ON r.node = p.facts ->> '$.node_id'
                     WHERE CASE WHEN p.facts ->> '$.repo_id' IS NULL
                       THEN p.repo COLLATE NOCASE NOT IN (SELECT repo FROM archived_names)
                       ELSE p.facts ->> '$.repo_id' NOT IN (SELECT repo_id FROM archived) END
                     ORDER BY p.updated_at DESC, p.repo, p.number"
                ),
                sql!("SELECT found_at, partial FROM pull_search"),
                sql!(
                    "SELECT repo_id, name FROM reviewers WHERE seen_at > ?1 ORDER BY name",
                    (now - FORGOTTEN).as_second(),
                ),
            ])
            .await?;
        let mut reviewers: HashMap<i64, Vec<String>> = HashMap::new();
        for row in &results[2] {
            let row: Reviewer = parse(row)?;
            reviewers.entry(row.repo_id).or_default().push(row.name);
        }
        let search: Search = one(&results[1])?;
        let searched = search.found_at.map(Timestamp::from_second).transpose()?;
        let is_recent = |at| now.duration_since(at) <= LONGEST_WITHOUT_SEARCH;
        let mut pulls = Pulls {
            ready: Vec::new(),
            ci: Vec::new(),
            unreviewed: Vec::new(),
            stuck: Vec::new(),
            parked: Vec::new(),
            rest: Vec::new(),
            searched,
            partial: search.partial != 0 || !searched.is_some_and(is_recent),
            behind: 0,
        };
        let mut placed = Vec::new();
        for row in &results[0] {
            let row: PullRow = parse(row)?;
            let facts = facts(row.facts.as_deref());
            let updated = Timestamp::from_second(row.updated_at)?;
            let claimed = row.claimed != 0;
            let around = Around {
                changed: facts.as_ref().is_some_and(|f| updated > f.updated_at),
                error: row.error,
                claimed,
                reviewers: facts
                    .as_ref()
                    .and_then(|f| reviewers.get(&f.repo_id).cloned())
                    .unwrap_or_default(),
            };
            if row.due_at < (now - BEHIND).as_second() {
                pulls.behind += 1;
            }
            let (state, blockers) = judge(facts.as_ref(), &around, now);
            let list = match state {
                PullState::Ready => List::Ready,
                PullState::Settled if is_only_ci(&blockers) => List::Ci,
                PullState::Settling if is_only_unreviewed(&blockers) => List::Unreviewed,
                _ if is_stuck(&blockers, claimed, updated, stuck_after, now) => List::Stuck,
                _ => List::Rest,
            };
            let item = Item {
                id: 0,
                repo: row.repo.clone(),
                kind: "PullRequest".into(),
                number: row.number,
            };
            let pull = Pull {
                created_at: row.created_at,
                name: item.to_string(),
                url: item.url(),
                title: row.title,
                state,
                why: match &facts {
                    Some(facts) if list == List::Unreviewed => vec![facts.who_reviewed(&blockers)],
                    _ => blockers.iter().map(Blocker::to_string).collect(),
                },
                updated,
                approved: facts.as_ref().is_some_and(|f| f.approved),
                needs_approval: facts.as_ref().and_then(|f| f.needs_approval),
                head: facts.as_ref().map(|f| f.head.clone()),
                base: facts.as_ref().and_then(|f| f.base.clone()),
                auto_merge: facts.as_ref().and_then(|f| f.auto_merge),
                merges_itself: false,
                onto: facts.as_ref().and_then(|f| f.onto.clone()),
                check_counts: facts
                    .as_ref()
                    .filter(|_| !around.changed && around.error.is_none())
                    .and_then(|f| f.check_counts),
                report_current: row.report_current.map(|matches| matches != 0),
                stack: facts.as_ref().and_then(|f| f.stack),
                stack_changed: false,
                below: Vec::new(),
                size: facts.as_ref().and_then(|f| f.size),
                release: facts.as_ref().is_some_and(|f| f.release),
                parked: row.hidden_at.map(Timestamp::from_second).transpose()?,
            };
            placed.push(Placed {
                list,
                repo: row.repo,
                number: row.number,
                merged_prefix: facts.as_ref().is_some_and(|f| f.merged_prefix),
                overdue: row.due_at < (now - BEHIND).as_second(),
                is_automatic: facts.as_ref().is_some_and(Facts::merges_itself),
                // Nothing is below one that goes into the default branch.
                below: facts.and_then(|f| f.below.or(f.onto.is_none().then(Vec::new))),
                pull,
            });
        }
        stack(&mut placed);
        linked_stacks(&mut placed, pulls.partial);
        let_go(&mut placed);
        park(&mut placed);
        for Placed { list, pull, .. } in placed {
            match list {
                List::Ready => pulls.ready.push(pull),
                List::Ci => pulls.ci.push(pull),
                List::Unreviewed => pulls.unreviewed.push(pull),
                List::Stuck => pulls.stuck.push(pull),
                List::Parked => pulls.parked.push(pull),
                List::Rest => pulls.rest.push(pull),
            }
        }
        Ok(pulls)
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ready;
    use guichet_core::{Subject, Talk, Worker};
    use std::collections::BTreeMap;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    const NOW: i64 = 1_000_000;

    fn search(store: &Store, numbers: &[u64], updated: i64, now: i64) {
        let found = numbers.iter().map(|number| Found {
            created_at: None,
            repo: "example/widget".into(),
            number: *number,
            title: format!("Example {number}"),
            updated_at: at(updated),
        });
        let found: Vec<_> = found.collect();
        ready(store.searched(&found, false, at(now), at(now + 300))).unwrap();
    }

    fn due(store: &Store, now: i64) -> Vec<DuePull> {
        ready(store.due_pulls(at(now), 9)).unwrap()
    }

    fn seen(now: i64, updated: i64, checks: Vec<Blocker>) -> Facts {
        Facts {
            node_id: None,
            base: None,
            repo_id: 5,
            head: "abc".into(),
            head_at: at(updated),
            looked_at: at(now),
            updated_at: at(updated),
            onto: None,
            below: Some(Vec::new()),
            stack: None,
            merged_prefix: false,
            size: None,
            release: false,
            check_counts: None,
            finished: true,
            approved: false,
            needs_approval: Some(false),
            auto_merge: Some(false),
            reviewers: BTreeMap::from([("reviewer".into(), at(updated))]),
            checks,
            talk: Talk {
                read_at: at(now),
                blockers: Vec::new(),
                reviewers: BTreeMap::new(),
                threads: 0,
            },
        }
    }

    fn names(list: &[Pull]) -> Vec<&str> {
        list.iter().map(|pull| &*pull.name).collect()
    }

    #[test]
    fn archiving_hides_ship_and_deployments_before_and_after_a_look() {
        let store = Store::in_memory().unwrap();
        search(&store, &[1, 2], NOW - 600, NOW);
        let facts = seen(NOW, NOW - 600, vec![]);
        ready(store.looked_at_pull(&due(&store, NOW)[0], &facts, at(NOW + 300))).unwrap();
        ready(store.deploy_changed("example/widget", at(NOW))).unwrap();
        let page = || {
            let pulls = ready(store.pulls(SignedDuration::from_hours(4), at(NOW + 3600))).unwrap();
            let deploys = ready(store.deploys(at(NOW + 3600))).unwrap();
            (pulls.behind, deploys.behind)
        };
        assert_eq!(page(), (2, 1));
        ready(store.update_catalog(&[], &[("example/widget".into(), 5)], &[], at(NOW))).unwrap();
        assert_eq!(page(), (0, 0));
        let renamed = [("example/renamed".into(), 5)];
        ready(store.update_catalog(&[], &renamed, &[], at(NOW + 1))).unwrap();
        assert_eq!(page(), (0, 0));
        ready(store.catalog(&renamed, at(NOW + 2))).unwrap();
        assert_eq!(page(), (2, 1));
        // The rename and archive can also happen between two listings.
        ready(store.catalog(&[("example/widget".into(), 5)], at(NOW + 3))).unwrap();
        ready(store.update_catalog(&[], &renamed, &[], at(NOW + 4))).unwrap();
        ready(store.catalog(&[], at(NOW + 5))).unwrap();
        assert_eq!(page(), (0, 0));
        // Even a late search cannot restore a deployment by name alone.
        search(&store, &[3], NOW, NOW + 6);
        assert_eq!(page().1, 0);
    }

    #[test]
    fn a_reopen_supersedes_a_look_already_in_progress() {
        let store = Store::in_memory().unwrap();
        ready(store.save_me("alex", at(NOW))).unwrap();
        let old = NOW - 3600;
        search(&store, &[1], old, NOW - 60);
        let first = &due(&store, NOW - 60)[0];
        let facts = seen(NOW - 60, old, vec![]);
        ready(store.looked_at_pull(first, &facts, at(NOW))).unwrap();
        let checking = &due(&store, NOW)[0];
        let reopened = Found {
            repo: checking.repo.clone(),
            number: checking.number,
            title: "Open again".into(),
            created_at: None,
            updated_at: at(NOW),
        };
        ready(store.pull_opened("alex", &reopened, at(NOW))).unwrap();
        ready(store.forget_pull(checking, at(NOW), at(NOW))).unwrap();
        ready(store.looked_at_pull(checking, &facts, at(NOW + 600))).unwrap();
        search(&store, &[1], old, NOW);
        search(&store, &[], NOW, NOW + 1);
        let pulls = ready(store.pulls(SignedDuration::from_hours(4), at(NOW + 1))).unwrap();
        assert_eq!(pulls.rest[0].title, "Open again");
        assert!(due(&store, NOW).is_empty());
        ready(store.look_again(&checking.repo, checking.number, at(NOW + 20))).unwrap();
        assert!(due(&store, NOW + 119).is_empty());
        assert!(due(&store, NOW + 120)[0].facts.is_none());
    }

    #[test]
    fn reports_follow_the_node_and_both_commits() {
        let store = Store::in_memory().unwrap();
        search(&store, &[1], NOW - 14_400, NOW);
        let pull = due(&store, NOW).pop().unwrap();
        let mut facts = seen(NOW, NOW - 14_400, Vec::new());
        facts.node_id = Some("PR_1".into());
        facts.base = Some("def".into());
        ready(store.looked_at_pull(&pull, &facts, at(NOW + 600))).unwrap();
        let status = || {
            ready(store.pulls(SignedDuration::from_hours(4), at(NOW)))
                .unwrap()
                .ready[0]
                .report_current
        };
        let save = |node, head: &str, base: &str| {
            let submission = serde_json::from_value(serde_json::json!({
                "pull": "example/widget#1", "head": head, "base": base,
                "report": { "overview": "Fix", "behavior": "Works", "risks": "None",
                            "findings": "None", "tests": "Passed", "rollout": "Revert" }
            }))
            .unwrap();
            ready(store.save_change(node, &submission, at(NOW))).unwrap();
        };
        save("PR_other", "abc", "def");
        assert_eq!(status(), None);
        save("PR_1", "abc", "def");
        assert_eq!(status(), Some(true));
        save("PR_1", "old", "def");
        assert_eq!(status(), Some(false));
        save("PR_1", "abc", "old");
        assert_eq!(status(), Some(false));
    }

    #[test]
    fn each_one_is_in_one_list() {
        let store = Store::in_memory().unwrap();
        let old = NOW - 14_400;
        search(&store, &[1, 2, 3], old, NOW);
        for at_pull in due(&store, NOW) {
            let checks = match at_pull.number {
                1 => Vec::new(),
                2 => vec![Blocker::Conflict],
                _ => vec![Blocker::ChecksRunning(1)],
            };
            let facts = seen(NOW, old, checks);
            ready(store.looked_at_pull(&at_pull, &facts, at(NOW + 600))).unwrap();
        }
        let pulls = |hours| {
            let hours = SignedDuration::from_hours(hours);
            ready(store.pulls(hours, at(NOW))).unwrap()
        };
        let all = pulls(4);
        assert_eq!(names(&all.ready), ["example/widget#1"]);
        assert_eq!(names(&all.stuck), ["example/widget#2"]);
        assert_eq!(names(&all.ci), ["example/widget#3"]);
        assert!(all.rest.is_empty());
        assert_eq!(all.stuck[0].why, ["it has a conflict"]);
        assert_eq!(all.ready[0].title, "Example 1");
        assert_eq!((all.partial, all.behind), (false, 0));
        assert!(pulls(5).stuck.is_empty());

        // Someone works on it, although it never sent a notification.
        let subject = Subject {
            repo_id: 5,
            repo: "example/renamed".into(),
            private: false,
            kind: "PullRequest".into(),
            number: 2,
        };
        let who = Worker {
            agent: "claude".into(),
            session: "one".into(),
        };
        let item = ready(store.item(&subject, at(NOW))).unwrap();
        ready(store.start(item.id, &who, false, at(NOW))).unwrap();
        assert!(pulls(4).stuck.is_empty());
        assert_eq!(names(&pulls(4).rest), ["example/widget#2"]);
        ready(store.stop(item.id, Some(&who), at(NOW))).unwrap();
        assert_eq!(pulls(4).stuck.len(), 1);
    }

    #[test]
    fn a_parked_pull_stays_parked_across_status_changes() {
        let store = Store::in_memory().unwrap();
        let look = |now: i64, updated: i64, checks: &[Blocker]| {
            search(&store, &[1, 2], updated, now);
            for at_pull in due(&store, now) {
                let facts = seen(now, updated, checks.to_vec());
                ready(store.looked_at_pull(&at_pull, &facts, at(now + 600))).unwrap();
            }
            ready(store.pulls(SignedDuration::from_hours(4), at(now))).unwrap()
        };
        let park = |number| ready(store.park_pull("Example/Widget", number, at(NOW))).unwrap();
        // guichet doesn't know anything about them yet.
        search(&store, &[1, 2], NOW - 20_000, NOW);
        assert_eq!(park(1), None);
        let both = look(NOW, NOW - 20_000, &[Blocker::Conflict]);
        assert_eq!(both.stuck.len(), 2);

        assert_eq!(park(1).as_deref(), Some("example/widget#1"));
        assert_eq!(park(3), None);
        let day = 86_400;
        // A conflict stays, one is solved and there is a new one, and another check fails.
        let failed = Blocker::ChecksFailed(vec!["test".into()]);
        for (days, updated, checks) in [
            (0, NOW - 20_000, vec![Blocker::Conflict]),
            (9, NOW - 20_000, vec![Blocker::Conflict]),
            (10, NOW + 10 * day - 600, vec![Blocker::Conflict]),
            (11, NOW + 10 * day, vec![Blocker::Conflict, failed]),
        ] {
            let now = NOW + days * day;
            let pulls = look(now, updated, &checks);
            assert_eq!(names(&pulls.parked), ["example/widget#1"], "{days}");
            assert_eq!(pulls.parked[0].parked, Some(at(NOW)), "{days}");
            assert_eq!(pulls.stuck.len() + pulls.rest.len(), 1, "{days}");
        }
        // Only the other pull request moves between lists.
        let (now, updated) = (NOW + 12 * day, NOW + 10 * day + 1);
        let pulls = look(now, updated, &[]);
        assert_eq!((pulls.ready.len(), pulls.parked.len()), (1, 1));
        let pulls = look(now + 700, updated, &[Blocker::ChecksRunning(1)]);
        assert_eq!((pulls.ci.len(), pulls.parked.len()), (1, 1));
        let pulls = look(now + 1400, updated, &[Blocker::Conflict]);
        assert_eq!((pulls.stuck.len(), pulls.parked.len()), (1, 1));

        // While it is a draft, it is in no list. It is still parked afterwards.
        search(&store, &[2], updated, now + 2100);
        let pulls = look(now + 2101, updated, &[Blocker::Conflict]);
        assert_eq!((pulls.stuck.len(), pulls.parked.len()), (1, 1));

        let unpark = || ready(store.unpark_pull("example/widget", 1)).unwrap();
        assert_eq!(unpark().as_deref(), Some("example/widget#1"));
        assert_eq!(unpark().as_deref(), Some("example/widget#1"));
        let pulls = look(now + 2800, updated, &[Blocker::Conflict]);
        assert_eq!((pulls.stuck.len(), pulls.parked.len()), (2, 0));
    }

    #[test]
    fn only_the_top_of_a_complete_ready_linked_stack_is_actionable() {
        let lists = |change: &dyn Fn(&mut Facts, u64)| {
            let store = Store::in_memory().unwrap();
            let old = NOW - 9000;
            search(&store, &[1, 2, 3, 4], old, NOW);
            for due in due(&store, NOW) {
                let n = due.number;
                let mut f = seen(NOW, old, Vec::new());
                if n <= 3 {
                    f.stack = Some(guichet_core::Stack {
                        number: 8,
                        position: n as usize,
                        size: 3,
                    });
                    f.head = format!("commit{n}");
                    f.base = Some(format!("commit{}", n - 1));
                    f.onto = (n > 1).then(|| "topic".into());
                    f.below = Some((1..n).rev().take(1).collect());
                }
                change(&mut f, n);
                ready(store.looked_at_pull(&due, &f, at(NOW + 600))).unwrap();
            }
            ready(store.pulls(SignedDuration::from_hours(4), at(NOW))).unwrap()
        };
        let all = lists(&|_, _| {});
        assert_eq!(names(&all.ready), ["example/widget#3", "example/widget#4"]);
        assert_eq!(all.ready[0].below.len(), 2);
        assert_eq!(all.rest.len(), 2);
        for confirmed in [true, false] {
            let suffix = lists(&|f, n| {
                let Some(layer) = f.stack.as_mut() else {
                    return;
                };
                layer.size += 1;
                layer.position += 1;
                f.merged_prefix = n == 1 && confirmed;
            });
            assert_eq!(suffix.ready.len(), if confirmed { 2 } else { 1 });
        }
        let sibling = lists(&|f, n| {
            if n == 4 {
                f.onto = Some("topic".into());
                f.below = Some(vec![1]);
            }
        });
        assert_eq!(
            names(&sibling.ready),
            ["example/widget#3", "example/widget#4"]
        );
        let ambiguous = lists(&|f, n| {
            if n == 2 {
                f.below = Some(vec![1, 4]);
            }
        });
        assert_eq!(names(&ambiguous.ready), ["example/widget#4"]);
        let stale = lists(&|f, n| match n {
            1 => f.stack = None,
            2 => f.below = Some(vec![1, 4]),
            _ => {}
        });
        assert!(stale.ready.is_empty());
        let growing = lists(&|f, n| match n {
            2 => f.stack.as_mut().unwrap().size = 2,
            3 => f.stack = None,
            _ => {}
        });
        assert_eq!(names(&growing.ready), ["example/widget#4"]);
        for fresh in [1, 3] {
            let consecutive = lists(&|f, n| {
                if n != fresh {
                    f.stack = None;
                }
            });
            assert_eq!(names(&consecutive.ready), ["example/widget#4"]);
        }
        let top_only = lists(&|f, n| f.auto_merge = Some(n == 3));
        assert_eq!(
            names(&top_only.ready),
            ["example/widget#3", "example/widget#4"]
        );
        assert!(!top_only.ready[0].merges_itself);
        for required in 0..=3 {
            let automatic = lists(&|f, n| {
                if n <= 3 {
                    f.auto_merge = Some(true);
                    f.needs_approval = Some(required == n);
                }
            });
            if required == 0 {
                assert_eq!(names(&automatic.ready), ["example/widget#4"]);
                assert!(automatic.rest.iter().all(|p| p.merges_itself));
            } else {
                assert_eq!(
                    names(&automatic.ready),
                    ["example/widget#3", "example/widget#4"]
                );
            }
        }
        let pending = lists(&|f, n| {
            if n == 3 {
                f.checks.push(Blocker::Threads(1));
            }
        });
        assert_eq!(names(&pending.ready), ["example/widget#4"]);
        assert!(
            pending
                .rest
                .iter()
                .any(|p| p.why[0].contains("waits for #3"))
        );
        for change in 0..6 {
            let mixed = lists(&|f, n| {
                if n == 2 {
                    match change {
                        0 => f.stack = None,
                        1 => f.stack.as_mut().unwrap().size = 4,
                        2 => f.stack.as_mut().unwrap().position = 1,
                        3 => f.head = "new".into(),
                        4 => f.checks.push(Blocker::ChecksRunning(1)),
                        _ => f.release = true,
                    }
                }
            });
            assert_eq!(names(&mixed.ready), ["example/widget#4"]);
        }
    }

    #[test]
    fn a_stack_is_only_as_ready_as_what_is_below() {
        // Each is on top of the one before.
        let lists = |change: &dyn Fn(&mut Facts, u64)| {
            let store = Store::in_memory().unwrap();
            let old = NOW - 9000;
            search(&store, &[1, 2, 3], old, NOW);
            for at_pull in due(&store, NOW) {
                let n = at_pull.number;
                let mut facts = seen(NOW, old, Vec::new());
                facts.onto = (n > 1).then(|| "other".into());
                facts.below = Some((1..n).rev().take(1).collect());
                facts.approved = n == 1;
                change(&mut facts, n);
                ready(store.looked_at_pull(&at_pull, &facts, at(NOW + 600))).unwrap();
            }
            ready(store.pulls(SignedDuration::from_hours(4), at(NOW))).unwrap()
        };
        let below = |pull: &Pull| -> Vec<(u64, bool)> {
            pull.below.iter().map(|l| (l.number, l.approved)).collect()
        };
        let all = lists(&|_, _| {});
        let stacks: Vec<_> = all.ready.iter().map(below).collect();
        assert_eq!(
            stacks,
            [vec![], vec![(1, true)], vec![(2, false), (1, true)]]
        );
        assert_eq!(all.ready[1].below[0].url, all.ready[0].url);

        let some = lists(&|f, n| {
            if n == 2 {
                f.checks.push(Blocker::ChecksRunning(1));
            }
        });
        assert_eq!(names(&some.ready), ["example/widget#1"]);
        assert_eq!(names(&some.ci), ["example/widget#2", "example/widget#3"]);
        let ci = "it is on top of #2, where only CI is left";
        assert_eq!(some.ci[1].why, [ci]);
        assert_eq!(some.ci[1].state, PullState::Settled);

        // The same with a review that won't come, but not with both.
        let paused = || Blocker::GaveUp("coderabbitai".into(), "Review paused".into());
        let some = lists(&|f, n| {
            if n == 2 {
                f.checks.push(paused());
            }
        });
        assert_eq!(names(&some.ready), ["example/widget#1"]);
        assert_eq!(
            names(&some.unreviewed),
            ["example/widget#2", "example/widget#3"]
        );
        let reviewed = "CodeRabbit paused, reviewer reviewed this commit";
        assert_eq!(some.unreviewed[0].why, [reviewed]);
        let why = "it is on top of #2, where only a review is missing";
        assert_eq!(some.unreviewed[1].why, [why]);
        assert_eq!(some.unreviewed[1].state, PullState::Settling);
        for (ci, review) in [(1, 2), (2, 1)] {
            let some = lists(&|f, n| {
                if n == ci {
                    f.checks.push(Blocker::ChecksRunning(1));
                } else if n == review {
                    f.checks.push(paused());
                }
            });
            assert_eq!(
                (some.ci.len(), some.unreviewed.len()),
                match ci {
                    1 => (1, 0),
                    _ => (0, 1),
                }
            );
            assert!(some.ready.is_empty());
            assert_eq!(names(&some.rest), ["example/widget#2", "example/widget#3"]);
        }

        // Only CI is left in the upper two, but something else is in the way below.
        for blocker in [Blocker::Conflict, Blocker::Threads(1)] {
            let some = lists(&|f, n| {
                f.checks.push(match n {
                    1 => blocker.clone(),
                    _ => Blocker::ChecksRunning(1),
                });
            });
            assert!(some.ready.is_empty() && some.ci.is_empty());
            for pull in some.rest.iter().filter(|pull| !pull.below.is_empty()) {
                assert_eq!(
                    pull.why,
                    [
                        "1 check still running",
                        "it is on top of #1, which isn't ready"
                    ]
                );
            }
        }

        // A draft, or one of someone else, which guichet doesn't have. Two can also have the
        // same branch.
        for below in [vec![9], vec![1, 9], vec![9, 1]] {
            let draft = lists(&|f, n| {
                if n == 2 {
                    f.below = Some(below.clone());
                }
            });
            assert_eq!(names(&draft.ready), ["example/widget#1"]);
            for pull in &draft.rest {
                assert_eq!(pull.why, ["it is on top of #9, which isn't ready"]);
            }
        }

        // The last look was by a version of guichet that didn't ask.
        let before = lists(&|f, _| f.below = None);
        assert_eq!(names(&before.ready), ["example/widget#1"]);
        assert!(before.rest[0].why[0].contains("doesn't know everything that it is on top of"));

        let circle = lists(&|f, n| f.below = Some(vec![n % 3 + 1]));
        assert!(circle.ready.iter().all(|pull| pull.below.len() == 2));
        assert_eq!(circle.ready.len(), 3);
    }

    #[test]
    fn a_pull_that_merges_by_itself_can_be_parked() {
        let store = Store::in_memory().unwrap();
        let old = NOW - 14_400;
        search(&store, &[1], old, NOW);
        let mut facts = seen(NOW, old, Vec::new());
        facts.auto_merge = Some(true);
        let pull = due(&store, NOW).remove(0);
        ready(store.looked_at_pull(&pull, &facts, at(NOW + 600))).unwrap();
        ready(store.park_pull("example/widget", 1, at(NOW))).unwrap();

        let all = ready(store.pulls(SignedDuration::from_hours(4), at(NOW))).unwrap();
        assert!(all.rest.is_empty());
        assert_eq!(names(&all.parked), ["example/widget#1"]);
        assert!(all.parked[0].merges_itself);
    }

    #[test]
    fn one_that_merges_by_itself_needs_nothing() {
        let lists = |change: &dyn Fn(&mut Facts)| {
            let store = Store::in_memory().unwrap();
            let old = NOW - 14_400;
            search(&store, &[1], old, NOW);
            let mut facts = seen(NOW, old, Vec::new());
            facts.auto_merge = Some(true);
            change(&mut facts);
            let at_pull = due(&store, NOW).remove(0);
            ready(store.looked_at_pull(&at_pull, &facts, at(NOW + 600))).unwrap();
            ready(store.pulls(SignedDuration::from_hours(4), at(NOW))).unwrap()
        };
        let which = |all: &Pulls| [&all.ready, &all.ci, &all.stuck, &all.rest].map(Vec::len);
        let running = |facts: &mut Facts| facts.checks = vec![Blocker::ChecksRunning(1)];
        let itself = "it merges by itself, because auto-merge is on";

        let all = lists(&|_| ());
        assert_eq!(which(&all), [0, 0, 0, 1]);
        assert_eq!(all.rest[0].why, [itself]);
        assert!(all.rest[0].merges_itself);
        assert_eq!(all.rest[0].auto_merge, Some(true));
        let all = lists(&running);
        assert_eq!(which(&all), [0, 0, 0, 1]);
        assert_eq!(all.rest[0].why, ["1 check still running", itself]);

        // Off or unknown, for auto-merge and for whether the user has to approve it.
        let kept: [&dyn Fn(&mut Facts); 4] = [
            &|f| f.auto_merge = Some(false),
            &|f| f.auto_merge = None,
            &|f| f.needs_approval = Some(true),
            &|f| f.needs_approval = None,
        ];
        for change in kept {
            let all = lists(change);
            assert_eq!(which(&all), [1, 0, 0, 0]);
            assert!(!all.ready[0].merges_itself);
            let all = lists(&|f| (change(f), running(f)).1);
            assert_eq!(which(&all), [0, 1, 0, 0]);
            assert_eq!(all.ci[0].why, ["1 check still running"]);
        }

        // Auto-merge doesn't finish these.
        for blocker in [
            Blocker::ChecksFailed(vec!["test".into()]),
            Blocker::Conflict,
            Blocker::Threads(1),
            Blocker::Findings("reviewer".into()),
        ] {
            let all = lists(&|f| f.checks = vec![Blocker::ChecksRunning(1), blocker.clone()]);
            assert_eq!(which(&all), [0, 0, 1, 0], "{blocker}");
            assert!(!all.stuck[0].merges_itself);
            assert!(!all.stuck[0].why.contains(&itself.into()));
        }
    }

    #[test]
    fn what_is_on_top_of_one_that_merges_by_itself_stays() {
        let store = Store::in_memory().unwrap();
        let old = NOW - 9000;
        search(&store, &[1, 2], old, NOW);
        for at_pull in due(&store, NOW) {
            let is_lower = at_pull.number == 1;
            let mut facts = seen(NOW, old, Vec::new());
            facts.auto_merge = Some(is_lower);
            if !is_lower {
                (facts.onto, facts.below) = (Some("other".into()), Some(vec![1]));
            }
            ready(store.looked_at_pull(&at_pull, &facts, at(NOW + 600))).unwrap();
        }
        let all = ready(store.pulls(SignedDuration::from_hours(4), at(NOW))).unwrap();
        assert_eq!(names(&all.rest), ["example/widget#1"]);
        assert_eq!(names(&all.ready), ["example/widget#2"]);
    }

    #[test]
    fn ship_rechecks_the_number_or_current_head_once_after_events() {
        let store = Store::in_memory().unwrap();
        search(&store, &[1, 2, 3], 100, 1000);
        for pull in due(&store, 1000) {
            let mut facts = seen(1000, 100, vec![]);
            facts.head = format!("head{}", pull.number);
            facts.looked_at += SignedDuration::from_millis(500);
            ready(store.looked_at_pull(&pull, &facts, at(5000))).unwrap();
        }
        let ring = |repo: &str, numbers: Vec<u64>, head: Option<&str>, second| {
            let event = crate::Ring {
                repo: repo.into(),
                numbers,
                pull_request: false,
                commit: head.map(str::to_owned),
            };
            let kind = if head.is_some() {
                "status"
            } else {
                "pull_request_review"
            };
            ready(store.event(kind, Some(&[event]), second)).unwrap();
        };
        ring("example/other", vec![3], Some("head3"), at(1500));
        ring("example/widget", vec![], Some("old"), at(1500));
        ring("example/widget", vec![3], None, at(900));
        // An event that had settled before the look needs no repeat.
        ring(
            "example/widget",
            vec![3],
            None,
            at(990) + SignedDuration::from_millis(500),
        );
        ring("Example/Widget", vec![1], None, at(1999));
        ring("Example/Widget", vec![1], None, at(2000));
        ring("example/widget", vec![], Some("head2"), at(2000));
        assert!(due(&store, 2009).is_empty());
        let pulls = due(&store, 2010);
        assert_eq!(pulls.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2]);
        ready(store.looked_at_pull(&pulls[0], &seen(2010, 100, vec![]), at(5000))).unwrap();
        ready(store.pull_failed(&pulls[1], "unavailable", at(4000))).unwrap();
        ring("example/widget", vec![2], None, at(2020));
        assert!(due(&store, 2030).is_empty());
        ring("example/widget", vec![1], None, at(2040));
        let slow = due(&store, 2050).remove(0);
        ring("example/widget", vec![1], None, at(2051));
        ready(store.looked_at_pull(&slow, &seen(2050, 100, vec![]), at(5000))).unwrap();
        assert_eq!(due(&store, 2061)[0].number, 1);
    }

    #[test]
    fn an_event_can_make_one_due() {
        let store = Store::in_memory().unwrap();
        search(&store, &[1, 2], 100, 1000);
        for at_pull in due(&store, 1000) {
            ready(store.looked_at_pull(&at_pull, &seen(1000, 100, vec![]), at(5000))).unwrap();
        }
        ready(store.look_again("example/widget", 1, at(2000))).unwrap();
        assert!(due(&store, 2009).is_empty());
        let slow = due(&store, 2010).remove(0);
        assert_eq!((slow.number, due(&store, 2010).len()), (1, 1));
        // That look has begun, and may not have seen what the next event is about.
        ready(store.look_again("example/widget", 1, at(2011))).unwrap();
        ready(store.looked_at_pull(&slow, &seen(2010, 100, vec![]), at(5000))).unwrap();
        assert!(due(&store, 2020).is_empty());
        let again = due(&store, 2021).remove(0);
        assert_eq!(again.facts.unwrap().looked_at, at(1000));
    }

    #[test]
    fn the_nearest_below_comes_first() {
        let store = Store::in_memory().unwrap();
        let old = NOW - 9000;
        search(&store, &[1, 2, 3, 4, 5, 6], old, NOW);
        for at_pull in due(&store, NOW) {
            let mut facts = seen(NOW, old, Vec::new());
            // 4 and 5 have the same branch, and each is on top of others.
            facts.below = Some(match at_pull.number {
                6 => vec![4, 5],
                5 => vec![3],
                4 => vec![1],
                3 => vec![2],
                _ => vec![],
            });
            ready(store.looked_at_pull(&at_pull, &facts, at(NOW + 600))).unwrap();
        }
        let all = ready(store.pulls(SignedDuration::from_hours(4), at(NOW))).unwrap();
        let top = all.ready.iter().find(|p| p.name.ends_with("#6")).unwrap();
        let below: Vec<_> = top.below.iter().map(|l| l.number).collect();
        assert_eq!(below, [4, 5, 1, 3, 2]);
    }

    #[test]
    fn a_change_during_a_look_isnt_lost() {
        let store = Store::in_memory().unwrap();
        search(&store, &[1], 100, 1000);
        let at_pull = due(&store, 1000).remove(0);
        ready(store.looked_at_pull(&at_pull, &seen(1000, 100, vec![]), at(5000))).unwrap();
        assert!(due(&store, 4999).is_empty());
        // The same search result again is nothing new.
        search(&store, &[1], 100, 1300);
        assert!(due(&store, 1300).is_empty());
        // GitHub may not show all of a change right away.
        search(&store, &[1], 1500, 1600);
        assert!(due(&store, 1619).is_empty());
        let slow = due(&store, 1620).remove(0);
        search(&store, &[1], 1800, 1900);
        ready(store.looked_at_pull(&slow, &seen(1620, 1500, vec![]), at(5000))).unwrap();
        let pulls = ready(store.pulls(SignedDuration::from_hours(4), at(1900))).unwrap();
        assert_eq!(pulls.rest[0].why[0], "it changed after guichet's last look");
        assert_eq!(due(&store, 1740).len(), 1);
    }

    #[test]
    fn a_review_bot_is_forgotten_after_its_last_review() {
        let store = Store::in_memory().unwrap();
        let day = 86_400;
        for today in (1..=20).map(|n| n * day) {
            search(&store, &[1, 2], 0, today);
            for at_pull in due(&store, today) {
                let mut facts = seen(today, 0, vec![]);
                // It reviewed the first one long ago, and never the second one.
                if at_pull.number == 2 {
                    facts.reviewers.clear();
                }
                ready(store.looked_at_pull(&at_pull, &facts, at(today + 600))).unwrap();
            }
            let pulls = ready(store.pulls(SignedDuration::from_hours(999), at(today + 400)));
            let expected = if today < 14 * day { 1 } else { 2 };
            assert_eq!(pulls.unwrap().ready.len(), expected, "{today}");
        }
    }

    #[test]
    fn a_reopened_one_isnt_forgotten() {
        let store = Store::in_memory().unwrap();
        search(&store, &[1], 100, 1000);
        let slow = due(&store, 1000).remove(0);
        // It is still due since then, but has changed.
        search(&store, &[1], 900, 1000);
        ready(store.forget_pull(&slow, at(1000), at(1000))).unwrap();
        let again = due(&store, 1000).remove(0);
        ready(store.forget_pull(&again, at(1000), at(1000))).unwrap();
        assert!(due(&store, 1000).is_empty());
    }

    #[test]
    fn each_new_review_counts() {
        let store = Store::in_memory().unwrap();
        let hour = 3600;
        for now in [0, 23 * hour] {
            search(&store, &[1, 2], now, now);
            let first = due(&store, now + 120).into_iter().find(|p| p.number == 1);
            let facts = seen(now, now, vec![]);
            ready(store.looked_at_pull(&first.unwrap(), &facts, at(now))).unwrap();
        }
        // The other one has no review, 13 days after the last one.
        let now = (14 * 24 + 1) * hour;
        let second = due(&store, now).into_iter().find(|p| p.number == 2);
        let mut facts = seen(now, 0, vec![]);
        facts.reviewers.clear();
        ready(store.looked_at_pull(&second.unwrap(), &facts, at(now + hour))).unwrap();
        let pulls = ready(store.pulls(SignedDuration::from_hours(999), at(now))).unwrap();
        let all = pulls.ready.iter().chain(&pulls.rest);
        let second = all.into_iter().find(|p| p.url.ends_with("/2")).unwrap();
        let silent = "reviewer hasn't reviewed the newest commit";
        assert!(second.why.iter().any(|why| why == silent));
    }

    #[test]
    fn a_slow_look_doesnt_replace_a_newer_one() {
        let store = Store::in_memory().unwrap();
        search(&store, &[1], 100, 1000);
        let slow = due(&store, 1000).remove(0);
        ready(store.pull_failed(&slow, "GitHub answered 500", at(3000))).unwrap();
        ready(store.looked_at_pull(&slow, &seen(1000, 100, vec![]), at(5000))).unwrap();
        ready(store.forget_pull(&slow, at(1000), at(1000))).unwrap();
        let pulls = ready(store.pulls(SignedDuration::from_hours(4), at(1000))).unwrap();
        assert!(pulls.ready.is_empty());
        assert!(pulls.rest[0].why[0].contains("GitHub answered 500"));
        assert_eq!(due(&store, 3000).len(), 1);
    }

    #[test]
    fn facts_from_another_version_are_no_facts() {
        let store = Store::in_memory().unwrap();
        search(&store, &[1], 100, 1000);
        let change = sql!("UPDATE pulls SET facts = '{\"repo_id\":5}'");
        ready(store.db.batch(&[change])).unwrap();
        let pulls = ready(store.pulls(SignedDuration::from_hours(4), at(1000))).unwrap();
        assert_eq!(pulls.rest[0].state, PullState::Working);
        assert!(due(&store, 1000)[0].facts.is_none());
    }

    #[test]
    fn closed_pull_leaves_ship_and_resists_lagging_search() {
        let store = Store::in_memory().unwrap();
        let list = |now| ready(store.pulls(SignedDuration::from_hours(4), at(now))).unwrap();
        search(&store, &[1, 2], 100, 1000);
        assert_eq!(list(1000).rest.len(), 2);

        // An older close event does not drop a PR with a newer update.
        ready(store.pull_closed(None, "Example/Widget", 1, at(99), at(1005))).unwrap();
        assert_eq!(list(1005).rest.len(), 2);

        // A current close event removes it immediately, regardless of repo case.
        ready(store.pull_closed(None, "EXAMPLE/Widget", 1, at(1050), at(1051))).unwrap();
        let names = |now| {
            list(now)
                .rest
                .into_iter()
                .map(|p| p.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(1051), ["example/widget#2"]);

        // A lagging GitHub search still listing #1 with an older/equal timestamp does not put it back.
        search(&store, &[1, 2], 1050, 1100);
        assert_eq!(names(1100), ["example/widget#2"]);

        // An out-of-order older opened event is also ignored while the close holds.
        ready(store.save_me("alex", at(1100))).unwrap();
        let stale_open = Found {
            repo: "example/widget".into(),
            number: 1,
            title: "Example 1".into(),
            created_at: None,
            updated_at: at(1040),
        };
        ready(store.pull_opened("alex", &stale_open, at(1100))).unwrap();
        assert_eq!(names(1100), ["example/widget#2"]);

        // A search with a newer timestamp (reopened without a webhook) puts it back.
        search(&store, &[1, 2], 1080, 1200);
        assert_eq!(names(1200), ["example/widget#1", "example/widget#2"]);

        // Closing again and waiting past CLOSED_HOLDS expires the tombstone.
        ready(store.pull_closed(None, "example/widget", 1, at(1250), at(1251))).unwrap();
        assert_eq!(names(1251), ["example/widget#2"]);
        search(&store, &[1, 2], 1250, 1251 + 15 * 60 + 1);
        assert_eq!(
            names(1251 + 15 * 60 + 1),
            ["example/widget#1", "example/widget#2"]
        );

        // An equal-second delayed close after a reopen does not drop or tombstone the PR,
        // and instead pulls its look forward so GitHub's current state settles the tie.
        let reopen = Found {
            repo: "example/widget".into(),
            number: 1,
            title: "Example 1".into(),
            created_at: None,
            updated_at: at(3000),
        };
        ready(store.save_me("alex", at(3000))).unwrap();
        ready(store.pull_opened("alex", &reopen, at(3000))).unwrap();
        ready(store.pull_closed(Some("alex"), "example/widget", 1, at(3000), at(3001))).unwrap();
        assert_eq!(names(3001), ["example/widget#1", "example/widget#2"]);
        // Search still keeps #1 listed (no tombstone blocked it), and a look is due after settling.
        search(&store, &[1, 2], 3000, 3005);
        assert_eq!(names(3005), ["example/widget#1", "example/widget#2"]);
        let tied = due(&store, 3011)
            .into_iter()
            .find(|p| p.number == 1)
            .unwrap();

        // When the authoritative look confirms that equal-second tie actually closed (even
        // with a newer closed_at timestamp than the saved row), forget_pull removes #1 and
        // records closed_at so an intermediate lagging search does not reinsert it.
        ready(store.forget_pull(&tied, at(3010), at(3012))).unwrap();
        assert_eq!(names(3012), ["example/widget#2"]);
        search(&store, &[1, 2], 3005, 3015);
        assert_eq!(names(3015), ["example/widget#2"]);

        // A subsequent newer reopen still restores #1.
        search(&store, &[1, 2], 3020, 3021);
        assert_eq!(names(3021), ["example/widget#1", "example/widget#2"]);

        // A live GitHub confirmation drops an unchanged equal-second row immediately,
        // while protecting an intervening reopen that changed the row while the read ran.
        let snap = ready(store.pull_snapshot("example/widget", 1)).unwrap();
        ready(store.pull_closed_confirmed("example/widget", 1, at(3020), snap, at(3022))).unwrap();
        assert_eq!(names(3022), ["example/widget#2"]);
        search(&store, &[1, 2], 3020, 3025);
        assert_eq!(names(3025), ["example/widget#2"]);
        search(&store, &[1, 2], 3030, 3031);
        assert_eq!(names(3031), ["example/widget#1", "example/widget#2"]);
        // Intervening reopen changed updated_at from 3029 -> 3030 during the read:
        // passing stale snapshot (3029, ...) must NOT delete or tombstone the reopen.
        ready(store.pull_closed_confirmed(
            "example/widget",
            1,
            at(3030),
            Some((3029, 3040)),
            at(3032),
        ))
        .unwrap();
        assert_eq!(names(3032), ["example/widget#1", "example/widget#2"]);
        search(&store, &[1, 2], 3030, 3033);
        assert_eq!(names(3033), ["example/widget#1", "example/widget#2"]);
    }

    #[test]
    fn merged_pulls_leave_ship_and_invalidate_copies() {
        let store = Store::in_memory().unwrap();
        search(&store, &[1, 2, 3], 100, 1000);
        let copy: guichet_core::PullCopy = serde_json::from_value(serde_json::json!({
            "read_at": at(1000), "repo": "example/widget", "repo_id": 1, "number": 2,
            "title": "Example 2", "url": "", "state": "OPEN", "draft": false,
            "mergeable": "MERGEABLE", "merge_state": "CLEAN", "review": null,
            "branch": "topic", "onto": "main", "head": "abc", "head_at": at(0),
            "updated_at": at(100), "checks": [], "threads": [], "reviews": [], "comments": [],
        }))
        .unwrap();
        ready(store.save_copy("example/widget", 2, &copy, None)).unwrap();

        ready(store.pulls_merged("Example/Widget", &[1, 2], true, at(1050))).unwrap();
        let names = |now| {
            ready(store.pulls(SignedDuration::from_hours(4), at(now)))
                .unwrap()
                .rest
                .into_iter()
                .map(|p| p.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(1050), ["example/widget#3"]);

        // Lagging search does not resurrect merged stack members (even with small clock skew).
        search(&store, &[1, 2, 3], 1060, 1100);
        assert_eq!(names(1100), ["example/widget#3"]);

        // Cached open copy was cleared and a ring was recorded.
        let known =
            ready(store.copy::<guichet_core::PullCopy>("example/widget", 2, at(1051))).unwrap();
        assert!(known.copy.is_none());
        assert_eq!(known.rung.pull, Some(at(1050)));
    }
}
