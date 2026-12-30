//! "Merge it when it's done": looks at a go-ahead again and again, and marks the commit
//! once nothing is left to wait for.
//!
//! The mark comes at the last moment, because GitHub merges within seconds. Until then,
//! nothing has to be taken back if something new comes up. After it, the program keeps
//! looking until GitHub has merged, and takes the mark back if anything is new.

use crate::done::{Rules, Verdict, judge};
use crate::github::{Api, Conclusion, Host, MarkError, Pull, Why};
use crate::journal::{self, Entry, Event};
use crate::look::{Before, Look, look, look_at};
use crate::pending::{Known, Memory, Pending};
use jdx_err::{Result, ensure};
use jiff::Timestamp;

/// How often the program looks at most while GitHub gets to merge.
const LOOKS: usize = 60;
const TOO_LATE: &str = "it was merged while the mark was taken back";
const ANOTHER: &str = "it was merged with another commit than the marked one";
/// How often it tries to take a mark back before it goes on with the others.
const TRIES: usize = 5;

/// What became of a mark.
enum After {
    Merged(Box<Pull>),
    /// Nothing is new.
    Fine,
    /// It has to go. If there are reasons, the owner has to look.
    TakeBack(Vec<String>),
}

/// Carries go-aheads out.
pub struct Later<'a, H, M> {
    pub api: Api<'a, H>,
    pub memory: &'a M,
}

impl<H: Host, M: Memory> Later<'_, H, M> {
    /// Look at a go-ahead once, and do what it takes. Give a problem to [`Self::failed`].
    pub async fn attend(&self, pending: &Pending) -> Result<()> {
        let asked = self.memory.known(pending).asked;
        if pending.marked.is_some() {
            // The program was stopped before it knew what became of the mark, or it
            // couldn't take it back.
            let pull = self.api.pull(&pending.repository, pending.number).await;
            return match pull {
                Ok(pull) if pull.merged_at.is_some() => self.merged(pending, pull).await,
                _ => self.take_back(pending, asked).await,
            };
        }
        if !pending.asks.is_empty() {
            return Ok(());
        }
        if !asked.is_empty() {
            return self.ask(pending, asked).await;
        }
        let (rules, mut reasons) = self.standing(pending)?;
        reasons.extend(self.over(pending)?);
        let Some(rules) = rules.filter(|_| reasons.is_empty()) else {
            return self.ask(pending, reasons).await;
        };
        let pull = (self.api.pull(&pending.repository, pending.number)).await?;
        if pull.merged_at.is_some() {
            return self.end(pending, "it was merged without it").await;
        }
        if pull.state != "open" {
            return self.end(pending, "it was closed").await;
        }
        let known = self.memory.known(pending);
        let look = self.look_again(pending, pull, &rules, known.before.as_ref());
        let look = look.await?;
        match judge(&pending.go, &look.seen, &rules) {
            Verdict::Ask(reasons) => self.ask(pending, reasons).await,
            Verdict::Wait(waits) => {
                self.saw(pending, &look, waits);
                Ok(())
            }
            Verdict::Mark => {
                self.saw(pending, &look, Vec::new());
                if let Some(marked) = self.mark(pending, &rules, &look).await? {
                    self.watch(&marked, &rules, look).await?;
                }
                Ok(())
            }
        }
    }

    /// Why the log says that a go-ahead is over.
    fn over(&self, pending: &Pending) -> Result<Vec<String>> {
        let entries = (self.memory).entries_of(&pending.repository, pending.number)?;
        Ok(journal::over(&entries, &pending.confirmation))
    }

    /// The rules, and why the go-ahead doesn't count anymore, whatever GitHub says.
    fn standing(&self, pending: &Pending) -> Result<(Option<Rules>, Vec<String>)> {
        let rules = self.memory.rules(&pending.repository);
        let mut reasons = Vec::new();
        match &rules {
            None => reasons.push("\"merge when it's done\" was turned off for it".into()),
            Some(rules) if self.memory.now() >= pending.go.at + rules.lasts => {
                reasons.push("the go-ahead has expired".into());
            }
            Some(_) => {}
        }
        if !self.memory.has_passkey(&pending.passkey_id)? {
            reasons.push("the passkey that it was given with was removed".into());
        }
        Ok((rules, reasons))
    }

    async fn look_again(
        &self,
        pending: &Pending,
        pull: Pull,
        rules: &Rules,
        before: Option<&Before>,
    ) -> Result<Look> {
        let now = self.memory.now();
        let repository = &pending.repository;
        look_at(self.api, repository, pull, &rules.owner, before, now).await
    }

    fn remember(&self, pending: &Pending, change: impl FnOnce(&mut Known)) {
        let mut known = Known {
            confirmation: pending.confirmation.clone(),
            ..self.memory.known(pending)
        };
        change(&mut known);
        self.memory.remember(pending, known);
    }

    fn saw(&self, pending: &Pending, look: &Look, waits: Vec<String>) {
        self.remember(pending, |known| {
            known.looked_at = Some(look.seen.now);
            known.before = Some(look.before());
            known.waits = waits;
            known.failing_since = None;
        });
    }

    /// It couldn't be looked at. The owner is asked if that goes on.
    pub async fn failed(&self, pending: &Pending, problem: &str) -> Result<()> {
        let now = self.memory.now();
        let mut since = now;
        self.remember(pending, |known| {
            since = *known.failing_since.get_or_insert(now);
            known.waits = vec![format!("it couldn't be looked at: {problem}")];
        });
        let patience = (self.memory.rules(&pending.repository)).map(|rules| rules.patience);
        if patience.is_some_and(|patience| now >= since + patience) {
            let reason = format!("it couldn't be looked at for too long: {problem}");
            self.ask(pending, vec![reason]).await?;
        }
        Ok(())
    }

    /// The same go-ahead as it is saved now, if there is one.
    fn saved(&self, pending: &Pending) -> Result<Option<Pending>> {
        let saved = (self.memory).get(&pending.repository, pending.number)?;
        Ok(saved.filter(|now| now.confirmation == pending.confirmation))
    }

    /// Change what is saved, if it is still the same go-ahead. The caller has the turn.
    fn change(&self, pending: &Pending, change: impl FnOnce(&mut Pending)) -> Result<bool> {
        let Some(mut now) = self.saved(pending)? else {
            return Ok(false);
        };
        change(&mut now);
        if now.over && now.marked.is_none() {
            self.memory.remove(&now.repository, now.number)?;
        } else {
            self.memory.save(&now)?;
        }
        Ok(true)
    }

    async fn log(
        &self,
        pending: &Pending,
        event: Event,
        commit: &str,
        run: Option<u64>,
        detail: Option<String>,
    ) -> Result<()> {
        let entry = Entry {
            at: self.memory.now(),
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
        self.memory.log(&entry).await
    }

    /// The go-ahead is over, also if the reasons go away again.
    pub async fn ask(&self, pending: &Pending, reasons: Vec<String>) -> Result<()> {
        let _turn = self.memory.turn().await;
        self.ask_now(pending, reasons).await
    }

    /// The same for a caller that has the turn.
    async fn ask_now(&self, pending: &Pending, reasons: Vec<String>) -> Result<()> {
        // The first reasons stay, wherever they can be kept.
        self.remember(pending, |known| {
            if known.asked.is_empty() {
                known.asked = reasons;
            }
        });
        let known = self.memory.known(pending);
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
            )
            .await?;
            self.remember(pending, |known| known.logged = true);
        }
        saved.map(|_| ())
    }

    /// Nothing is left to do for it.
    async fn end(&self, pending: &Pending, why: &str) -> Result<()> {
        let _turn = self.memory.turn().await;
        if self.change(pending, |now| now.over = true)? {
            self.log(
                pending,
                Event::Ended,
                &pending.go.commit,
                None,
                Some(why.into()),
            )
            .await?;
        }
        Ok(())
    }

    /// Look once more and mark the commit. Returns the go-ahead with the commit that may
    /// have a mark now.
    ///
    /// It has the turn all the time, so nobody can withdraw the go-ahead in between.
    async fn mark(
        &self,
        pending: &Pending,
        rules: &Rules,
        before: &Look,
    ) -> Result<Option<Pending>> {
        let _turn = self.memory.turn().await;
        let saved = self.memory.get(&pending.repository, pending.number)?;
        let (_, reasons) = self.standing(pending)?;
        // The next round says why.
        if saved.as_ref() != Some(pending) || !reasons.is_empty() || !self.over(pending)?.is_empty()
        {
            return Ok(None);
        }
        let now = self.memory.now();
        let (repository, number) = (&pending.repository, pending.number);
        let before = before.before();
        let last = look(
            self.api,
            repository,
            number,
            &rules.owner,
            Some(&before),
            now,
        );
        let last = last.await?;
        match judge(&pending.go, &last.seen, rules) {
            Verdict::Mark => {}
            Verdict::Wait(_) => return Ok(None),
            // Saved right away, because the reason may be gone by the next round.
            Verdict::Ask(reasons) => return self.ask_now(pending, reasons).await.map(|()| None),
        }
        let commit = &last.seen.commit;
        // Saved first, so that no mark is ever forgotten.
        let saved = self.change(pending, |now| now.marked = Some(commit.clone()))?;
        ensure!(saved, "the go-ahead is gone");
        let unmark = || self.change(pending, |now| now.marked = None);
        if let Err(e) = self
            .log(pending, Event::Approving, commit, None, None)
            .await
        {
            unmark()?;
            return Err(e);
        }
        let id = &pending.confirmation;
        let marked = (self.api).mark(repository, commit, Conclusion::Success, Why::GoAhead, id);
        let logged = match marked.await {
            Ok(run) => {
                self.log(pending, Event::Approved, commit, Some(run), None)
                    .await
            }
            Err(MarkError::Refused(e)) => {
                let detail = Some(format!("{e:#}"));
                self.log(pending, Event::Refused, commit, None, detail)
                    .await?;
                unmark()?;
                return Err(e);
            }
            Err(MarkError::Unconfirmed(e)) => {
                let detail = Some(format!("{e:#}"));
                self.log(pending, Event::Unconfirmed, commit, None, detail)
                    .await
            }
        };
        // It may be there, so it has to be watched in any case.
        if let Err(e) = logged {
            let problem = format!("the log failed: {e:#}");
            self.memory.report(pending, &problem);
            self.remember(pending, |known| known.waits = vec![problem]);
        }
        Ok(Some(Pending {
            marked: Some(commit.clone()),
            ..pending.clone()
        }))
    }

    /// Look until GitHub has merged it, or take the mark back.
    async fn watch(&self, pending: &Pending, rules: &Rules, mut before: Look) -> Result<()> {
        // Slow answers don't make it longer.
        let deadline = self.memory.elapsed() + self.memory.to_merge();
        for _ in 0..LOOKS {
            self.memory.pause().await;
            let left = deadline.saturating_sub(self.memory.elapsed());
            let after = self.after(pending, rules, &mut before);
            match self.memory.within(left, after).await {
                Some(Ok(After::Merged(pull))) => return self.merged(pending, *pull).await,
                Some(Ok(After::TakeBack(reasons))) => {
                    return self.take_back(pending, reasons).await;
                }
                // What can't be read now may be readable in a second.
                Some(Ok(After::Fine) | Err(_)) | None => {}
            }
            if self.memory.elapsed() >= deadline {
                break;
            }
        }
        // Asked in any case, or it would be marked again and again.
        let reason = "GitHub didn't merge it within a minute";
        self.take_back(pending, vec![reason.into()]).await
    }

    async fn after(&self, pending: &Pending, rules: &Rules, before: &mut Look) -> Result<After> {
        let saved = self.memory.get(&pending.repository, pending.number)?;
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
        let pull = (self.api.pull(&pending.repository, pending.number)).await?;
        if pull.merged_at.is_some() {
            return Ok(After::Merged(Box::new(pull)));
        }
        if pull.state != "open" || pull.head.sha != before.seen.commit {
            return Ok(After::TakeBack(Vec::new()));
        }
        let mut look = (self.look_again(pending, pull, rules, Some(&before.before()))).await?;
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
    async fn take_back(&self, pending: &Pending, reasons: Vec<String>) -> Result<()> {
        // First of all, so that it is never marked again. The mark has to go even if that
        // can't be saved.
        let asked = match reasons.is_empty() {
            true => Ok(()),
            false => self.ask(pending, reasons.clone()).await,
        };
        let (repository, number) = (&pending.repository, pending.number);
        let mut problem = None;
        for attempt in 0..TRIES {
            if attempt > 0 {
                self.memory.pause().await;
            }
            let turn = self.memory.turn().await;
            // No later round looks at one that can't be read, so all is done now.
            let (saved, lost) = match self.saved(pending) {
                Err(e) if pending.marked.is_some() => (Some(pending.clone()), Some(e)),
                saved => (saved?, None),
            };
            let Some(commit) = saved.and_then(|now| now.marked) else {
                return asked;
            };
            let id = &pending.confirmation;
            let result =
                (self.api).mark(repository, &commit, Conclusion::Failure, Why::GoAhead, id);
            let run = match result.await {
                Ok(run) => run,
                Err(MarkError::Refused(e) | MarkError::Unconfirmed(e)) => {
                    problem = Some(e);
                    continue;
                }
            };
            if lost.is_none() {
                self.change(pending, |now| {
                    now.taken_back = true;
                    if now.asks.is_empty() {
                        now.asks = reasons.clone();
                    }
                })?;
            }
            self.log(pending, Event::Withdrawn, &commit, Some(run), None)
                .await?;
            // GitHub may have been faster. If that isn't known, the next round looks again,
            // because the mark is only forgotten below.
            let mut pull = self.api.pull(repository, number).await;
            for _ in 1..TRIES {
                if pull.is_ok() || lost.is_none() {
                    break;
                }
                self.memory.pause().await;
                pull = self.api.pull(repository, number).await;
            }
            let pull = pull?;
            let done = if pull.merged_at.is_some() {
                drop(turn);
                let marked = Pending {
                    marked: Some(commit),
                    taken_back: true,
                    ..pending.clone()
                };
                self.merged(&marked, pull).await
            } else if lost.is_none() {
                let change = self.change(pending, |now| {
                    now.marked = None;
                    now.taken_back = false;
                    if now.asks.is_empty() {
                        now.asks = reasons;
                    }
                });
                change.map(|_| ())
            } else {
                Ok(())
            };
            return match lost {
                Some(e) => Err(e),
                None => done.and(asked),
            };
        }
        match problem {
            Some(e) => Err(e.wrap_err("its mark couldn't be taken back yet")),
            None => Ok(()),
        }
    }

    /// GitHub merged it. Tell the owner if anything came right before that.
    async fn merged(&self, pending: &Pending, pull: Pull) -> Result<()> {
        let commit = pull.head.sha.clone();
        let mut slipped = match self.slipped(pending, pull).await {
            Ok(slipped) => slipped,
            // It isn't tried again, because GitHub has merged it. Not knowing counts as
            // something to look at.
            Err(e) => vec![format!("the last look at it didn't work: {e:#}")],
        };
        if pending.taken_back {
            slipped.insert(0, TOO_LATE.into());
        }
        let _turn = self.memory.turn().await;
        self.log_merge(pending, &commit, slipped).await?;
        self.change(pending, |now| {
            now.marked = None;
            now.over = true;
        })?;
        Ok(())
    }

    /// Only once, also if what comes after it fails and is tried again.
    async fn log_merge(
        &self,
        pending: &Pending,
        commit: &str,
        mut slipped: Vec<String>,
    ) -> Result<()> {
        let entries = (self.memory).entries_of(&pending.repository, pending.number)?;
        let known = (entries.iter()).any(|entry| {
            entry.event == Event::Merged
                && entry.confirmation.as_ref() == Some(&pending.confirmation)
        });
        if known {
            return Ok(());
        }
        // Why it should have stopped, even if that is gone by now.
        let saved = self.saved(pending).ok().flatten();
        let stopped = with_reasons(self.memory, saved.unwrap_or(pending.clone()));
        for reason in &stopped.asks {
            if !slipped.contains(reason) {
                slipped.push(reason.clone());
            }
        }
        let detail = (!slipped.is_empty()).then(|| slipped.join(", "));
        self.log(pending, Event::Merged, commit, None, detail).await
    }

    async fn slipped(&self, pending: &Pending, pull: Pull) -> Result<Vec<String>> {
        let mut slipped = Vec::new();
        if pending.marked.as_ref().is_some_and(|c| *c != pull.head.sha) {
            slipped.push(ANOTHER.into());
        }
        let Some(rules) = self.memory.rules(&pending.repository) else {
            return Ok(slipped);
        };
        let merged_at = pull.merged_at;
        let mut look = None;
        let mut problem = None;
        for attempt in 0..TRIES {
            if attempt > 0 {
                self.memory.pause().await;
            }
            let before = self.memory.known(pending).before;
            let look_again = self.look_again(pending, pull.clone(), &rules, before.as_ref());
            match look_again.await {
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

/// A go-ahead with every reason why it is over, wherever it was kept: with the go-ahead, in
/// this program, or in the log.
pub fn with_reasons(memory: &impl Memory, mut pending: Pending) -> Pending {
    let asked = memory.known(&pending).asked;
    let entries = memory.entries_of(&pending.repository, pending.number);
    // The page says elsewhere if the log can't be read.
    let logged = entries.map_or(Vec::new(), |entries| {
        journal::over(&entries, &pending.confirmation)
    });
    // The log has all of them in one text.
    let texts = [pending.asks.join(", "), asked.join(", ")];
    let logged = logged.into_iter().filter(|reason| !texts.contains(reason));
    for reason in asked.into_iter().chain(logged) {
        if !pending.asks.contains(&reason) {
            pending.asks.push(reason);
        }
    }
    pending
}

/// The go-ahead of a pull request, with everything that is known about why it is over.
pub fn go_ahead(memory: &impl Memory, repository: &str, number: u64) -> Result<Option<Pending>> {
    let found = memory.get(repository, number)?;
    Ok(found.map(|pending| with_reasons(memory, pending)))
}

/// Whether a go-ahead can be given. GitHub has no auto-merge for a stack.
pub fn can_wait(memory: &impl Memory, repository: &str, pull: &Pull) -> bool {
    memory.rules(repository).is_some() && pull.stack.is_none()
}
