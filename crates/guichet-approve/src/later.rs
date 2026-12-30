//! "Merge it when it's done": looks at every go-ahead again and again, and marks a commit
//! once nothing is left to wait for.
//!
//! The mark comes at the last moment, because GitHub merges within seconds. Until then,
//! nothing has to be taken back if something new comes up. After it, the program keeps
//! looking until GitHub has merged, and takes the mark back if anything is new.

use crate::desk::Desk;
use crate::files;
use crate::github::{Api, Conclusion, MarkError, Pull, Why, until, wait};
use crate::journal::{self, Entry, Event};
use crate::pending::{self, Pending};
use guichet_approval::done::{Rules, Verdict, judge};
use guichet_approval::look::{Before, Look, look, look_at};
use guichet_approval::text::plain;
use jdx_err::{Result, ensure};
use jiff::Timestamp;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Between two looks at everything.
const EVERY: Duration = Duration::from_secs(60);
/// How long GitHub gets to merge after a mark, and how often the program looks then.
pub const TO_MERGE: Duration = Duration::from_secs(60);
const LOOKS: usize = 60;
const TOO_LATE: &str = "it was merged while the mark was taken back";
const ANOTHER: &str = "it was merged with another commit than the marked one";
/// How often it tries to take a mark back before it goes on with the others.
const TRIES: usize = 5;

/// What is known about each go-ahead. Only in memory: a restart looks again.
#[derive(Default)]
pub struct Progress(Mutex<HashMap<(String, u64), Known>>);

#[derive(Clone, Default)]
pub struct Known {
    confirmation: String,
    before: Option<Before>,
    pub waits: Vec<String>,
    /// When the last look worked.
    pub looked_at: Option<Timestamp>,
    failing_since: Option<Timestamp>,
    /// Why the owner has to look, also if that couldn't be saved.
    asked: Vec<String>,
    /// Whether the log has that.
    logged: bool,
}

impl Progress {
    /// What is known about exactly this go-ahead.
    pub fn of(&self, pending: &Pending) -> Known {
        let all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        (all.get(&key(pending)))
            .filter(|known| known.confirmation == pending.confirmation)
            .cloned()
            .unwrap_or_default()
    }

    fn change(&self, pending: &Pending, change: impl FnOnce(&mut Known)) {
        let mut known = Known {
            confirmation: pending.confirmation.clone(),
            ..self.of(pending)
        };
        change(&mut known);
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.insert(key(pending), known);
    }

    /// Forget those that are over.
    fn keep_only(&self, pending: &[Result<Pending>]) {
        // One that can't be read now may be readable again later.
        if pending.iter().any(|one| one.is_err()) {
            return;
        }
        let left: Vec<_> = pending.iter().flatten().map(key).collect();
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|key, _| left.contains(key));
    }
}

fn key(pending: &Pending) -> (String, u64) {
    (pending.repository.clone(), pending.number)
}

/// What became of a mark.
enum After {
    Merged(Box<Pull>),
    /// Nothing is new.
    Fine,
    /// It has to go. If there are reasons, the owner has to look.
    TakeBack(Vec<String>),
}

impl Desk {
    /// Never ends. `done` runs after each round.
    pub fn keep_looking(&self, done: impl Fn()) -> ! {
        loop {
            self.round();
            done();
            std::thread::sleep(EVERY);
        }
    }

    /// Look at every go-ahead once. A problem with one doesn't stop the others.
    pub fn round(&self) {
        let all = match pending::all(&self.config.dir) {
            Ok(all) => all,
            Err(e) => return eprintln!("Go-aheads can't be read: {e:#}"),
        };
        self.progress.keep_only(&all);
        for pending in all {
            let pending = match pending {
                Ok(pending) => pending,
                Err(e) => {
                    eprintln!("A go-ahead can't be read: {e:#}");
                    continue;
                }
            };
            let result = catch_unwind(AssertUnwindSafe(|| self.attend(&pending)));
            let problem = match result {
                Ok(Ok(())) => continue,
                Ok(Err(e)) => format!("{e:#}"),
                Err(_) => "the program failed".into(),
            };
            let (repository, number) = (&pending.repository, pending.number);
            eprintln!("{repository}#{number}: {}", plain(&problem, 1000));
            if let Err(e) = self.failed(&pending, problem) {
                eprintln!("{repository}#{number}: {e:#}");
            }
        }
    }

    fn attend(&self, pending: &Pending) -> Result<()> {
        let asked = self.progress.of(pending).asked;
        if pending.marked.is_some() {
            // The program was stopped before it knew what became of the mark, or it
            // couldn't take it back.
            let pull = self.github.pull(&pending.repository, pending.number);
            return match pull {
                Ok(pull) if pull.merged_at.is_some() => self.merged(pending, pull),
                _ => self.take_back(pending, asked),
            };
        }
        if !pending.asks.is_empty() {
            return Ok(());
        }
        if !asked.is_empty() {
            return self.ask(pending, asked);
        }
        let (rules, mut reasons) = self.standing(pending)?;
        reasons.extend(self.over(pending)?);
        let Some(rules) = rules.filter(|_| reasons.is_empty()) else {
            return self.ask(pending, reasons);
        };
        let pull = self.github.pull(&pending.repository, pending.number)?;
        if pull.merged_at.is_some() {
            return self.end(pending, "it was merged without it");
        }
        if pull.state != "open" {
            return self.end(pending, "it was closed");
        }
        let known = self.progress.of(pending);
        let look = self.look_again(pending, pull, &rules, known.before.as_ref())?;
        match judge(&pending.go, &look.seen, &rules) {
            Verdict::Ask(reasons) => self.ask(pending, reasons),
            Verdict::Wait(waits) => {
                self.saw(pending, look, waits);
                Ok(())
            }
            Verdict::Mark => {
                self.saw(pending, look.clone(), Vec::new());
                if let Some(marked) = self.mark(pending, &rules, &look)? {
                    self.watch(&marked, &rules, look)?;
                }
                Ok(())
            }
        }
    }

    /// The go-ahead with why it is over, also if only the log or this process knows that.
    pub fn with_reasons(&self, mut pending: Pending) -> Pending {
        if pending.asks.is_empty() {
            pending.asks = self.progress.of(&pending).asked;
        }
        if pending.asks.is_empty() {
            // The page says elsewhere if the log can't be read.
            pending.asks.extend(self.over(&pending).unwrap_or_default());
        }
        pending
    }

    fn over(&self, pending: &Pending) -> Result<Option<String>> {
        journal::over(
            &self.config.dir,
            &pending.repository,
            pending.number,
            &pending.confirmation,
        )
    }

    /// The rules, and why the go-ahead doesn't count anymore, whatever GitHub says.
    fn standing(&self, pending: &Pending) -> Result<(Option<Rules>, Vec<String>)> {
        let rules = self.config.rules(&pending.repository);
        let mut reasons = Vec::new();
        match &rules {
            None => reasons.push("\"merge when it's done\" was turned off for it".into()),
            Some(rules) if (self.clock)() >= pending.go.at + rules.lasts => {
                reasons.push("the go-ahead has expired".into());
            }
            Some(_) => {}
        }
        let passkeys = self.passkeys.load()?.passkeys;
        if !passkeys
            .iter()
            .any(|named| named.id() == pending.passkey_id)
        {
            reasons.push("the passkey that it was given with was removed".into());
        }
        Ok((rules, reasons))
    }

    fn look_again(
        &self,
        pending: &Pending,
        pull: Pull,
        rules: &Rules,
        before: Option<&Before>,
    ) -> Result<Look> {
        let now = (self.clock)();
        let api = Api(&self.github);
        wait(look_at(
            api,
            &pending.repository,
            pull,
            &rules.owner,
            before,
            now,
        ))
    }

    fn saw(&self, pending: &Pending, look: Look, waits: Vec<String>) {
        self.progress.change(pending, |known| {
            known.looked_at = Some(look.seen.now);
            known.before = Some(look.before());
            known.waits = waits;
            known.failing_since = None;
        });
    }

    /// It couldn't be looked at. The owner is asked if that goes on.
    fn failed(&self, pending: &Pending, problem: String) -> Result<()> {
        let now = (self.clock)();
        let mut since = now;
        self.progress.change(pending, |known| {
            since = *known.failing_since.get_or_insert(now);
            known.waits = vec![format!("it couldn't be looked at: {problem}")];
        });
        let patience = (self.config.rules(&pending.repository)).map(|rules| rules.patience);
        if patience.is_some_and(|patience| now >= since + patience) {
            self.ask(
                pending,
                vec![format!("it couldn't be looked at for too long: {problem}")],
            )?;
        }
        Ok(())
    }

    /// Change what is saved, if it is still the same go-ahead. The caller has the turn.
    fn change(&self, pending: &Pending, change: impl FnOnce(&mut Pending)) -> Result<bool> {
        let dir = &self.config.dir;
        let _lock = files::lock(dir)?;
        let now = pending::get(dir, &pending.repository, pending.number)?;
        let Some(mut now) = now.filter(|now| now.confirmation == pending.confirmation) else {
            return Ok(false);
        };
        change(&mut now);
        if now.over && now.marked.is_none() {
            pending::remove(dir, &now.repository, now.number)?;
        } else {
            pending::save(dir, &now)?;
        }
        Ok(true)
    }

    fn log(
        &self,
        pending: &Pending,
        event: Event,
        commit: &str,
        run: Option<u64>,
        detail: Option<String>,
    ) -> Result<()> {
        let entry = Entry {
            at: (self.clock)(),
            event,
            passkey: pending.passkey.clone(),
            passkey_id: pending.passkey_id.clone(),
            confirmation: Some(pending.confirmation.clone()),
            repository: Some(pending.repository.clone()),
            number: Some(pending.number),
            commit: Some(commit.to_string()),
            on: Vec::new(),
            check_run: run,
            detail,
        };
        let _lock = files::lock(&self.config.dir)?;
        journal::append(&self.config.dir, &entry)
    }

    /// The go-ahead is over, also if the reasons go away again.
    pub fn ask(&self, pending: &Pending, reasons: Vec<String>) -> Result<()> {
        let _turn = self.turn();
        self.ask_now(pending, reasons)
    }

    /// The same for a caller that has the turn.
    fn ask_now(&self, pending: &Pending, reasons: Vec<String>) -> Result<()> {
        // The first reasons stay, wherever they can be kept.
        self.progress.change(pending, |known| {
            if known.asked.is_empty() {
                known.asked = reasons;
            }
        });
        let known = self.progress.of(pending);
        let reasons = known.asked;
        let detail = reasons.join(", ");
        let saved = self.change(pending, |now| {
            if now.asks.is_empty() {
                now.asks = reasons;
            }
        });
        // Tried again each time until it works. Nothing is left to say if it is gone.
        if !known.logged && !matches!(saved, Ok(false)) {
            self.log(
                pending,
                Event::Asked,
                &pending.go.commit,
                None,
                Some(detail),
            )?;
            self.progress.change(pending, |known| known.logged = true);
        }
        saved.map(|_| ())
    }

    /// Nothing is left to do for it.
    fn end(&self, pending: &Pending, why: &str) -> Result<()> {
        let _turn = self.turn();
        if self.change(pending, |now| now.over = true)? {
            self.log(
                pending,
                Event::Ended,
                &pending.go.commit,
                None,
                Some(why.into()),
            )?;
        }
        Ok(())
    }

    /// Look once more and mark the commit. Returns the go-ahead with the commit that may
    /// have a mark now.
    ///
    /// It has the turn all the time, so nobody can withdraw the go-ahead in between.
    fn mark(&self, pending: &Pending, rules: &Rules, before: &Look) -> Result<Option<Pending>> {
        let _turn = self.turn();
        let saved = pending::get(&self.config.dir, &pending.repository, pending.number)?;
        let (_, reasons) = self.standing(pending)?;
        // The next round says why.
        if saved.as_ref() != Some(pending) || !reasons.is_empty() || self.over(pending)?.is_some() {
            return Ok(None);
        }
        let now = (self.clock)();
        let (repository, number) = (&pending.repository, pending.number);
        let last = wait(look(
            Api(&self.github),
            repository,
            number,
            &rules.owner,
            Some(&before.before()),
            now,
        ))?;
        match judge(&pending.go, &last.seen, rules) {
            Verdict::Mark => {}
            Verdict::Wait(_) => return Ok(None),
            // Saved right away, because the reason may be gone by the next round.
            Verdict::Ask(reasons) => return self.ask_now(pending, reasons).map(|()| None),
        }
        let commit = &last.seen.commit;
        // Saved first, so that no mark is ever forgotten.
        let saved = self.change(pending, |now| now.marked = Some(commit.clone()))?;
        ensure!(saved, "the go-ahead is gone");
        let unmark = || self.change(pending, |now| now.marked = None);
        if let Err(e) = self.log(pending, Event::Approving, commit, None, None) {
            unmark()?;
            return Err(e);
        }
        let id = &pending.confirmation;
        let marked = (self.github).mark(repository, commit, Conclusion::Success, Why::GoAhead, id);
        let logged = match marked {
            Ok(run) => self.log(pending, Event::Approved, commit, Some(run), None),
            Err(MarkError::Refused(e)) => {
                let detail = Some(format!("{e:#}"));
                self.log(pending, Event::Refused, commit, None, detail)?;
                unmark()?;
                return Err(e);
            }
            Err(MarkError::Unconfirmed(e)) => {
                let detail = Some(format!("{e:#}"));
                self.log(pending, Event::Unconfirmed, commit, None, detail)
            }
        };
        // It may be there, so it has to be watched in any case.
        if let Err(e) = logged {
            eprintln!("{repository}#{number}: {e:#}");
        }
        Ok(Some(Pending {
            marked: Some(commit.clone()),
            ..pending.clone()
        }))
    }

    /// Look until GitHub has merged it, or take the mark back.
    fn watch(&self, pending: &Pending, rules: &Rules, mut before: Look) -> Result<()> {
        // Slow answers don't make it longer.
        let deadline = Instant::now() + self.to_merge;
        for _ in 0..LOOKS {
            std::thread::sleep(self.pace);
            match until(deadline, || self.after(pending, rules, &mut before)) {
                Ok(After::Merged(pull)) => return self.merged(pending, *pull),
                Ok(After::TakeBack(reasons)) => return self.take_back(pending, reasons),
                // What can't be read now may be readable in a second.
                Ok(After::Fine) | Err(_) => {}
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        // Asked in any case, or it would be marked again and again.
        let reason = "GitHub didn't merge it within a minute";
        self.take_back(pending, vec![reason.into()])
    }

    fn after(&self, pending: &Pending, rules: &Rules, before: &mut Look) -> Result<After> {
        let saved = pending::get(&self.config.dir, &pending.repository, pending.number)?;
        let same = saved.is_some_and(|now| {
            now.confirmation == pending.confirmation && !now.over && now.asks.is_empty()
        });
        if !same {
            return Ok(After::TakeBack(Vec::new()));
        }
        let (_, mut reasons) = self.standing(pending)?;
        // If the log can't be read now, the rest still has to be looked at.
        reasons.extend(self.over(pending).unwrap_or_default());
        if !reasons.is_empty() {
            return Ok(After::TakeBack(reasons));
        }
        let pull = self.github.pull(&pending.repository, pending.number)?;
        if pull.merged_at.is_some() {
            return Ok(After::Merged(Box::new(pull)));
        }
        if pull.state != "open" || pull.head.sha != before.seen.commit {
            return Ok(After::TakeBack(Vec::new()));
        }
        let mut look = self.look_again(pending, pull, rules, Some(&before.before()))?;
        // GitHub works that out again whenever the base moves, and doesn't merge what has
        // a conflict.
        look.seen.mergeable.get_or_insert(true);
        let after = match judge(&pending.go, &look.seen, rules) {
            Verdict::Mark => After::Fine,
            Verdict::Wait(_) => After::TakeBack(Vec::new()),
            Verdict::Ask(reasons) => After::TakeBack(reasons),
        };
        *before = look;
        Ok(after)
    }

    /// Take the mark back. If that doesn't work, the next round tries again.
    fn take_back(&self, pending: &Pending, reasons: Vec<String>) -> Result<()> {
        // First of all, so that it is never marked again. The mark has to go even if that
        // can't be saved.
        let asked = match reasons.is_empty() {
            true => Ok(()),
            false => self.ask(pending, reasons.clone()),
        };
        let (repository, number) = (&pending.repository, pending.number);
        let mut problem = None;
        for attempt in 0..TRIES {
            if attempt > 0 {
                std::thread::sleep(self.pace);
            }
            let _turn = self.turn();
            // No later round looks at one that can't be read, so all is done now.
            let (saved, lost) = match pending::get(&self.config.dir, repository, number) {
                Err(e) if pending.marked.is_some() => (Some(pending.clone()), Some(e)),
                saved => (saved?, None),
            };
            let Some(commit) = saved
                .filter(|now| now.confirmation == pending.confirmation)
                .and_then(|now| now.marked)
            else {
                return asked;
            };
            let id = &pending.confirmation;
            let result =
                (self.github).mark(repository, &commit, Conclusion::Failure, Why::GoAhead, id);
            match result {
                Ok(run) => {
                    if lost.is_none() {
                        self.change(pending, |now| {
                            now.taken_back = true;
                            if now.asks.is_empty() {
                                now.asks = reasons.clone();
                            }
                        })?;
                    }
                    self.log(pending, Event::Withdrawn, &commit, Some(run), None)?;
                    // GitHub may have been faster. If that isn't known, the next round
                    // looks again, because the mark is only forgotten below.
                    let mut pull = self.github.pull(repository, number);
                    for _ in 1..TRIES {
                        if pull.is_ok() || lost.is_none() {
                            break;
                        }
                        std::thread::sleep(self.pace);
                        pull = self.github.pull(repository, number);
                    }
                    let pull = pull?;
                    let merged = pull.merged_at.is_some();
                    if merged {
                        let mut slipped = vec![TOO_LATE.into()];
                        if pull.head.sha != commit {
                            slipped.push(ANOTHER.into());
                        }
                        self.log_merge(pending, &pull.head.sha, slipped)?;
                    }
                    if let Some(e) = lost {
                        return Err(e);
                    }
                    self.change(pending, |now| {
                        now.marked = None;
                        now.taken_back = false;
                        now.over |= merged;
                        if now.asks.is_empty() {
                            now.asks = reasons;
                        }
                    })?;
                    return asked;
                }
                Err(MarkError::Refused(e) | MarkError::Unconfirmed(e)) => problem = Some(e),
            }
        }
        match problem {
            Some(e) => Err(e.wrap_err("its mark couldn't be taken back yet")),
            None => Ok(()),
        }
    }

    /// GitHub merged it. Tell the owner if anything came right before that.
    fn merged(&self, pending: &Pending, pull: Pull) -> Result<()> {
        let commit = pull.head.sha.clone();
        let mut slipped = match self.slipped(pending, pull) {
            Ok(slipped) => slipped,
            // It isn't tried again, because GitHub has merged it. Not knowing counts as
            // something to look at.
            Err(e) => vec![format!("the last look at it didn't work: {e:#}")],
        };
        if pending.taken_back {
            slipped.insert(0, TOO_LATE.into());
        }
        let _turn = self.turn();
        self.log_merge(pending, &commit, slipped)?;
        self.change(pending, |now| {
            now.marked = None;
            now.over = true;
        })?;
        Ok(())
    }

    /// Only once, also if what comes after it fails and is tried again.
    fn log_merge(&self, pending: &Pending, commit: &str, mut slipped: Vec<String>) -> Result<()> {
        let known = journal::read(&self.config.dir)?
            .into_iter()
            .flatten()
            .any(|entry| {
                entry.event == Event::Merged
                    && entry.confirmation.as_ref() == Some(&pending.confirmation)
            });
        if known {
            return Ok(());
        }
        // Why it should have stopped, even if that is gone by now.
        for reason in &self.with_reasons(pending.clone()).asks {
            if !slipped.contains(reason) {
                slipped.push(reason.clone());
            }
        }
        let detail = (!slipped.is_empty()).then(|| slipped.join(", "));
        self.log(pending, Event::Merged, commit, None, detail)
    }

    fn slipped(&self, pending: &Pending, pull: Pull) -> Result<Vec<String>> {
        let mut slipped = Vec::new();
        if pending.marked.as_ref().is_some_and(|c| *c != pull.head.sha) {
            slipped.push(ANOTHER.into());
        }
        let Some(rules) = self.config.rules(&pending.repository) else {
            return Ok(slipped);
        };
        let merged_at = pull.merged_at;
        let mut look = None;
        let mut problem = None;
        for attempt in 0..TRIES {
            if attempt > 0 {
                std::thread::sleep(self.pace);
            }
            let before = self.progress.of(pending).before;
            match self.look_again(pending, pull.clone(), &rules, before.as_ref()) {
                Ok(found) => {
                    look = Some(found);
                    break;
                }
                Err(e) => problem = Some(e),
            }
        }
        let Some(Look { mut seen, .. }) = look else {
            return Err(problem.expect("it was tried"));
        };
        // Whatever comes after the merge can't have stopped it.
        let before_merge = |at: Timestamp| merged_at.is_none_or(|merged| at <= merged);
        seen.posts.retain(|post| before_merge(post.written()));
        for thread in &mut seen.threads {
            thread.posts.retain(|post| before_merge(post.written()));
        }
        seen.threads.retain(|thread| !thread.posts.is_empty());
        // Only what is new matters now, and not how long it took.
        seen.now = pending.go.at;
        if let Verdict::Ask(reasons) = judge(&pending.go, &seen, &rules) {
            slipped.extend(reasons);
        }
        Ok(slipped)
    }
}
