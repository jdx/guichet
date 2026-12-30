//! What one confirmation is about, and carrying it out.

use crate::github::{Api, Conclusion, Host, MarkError, Pull, Why, is_commit};
use crate::journal::{Entry, Event, on_top};
use crate::view::{Details, together};
use jdx_err::{Result, ensure};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// Pull requests in one confirmation.
pub const MAX_TARGETS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Approve,
    Withdraw,
    /// Merge it when it's done.
    #[serde(rename = "when-done")]
    WhenDone,
}

/// One commit of one pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub repository: String,
    pub number: u64,
    pub commit: String,
}

impl Target {
    /// The newest commit of `pull`.
    pub fn of(repository: &str, pull: &Pull) -> Self {
        Self {
            repository: repository.to_string(),
            number: pull.number,
            commit: pull.head.sha.clone(),
        }
    }
}

/// What the owner saw of one pull request. Its files are the difference between two
/// commits, so another base can mean other files with the same newest commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shown {
    pub target: Target,
    /// The branch that it goes into, and the commit it was compared with.
    pub into: String,
    pub base: String,
    /// The same for the lowest one of its stack, which can be approved already and so
    /// have no entry of its own.
    pub stack_into: String,
    pub stack_base: String,
    /// The open pull requests that it was on top of, the lowest one first.
    pub below: Vec<Target>,
}

impl Shown {
    pub fn of(repository: &str, pull: &Pull, below: &[Pull]) -> Self {
        let lowest = below.first().unwrap_or(pull);
        Self {
            target: Target::of(repository, pull),
            into: pull.base.branch.clone(),
            base: pull.base.sha.clone(),
            stack_into: lowest.base.branch.clone(),
            stack_base: lowest.base.sha.clone(),
            below: (below.iter())
                .map(|lower| Target::of(repository, lower))
                .collect(),
        }
    }
}

impl From<&Details> for Shown {
    fn from(one: &Details) -> Self {
        Self::of(&one.target.repository, &one.pull, &one.below)
    }
}

/// What happened to one [`Target`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    #[serde(flatten)]
    pub target: Target,
    pub done: bool,
    /// Whether GitHub gave no clear answer, so that it may be done.
    pub unclear: bool,
    /// Whether GitHub has the mark, also if something else is left to do.
    #[serde(skip)]
    pub marked: bool,
    pub message: String,
}

/// What a program remembers.
pub trait Keeper {
    fn now(&self) -> Timestamp;

    /// Add an entry to the log, and wait until it is safe there.
    fn log(&self, entry: &Entry) -> impl Future<Output = Result<()>>;

    /// Everything in the log that can be read.
    fn entries(&self) -> Result<Vec<Entry>>;

    /// End the go-ahead of a pull request, if it has one. A mark on the commit in
    /// `keeps` stays. `all` is everything that is confirmed together with it. Returns
    /// whether it had one.
    fn drop_go_ahead(&self, target: &Target, keeps: Option<&str>, all: &[Target]) -> Result<bool>;
}

/// Refuse a list that can't be confirmed. `is_known` is whether a repository is one of
/// those that the program is for.
pub fn check(action: Action, targets: &[Target], is_known: impl Fn(&str) -> bool) -> Result<()> {
    ensure!(!targets.is_empty(), "nothing is selected");
    ensure!(
        targets.len() <= MAX_TARGETS,
        "at most {MAX_TARGETS} pull requests fit in one confirmation"
    );
    for (i, target) in targets.iter().enumerate() {
        ensure!(
            is_known(&target.repository) && target.number > 0 && is_commit(&target.commit),
            "the list has an invalid entry"
        );
        // An approval is about the newest commit, so there is one for each
        // pull request. Older ones can still have an approval to take back.
        ensure!(
            (targets[..i].iter()).all(|t| {
                (&t.repository, t.number) != (&target.repository, target.number)
                    || (action == Action::Withdraw && t.commit != target.commit)
            }),
            "the list has an entry twice"
        );
    }
    Ok(())
}

/// A confirmation that a passkey was accepted for.
pub struct Confirmed<'a, H, K> {
    pub api: Api<'a, H>,
    pub keeper: &'a K,
    pub action: Action,
    pub targets: &'a [Target],
    /// What the owner saw of each one, if the program knows. Whatever is different by now
    /// isn't approved.
    pub shown: Option<&'a [Shown]>,
    pub id: &'a str,
    /// The name of the passkey, and its credential id.
    pub passkey: &'a str,
    pub passkey_id: &'a str,
}

impl<H: Host, K: Keeper> Confirmed<'_, H, K> {
    /// Mark everything. Something that is on top of another one waits until that is
    /// marked. Only one confirmation can be carried out at a time, so that the log has
    /// the same order as the check runs on GitHub.
    pub async fn settle_all(&self) -> Vec<Outcome> {
        let targets = self.targets;
        let mut outcomes: Vec<Option<Outcome>> = targets.iter().map(|_| None).collect();
        // What each one still waits for. Nothing at first, because only GitHub knows.
        let mut waiting: Vec<_> = targets.iter().map(|t| (t, Vec::new())).collect();
        loop {
            let settled: Vec<_> = outcomes.iter().flatten().collect();
            let (next, mut later): (Vec<_>, Vec<_>) =
                (waiting.into_iter()).partition(|(_, lower): &(_, Vec<Target>)| {
                    lower.iter().all(|t| settled.iter().any(|o| o.target == *t))
                });
            if next.is_empty() {
                waiting = later;
                break;
            }
            let results = together(&next, async |(target, _)| {
                self.settle(target, &settled).await
            })
            .await;
            for ((target, _), result) in next.into_iter().zip(results) {
                match result {
                    Ok(outcome) => {
                        let place = targets.iter().position(|t| t == target);
                        outcomes[place.expect("it is from there")] = Some(outcome);
                    }
                    Err(lower) => later.push((target, lower)),
                }
            }
            waiting = later;
        }
        // Only if a stack changes all the time.
        for (target, _) in waiting {
            let place = targets.iter().position(|t| t == target);
            outcomes[place.expect("it is from there")] = Some(Outcome {
                target: target.clone(),
                done: false,
                unclear: false,
                marked: false,
                message: "Not sent to GitHub: its stack changed meanwhile".into(),
            });
        }
        let mut outcomes: Vec<_> = outcomes.into_iter().flatten().collect();
        if self.action == Action::Withdraw {
            // Now the log knows which ones on top were taken back too.
            for outcome in outcomes.iter_mut().filter(|outcome| outcome.marked) {
                outcome.message += &self.still_covered(&outcome.target).await;
            }
        }
        outcomes
    }

    /// Mark one commit after its confirmation. It never fails as a whole, so
    /// that the page can show what happened to each pull request.
    ///
    /// `settled` is what happened to some of the confirmation already. An `Err` means
    /// that nothing happened yet, because these have to be settled first.
    async fn settle(&self, target: &Target, settled: &[&Outcome]) -> Result<Outcome, Vec<Target>> {
        let mut ended = false;
        let mut not_ended = None;
        let valid = match self.action {
            Action::Approve => self.can_approve(target, settled).await?,
            Action::Withdraw => {
                // Neither waits for the other: the mark goes even if this fails, and this
                // is done even if GitHub can't be asked.
                match self.keeper.drop_go_ahead(target, None, self.targets) {
                    Ok(had) => ended = had,
                    Err(e) => not_ended = Some(format!("its go-ahead couldn't be ended: {e:#}")),
                }
                self.can_withdraw(target).await
            }
            Action::WhenDone => Err("a go-ahead doesn't mark anything".into()),
        };
        let log = async |event, check_run, detail: Option<&str>| {
            let entry = Entry {
                at: self.keeper.now(),
                event,
                passkey: self.passkey.to_string(),
                passkey_id: self.passkey_id.to_string(),
                confirmation: Some(self.id.to_string()),
                repository: Some(target.repository.clone()),
                number: Some(target.number),
                commit: Some(target.commit.clone()),
                on: valid.clone().unwrap_or_default(),
                check_run,
                detail: detail.map(str::to_string),
            };
            self.keeper.log(&entry).await
        };
        let (intent, event, conclusion, done) = match self.action {
            Action::Approve | Action::WhenDone => (
                Event::Approving,
                Event::Approved,
                Conclusion::Success,
                "Approved",
            ),
            Action::Withdraw => (
                Event::Withdrawing,
                Event::Withdrawn,
                Conclusion::Failure,
                "Approval withdrawn",
            ),
        };
        let refused = async |reason: String| match log(Event::Refused, None, Some(&reason)).await {
            Ok(()) => (false, reason),
            Err(e) => (false, format!("{reason}. The log failed too: {e:#}")),
        };

        let mut unclear = false;
        let (mut done, mut message) = if let Err(e) = log(intent, None, None).await {
            (false, format!("Not sent to GitHub: {e:#}"))
        } else if let Err(reason) = &valid {
            refused(format!("Not sent to GitHub: {reason}")).await
        } else {
            let marked = self.api.mark(
                &target.repository,
                &target.commit,
                conclusion,
                Why::Passkey,
                self.id,
            );
            match marked.await {
                Ok(run) => match log(event, Some(run), None).await {
                    Ok(()) => (true, done.to_string()),
                    Err(e) => (true, format!("{done}, but the log failed: {e:#}")),
                },
                Err(MarkError::Refused(e)) => {
                    refused(format!("GitHub didn't take it: {e:#}")).await
                }
                Err(MarkError::Unconfirmed(e)) => {
                    unclear = true;
                    let reason = format!(
                        "GitHub didn't confirm it, so it may or may not be there. \
                         Look at the pull request: {e:#}"
                    );
                    match log(Event::Unconfirmed, None, Some(&reason)).await {
                        Ok(()) => (false, reason),
                        Err(e) => (false, format!("{reason}. The log failed too: {e:#}")),
                    }
                }
            }
        };
        let marked = done;
        if let Some(problem) = not_ended {
            message += &format!(", but {problem}");
            done = false;
        }
        if ended && !done {
            message += ". Its go-ahead is over all the same";
        }
        if (done || unclear) && self.action == Action::Approve {
            // The approval takes its place. If it may be there, nothing else may take it back.
            if let Err(e) = (self.keeper).drop_go_ahead(target, Some(&target.commit), self.targets)
            {
                message += &format!(", but its go-ahead couldn't be ended: {e:#}");
            }
        }
        Ok(Outcome {
            target: target.clone(),
            done,
            unclear,
            marked,
            message,
        })
    }

    /// Ask GitHub again right before marking. Returns the open pull requests below,
    /// which an approval covers too. See [`Self::settle`] for the outer `Err`.
    async fn can_approve(
        &self,
        target: &Target,
        settled: &[&Outcome],
    ) -> Result<Result<Vec<u64>, String>, Vec<Target>> {
        let below = match self.newest(target).await {
            Ok(below) => below,
            Err(reason) => return Ok(Err(reason)),
        };
        let (confirmed, others): (Vec<_>, Vec<_>) = (below.iter())
            .map(|lower| Target::of(&target.repository, lower))
            .partition(|lower| self.targets.contains(lower));
        for lower in others {
            match self.is_approved(&lower).await {
                Ok(true) => {}
                Ok(false) => {
                    return Ok(Err(format!(
                        "it is on top of #{}, which isn't approved. Approve them together",
                        lower.number
                    )));
                }
                Err(e) => return Ok(Err(e)),
            }
        }
        for lower in &confirmed {
            match settled.iter().find(|outcome| outcome.target == *lower) {
                None => return Err(confirmed),
                Some(outcome) if outcome.done => {}
                Some(_) => {
                    return Ok(Err(format!(
                        "it is on top of #{}, whose approval didn't work",
                        lower.number
                    )));
                }
            }
        }
        Ok(Ok(below.iter().map(|lower| lower.number).collect()))
    }

    /// Whether this is the newest commit of a pull request that can be approved, and
    /// still what the owner saw. Returns those below it.
    async fn newest(&self, target: &Target) -> Result<Vec<Pull>, String> {
        let pull = (self.api.pull(&target.repository, target.number).await)
            .map_err(|e| format!("{e:#}"))?;
        if let Some(problem) = pull.problem() {
            return Err(problem);
        }
        if pull.head.sha != target.commit {
            return Err(format!("it has a new commit, {}", &pull.head.sha[..10]));
        }
        let below =
            (self.api.below(&target.repository, &pull).await).map_err(|e| format!("{e:#}"))?;
        if let Some(shown) = self.shown {
            let now = Shown::of(&target.repository, &pull, &below);
            match shown.iter().find(|shown| shown.target == *target) {
                None => return Err("it wasn't on the page".into()),
                Some(shown) if shown.into != now.into || shown.base != now.base => {
                    return Err("what it goes into has changed, and its files with it".into());
                }
                Some(shown) if shown.below != now.below => {
                    return Err("what it is on top of has changed".into());
                }
                Some(shown)
                    if shown.stack_into != now.stack_into || shown.stack_base != now.stack_base =>
                {
                    return Err("what its stack goes into has changed".into());
                }
                Some(_) => {}
            }
        }
        Ok(below)
    }

    /// Taking an approval back can only block a merge. An older commit can become
    /// the newest one again, so the commit doesn't matter here.
    async fn can_withdraw(&self, target: &Target) -> Result<Vec<u64>, String> {
        let pull = (self.api.pull(&target.repository, target.number).await)
            .map_err(|e| format!("{e:#}"))?;
        if pull.merged_at.is_some() || pull.state != "open" {
            return Err("it is already merged or closed".into());
        }
        Ok(Vec::new())
    }

    /// What to say about other approvals that count for the changes of `target` too.
    /// Someone can have given them after the page was made. That is no reason to
    /// refuse, because it is still better to take this one back.
    async fn still_covered(&self, target: &Target) -> String {
        let above = match self.keeper.entries() {
            Ok(entries) => on_top(&entries, &target.repository, target.number),
            Err(e) => return format!(", but approvals on top of it aren't known: {e:#}"),
        };
        let mut left = Vec::new();
        for number in above.into_keys() {
            // Of a closed one, it can't be taken back here.
            let pull = self.api.pull(&target.repository, number).await;
            if pull.map_or(true, |pull| pull.state == "open") {
                left.push(format!("#{number}"));
            }
        }
        if left.is_empty() {
            return String::new();
        }
        format!(
            ", but approvals on top of it still cover its changes. Withdraw these too: {}",
            left.join(", ")
        )
    }

    async fn is_approved(&self, target: &Target) -> Result<bool, String> {
        (self.api.checks(&target.repository, &target.commit).await)
            .map(|checks| checks.mark == Some(Conclusion::Success))
            .map_err(|e| format!("{e:#}"))
    }
}

#[cfg(test)]
mod tests;
