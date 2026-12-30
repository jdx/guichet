//! What the log of approvals says. Each program keeps its own, and only ever adds to it.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The approved commits of each pull request.
pub type Approved = HashMap<(String, u64), BTreeSet<String>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Event {
    /// Written before anything is sent to GitHub.
    Approving,
    Approved,
    Withdrawing,
    Withdrawn,
    /// Nothing was changed on GitHub.
    Refused,
    /// GitHub may or may not have taken it.
    Unconfirmed,
    /// The owner said "merge it when it's done". That marks nothing by itself.
    GoAhead,
    /// A go-ahead doesn't cover the pull request anymore. The detail says why.
    Asked,
    /// A go-ahead is over, because the pull request was closed or merged without it.
    Ended,
    /// GitHub merged it because of a go-ahead. The detail is what came too late to stop it.
    Merged,
    PasskeyAdded,
    PasskeyRemoved,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub at: Timestamp,
    pub event: Event,
    /// The name of the passkey, and its credential id.
    pub passkey: String,
    pub passkey_id: String,
    /// The same for everything that one confirmation covered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The pull requests that this one is on top of. Its commit contains theirs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_run: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The commits of each pull request that have an approval, or may have one.
///
/// An approval stays on its commit when a newer one arrives, and counts again if
/// the commit comes back.
///
/// The entries of one commit are in the order in which GitHub got the marks,
/// because only one confirmation is carried out at a time.
pub fn approved(entries: &[Entry]) -> Approved {
    #[derive(Default)]
    struct State {
        marked: bool,
        /// Confirmations that started to approve, without a result so far.
        open: BTreeSet<Option<String>>,
        /// Those that started to withdraw. An unclear answer to that doesn't approve.
        closing: BTreeSet<Option<String>>,
    }
    let mut commits: BTreeMap<(String, u64, String), State> = BTreeMap::new();
    for entry in entries.iter().cloned() {
        let (Some(repository), Some(number), Some(commit)) =
            (entry.repository, entry.number, entry.commit)
        else {
            continue;
        };
        let state = commits.entry((repository, number, commit)).or_default();
        match entry.event {
            Event::Approving => {
                state.open.insert(entry.confirmation);
            }
            Event::Withdrawing => {
                state.closing.insert(entry.confirmation);
            }
            Event::Unconfirmed if state.closing.contains(&entry.confirmation) => {}
            Event::Approved | Event::Unconfirmed => {
                state.marked = true;
                state.open.remove(&entry.confirmation);
            }
            // Says nothing about what other confirmations did.
            Event::Refused => {
                state.open.remove(&entry.confirmation);
            }
            Event::Withdrawn => *state = State::default(),
            Event::GoAhead | Event::Asked | Event::Ended | Event::Merged => {}
            Event::PasskeyAdded | Event::PasskeyRemoved => {}
        }
    }
    let mut approved = Approved::new();
    for ((repository, number, commit), state) in commits {
        if state.marked || !state.open.is_empty() {
            approved
                .entry((repository, number))
                .or_default()
                .insert(commit);
        }
    }
    approved
}

/// The commits that were approved while they were on top of `number`, by pull
/// request, and still have an approval. It counts for the changes of `number` too.
pub fn on_top(entries: &[Entry], repository: &str, number: u64) -> BTreeMap<u64, BTreeSet<String>> {
    let approved = approved(entries);
    let mut found: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for entry in entries.iter().cloned() {
        let (Some(upper), Some(commit)) = (entry.number, entry.commit) else {
            continue;
        };
        if entry.repository.as_deref() == Some(repository)
            && entry.on.contains(&number)
            && (approved.get(&(repository.to_string(), upper))).is_some_and(|c| c.contains(&commit))
        {
            found.entry(upper).or_default().insert(commit);
        }
    }
    found
}

/// Why the go-ahead that was given with `confirmation` is over, even if it couldn't be
/// changed itself: the owner approved or withdrew anything of this pull request after it,
/// or has to look at it. One that isn't in the log doesn't count either. `entries` are
/// those of the pull request.
pub fn over(entries: &[Entry], confirmation: &str) -> Vec<String> {
    let mut given = false;
    let mut reasons: Vec<String> = Vec::new();
    for entry in entries {
        let own = entry.confirmation.as_deref() == Some(confirmation);
        let reason = match entry.event {
            Event::GoAhead if own => {
                given = true;
                // What came before it doesn't matter.
                reasons.clear();
                continue;
            }
            Event::Asked if own => (entry.detail.clone()).unwrap_or("you had to look at it".into()),
            Event::Approved | Event::Unconfirmed | Event::Withdrawing if !own => {
                "you approved or withdrew it after the go-ahead".into()
            }
            _ => continue,
        };
        if !reasons.contains(&reason) {
            reasons.push(reason);
        }
    }
    if !given {
        return vec!["the log doesn't have it".into()];
    }
    reasons
}
