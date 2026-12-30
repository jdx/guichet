//! Confirming with a passkey, and what happens then.
//!
//! A challenge is bound to the exact list it was made for. It works once, for
//! two minutes, and only as long as the program runs.

use crate::config::Config;
use crate::github::{Conclusion, GitHub, MarkError, Pull, Why, is_commit};
use crate::journal::{self, Entry, Event};
use crate::later::Progress;
use crate::look::look;
use crate::passkeys::{Invitation, Named, Passkeys};
use crate::pending::{self, Pending};
use crate::{Clock, files, parallel};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use guichet_approval::done::{GoAhead, Verdict, excused, judge};
use guichet_approval::*;
use jdx_err::{Result, WrapErr, bail, ensure, err};
use jiff::{SignedDuration, Timestamp};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

const CHALLENGE_TIME: SignedDuration = SignedDuration::from_secs(CHALLENGE_SECONDS as i64);
/// Pull requests in one confirmation.
pub const MAX_TARGETS: usize = 50;
/// Challenges waiting at the same time.
const MAX_WAITING: usize = 1000;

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

/// What happened to one [`Target`].
#[derive(Debug, Serialize)]
pub struct Outcome {
    #[serde(flatten)]
    pub target: Target,
    pub done: bool,
    /// Whether GitHub gave no clear answer, so that it may be done.
    pub unclear: bool,
    /// Whether GitHub has the mark, also if something else is left to do.
    #[serde(skip)]
    marked: bool,
    pub message: String,
}

pub struct Desk {
    pub config: Config,
    pub github: GitHub,
    pub passkeys: Passkeys,
    webauthn: Webauthn,
    pub clock: Clock,
    /// When the program started.
    pub started: Timestamp,
    /// What is known about the go-aheads.
    pub progress: Progress,
    /// Between two looks at a pull request that was just marked.
    pub pace: Duration,
    /// How long GitHub gets to merge after a mark.
    pub to_merge: Duration,
    confirmations: Waiting<Confirmation>,
    registrations: Waiting<Registration>,
    /// Held while a confirmation is carried out, so that the log has the same
    /// order as the check runs on GitHub.
    one_at_a_time: Mutex<()>,
    /// How often the go-ahead of a pull request was ended here, also if the log couldn't
    /// be written. A restart forgets the open confirmations too.
    ended: Mutex<HashMap<(String, u64), usize>>,
    /// Confirmations that asked for their turn so far.
    #[cfg(test)]
    pub asked_for_turn: std::sync::atomic::AtomicUsize,
}

struct Confirmation {
    action: Action,
    targets: Vec<Target>,
    /// What was there when the challenge was made, for [`Action::WhenDone`]. Whatever
    /// comes later isn't covered, also if it comes before the passkey. The number is how
    /// much was decided about the pull request until then.
    go: Option<(GoAhead, usize)>,
    challenge: PasskeyAuthentication,
}

/// A challenge for the passkey.
pub struct Started {
    pub id: String,
    pub options: RequestChallengeResponse,
    /// What a go-ahead excuses. The page shows it before it asks for the passkey.
    pub covers: Vec<String>,
}

struct Registration {
    invitation: Invitation,
    user: Uuid,
    challenge: PasskeyRegistration,
}

impl Desk {
    pub fn new(config: Config, key_pem: &[u8], clock: Clock) -> Result<Self> {
        let webauthn = relying_party(&config.url)?;
        Ok(Self {
            github: GitHub::new(&config, key_pem, clock.clone())?,
            passkeys: Passkeys::new(&config.dir, clock.clone()),
            webauthn,
            started: clock(),
            clock,
            progress: Progress::default(),
            pace: Duration::from_secs(1),
            to_merge: crate::later::TO_MERGE,
            confirmations: Waiting::default(),
            registrations: Waiting::default(),
            one_at_a_time: Mutex::default(),
            ended: Mutex::default(),
            #[cfg(test)]
            asked_for_turn: Default::default(),
            config,
        })
    }

    /// Make a challenge for exactly these commits.
    pub fn start(&self, action: Action, targets: Vec<Target>) -> Result<Started> {
        ensure!(!targets.is_empty(), "nothing is selected");
        ensure!(
            targets.len() <= MAX_TARGETS,
            "at most {MAX_TARGETS} pull requests fit in one confirmation"
        );
        for (i, target) in targets.iter().enumerate() {
            ensure!(
                self.config.repository(&target.repository) == Some(&target.repository)
                    && target.number > 0
                    && is_commit(&target.commit),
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
        let passkeys = self.passkeys.load()?.passkeys;
        ensure!(!passkeys.is_empty(), "no passkey was added yet");
        let passkeys: Vec<_> = passkeys.into_iter().map(|p| p.passkey).collect();
        let (go, covers) = match (action, targets.as_slice()) {
            (Action::WhenDone, [target]) => {
                let decided = self.decided(target)?;
                let (go, covers) = self.go_ahead(target)?;
                (Some((go, decided)), covers)
            }
            (Action::WhenDone, _) => bail!("a go-ahead is for one pull request at a time"),
            _ => (None, Vec::new()),
        };
        let (options, challenge) = self.webauthn.start_passkey_authentication(&passkeys)?;
        let confirmation = Confirmation {
            action,
            targets,
            go,
            challenge,
        };
        let id = (self.confirmations).add(confirmation, (self.clock)())?;
        Ok(Started {
            id,
            options,
            covers,
        })
    }

    /// How much was decided about a pull request. An approval, a withdrawal or another
    /// go-ahead adds to it.
    fn decided(&self, target: &Target) -> Result<usize> {
        let entries = journal::read(&self.config.dir)?;
        let ended = self.ended.lock().unwrap_or_else(|e| e.into_inner());
        let key = (target.repository.clone(), target.number);
        let ended = ended.get(&key).copied().unwrap_or_default();
        Ok(ended
            + (entries.iter().flatten())
                .filter(|entry| {
                    entry.repository.as_ref() == Some(&target.repository)
                        && entry.number == Some(target.number)
                })
                .count())
    }

    /// What a go-ahead for `target` would be, and what it excuses.
    fn go_ahead(&self, target: &Target) -> Result<(GoAhead, Vec<String>)> {
        let Target {
            repository, number, ..
        } = target;
        let rules = (self.config.rules(repository))
            .ok_or_else(|| err!("\"merge when it's done\" isn't on for {repository}"))?;
        let now = (self.clock)();
        let seen = look(&self.github, repository, *number, &rules.owner, None, now)?.seen;
        ensure!(
            seen.commit == target.commit,
            "it has a new commit. Load the page again"
        );
        let go = GoAhead::new(&seen);
        // Nothing has changed since, so these are about the pull request itself.
        if let Verdict::Ask(reasons) = judge(&go, &seen, &rules) {
            bail!("it can't be merged later: {}", reasons.join(", "));
        }
        Ok((go, excused(&seen, &rules)))
    }

    /// Check the passkey and mark every commit that is still the newest one.
    ///
    /// `shown` is the list as the page has it. It has to be the one that the
    /// challenge was made for.
    pub fn finish(
        &self,
        id: &str,
        shown: &[Target],
        credential: &PublicKeyCredential,
    ) -> Result<Vec<Outcome>> {
        // Gone from here on, whatever happens next.
        let Confirmation {
            action,
            targets,
            go,
            challenge,
        } = (self.confirmations)
            .take(id, (self.clock)())
            .ok_or_else(|| err!("the confirmation has expired or was used. Nothing was changed"))?;
        ensure!(
            shown == targets,
            "the list isn't the one that was confirmed. Nothing was changed"
        );
        let result = verify(&self.webauthn, credential, &challenge)?;
        // The passkey may be removed while this waits for its turn.
        let _turn = self.turn();
        let passkey = (self.passkeys)
            .used(&result)
            .wrap_err("nothing was changed")?;
        match (go, targets.as_slice()) {
            (Some((go, decided)), [target]) => {
                ensure!(
                    self.decided(target)? == decided,
                    "something else was decided about it meanwhile. Load the page again. \
                     Nothing was changed"
                );
                Ok(vec![self.keep(target, go, id, &passkey)])
            }
            _ => Ok(self.settle_all(action, &targets, id, &passkey)),
        }
    }

    /// Remember a go-ahead. This marks nothing on GitHub.
    fn keep(&self, target: &Target, go: GoAhead, id: &str, by: &Named) -> Outcome {
        let mut pending = Pending {
            repository: target.repository.clone(),
            number: target.number,
            go,
            passkey: by.name.clone(),
            passkey_id: by.id(),
            confirmation: id.to_string(),
            asks: Vec::new(),
            marked: None,
            taken_back: false,
            over: false,
        };
        let entry = Entry {
            at: (self.clock)(),
            event: Event::GoAhead,
            passkey: by.name.clone(),
            passkey_id: by.id(),
            confirmation: Some(id.to_string()),
            repository: Some(target.repository.clone()),
            number: Some(target.number),
            commit: Some(target.commit.clone()),
            on: Vec::new(),
            check_run: None,
            detail: None,
        };
        let mut keep = || {
            let _lock = files::lock(&self.config.dir)?;
            // An earlier one can still have a mark to take back.
            let earlier = pending::get(&self.config.dir, &target.repository, target.number)?;
            pending.marked = earlier.and_then(|earlier| earlier.marked);
            // Without the log, it doesn't count.
            journal::append(&self.config.dir, &entry)?;
            pending::save(&self.config.dir, &pending)
        };
        let (done, message) = match keep() {
            Ok(()) => (true, "Go-ahead given".to_string()),
            Err(e) => (false, format!("The go-ahead wasn't saved: {e:#}")),
        };
        // It can fail after the file is in place.
        let saved = pending::get(&self.config.dir, &target.repository, target.number);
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

    /// End the go-ahead of a pull request, if it has one. A mark that it left is taken
    /// back by the next look, unless it is on the commit in `keeps`. `all` is everything
    /// that is confirmed together with it.
    fn drop_go_ahead(&self, target: &Target, keeps: Option<&str>, all: &[Target]) -> Result<()> {
        let key = (target.repository.clone(), target.number);
        let mut ended = self.ended.lock().unwrap_or_else(|e| e.into_inner());
        *ended.entry(key).or_default() += 1;
        drop(ended);
        let dir = &self.config.dir;
        let _lock = files::lock(dir)?;
        let pending = match pending::get(dir, &target.repository, target.number) {
            Ok(pending) => pending,
            // It can't be carried out, but only it knows about a mark that it left. So it
            // stays if the log has an approval that isn't dealt with here.
            Err(e) => {
                let key = (target.repository.clone(), target.number);
                let approved = journal::approved(dir)?.remove(&key).unwrap_or_default();
                let here = |commit: &String| {
                    (all.iter()).any(|t| {
                        (&t.repository, t.number) == (&key.0, key.1) && t.commit == *commit
                    })
                };
                if !approved.iter().all(here) {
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
                pending::save(dir, &pending)
            }
            _ => pending::remove(dir, &target.repository, target.number),
        }
    }

    /// Mark everything in one confirmation. Something that is on top of another one
    /// waits until that is marked.
    fn settle_all(&self, action: Action, targets: &[Target], id: &str, by: &Named) -> Vec<Outcome> {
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
            let results = parallel(&next, |(target, _)| {
                self.settle(action, target, targets, &settled, id, by)
            });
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
        if action == Action::Withdraw {
            // Now the log knows which ones on top were taken back too.
            for outcome in outcomes.iter_mut().filter(|outcome| outcome.marked) {
                outcome.message += &self.still_covered(&outcome.target);
            }
        }
        outcomes
    }

    pub fn turn(&self) -> MutexGuard<'_, ()> {
        #[cfg(test)]
        (self.asked_for_turn).fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        (self.one_at_a_time.lock()).unwrap_or_else(|e| e.into_inner())
    }

    /// Mark one commit after its confirmation. It never fails as a whole, so
    /// that the page can show what happened to each pull request.
    ///
    /// `all` is everything in the same confirmation, and `settled` what happened to
    /// some of it already. An `Err` means that nothing happened yet, because these
    /// have to be settled first.
    fn settle(
        &self,
        action: Action,
        target: &Target,
        all: &[Target],
        settled: &[&Outcome],
        id: &str,
        by: &Named,
    ) -> Result<Outcome, Vec<Target>> {
        // What can't be read is one too.
        let saved = pending::get(&self.config.dir, &target.repository, target.number);
        let mut ended = false;
        let mut not_ended = None;
        let valid = match action {
            Action::Approve => self.can_approve(target, all, settled)?,
            Action::Withdraw => {
                // Neither waits for the other: the mark goes even if this fails, and this
                // is done even if GitHub can't be asked.
                match self.drop_go_ahead(target, None, all) {
                    Ok(()) => ended = !matches!(saved, Ok(None)),
                    Err(e) => not_ended = Some(format!("its go-ahead couldn't be ended: {e:#}")),
                }
                self.can_withdraw(target)
            }
            Action::WhenDone => Err("a go-ahead doesn't mark anything".into()),
        };
        let log = |event, check_run, detail: Option<&str>| {
            let _lock = files::lock(&self.config.dir)?;
            let entry = Entry {
                at: (self.clock)(),
                event,
                passkey: by.name.clone(),
                passkey_id: by.id(),
                confirmation: Some(id.to_string()),
                repository: Some(target.repository.clone()),
                number: Some(target.number),
                commit: Some(target.commit.clone()),
                on: valid.clone().unwrap_or_default(),
                check_run,
                detail: detail.map(str::to_string),
            };
            journal::append(&self.config.dir, &entry)
        };
        let (intent, event, conclusion, done) = match action {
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
        let refused = |reason: String| match log(Event::Refused, None, Some(&reason)) {
            Ok(()) => (false, reason),
            Err(e) => (false, format!("{reason}. The log failed too: {e:#}")),
        };

        let mut unclear = false;
        let (done, message) = if let Err(e) = log(intent, None, None) {
            (false, format!("Not sent to GitHub: {e:#}"))
        } else if let Err(reason) = &valid {
            refused(format!("Not sent to GitHub: {reason}"))
        } else {
            match (self.github).mark(
                &target.repository,
                &target.commit,
                conclusion,
                Why::Passkey,
                id,
            ) {
                Ok(run) => match log(event, Some(run), None) {
                    Ok(()) => (true, done.to_string()),
                    Err(e) => (true, format!("{done}, but the log failed: {e:#}")),
                },
                Err(MarkError::Refused(e)) => refused(format!("GitHub didn't take it: {e:#}")),
                Err(MarkError::Unconfirmed(e)) => {
                    unclear = true;
                    let reason = format!(
                        "GitHub didn't confirm it, so it may or may not be there. \
                         Look at the pull request: {e:#}"
                    );
                    let logged = log(Event::Unconfirmed, None, Some(&reason));
                    match logged {
                        Ok(()) => (false, reason),
                        Err(e) => (false, format!("{reason}. The log failed too: {e:#}")),
                    }
                }
            }
        };
        let marked = done;
        let (mut done, mut message) = (done, message);
        if let Some(problem) = not_ended {
            message += &format!(", but {problem}");
            done = false;
        }
        if ended && !done {
            message += ". Its go-ahead is over all the same";
        }
        if (done || unclear) && action == Action::Approve {
            // The approval takes its place. If it may be there, nothing else may take it back.
            if let Err(e) = self.drop_go_ahead(target, Some(&target.commit), all) {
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
    /// which an approval covers too. See [`Desk::settle`] for the outer `Err`.
    fn can_approve(
        &self,
        target: &Target,
        all: &[Target],
        settled: &[&Outcome],
    ) -> Result<Result<Vec<u64>, String>, Vec<Target>> {
        let below = match self.newest(target) {
            Ok(below) => below,
            Err(reason) => return Ok(Err(reason)),
        };
        let (confirmed, others): (Vec<_>, Vec<_>) = (below.iter())
            .map(|lower| Target::of(&target.repository, lower))
            .partition(|lower| all.contains(lower));
        for lower in others {
            match self.is_approved(&lower) {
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

    /// Whether this is the newest commit of a pull request that can be approved.
    /// Returns those below it.
    fn newest(&self, target: &Target) -> Result<Vec<Pull>, String> {
        let pull = (self.github)
            .pull(&target.repository, target.number)
            .map_err(|e| format!("{e:#}"))?;
        if let Some(problem) = pull.problem() {
            return Err(problem);
        }
        if pull.head.sha != target.commit {
            return Err(format!("it has a new commit, {}", &pull.head.sha[..10]));
        }
        (self.github.below(&target.repository, &pull)).map_err(|e| format!("{e:#}"))
    }

    /// Taking an approval back can only block a merge. An older commit can become
    /// the newest one again, so the commit doesn't matter here.
    fn can_withdraw(&self, target: &Target) -> Result<Vec<u64>, String> {
        let pull = (self.github)
            .pull(&target.repository, target.number)
            .map_err(|e| format!("{e:#}"))?;
        if pull.merged_at.is_some() || pull.state != "open" {
            return Err("it is already merged or closed".into());
        }
        Ok(Vec::new())
    }

    /// What to say about other approvals that count for the changes of `target` too.
    /// Someone can have given them after the page was made. That is no reason to
    /// refuse, because it is still better to take this one back.
    fn still_covered(&self, target: &Target) -> String {
        let above = match journal::on_top(&self.config.dir, &target.repository, target.number) {
            Ok(above) => above,
            Err(e) => return format!(", but approvals on top of it aren't known: {e:#}"),
        };
        let left: Vec<_> = (above.into_iter())
            .filter(|(number, _)| {
                // Of a closed one, it can't be taken back here.
                (self.github.pull(&target.repository, *number))
                    .map_or(true, |pull| pull.state == "open")
            })
            .map(|(number, _)| format!("#{number}"))
            .collect();
        if left.is_empty() {
            return String::new();
        }
        format!(
            ", but approvals on top of it still cover its changes. Withdraw these too: {}",
            left.join(", ")
        )
    }

    fn is_approved(&self, target: &Target) -> Result<bool, String> {
        (self.github.checks(&target.repository, &target.commit))
            .map(|checks| checks.mark == Some(Conclusion::Success))
            .map_err(|e| format!("{e:#}"))
    }

    /// Make a challenge for a new passkey. Needs the code from the machine.
    pub fn start_adding(&self, code: &str) -> Result<(String, CreationChallengeResponse)> {
        let invitation = self.passkeys.invitation(code)?;
        let saved = self.passkeys.load()?;
        let known = (saved.passkeys.iter())
            .map(|p| p.passkey.cred_id().clone())
            .collect();
        let (options, challenge) = self.webauthn.start_passkey_registration(
            saved.user,
            &invitation.name,
            &invitation.name,
            Some(known),
        )?;
        let registration = Registration {
            invitation,
            user: saved.user,
            challenge,
        };
        let id = (self.registrations).add(registration, (self.clock)())?;
        Ok((id, options))
    }

    /// Returns the name of the new passkey.
    pub fn finish_adding(
        &self,
        id: &str,
        credential: &RegisterPublicKeyCredential,
    ) -> Result<String> {
        let Registration {
            invitation,
            user,
            challenge,
        } = (self.registrations)
            .take(id, (self.clock)())
            .ok_or_else(|| err!("this took too long or was used. No passkey was added"))?;
        let passkey = register(&self.webauthn, credential, &challenge)?;
        self.passkeys.add(&invitation, passkey, user)?;
        Ok(invitation.name)
    }
}

/// Challenges by a random id. Each can be taken once.
struct Waiting<T>(Mutex<HashMap<String, (Timestamp, T)>>);

impl<T> Default for Waiting<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T> Waiting<T> {
    fn add(&self, value: T, now: Timestamp) -> Result<String> {
        let mut random = [0; 32];
        SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| err!("the system has no random numbers"))?;
        let id = BASE64_URL_SAFE_NO_PAD.encode(random);
        let mut all = self.0.lock().unwrap();
        all.retain(|_, (expires, _)| *expires > now);
        ensure!(
            all.len() < MAX_WAITING,
            "too many confirmations are waiting. Try again in two minutes"
        );
        all.insert(id.clone(), (now + CHALLENGE_TIME, value));
        Ok(id)
    }

    fn take(&self, id: &str, now: Timestamp) -> Option<T> {
        let (expires, value) = self.0.lock().unwrap().remove(id)?;
        (expires > now).then_some(value)
    }
}
