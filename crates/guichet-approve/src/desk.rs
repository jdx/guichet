//! Confirming with a passkey, and what happens then.
//!
//! A challenge is bound to the exact list it was made for. It works once, for
//! two minutes, and only as long as the program runs.

use crate::config::Config;
use crate::github::{Api, GitHub, wait};
use crate::journal::{self, Entry, Event};
use crate::later::Progress;
use crate::passkeys::{Invitation, Named, Passkeys};
use crate::pending::{self, Pending};
use crate::{Clock, files};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
pub use guichet_approval::desk::*;
use guichet_approval::done::{GoAhead, Verdict, excused, judge};
use guichet_approval::look::look;
use guichet_approval::*;
use jdx_err::{Result, WrapErr, bail, ensure, err};
use jiff::{SignedDuration, Timestamp};
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

const CHALLENGE_TIME: SignedDuration = SignedDuration::from_secs(CHALLENGE_SECONDS as i64);
/// Challenges waiting at the same time.
const MAX_WAITING: usize = 1000;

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
        check(action, &targets, |name| {
            self.config.repository(name) == Some(name)
        })?;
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
        let look = look(
            Api(&self.github),
            repository,
            *number,
            &rules.owner,
            None,
            now,
        );
        let seen = wait(look)?.seen;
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
            _ => {
                let confirmed = Confirmed {
                    api: Api(&self.github),
                    keeper: self,
                    action,
                    targets: &targets,
                    shown: None,
                    id,
                    passkey: &passkey.name,
                    passkey_id: &passkey.id(),
                };
                Ok(wait(confirmed.settle_all()))
            }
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

    pub fn turn(&self) -> MutexGuard<'_, ()> {
        #[cfg(test)]
        (self.asked_for_turn).fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        (self.one_at_a_time.lock()).unwrap_or_else(|e| e.into_inner())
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

impl Keeper for Desk {
    fn now(&self) -> Timestamp {
        (self.clock)()
    }

    async fn log(&self, entry: &Entry) -> Result<()> {
        let _lock = files::lock(&self.config.dir)?;
        journal::append(&self.config.dir, entry)
    }

    fn entries(&self) -> Result<Vec<Entry>> {
        journal::entries(&self.config.dir)
    }

    /// A mark that it left is taken back by the next look.
    fn drop_go_ahead(&self, target: &Target, keeps: Option<&str>, all: &[Target]) -> Result<bool> {
        let key = (target.repository.clone(), target.number);
        let mut ended = self.ended.lock().unwrap_or_else(|e| e.into_inner());
        *ended.entry(key.clone()).or_default() += 1;
        drop(ended);
        let dir = &self.config.dir;
        let _lock = files::lock(dir)?;
        let pending = pending::get(dir, &target.repository, target.number);
        // One that can't be read is one too.
        let had = !matches!(pending, Ok(None));
        let pending = match pending {
            Ok(pending) => pending,
            // It can't be carried out, but only it knows about a mark that it left. So it
            // stays if the log has an approval that isn't dealt with here.
            Err(e) => {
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
                pending::save(dir, &pending)?;
            }
            _ => pending::remove(dir, &target.repository, target.number)?,
        }
        Ok(had)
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
