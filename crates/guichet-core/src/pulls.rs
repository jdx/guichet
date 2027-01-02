//! What state a pull request of the user is in, from facts on GitHub.
//!
//! Showing one as ready when it isn't is much worse than leaving one out. So it is only
//! ready if nothing at all stands in its way, and what guichet can't read does.

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Checks and reviews need this long to show up for a new commit.
pub const COMMIT_SETTLES: SignedDuration = SignedDuration::from_mins(5);
/// For some seconds after a change, GitHub can still answer as if nothing happened.
pub const CHANGE_SETTLES: SignedDuration = SignedDuration::from_mins(2);
/// Whoever claimed it is still changing it if the newest commit isn't older.
const CHANGING: SignedDuration = SignedDuration::from_mins(30);
/// What guichet saw longer ago says nothing about now.
const LONGEST_WITHOUT_LOOK: SignedDuration = SignedDuration::from_mins(45);
/// The same for one that wasn't ready then. It is looked at less often.
const LONGEST_IF_UNREADY: SignedDuration = SignedDuration::from_hours(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PullState {
    /// Nothing is known to be finished yet, or someone is changing it.
    Working,
    /// A review isn't finished, or a finding is open.
    Settling,
    /// Only CI or a conflict is left.
    Settled,
    Ready,
}

/// Something that keeps a pull request from being ready.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "what", rename_all = "snake_case")]
pub enum Blocker {
    /// guichet doesn't know enough yet.
    Unknown(String),
    /// Someone has claimed it, and its newest commit is recent.
    Changing,
    /// A review bot is still running.
    Reviewing(String),
    /// A review bot that reviews in this repository hasn't started on the newest commit.
    Silent(String),
    /// A review bot has ended without a review: its name, and what it said.
    Unreviewed(String, String),
    /// The same, and it stays like that until someone asks for a review: the bot is paused or
    /// has used up its limit.
    GaveUp(String, String),
    /// So many review threads count as open.
    Threads(usize),
    /// A review bot wrote findings that have no thread.
    Findings(String),
    /// A person had the last word, or asked for changes.
    Person(String),
    ChecksRunning(usize),
    /// Checks are running, and this one, which GitHub requires, hasn't begun.
    CheckMissing(String),
    ChecksFailed(Vec<String>),
    Conflict,
    /// GitHub doesn't allow merging it, for this reason.
    Blocked(String),
}

impl Blocker {
    fn state(&self) -> PullState {
        match self {
            Self::Unknown(_) | Self::Changing => PullState::Working,
            Self::Reviewing(_)
            | Self::Silent(_)
            | Self::Unreviewed(..)
            | Self::GaveUp(..)
            | Self::Threads(_)
            | Self::Findings(_)
            | Self::Person(_) => PullState::Settling,
            Self::ChecksRunning(_)
            | Self::CheckMissing(_)
            | Self::ChecksFailed(_)
            | Self::Conflict
            | Self::Blocked(_) => PullState::Settled,
        }
    }

    /// It goes away by itself if CI passes.
    fn is_ci(&self) -> bool {
        matches!(self, Self::ChecksRunning(_) | Self::CheckMissing(_))
    }

    /// A review bot has ended without a review, and won't try again by itself.
    pub fn gave_up(&self) -> bool {
        matches!(self, Self::GaveUp(..))
    }

    /// It stays like this until someone does something.
    fn needs_work(&self) -> bool {
        matches!(
            self,
            Self::Threads(_) | Self::Findings(_) | Self::ChecksFailed(_) | Self::Conflict
        )
    }
}

impl fmt::Display for Blocker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = |n: &usize| if *n == 1 { "" } else { "s" };
        match self {
            Self::Unknown(why) | Self::Blocked(why) => write!(f, "{why}"),
            Self::Changing => write!(f, "someone is changing it"),
            Self::Reviewing(who) => write!(f, "{who} is still reviewing"),
            Self::Silent(who) => write!(f, "{who} hasn't reviewed the newest commit"),
            Self::Unreviewed(who, why) | Self::GaveUp(who, why) => {
                write!(f, "{who} didn't finish: {why}")
            }
            Self::Threads(n) => write!(f, "{n} open review thread{}", s(n)),
            Self::Findings(who) => write!(f, "needs a look: {who} wrote findings without a thread"),
            Self::Person(who) => write!(f, "{who} is waiting for an answer"),
            Self::ChecksRunning(n) => write!(f, "{n} check{} still running", s(n)),
            Self::CheckMissing(name) => write!(f, "the required check {name} hasn't begun"),
            Self::ChecksFailed(names) => {
                write!(f, "failed: {}", names[..names.len().min(3)].join(", "))?;
                match names.len() {
                    0..=3 => Ok(()),
                    n => write!(f, " and {} more", n - 3),
                }
            }
            Self::Conflict => write!(f, "it has a conflict"),
        }
    }
}

/// GitHub's own stack, independent of which branches happen to target each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stack {
    pub number: u64,
    pub position: usize,
    pub size: usize,
}

/// Check runs and commit statuses reported for the head. A failed check
/// counts as finished. Merge requirements are assessed separately.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckCounts {
    pub total: usize,
    pub running: usize,
    pub failed: usize,
}

/// What a look at GitHub found. It is saved, and read by later versions of guichet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Facts {
    /// Older looks did not record the identity and base used by agent reports.
    pub node_id: Option<String>,
    pub base: Option<String>,
    pub repo_id: i64,
    /// The newest commit, and a time at which it was there already.
    pub head: String,
    pub head_at: Timestamp,
    pub looked_at: Timestamp,
    /// When something last changed there, according to GitHub.
    pub updated_at: Timestamp,
    /// The branch it goes into, if that isn't the default branch.
    pub onto: Option<String>,
    #[serde(default)]
    pub stack: Option<Stack>,
    /// GitHub confirmed that all earlier positions have merged.
    #[serde(default)]
    pub merged_prefix: bool,
    /// The open pull requests of that branch, whoever opened them. `None` if there are more
    /// than guichet reads, or the look was by a version that didn't ask.
    #[serde(default)]
    pub below: Option<Vec<u64>>,
    /// `None` if the look was by a version of guichet that didn't ask.
    #[serde(default)]
    pub size: Option<Size>,
    /// It has the label `release`.
    #[serde(default)]
    pub release: bool,
    /// Older snapshots have no counts.
    #[serde(default)]
    pub check_counts: Option<CheckCounts>,
    /// At least one check or review of the newest commit has ended.
    pub finished: bool,
    /// The user has approved the newest commit.
    pub approved: bool,
    /// The user still has to approve the newest commit before GitHub merges it. `None` if guichet
    /// didn't find out, because more than CI was left.
    #[serde(default)]
    pub needs_approval: Option<bool>,
    /// GitHub merges it by itself once nothing that it requires is left. `None` if GitHub didn't
    /// say, or the look was by a version that didn't ask.
    #[serde(default)]
    pub auto_merge: Option<bool>,
    /// The review bots that have a check on the newest commit, finished or not, and when
    /// it began.
    pub reviewers: BTreeMap<String, Timestamp>,
    /// What checks, reviewers and GitHub say about the newest commit.
    pub checks: Vec<Blocker>,
    pub talk: Talk,
}

/// How many lines it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub additions: u64,
    pub deletions: u64,
}

/// What was written there. Reading it takes the most requests, so it is kept for as long
/// as nothing changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Talk {
    pub read_at: Timestamp,
    pub blockers: Vec<Blocker>,
    /// The review bots that wrote something, and when they last did.
    pub reviewers: BTreeMap<String, Timestamp>,
    /// How many review threads may not be resolved yet.
    pub threads: usize,
}

/// What is known beyond the last look.
#[derive(Debug, Clone, Default)]
pub struct Around {
    /// GitHub said later that something had changed.
    pub changed: bool,
    /// Why the last look failed.
    pub error: Option<String>,
    pub claimed: bool,
    /// The review bots of its repository.
    pub reviewers: Vec<String>,
}

/// The state of a pull request, and why it isn't ready.
pub fn judge(facts: Option<&Facts>, around: &Around, now: Timestamp) -> (PullState, Vec<Blocker>) {
    let unknown = |why: &str| Blocker::Unknown(why.into());
    let mut blockers = Vec::new();
    if let Some(error) = &around.error {
        blockers.push(Blocker::Unknown(format!(
            "guichet couldn't read it: {error}"
        )));
    }
    let Some(facts) = facts else {
        if blockers.is_empty() {
            blockers.push(unknown("guichet hasn't looked at it yet"));
        }
        return (PullState::Working, blockers);
    };
    if around.changed {
        blockers.push(unknown("it changed after guichet's last look"));
    } else if facts.is_fresh() {
        blockers.push(unknown(if now < facts.settled_at() {
            "it has just changed"
        } else {
            "it had just changed when guichet looked"
        }));
    }
    if !facts.finished {
        blockers.push(unknown("no check of the newest commit has finished"));
    }
    if around.claimed && now.duration_since(facts.head_at) < CHANGING {
        blockers.push(Blocker::Changing);
    }
    blockers.extend(facts.talk.blockers.iter().cloned());
    let silent = around.reviewers.iter().filter(|r| {
        !facts
            .reviewers
            .keys()
            .any(|name| name.eq_ignore_ascii_case(r))
    });
    blockers.extend(silent.cloned().map(Blocker::Silent));
    blockers.extend(facts.checks.iter().cloned());
    // With only CI or a review left, a check can have failed since.
    let longest = match blockers.iter().all(|b| b.is_ci() || b.gave_up()) {
        true => LONGEST_WITHOUT_LOOK,
        false => LONGEST_IF_UNREADY,
    };
    if now.duration_since(facts.looked_at) > longest {
        blockers.push(unknown("guichet hasn't looked at it for a while"));
    }
    let rank = |state| match state {
        PullState::Working => 0,
        PullState::Settling => 1,
        PullState::Settled => 2,
        PullState::Ready => 3,
    };
    blockers.sort_by_key(|blocker| rank(blocker.state()));
    let state = blockers.first().map_or(PullState::Ready, Blocker::state);
    (state, blockers)
}

/// Checks are still running, and nothing else keeps it from being ready.
pub fn is_only_ci(blockers: &[Blocker]) -> bool {
    !blockers.is_empty() && blockers.iter().all(Blocker::is_ci)
}

/// Review bots that won't try again by themselves are all that keeps it from being ready.
pub fn is_only_unreviewed(blockers: &[Blocker]) -> bool {
    !blockers.is_empty() && blockers.iter().all(Blocker::gave_up)
}

/// It needs work, nobody does it, and nothing has changed for `after`.
pub fn is_stuck(
    blockers: &[Blocker],
    claimed: bool,
    updated_at: Timestamp,
    after: SignedDuration,
    now: Timestamp,
) -> bool {
    !claimed && now.duration_since(updated_at) >= after && blockers.iter().any(Blocker::needs_work)
}

/// What people call a review bot.
fn bot_name(app: &str) -> &str {
    match app {
        "coderabbitai" => "CodeRabbit",
        "cursor" => "Bugbot",
        "greptile-apps" => "Greptile",
        other => other,
    }
}

impl Facts {
    /// Nobody has to do anything once CI passes. What isn't known counts as something to do.
    pub fn merges_itself(&self) -> bool {
        self.auto_merge == Some(true) && self.needs_approval == Some(false)
    }

    /// Which review bots gave up on the newest commit, and which ones reviewed it. Only for one
    /// with [`is_only_unreviewed`], because all other bots have finished then.
    pub fn who_reviewed(&self, blockers: &[Blocker]) -> String {
        let mut gave_up: Vec<(&str, &str)> = Vec::new();
        for blocker in blockers {
            if let Blocker::GaveUp(who, why) = blocker
                && !gave_up.iter().any(|(name, _)| name == who)
            {
                gave_up.push((who, why));
            }
        }
        let others: Vec<_> = (self.reviewers.keys())
            .filter(|name| !gave_up.iter().any(|(who, _)| who == name))
            .map(|name| bot_name(name))
            .collect();
        let others = match &others[..] {
            [] => "no other bot".to_string(),
            [one] => one.to_string(),
            [first @ .., last] => format!("{} and {last}", first.join(", ")),
        };
        let mut said: Vec<_> = (gave_up.iter())
            .map(|(who, why)| match *why {
                "Review paused" => format!("{} paused", bot_name(who)),
                "Review rate limited" => format!("{} reached its limit", bot_name(who)),
                _ => format!("{} didn't finish: {why}", bot_name(who)),
            })
            .collect();
        said.push(format!("{others} reviewed this commit"));
        said.join(", ")
    }

    /// At the last look, GitHub may not have shown everything about the last change yet.
    pub fn is_fresh(&self) -> bool {
        self.looked_at < self.settled_at()
    }

    /// From then on, GitHub shows everything about the last change.
    pub fn settled_at(&self) -> Timestamp {
        (self.head_at + COMMIT_SETTLES).max(self.updated_at + CHANGE_SETTLES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    const NOW: i64 = 100_000;

    fn good() -> Facts {
        Facts {
            node_id: None,
            base: None,
            repo_id: 5,
            head: "abc".into(),
            head_at: at(NOW - 9000),
            looked_at: at(NOW - 60),
            updated_at: at(NOW - 8000),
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
            reviewers: BTreeMap::from([("Reviewer".into(), at(NOW - 8000))]),
            checks: Vec::new(),
            talk: Talk {
                read_at: at(NOW - 60),
                blockers: Vec::new(),
                reviewers: BTreeMap::new(),
                threads: 0,
            },
        }
    }

    #[test]
    fn it_says_who_reviewed() {
        let mut facts = good();
        let gave_up = |who: &str, why: &str| Blocker::GaveUp(who.into(), why.into());
        let paused = gave_up("coderabbitai", "Review paused");
        let mut said = |bots: &[&str], blockers: &[Blocker]| {
            facts.reviewers = bots.iter().map(|bot| (bot.to_string(), at(NOW))).collect();
            facts.who_reviewed(blockers)
        };
        let all = ["coderabbitai", "cursor", "greptile-apps", "other"];
        for (bots, others) in [
            (1, "no other bot"),
            (2, "Bugbot"),
            (3, "Bugbot and Greptile"),
            (4, "Bugbot, Greptile and other"),
        ] {
            assert_eq!(
                said(&all[..bots], &[paused.clone(), paused.clone()]),
                format!("CodeRabbit paused, {others} reviewed this commit")
            );
        }
        assert_eq!(
            said(&all[..2], &[gave_up("coderabbitai", "Review rate limited")]),
            "CodeRabbit reached its limit, Bugbot reviewed this commit"
        );
        // A check can fail after the look, as with only CI left.
        let mut facts = good();
        facts.checks = vec![paused];
        for (age, is_only) in [(2700, true), (2701, false)] {
            facts.looked_at = at(NOW - age);
            let (state, blockers) = judge(Some(&facts), &Around::default(), at(NOW));
            assert_eq!(is_only_unreviewed(&blockers), is_only);
            assert_ne!(state, PullState::Ready);
        }
        assert!(!is_only_unreviewed(&[]));
    }

    fn state(change: impl Fn(&mut Facts, &mut Around)) -> PullState {
        let mut facts = good();
        let mut around = Around {
            reviewers: vec!["reviewer".into()],
            ..Around::default()
        };
        change(&mut facts, &mut around);
        let (state, blockers) = judge(Some(&facts), &around, at(NOW));
        assert_eq!(state == PullState::Ready, blockers.is_empty());
        state
    }

    #[test]
    fn it_is_ready_only_if_nothing_stands_in_its_way() {
        use PullState::*;
        assert_eq!(state(|_, _| {}), Ready);
        // It was approved or claimed, and nobody changes it.
        assert_eq!(state(|f, a| (f.approved, a.claimed) = (true, true)), Ready);

        assert_eq!(judge(None, &Around::default(), at(NOW)).0, Working);
        assert_eq!(state(|f, _| f.finished = false), Working);
        assert_eq!(state(|_, a| a.changed = true), Working);
        assert_eq!(
            state(|_, a| a.error = Some("GitHub answered 500".into())),
            Working
        );
        assert_eq!(state(|f, _| f.looked_at = at(NOW - 2701)), Working);
        // A new commit, or a comment a moment ago.
        assert_eq!(state(|f, _| f.head_at = at(NOW - 300)), Working);
        assert_eq!(state(|f, _| f.updated_at = at(NOW - 100)), Working);
        let recent = |f: &mut Facts| f.head_at = at(NOW - 1700);
        assert_eq!(state(|f, _| recent(f)), Ready);
        assert_eq!(
            state(|f, a| {
                recent(f);
                a.claimed = true;
            }),
            Working
        );

        assert_eq!(state(|_, a| a.reviewers.push("silent".into())), Settling);
        let bot = || "bot".to_string();
        for blocker in [
            Blocker::Reviewing(bot()),
            Blocker::Unreviewed(bot(), "Review cancelled".into()),
            Blocker::GaveUp(bot(), "Review paused".into()),
            Blocker::Threads(1),
            Blocker::Findings(bot()),
            Blocker::Person("someone".into()),
        ] {
            assert_eq!(
                state(|f, _| f.talk.blockers.push(blocker.clone())),
                Settling
            );
            // CI doesn't matter while something is open.
            assert_eq!(
                state(|f, _| f.checks = vec![Blocker::Conflict, blocker.clone()]),
                Settling
            );
        }
        for blocker in [
            Blocker::ChecksRunning(1),
            Blocker::ChecksFailed(vec!["test".into()]),
            Blocker::Conflict,
            Blocker::Blocked("GitHub doesn't say why".into()),
        ] {
            assert_eq!(state(|f, _| f.checks.push(blocker.clone())), Settled);
        }
    }

    #[test]
    fn only_ci_is_left_if_nothing_else_is() {
        let left = |change: &dyn Fn(&mut Facts)| {
            let mut facts = good();
            facts.checks.push(Blocker::ChecksRunning(2));
            change(&mut facts);
            let (state, blockers) = judge(Some(&facts), &Around::default(), at(NOW));
            (state == PullState::Settled, is_only_ci(&blockers))
        };
        assert_eq!(left(&|_| {}), (true, true));
        assert_eq!(
            left(&|f| f.checks.push(Blocker::CheckMissing("all".into()))),
            (true, true)
        );
        for blocker in [
            Blocker::ChecksFailed(vec!["test".into()]),
            Blocker::Conflict,
            Blocker::Blocked("it has to be updated first".into()),
        ] {
            assert_eq!(left(&|f| f.checks.push(blocker.clone())), (true, false));
        }
        for blocker in [Blocker::Threads(1), Blocker::Reviewing("bot".into())] {
            assert_eq!(left(&|f| f.checks.push(blocker.clone())), (false, false));
        }
        assert_eq!(left(&|f| f.finished = false), (false, false));
        // They can have failed since.
        assert_eq!(left(&|f| f.looked_at = at(NOW - 2701)), (false, false));
        assert!(!is_only_ci(&[]));
    }

    #[test]
    fn it_is_stuck_if_it_needs_work_and_nobody_does_it() {
        let stuck = |blocker, claimed, age| {
            let hours = SignedDuration::from_hours(4);
            is_stuck(&[blocker], claimed, at(NOW - age), hours, at(NOW))
        };
        for blocker in [
            Blocker::Threads(1),
            Blocker::Findings("bot".into()),
            Blocker::ChecksFailed(vec!["test".into()]),
            Blocker::Conflict,
        ] {
            assert!(stuck(blocker.clone(), false, 14_400));
            assert!(!stuck(blocker.clone(), false, 14_399));
            assert!(!stuck(blocker, true, 99_999));
        }
        assert!(!stuck(Blocker::ChecksRunning(1), false, 99_999));
        assert!(!stuck(Blocker::Silent("bot".into()), false, 99_999));
    }

    #[test]
    fn it_says_what_is_missing() {
        let failed = |n: usize| Blocker::ChecksFailed(vec!["test".into(); n]).to_string();
        assert_eq!(failed(1), "failed: test");
        assert_eq!(failed(5), "failed: test, test, test and 2 more");
        assert_eq!(Blocker::Threads(1).to_string(), "1 open review thread");
        assert_eq!(
            Blocker::ChecksRunning(2).to_string(),
            "2 checks still running"
        );
    }
}
