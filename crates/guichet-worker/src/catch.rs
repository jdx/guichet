//! Reading GitHub's list, and deciding when to read it again.
//!
//! Cloudflare starts [`run`] every minute, perhaps on another machine each time.
//! So what a [`Catcher`] remembers is kept in the database in between.

use guichet_core::{FULL_EVERY, GAP, Kind, Outcome, Totals};
use guichet_github::{GitHub, Response};
use guichet_store::{Listed, Page, Store};
use jdx_err::{Result, bail};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const QUICK_EVERY: SignedDuration = SignedDuration::from_secs(60);
/// Cloudflare starts a check once a minute, but not to the second. One that starts
/// a little early must not be skipped, or the next would be a minute late.
const EARLY: SignedDuration = SignedDuration::from_secs(30);
const LONGEST_WAIT: SignedDuration = SignedDuration::from_mins(15);
const PER_PAGE: usize = 50;
/// GitHub's list has never been near this long. It stops a loop that wouldn't end.
const MOST_PAGES: i64 = 1000;

/// A check that takes longer gives up. A full read takes about half a minute.
const LONGEST_CHECK: SignedDuration = SignedDuration::from_secs(150);
/// One that is still running then was cut off. The difference leaves time for a
/// last request, which `worker/src/host.js` stops after 30 seconds, and to save how
/// the check ended.
const TURN: SignedDuration = SignedDuration::from_secs(210);

/// What GitHub last said about how fast to go.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Limits {
    poll_interval: Option<i64>,
    limit: Option<i64>,
    remaining: Option<i64>,
    reset: Option<i64>,
    retry_after: Option<i64>,
}

impl Limits {
    fn note(&mut self, res: &Response) {
        self.poll_interval = res.number("x-poll-interval").or(self.poll_interval);
        self.limit = res.number("x-ratelimit-limit").or(self.limit);
        self.remaining = res.number("x-ratelimit-remaining").or(self.remaining);
        self.reset = res.number("x-ratelimit-reset").or(self.reset);
        self.retry_after = res.number("retry-after");
    }

    /// Whether less than one part in `parts` of the hourly limit is left.
    fn below(&self, parts: i64, now: Timestamp) -> bool {
        let (Some(limit), Some(remaining), Some(reset)) = (self.limit, self.remaining, self.reset)
        else {
            return false;
        };
        now.as_second() < reset && remaining < limit / parts
    }

    /// So little is left that catching waits for the next hour.
    fn are_used_up(&self, now: Timestamp) -> bool {
        self.below(20, now)
    }
}

/// What a check leaves for the next one. All of it can be lost: then the next
/// check reads the whole list.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Memory {
    limits: Limits,
    /// The `ETag` and contents of each page at its last read. Everything in here
    /// is saved.
    pages: BTreeMap<i64, (String, Page)>,
    /// The last check failed, perhaps halfway.
    failed: bool,
    /// Failed checks in a row that asked GitHub for something.
    failures: u32,
    last_ok: Option<Timestamp>,
    last_full_ok: Option<Timestamp>,
    /// Until then, catching would wait whatever is left of the limit.
    paused_until: Option<Timestamp>,
}

pub(crate) struct Catcher<'a, G> {
    pub github: G,
    pub store: &'a Store,
    pub memory: Memory,
}

/// The check that is running.
#[derive(Clone, Copy)]
struct Current {
    id: i64,
    deadline: Timestamp,
}

impl Current {
    /// After a while the next check may start, and this one must not replace what
    /// it finds.
    fn is_in_time(self, now: Timestamp) -> Result<()> {
        if now >= self.deadline {
            bail!("the check took too long");
        }
        Ok(())
    }
}

/// What one check did, for the log.
#[derive(Debug)]
pub struct Report {
    pub kind: Kind,
    pub outcome: Outcome,
    pub new_arrivals: i64,
    pub totals: Option<Totals>,
    /// Something that isn't about catching went wrong.
    pub warning: Option<String>,
}

/// Run the check that is due, if there is one.
pub async fn run<G: GitHub>(
    github: G,
    store: &Store,
    clock: impl Fn() -> Timestamp,
) -> Result<Option<Report>> {
    let started = clock();
    let Some(turn) = store.take_turn(started, TURN).await? else {
        return Ok(None);
    };
    // Another version of guichet may have written something else.
    let memory = turn.memory.as_deref().map(serde_json::from_str);
    let mut catcher = Catcher {
        github,
        store,
        memory: memory.and_then(Result::ok).unwrap_or_default(),
    };
    catcher.memory.failed |= turn.cut_off;
    // That pause is over, and mustn't begin again if GitHub doesn't answer now.
    catcher.memory.limits.retry_after = None;
    let report = catcher.check(&clock).await;
    let now = clock();
    let next = catcher.next(started, now);
    catcher.memory.paused_until = Some(catcher.pause(started, now));
    let memory = serde_json::to_string(&catcher.memory)?;
    store.end_turn(&turn, &memory, next).await?;
    Ok(Some(report))
}

/// Whether catching only waits because the user's hourly limit is nearly used up. An app has
/// another limit, so its lookups go on. All other waits are for them too: then GitHub has
/// trouble, or another check is running.
pub async fn is_limit_used_up(store: &Store, now: Timestamp) -> Result<bool> {
    let memory = store.memory_between_turns(now).await?;
    let memory = memory.and_then(|memory| serde_json::from_str::<Memory>(&memory).ok());
    Ok(memory.is_some_and(|memory| {
        memory.limits.are_used_up(now) && memory.paused_until.is_none_or(|until| now >= until)
    }))
}

impl<G: GitHub> Catcher<'_, G> {
    /// Run the check that is due. Trouble with GitHub or the database is part of
    /// the [`Report`].
    pub async fn check(&mut self, clock: &impl Fn() -> Timestamp) -> Report {
        let started = clock();
        let kind = self.due(started);
        let mut report = Report {
            kind,
            outcome: Outcome::Ok,
            new_arrivals: 0,
            totals: None,
            warning: None,
        };
        let id = match self.store.begin_check(kind, started).await {
            Ok(id) => id,
            Err(err) => {
                self.memory.failed = true;
                report.outcome = Outcome::Failed(format!("{err:#}"));
                return report;
            }
        };
        let mut list = None;
        let current = Current {
            id,
            deadline: started + LONGEST_CHECK,
        };
        let result = match kind {
            Kind::Quick => self
                .quick(current, clock)
                .await
                .map(|new| report.new_arrivals = new),
            Kind::Full => self
                .full(current, clock)
                .await
                .map(|(new, totals, entries)| {
                    report.new_arrivals = new;
                    report.totals = Some(totals);
                    if totals.steady && totals.read == totals.counted {
                        list = Some(entries);
                    } else {
                        report.outcome = Outcome::Uneven;
                    }
                }),
        };
        if let Err(err) = result {
            report.outcome = Outcome::Failed(format!("{err:#}"));
        }
        let now = clock();
        let finished = self
            .store
            .finish_check(id, now, &report.outcome, report.totals, list.as_deref())
            .await;
        match finished {
            Ok(0) => {}
            // Someone changed the database. Send everything again.
            Ok(_) => self.memory.pages.clear(),
            Err(err) => report.outcome = Outcome::Failed(format!("{err:#}")),
        }
        self.memory.failed = matches!(report.outcome, Outcome::Failed(_));
        self.memory.failures = if self.memory.failed {
            self.memory.failures + 1
        } else {
            0
        };
        if report.outcome == Outcome::Ok {
            self.memory.last_ok = Some(started);
            if kind == Kind::Full {
                self.memory.last_full_ok = Some(started);
                // The page notices that its report is from an older read.
                if let Err(err) = self.store.save_report(id, now).await {
                    report.warning = Some(format!("could not update the page: {err:#}"));
                }
            }
        }
        report
    }

    fn due(&self, now: Timestamp) -> Kind {
        let older = |t: Option<Timestamp>, age| t.is_none_or(|t| now.duration_since(t) >= age);
        // After a gap, only a full read can show what was missed. The same goes
        // for a check that failed after it saved the first page: the next quick
        // one would find nothing new there and stop.
        if self.memory.failed || older(self.memory.last_ok, GAP) {
            return Kind::Full;
        }
        if older(self.memory.last_full_ok, FULL_EVERY) && !self.memory.limits.below(5, now) {
            return Kind::Full;
        }
        Kind::Quick
    }

    /// When the next check is due, after one that ran from `started` to `now`.
    pub fn next(&self, started: Timestamp, now: Timestamp) -> Timestamp {
        let next = self.pause(started, now);
        let limits = &self.memory.limits;
        match limits.reset.filter(|_| limits.are_used_up(now)) {
            Some(reset) => next.max(now + SignedDuration::from_secs(reset - now.as_second() + 1)),
            None => next,
        }
    }

    /// The same, but without the wait for the hourly limit, which is only the user's.
    fn pause(&self, started: Timestamp, now: Timestamp) -> Timestamp {
        let mut next = started + QUICK_EVERY - EARLY;
        if self.memory.failures > 0 {
            let backoff = QUICK_EVERY * (1 << (self.memory.failures - 1).min(4));
            next = now + backoff.min(LONGEST_WAIT) - EARLY;
        }
        // What GitHub asks for goes above our own pace. It usually asks for a
        // minute between checks, which is how often Cloudflare starts one.
        let limits = &self.memory.limits;
        let every = limits.poll_interval.unwrap_or(0);
        if every > QUICK_EVERY.as_secs() {
            next = next.max(now + SignedDuration::from_secs(every));
        }
        if let Some(wait) = limits.retry_after {
            next = next.max(now + SignedDuration::from_secs(wait.max(0)));
        }
        next
    }

    /// Read from the front until a page holds nothing new.
    async fn quick(&mut self, check: Current, clock: &impl Fn() -> Timestamp) -> Result<i64> {
        let mut new = 0;
        for number in 1..=MOST_PAGES {
            let page = self.page(check, number, clock).await?;
            new += page.new_arrivals;
            if page.new_arrivals == 0 || page.entries.len() < PER_PAGE {
                return Ok(new);
            }
        }
        bail!("GitHub's list has no end")
    }

    /// Read every page, and ask GitHub before and after how many entries there
    /// are.
    ///
    /// If a thread is removed after its page was read, the first thread of the
    /// next page moves back a page and is never read. The number read can still
    /// match the count afterwards, but the two counts differ.
    async fn full(
        &mut self,
        check: Current,
        clock: &impl Fn() -> Timestamp,
    ) -> Result<(i64, Totals, Vec<Listed>)> {
        let mut new = 0;
        let mut entries = Vec::new();
        let before = self.count(check, clock).await?;
        for number in 1.. {
            if number > MOST_PAGES {
                bail!("GitHub's list has no end");
            }
            let page = self.page(check, number, clock).await?;
            new += page.new_arrivals;
            let last = page.entries.len() < PER_PAGE;
            entries.extend(page.entries);
            if last {
                break;
            }
        }
        let counted = self.count(check, clock).await?;
        check.is_in_time(clock())?;
        let keys: BTreeSet<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
        let totals = Totals {
            read: keys.len() as i64,
            counted,
            steady: before == counted,
        };
        Ok((new, totals, entries))
    }

    /// Read one page and save it. An unchanged page comes from the last read.
    async fn page(
        &mut self,
        check: Current,
        number: i64,
        clock: &impl Fn() -> Timestamp,
    ) -> Result<Page> {
        let requested = clock();
        check.is_in_time(requested)?;
        let known = self.memory.pages.get(&number).cloned();
        let path = format!("notifications?all=true&per_page={PER_PAGE}&page={number}");
        let res = self
            .get(&path, known.as_ref().map(|(etag, _)| etag.as_str()))
            .await?;
        match (res.status, known) {
            (304, Some((_, page))) => Ok(page),
            (200, _) => {
                let page = self
                    .store
                    .save_requested_page(check.id, &res.body, requested, clock())
                    .await?;
                self.memory.pages.remove(&number);
                if let Some(etag) = res.header("etag") {
                    let known = Page {
                        new_arrivals: 0,
                        ..page.clone()
                    };
                    self.memory.pages.insert(number, (etag.into(), known));
                }
                Ok(page)
            }
            (status, _) => bail!("GitHub answered {status}"),
        }
    }

    /// With one entry per page, the number of the last page is the total.
    async fn count(&mut self, check: Current, clock: &impl Fn() -> Timestamp) -> Result<i64> {
        check.is_in_time(clock())?;
        let res = self.get("notifications?all=true&per_page=1", None).await?;
        if res.status != 200 {
            bail!("GitHub answered {}", res.status);
        }
        if let Some(last) = res.last_page() {
            return Ok(last);
        }
        let only: Vec<serde::de::IgnoredAny> = serde_json::from_str(&res.body)?;
        Ok(only.len() as i64)
    }

    async fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Response> {
        let res = self.github.get(path, etag).await?;
        self.memory.limits.note(&res);
        Ok(res)
    }
}
