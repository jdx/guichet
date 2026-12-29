//! Reading GitHub's list, and deciding when to read it again.

use eyre::{Result, bail};
use guichet_core::{FULL_EVERY, GAP, Kind, Outcome, Totals};
use guichet_github::{GitHub, Response};
use guichet_store::{Listed, Page, Store};
use jiff::{SignedDuration, Timestamp};
use std::collections::{BTreeSet, HashMap};

pub const QUICK_EVERY: SignedDuration = SignedDuration::from_secs(60);
const LONGEST_WAIT: SignedDuration = SignedDuration::from_mins(15);
const PER_PAGE: usize = 50;
/// GitHub's list has never been near this long. It stops a loop that wouldn't end.
const MOST_PAGES: i64 = 1000;

/// What GitHub last said about how fast to go.
#[derive(Debug, Default)]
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
}

pub struct Catcher<G> {
    github: G,
    pub(crate) store: Store,
    limits: Limits,
    /// The `ETag` and contents of each page at its last read. Everything in here
    /// is saved.
    pages: HashMap<i64, (String, Page)>,
    /// The last check failed, perhaps halfway.
    failed: bool,
    /// Failed checks in a row that asked GitHub for something.
    failures: u32,
    last_ok: Option<Timestamp>,
    last_full_ok: Option<Timestamp>,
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

impl<G: GitHub> Catcher<G> {
    pub fn new(github: G, store: Store) -> Self {
        Self {
            github,
            store,
            limits: Limits::default(),
            pages: HashMap::new(),
            failed: false,
            failures: 0,
            last_ok: None,
            last_full_ok: None,
        }
    }

    /// Run the check that is due. Trouble with GitHub or the database is part of
    /// the [`Report`].
    pub fn check(&mut self, clock: impl Fn() -> Timestamp) -> Report {
        let started = clock();
        let kind = self.due(started);
        let mut report = Report {
            kind,
            outcome: Outcome::Ok,
            new_arrivals: 0,
            totals: None,
            warning: None,
        };
        let id = match self.store.begin_check(kind, started) {
            Ok(id) => id,
            Err(err) => {
                self.failed = true;
                report.outcome = Outcome::Failed(format!("{err:#}"));
                return report;
            }
        };
        let mut list = None;
        let result = match kind {
            Kind::Quick => self.quick(id, &clock).map(|new| report.new_arrivals = new),
            Kind::Full => self.full(id, &clock).map(|(new, totals, entries)| {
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
        let finished =
            self.store
                .finish_check(id, now, &report.outcome, report.totals, list.as_deref());
        match finished {
            Ok(0) => {}
            // Someone changed the database. Send everything again.
            Ok(_) => self.pages.clear(),
            Err(err) => report.outcome = Outcome::Failed(format!("{err:#}")),
        }
        self.failed = matches!(report.outcome, Outcome::Failed(_));
        self.failures = if self.failed { self.failures + 1 } else { 0 };
        if report.outcome == Outcome::Ok {
            self.last_ok = Some(started);
            if kind == Kind::Full {
                self.last_full_ok = Some(started);
                // The page notices that its report is from an older read.
                if let Err(err) = self.store.save_report(id, now) {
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
        if self.failed || older(self.last_ok, GAP) {
            return Kind::Full;
        }
        if older(self.last_full_ok, FULL_EVERY) && !self.limits.below(5, now) {
            return Kind::Full;
        }
        Kind::Quick
    }

    /// How long to wait before the next check.
    pub fn pause(&self, now: Timestamp) -> SignedDuration {
        let secs = |s: i64| SignedDuration::from_secs(s.max(0));
        let mut wait = QUICK_EVERY.max(secs(self.limits.poll_interval.unwrap_or(0)));
        if self.failures > 0 {
            let backoff = QUICK_EVERY * (1 << (self.failures - 1).min(4));
            wait = wait.max(backoff.min(LONGEST_WAIT));
        }
        // What GitHub asks for goes above our own longest wait.
        wait = wait.max(secs(self.limits.retry_after.unwrap_or(0)));
        if self.limits.below(20, now) {
            wait = wait.max(secs(self.limits.reset.unwrap_or(0) - now.as_second() + 1));
        }
        wait
    }

    /// Read from the front until a page holds nothing new.
    fn quick(&mut self, check: i64, clock: &impl Fn() -> Timestamp) -> Result<i64> {
        let mut new = 0;
        for number in 1..=MOST_PAGES {
            let page = self.page(check, number, clock)?;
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
    fn full(
        &mut self,
        check: i64,
        clock: &impl Fn() -> Timestamp,
    ) -> Result<(i64, Totals, Vec<Listed>)> {
        let mut new = 0;
        let mut entries = Vec::new();
        let before = self.count()?;
        for number in 1.. {
            if number > MOST_PAGES {
                bail!("GitHub's list has no end");
            }
            let page = self.page(check, number, clock)?;
            new += page.new_arrivals;
            let last = page.entries.len() < PER_PAGE;
            entries.extend(page.entries);
            if last {
                break;
            }
        }
        let counted = self.count()?;
        let keys: BTreeSet<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
        let totals = Totals {
            read: keys.len() as i64,
            counted,
            steady: before == counted,
        };
        Ok((new, totals, entries))
    }

    /// Read one page and save it. An unchanged page comes from the last read.
    fn page(&mut self, check: i64, number: i64, clock: &impl Fn() -> Timestamp) -> Result<Page> {
        let known = self.pages.get(&number).cloned();
        let path = format!("notifications?all=true&per_page={PER_PAGE}&page={number}");
        let res = self.get(&path, known.as_ref().map(|(etag, _)| etag.as_str()))?;
        match (res.status, known) {
            (304, Some((_, page))) => Ok(page),
            (200, _) => {
                let page = self.store.save_page(check, &res.body, clock())?;
                self.pages.remove(&number);
                if let Some(etag) = res.header("etag") {
                    let known = Page {
                        new_arrivals: 0,
                        ..page.clone()
                    };
                    self.pages.insert(number, (etag.into(), known));
                }
                Ok(page)
            }
            (status, _) => bail!("GitHub answered {status}"),
        }
    }

    /// With one entry per page, the number of the last page is the total.
    fn count(&mut self) -> Result<i64> {
        let res = self.get("notifications?all=true&per_page=1", None)?;
        if res.status != 200 {
            bail!("GitHub answered {}", res.status);
        }
        if let Some(last) = res.last_page() {
            return Ok(last);
        }
        let only: Vec<serde::de::IgnoredAny> = serde_json::from_str(&res.body)?;
        Ok(only.len() as i64)
    }

    fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Response> {
        let res = self.github.get(path, etag)?;
        self.limits.note(&res);
        Ok(res)
    }
}
