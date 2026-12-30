//! The go-aheads for "merge it when it's done" that aren't over yet: giving one, ending
//! one, and what a program has to remember about it.

use crate::desk::{Keeper, Outcome, Shown, Target};
use crate::done::{GoAhead, Rules, Verdict, excused, judge};
use crate::github::{Api, Host};
use crate::journal::{Entry, Event, approved};
use crate::look::{Before, look};
use jdx_err::{Result, bail, ensure, err};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub repository: String,
    pub number: u64,
    pub go: GoAhead,
    /// The name of the passkey, and its credential id.
    pub passkey: String,
    pub passkey_id: String,
    pub confirmation: String,
    /// Why the owner has to look again. If there is anything in here, it is over, even
    /// if the reason is gone.
    #[serde(default)]
    pub asks: Vec<String>,
    /// The commit that has a mark because of this, or may have one. If GitHub doesn't
    /// merge it soon, the mark has to be taken back.
    #[serde(default)]
    pub marked: Option<String>,
    /// GitHub took the mark back, but it isn't known whether it had merged before that.
    #[serde(default)]
    pub taken_back: bool,
    /// It was withdrawn or replaced, and only the mark is left to take back.
    #[serde(default)]
    pub over: bool,
}

/// What is known about a go-ahead from looking at it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Known {
    pub confirmation: String,
    pub before: Option<Before>,
    pub waits: Vec<String>,
    /// When the last look worked.
    pub looked_at: Option<Timestamp>,
    pub failing_since: Option<Timestamp>,
    /// Why the owner has to look, also if that couldn't be saved.
    pub asked: Vec<String>,
    /// Whether the log has that.
    pub logged: bool,
}

/// What a program that keeps go-aheads can do. The go-aheads are changed only by someone
/// who has the [`turn`](Memory::turn).
pub trait Memory: Keeper {
    /// Nothing else is marked, withdrawn or given while this exists.
    type Turn<'a>
    where
        Self: 'a;

    fn turn(&self) -> impl Future<Output = Self::Turn<'_>>;

    /// The rules for a repository, if this is on for it.
    fn rules(&self, repository: &str) -> Option<Rules>;

    /// Whether a passkey can still be used.
    fn has_passkey(&self, id: &str) -> Result<bool>;

    fn get(&self, repository: &str, number: u64) -> Result<Option<Pending>>;

    /// Replaces an earlier one for the same pull request.
    fn save(&self, pending: &Pending) -> Result<()>;

    fn remove(&self, repository: &str, number: u64) -> Result<()>;

    /// What the log has about one pull request.
    fn entries_of(&self, repository: &str, number: u64) -> Result<Vec<Entry>> {
        let mut entries = self.entries()?;
        entries.retain(|entry| {
            entry.repository.as_deref() == Some(repository) && entry.number == Some(number)
        });
        Ok(entries)
    }

    fn progress(&self) -> &Progress;

    /// What is known about exactly this go-ahead.
    fn known(&self, pending: &Pending) -> Known {
        self.progress().of(pending).unwrap_or_default()
    }

    fn remember(&self, pending: &Pending, known: Known) {
        self.progress().set(pending, known);
    }

    /// Tell whoever runs the program about a problem that nothing waits for. It is already
    /// remembered, so a program that can't print anything has nothing to do.
    fn report(&self, _pending: &Pending, _problem: &str) {}

    /// Wait between two looks at a pull request that was just marked.
    fn pause(&self) -> impl Future<Output = ()>;

    /// How long GitHub gets to merge after a mark.
    fn to_merge(&self) -> Duration;

    /// The time since some moment, by a clock that nobody sets.
    fn elapsed(&self) -> Duration;

    /// Do something that may not take longer. `None` if it wasn't done by then.
    fn within<T>(
        &self,
        limit: Duration,
        work: impl Future<Output = T>,
    ) -> impl Future<Output = Option<T>>;
}

/// What a running program knows, also if it can't be saved.
#[derive(Default)]
pub struct Progress {
    known: Mutex<HashMap<(String, u64), Known>>,
    /// How often the go-ahead of a pull request was ended here, also if the log couldn't
    /// be written. A restart forgets the open confirmations too.
    ended: Mutex<HashMap<(String, u64), usize>>,
}

fn key(pending: &Pending) -> (String, u64) {
    (pending.repository.clone(), pending.number)
}

impl Progress {
    pub fn of(&self, pending: &Pending) -> Option<Known> {
        let all = self.known.lock().unwrap_or_else(|e| e.into_inner());
        (all.get(&key(pending)))
            .filter(|known| known.confirmation == pending.confirmation)
            .cloned()
    }

    pub fn set(&self, pending: &Pending, known: Known) {
        let mut all = self.known.lock().unwrap_or_else(|e| e.into_inner());
        all.insert(key(pending), known);
    }

    /// Forget those that are over. `pending` is all of them.
    pub fn keep_only(&self, pending: &[Result<Pending>]) {
        // One that can't be read now may be readable again later.
        if pending.iter().any(|one| one.is_err()) {
            return;
        }
        let left: Vec<_> = pending.iter().flatten().map(key).collect();
        let mut all = self.known.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|key, _| left.contains(key));
    }
}

/// How much was decided about a pull request. An approval, a withdrawal or another
/// go-ahead adds to it.
pub fn decided(memory: &impl Memory, target: &Target) -> Result<usize> {
    let entries = memory.entries_of(&target.repository, target.number)?;
    let ended = (memory.progress().ended.lock()).unwrap_or_else(|e| e.into_inner());
    let key = (target.repository.clone(), target.number);
    Ok(ended.get(&key).copied().unwrap_or_default() + entries.len())
}

/// What a go-ahead for `target` would be, and what it excuses. The owner has to know that
/// before the passkey. Whatever comes later isn't covered. `shown` is what the page showed, if
/// the program knows.
pub async fn go_ahead<H: Host>(
    api: Api<'_, H>,
    memory: &impl Memory,
    target: &Target,
    shown: Option<&Shown>,
) -> Result<(GoAhead, Vec<String>)> {
    let Target {
        repository, number, ..
    } = target;
    let rules = (memory.rules(repository))
        .ok_or_else(|| err!("\"merge when it's done\" isn't on for {repository}"))?;
    let now = memory.now();
    let look = look(api, repository, *number, &rules.owner, None, now).await?;
    let seen = look.seen;
    ensure!(
        seen.commit == target.commit,
        "it has a new commit. Load the page again"
    );
    ensure!(
        shown.is_none_or(|shown| *shown == Shown::of(repository, &look.pull, &[])),
        "what it goes into has changed, and its files with it. Load the page again"
    );
    let go = GoAhead::new(&seen);
    // Nothing has changed since, so these are about the pull request itself.
    if let Verdict::Ask(reasons) = judge(&go, &seen, &rules) {
        bail!("it can't be merged later: {}", reasons.join(", "));
    }
    Ok((go, excused(&seen, &rules)))
}

/// Remember a go-ahead that a passkey confirmed. This marks nothing on GitHub. The caller
/// has the turn.
pub async fn give(
    memory: &impl Memory,
    target: &Target,
    go: GoAhead,
    id: &str,
    passkey: &str,
    passkey_id: &str,
) -> Outcome {
    let Target {
        repository, number, ..
    } = target;
    let mut pending = Pending {
        repository: repository.clone(),
        number: *number,
        go,
        passkey: passkey.to_string(),
        passkey_id: passkey_id.to_string(),
        confirmation: id.to_string(),
        asks: Vec::new(),
        marked: None,
        taken_back: false,
        over: false,
    };
    let entry = Entry {
        at: memory.now(),
        event: Event::GoAhead,
        passkey: passkey.to_string(),
        passkey_id: passkey_id.to_string(),
        confirmation: Some(id.to_string()),
        repository: Some(repository.clone()),
        number: Some(*number),
        commit: Some(target.commit.clone()),
        on: Vec::new(),
        check_run: None,
        detail: None,
    };
    let keep = async {
        // An earlier one can still have a mark to take back.
        let earlier = memory.get(repository, *number)?;
        pending.marked = earlier.and_then(|earlier| earlier.marked);
        // Without the log, it doesn't count.
        memory.log(&entry).await?;
        memory.save(&pending)
    };
    let (done, message) = match keep.await {
        Ok(()) => (true, "Go-ahead given".to_string()),
        Err(e) => (false, format!("The go-ahead wasn't saved: {e:#}")),
    };
    // It can fail after it is in place.
    let saved = memory.get(repository, *number);
    let unclear = !done && !saved.is_ok_and(|saved| saved.is_none_or(|p| p.confirmation != id));
    let message = if unclear {
        format!("{message}. It may count all the same. Withdraw it to be sure")
    } else {
        message
    };
    Outcome {
        target: target.clone(),
        done,
        unclear,
        marked: false,
        message,
    }
}

/// What [`Keeper::drop_go_ahead`] does. A mark that it left is taken back by the next look.
/// The caller has the turn.
pub fn drop_go_ahead(
    memory: &impl Memory,
    target: &Target,
    keeps: Option<&str>,
    all: &[Target],
) -> Result<bool> {
    let key = (target.repository.clone(), target.number);
    let progress = memory.progress();
    let mut ended = progress.ended.lock().unwrap_or_else(|e| e.into_inner());
    *ended.entry(key.clone()).or_default() += 1;
    drop(ended);
    let pending = memory.get(&target.repository, target.number);
    // One that can't be read is one too.
    let had = !matches!(pending, Ok(None));
    let pending = match pending {
        Ok(pending) => pending,
        // It can't be carried out, but only it knows about a mark that it left. So it
        // stays if the log has an approval that isn't dealt with here.
        Err(e) => {
            let approved = approved(&memory.entries()?).remove(&key);
            let here = |commit: &String| {
                (all.iter())
                    .any(|t| (&t.repository, t.number) == (&key.0, key.1) && t.commit == *commit)
            };
            if !approved.unwrap_or_default().iter().all(here) {
                return Err(e.wrap_err(
                    "another commit still has an approval. Load the page again and withdraw all of them",
                ));
            }
            None
        }
    };
    match pending {
        Some(mut pending) if pending.marked.as_deref().is_some_and(|c| Some(c) != keeps) => {
            pending.over = true;
            memory.save(&pending)?;
        }
        _ => memory.remove(&target.repository, target.number)?,
    }
    Ok(had)
}
