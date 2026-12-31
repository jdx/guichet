//! The catcher against a stand-in for GitHub that behaves like the real list:
//! ordered by a time that isn't in the entries, and moving while it is read.

use crate::catch::{Catcher, Memory, Report, is_limit_used_up, run};
use guichet_core::{FULL_EVERY, Kind, Outcome, Status};
use guichet_github::{GitHub, Response};
use guichet_store::{Store, ready, status};
use jdx_err::{Result, bail};
use jiff::{SignedDuration, Timestamp};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const START: i64 = 1_800_000_000;

#[derive(Clone)]
struct Thread {
    id: u32,
    updated_at: i64,
    kind: &'static str,
}

#[derive(Default)]
struct Fake {
    /// In GitHub's order: the thread it notified about last comes first.
    list: RefCell<Vec<Thread>>,
    now: Cell<i64>,
    down: Cell<bool>,
    refuse: RefCell<Option<Response>>,
    headers: RefCell<Vec<(&'static str, String)>>,
    /// Marked done just before this page is read.
    done_before_page: Cell<Option<(i64, u32)>>,
    /// How long each answer takes.
    seconds: Cell<i64>,
    /// Reading this page fails once.
    fail_page: Cell<Option<usize>>,
    requests: RefCell<Vec<(String, u16)>>,
}

impl Fake {
    fn new(threads: u32) -> Rc<Self> {
        let fake = Self::default();
        fake.now.set(START);
        *fake.list.borrow_mut() = (0..threads)
            .map(|id| Thread {
                id,
                updated_at: START - 1000 - i64::from(id) * 60,
                kind: "Issue",
            })
            .collect();
        Rc::new(fake)
    }

    fn clock(&self) -> Timestamp {
        Timestamp::from_second(self.now.get()).unwrap()
    }

    fn wait(&self, by: SignedDuration) {
        self.now.set(self.now.get() + by.as_secs());
    }

    /// Something happens in a thread and GitHub notifies about it.
    fn notify(&self, id: u32) {
        let mut list = self.list.borrow_mut();
        let old = list.iter().position(|t| t.id == id);
        let kind = old.map_or("Issue", |i| list.remove(i).kind);
        let updated_at = self.now.get();
        list.insert(
            0,
            Thread {
                id,
                updated_at,
                kind,
            },
        );
    }

    /// `updated_at` changes, but the entry stays where it is.
    fn update_quietly(&self, id: u32) {
        let mut list = self.list.borrow_mut();
        let thread = list.iter_mut().find(|t| t.id == id).unwrap();
        thread.updated_at = self.now.get();
    }

    fn remove(&self, id: u32) {
        self.list.borrow_mut().retain(|t| t.id != id);
    }

    fn json(t: &Thread) -> String {
        let at = Timestamp::from_second(t.updated_at).unwrap();
        format!(
            r#"{{"id":"{id}","updated_at":"{at}","reason":"mention","unread":true,
            "subject":{{"title":"Example {id}","type":"{kind}",
              "url":"https://api.github.com/repos/example/widget/issues/{id}","latest_comment_url":null}},
            "repository":{{"id":1,"full_name":"example/widget","private":false}}}}"#,
            id = t.id,
            kind = t.kind,
        )
    }

    fn count(&self, status: u16) -> usize {
        let requests = self.requests.borrow();
        requests.iter().filter(|(_, s)| *s == status).count()
    }
}

impl GitHub for Fake {
    async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        self.now.set(self.now.get() + self.seconds.get());
        if self.down.get() {
            bail!("no route to host");
        }
        if let Some(refusal) = self.refuse.borrow().clone() {
            return Ok(refusal);
        }
        let query: Vec<(&str, &str)> = path
            .strip_prefix("notifications?")
            .expect("only the notification list is read")
            .split('&')
            .filter_map(|p| p.split_once('='))
            .collect();
        let arg = |name| query.iter().find(|(k, _)| *k == name).map(|(_, v)| *v);
        assert_eq!(arg("all"), Some("true"));
        assert_eq!((arg("since"), arg("before")), (None, None));
        let size: usize = arg("per_page").unwrap().parse().unwrap();
        let page: usize = arg("page").unwrap_or("1").parse().unwrap();
        if let Some((at, id)) = self.done_before_page.get()
            && at == page as i64
        {
            self.done_before_page.set(None);
            self.remove(id);
        }
        if self.fail_page.get() == Some(page) {
            self.fail_page.set(None);
            bail!("connection reset");
        }
        let list = self.list.borrow();
        let rows: Vec<String> = list
            .iter()
            .skip((page - 1) * size)
            .take(size)
            .map(Fake::json)
            .collect();
        let body = format!("[{}]", rows.join(","));
        let mut headers = self.headers.borrow().clone();
        let new_etag = format!("W/\"{}\"", body.len() as u64 ^ hash(&body));
        let unchanged = etag == Some(new_etag.as_str());
        headers.push(("ETag", new_etag));
        let pages = list.len().div_ceil(size);
        if pages > 1 && !unchanged {
            let url = "https://api.github.com/notifications?all=true&per_page";
            headers.push(("Link", format!("<{url}={size}&page={pages}>; rel=\"last\"")));
        }
        let (status, body) = if unchanged {
            (304, String::new())
        } else {
            (200, body)
        };
        self.requests.borrow_mut().push((path.into(), status));
        Ok(Response::new(status, &headers, body))
    }
}

fn hash(s: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

struct World {
    fake: Rc<Fake>,
    store: Store,
    memory: Memory,
    started: Timestamp,
}

impl World {
    fn new(threads: u32) -> Self {
        Self::with_store(threads, Store::in_memory().unwrap())
    }

    fn with_store(threads: u32, store: Store) -> Self {
        Self {
            fake: Fake::new(threads),
            store,
            memory: Memory::default(),
            started: Timestamp::UNIX_EPOCH,
        }
    }

    fn catcher(&self) -> Catcher<'_, Rc<Fake>> {
        // It is saved between checks.
        let memory = serde_json::to_string(&self.memory).unwrap();
        Catcher {
            github: self.fake.clone(),
            store: &self.store,
            memory: serde_json::from_str(&memory).unwrap(),
        }
    }

    fn check(&mut self) -> Report {
        self.started = self.fake.clock();
        let mut catcher = self.catcher();
        let report = ready(catcher.check(&|| self.fake.clock()));
        self.memory = catcher.memory;
        report
    }

    fn check_after(&mut self, wait: SignedDuration) -> Report {
        self.fake.wait(wait);
        self.check()
    }

    /// Check at the catcher's own pace for this long.
    fn run_for(&mut self, time: SignedDuration) {
        let end = self.fake.now.get() + time.as_secs();
        while self.fake.now.get() < end {
            let pause = self.pause();
            self.check_after(pause);
        }
    }

    /// What Cloudflare does every minute.
    fn tick(&self) -> Option<Report> {
        ready(run(self.fake.clone(), &self.store, || self.fake.clock())).unwrap()
    }

    fn restart(self) -> Self {
        Self {
            memory: Memory::default(),
            ..self
        }
    }

    /// Until Cloudflare starts a check that is due.
    fn pause(&self) -> SignedDuration {
        let now = self.fake.clock();
        let next = self.catcher().next(self.started, now);
        let secs = next.duration_since(now).as_secs().max(1) as u64;
        MINUTE * secs.div_ceil(60) as i32
    }

    fn status(&self) -> Status {
        ready(status(&self.store, self.fake.clock())).unwrap()
    }
}

const MINUTE: SignedDuration = SignedDuration::from_secs(60);
const HOUR: SignedDuration = SignedDuration::from_hours(1);

#[test]
fn the_first_check_saves_the_whole_list() {
    let mut w = World::new(120);
    assert!(!w.status().sure);
    let report = w.check();
    assert_eq!((report.kind, report.outcome), (Kind::Full, Outcome::Ok));
    assert_eq!(report.new_arrivals, 120);
    let status = w.status();
    let list = status.list.as_ref().unwrap();
    assert_eq!((list.counted, list.saved), (120, 120));
    assert_eq!(status.saved.threads, 120);
    assert!(status.sure, "{:?}", status.doubts);
}

#[test]
fn list_lengths_around_a_full_page() {
    for n in [0, 1, 49, 50, 51, 100] {
        let mut w = World::new(n);
        let totals = w.check().totals.unwrap();
        assert_eq!((totals.read, totals.counted), (n.into(), n.into()));
        assert!(w.status().sure, "{n}");
    }
}

#[test]
fn a_quick_check_saves_what_is_new_and_costs_one_request_or_none() {
    let mut w = World::new(120);
    w.check();
    w.fake.requests.borrow_mut().clear();
    assert_eq!(w.check_after(MINUTE).kind, Kind::Quick);
    assert_eq!((w.fake.count(200), w.fake.count(304)), (0, 1));

    w.fake.notify(500);
    w.fake.notify(80);
    assert_eq!(w.check_after(MINUTE).new_arrivals, 2);
    let status = w.status();
    assert_eq!((status.saved.threads, status.saved.arrivals), (121, 122));
}

#[test]
fn a_quick_check_reads_on_while_pages_hold_new_entries() {
    let mut w = World::new(10);
    w.check();
    (1000..1130).for_each(|id| w.fake.notify(id));
    let report = w.check_after(MINUTE);
    assert_eq!((report.kind, report.new_arrivals), (Kind::Quick, 130));
}

#[test]
fn an_update_deep_in_the_list_is_found_by_the_next_full_check() {
    let mut w = World::new(200);
    w.check();
    w.fake.wait(MINUTE);
    w.fake.update_quietly(170);
    assert_eq!(w.check().new_arrivals, 0);
    w.fake.requests.borrow_mut().clear();
    let report = w.check_after(FULL_EVERY);
    assert_eq!((report.kind, report.new_arrivals), (Kind::Full, 1));
    // Only the changed page and the two counts were sent again.
    assert_eq!(w.fake.count(200), 1 + 2);
}

#[test]
fn a_restart_saves_nothing_twice() {
    let mut w = World::new(120);
    w.check();
    let mut w = w.restart();
    let report = w.check_after(MINUTE);
    assert_eq!((report.kind, report.new_arrivals), (Kind::Full, 0));
    assert_eq!(w.status().saved.arrivals, 120);
}

#[test]
fn a_list_that_moves_during_a_full_check_is_read_again() {
    let mut w = World::new(120);
    // Thread 3 disappears from page 1, so thread 50 moves there unread.
    w.fake.done_before_page.set(Some((2, 3)));
    let report = w.check();
    let totals = report.totals.unwrap();
    assert_eq!((totals.read, totals.counted), (119, 119));
    assert_eq!(report.outcome, Outcome::Uneven);
    assert!(!w.status().sure);

    let report = w.check_after(MINUTE);
    assert_eq!((report.kind, report.outcome), (Kind::Full, Outcome::Ok));
    assert_eq!(report.new_arrivals, 1);
    assert!(w.status().sure);
}

#[test]
fn an_outage_leaves_a_covered_gap() {
    let mut w = World::new(120);
    w.check();
    w.fake.down.set(true);
    w.fake.notify(700);
    w.run_for(HOUR);
    let status = w.status();
    assert!(!status.sure);
    assert!(status.error.unwrap().contains("no route"));

    w.fake.down.set(false);
    let report = w.check_after(MINUTE);
    assert_eq!((report.kind, report.new_arrivals), (Kind::Full, 1));
    let status = w.status();
    assert_eq!(status.gaps.len(), 1);
    assert!(status.gaps[0].covered);
    assert!(status.sure, "{:?}", status.doubts);
}

#[test]
fn a_gap_longer_than_githubs_list_is_never_forgotten() {
    let mut w = World::new(5);
    w.check();
    let mut w = w.restart();
    w.fake.wait(HOUR * 24 * 30);
    (0..5).for_each(|id| w.fake.remove(id));
    (800..810).for_each(|id| w.fake.notify(id));
    w.check_after(MINUTE);
    w.run_for(HOUR * 2);
    let status = w.status();
    assert!(!status.gaps[0].covered);
    assert!(!status.sure);
    assert!(status.doubts[0].contains("no later read reached back that far"));
}

#[test]
fn an_old_time_on_a_recent_entry_covers_no_gap() {
    let mut w = World::new(5);
    w.check();
    w.fake.wait(HOUR * 24 * 30);
    (0..5).for_each(|id| w.fake.remove(id));
    (800..810).for_each(|id| w.fake.notify(id));
    // GitHub's times don't have to agree with the order of the list.
    w.fake.list.borrow_mut()[4].updated_at = START - 100_000;
    w.check();
    assert!(!w.status().gaps[0].covered);
}

#[test]
fn a_slow_read_is_followed_by_a_full_one() {
    let mut w = World::new(200);
    w.fake.seconds.set(20);
    let report = w.check();
    assert_eq!((report.kind, report.outcome), (Kind::Full, Outcome::Ok));
    w.fake.seconds.set(0);
    // Nobody looked at the front of the list since that read began.
    assert_eq!(w.check_after(MINUTE * 4).kind, Kind::Full);
    let status = w.status();
    assert!(status.gaps.iter().all(|gap| gap.covered) && !status.gaps.is_empty());
    assert!(status.sure, "{:?}", status.doubts);
}

#[test]
fn a_stopped_catcher_makes_the_status_unsure() {
    let mut w = World::new(5);
    w.check();
    w.fake.wait(MINUTE * 6);
    assert!(w.status().doubts[0].contains("6 minutes ago"));
}

#[test]
fn failures_are_retried_more_and_more_slowly() {
    let mut w = World::new(5);
    w.fake.down.set(true);
    let mut waits = Vec::new();
    for _ in 0..7 {
        w.check();
        waits.push(w.pause().as_secs() / 60);
    }
    assert_eq!(waits, [1, 2, 4, 8, 15, 15, 15]);
    w.fake.down.set(false);
    w.check();
    assert_eq!(w.pause(), MINUTE);
}

#[test]
fn github_sets_the_pace() {
    let mut w = World::new(5);
    *w.fake.headers.borrow_mut() = vec![("X-Poll-Interval", "120".into())];
    w.check();
    assert_eq!(w.pause(), MINUTE * 2);

    let refusal = Response::new(429, &[("Retry-After", "3600".into())], "{}".into());
    *w.fake.refuse.borrow_mut() = Some(refusal);
    let report = w.check_after(MINUTE);
    assert!(matches!(report.outcome, Outcome::Failed(e) if e.contains("429")));
    assert_eq!(w.pause(), HOUR);
}

#[test]
fn a_shared_rate_limit_is_left_for_others() {
    let mut w = World::new(120);
    let left = |w: &World, n: i64| {
        *w.fake.headers.borrow_mut() = vec![
            ("X-RateLimit-Limit", "5000".into()),
            ("X-RateLimit-Remaining", n.to_string()),
            ("X-RateLimit-Reset", (START + 7200).to_string()),
        ];
    };
    left(&w, 900);
    w.check();
    // Quick checks go on, and the full one waits.
    for _ in 0..20 {
        assert_eq!(w.check_after(MINUTE).kind, Kind::Quick);
    }
    assert_eq!(w.pause(), MINUTE);
    left(&w, 100);
    w.fake.notify(1);
    w.check_after(MINUTE);
    let reset = START + 7200 - w.fake.now.get();
    assert!((reset + 1..=reset + 60).contains(&w.pause().as_secs()));
}

#[test]
fn an_unknown_type_is_kept_and_counted() {
    let mut w = World::new(3);
    w.fake.list.borrow_mut()[1].kind = "SomethingNew";
    w.check();
    let status = w.status();
    assert_eq!((status.saved.threads, status.saved.unrecognized), (3, 1));
    assert!(status.sure);
}

#[test]
fn an_unreadable_entry_fails_the_check() {
    let mut w = World::new(0);
    let body = format!(
        "[{},{{\"id\":\"9\"}}]",
        Fake::json(&Thread {
            id: 1,
            updated_at: START,
            kind: "Issue"
        })
    );
    *w.fake.refuse.borrow_mut() = Some(Response::new(200, &[], body));
    let report = w.check();
    assert!(matches!(report.outcome, Outcome::Failed(e) if e.contains("unreadable")));
    assert_eq!(w.status().saved.arrivals, 0);
}

#[test]
fn threads_marked_done_in_a_gap_leave_a_doubt() {
    let mut w = World::new(120);
    w.check();
    w.fake.wait(HOUR);
    w.fake.remove(3);
    w.check();
    w.run_for(HOUR);
    let status = w.status();
    assert!(status.gaps[0].covered);
    assert_eq!(status.gaps[0].removed, 1);
    assert!(!status.sure);
    assert!(status.doubts[0].contains("around then (1)"));
    // What was saved stays saved.
    assert_eq!((status.saved.threads, status.saved.unlisted), (120, 1));
}

#[test]
fn threads_from_quick_checks_count_when_they_are_marked_done_in_a_gap() {
    let mut w = World::new(120);
    w.check();
    w.fake.wait(MINUTE);
    w.fake.notify(500); // new
    w.fake.notify(119); // was last
    assert_eq!(w.check().kind, Kind::Quick);
    w.fake.wait(HOUR);
    w.fake.remove(500);
    w.fake.remove(119);
    w.check();
    let status = w.status();
    assert_eq!(status.gaps[0].removed, 2);
    assert!(!status.sure);
}

#[test]
fn old_threads_that_drop_off_the_end_leave_no_doubt() {
    let mut w = World::new(120);
    w.check();
    w.fake.wait(HOUR);
    w.fake.notify(119); // moves to the front, so it doesn't mark the end
    (110..119).for_each(|id| w.fake.remove(id));
    w.check();
    let status = w.status();
    assert_eq!((status.gaps.len(), status.gaps[0].removed), (1, 0));
    assert!(status.sure, "{:?}", status.doubts);
}

#[test]
fn threads_marked_done_while_checks_run_leave_no_doubt() {
    let mut w = World::new(120);
    w.check();
    w.fake.remove(3);
    w.run_for(HOUR);
    let status = w.status();
    assert_eq!(status.saved.unlisted, 1);
    assert!(status.sure, "{:?}", status.doubts);
}

#[test]
fn a_check_that_failed_halfway_is_followed_by_a_full_one() {
    let mut w = World::new(200);
    w.check();
    w.fake.wait(MINUTE);
    (1000..1060).for_each(|id| w.fake.notify(id));
    w.fake.fail_page.set(Some(2));
    let report = w.check();
    assert!(matches!(report.outcome, Outcome::Failed(_)));
    // The first page is saved, so a quick check would stop there.
    let report = w.check_after(MINUTE);
    assert_eq!((report.kind, report.new_arrivals), (Kind::Full, 10));
}

#[test]
fn without_the_database_nothing_is_read_and_a_gap_remains() {
    let down = Rc::new(Cell::new(false));
    let mut w = World::with_store(120, Store::in_memory_with_outages(down.clone()).unwrap());
    w.check();
    w.fake.requests.borrow_mut().clear();
    down.set(true);
    for _ in 0..30 {
        let report = w.check_after(MINUTE);
        assert!(matches!(report.outcome, Outcome::Failed(e) if e.contains("down")));
        // GitHub isn't the problem, so there is no reason to wait longer.
        assert_eq!(w.pause(), MINUTE);
    }
    assert!(w.fake.requests.borrow().is_empty());

    down.set(false);
    w.fake.notify(700);
    let report = w.check_after(MINUTE);
    assert_eq!((report.kind, report.new_arrivals), (Kind::Full, 1));
    let status = w.status();
    assert_eq!((status.gaps.len(), status.gaps[0].covered), (1, true));
    assert!(status.sure, "{:?}", status.doubts);
}

#[test]
fn cloudflare_starts_checks_that_remember_the_last_one() {
    let w = World::new(120);
    assert_eq!(w.tick().unwrap().kind, Kind::Full);
    // It isn't on time to the second.
    for (wait, id) in [(59, 500), (61, 501), (60, 502)] {
        w.fake.wait(SignedDuration::from_secs(wait));
        w.fake.notify(id);
        let report = w.tick().unwrap();
        assert_eq!((report.kind, report.new_arrivals), (Kind::Quick, 1));
        assert!(w.tick().is_none());
    }
    w.fake.requests.borrow_mut().clear();
    w.fake.wait(MINUTE);
    w.tick().unwrap();
    assert_eq!((w.fake.count(200), w.fake.count(304)), (0, 1));
    assert!(w.status().sure);
}

#[test]
fn a_check_waits_as_long_as_github_asks() {
    let w = World::new(5);
    let refusal = Response::new(429, &[("Retry-After", "600".into())], "{}".into());
    *w.fake.refuse.borrow_mut() = Some(refusal);
    assert!(matches!(w.tick().unwrap().outcome, Outcome::Failed(_)));
    *w.fake.refuse.borrow_mut() = None;
    for _ in 0..9 {
        w.fake.wait(MINUTE);
        assert!(w.tick().is_none());
    }
    w.fake.wait(MINUTE);
    assert_eq!(w.tick().unwrap().kind, Kind::Full);
}

#[test]
fn a_minute_that_github_asks_for_isnt_shortened() {
    let w = World::new(5);
    let refusal = Response::new(429, &[("Retry-After", "60".into())], "{}".into());
    *w.fake.refuse.borrow_mut() = Some(refusal);
    w.fake.seconds.set(20);
    assert!(matches!(w.tick().unwrap().outcome, Outcome::Failed(_)));
    w.fake.wait(SignedDuration::from_secs(59));
    assert!(w.tick().is_none());
    w.fake.wait(SignedDuration::from_secs(1));
    assert!(w.tick().is_some());
}

#[test]
fn a_slow_failure_is_followed_by_a_pause() {
    let w = World::new(5);
    w.fake.down.set(true);
    w.fake.seconds.set(100);
    assert!(matches!(w.tick().unwrap().outcome, Outcome::Failed(_)));
    w.fake.wait(SignedDuration::from_secs(20));
    assert!(w.tick().is_none());
    w.fake.wait(MINUTE);
    assert!(w.tick().is_some());
}

#[test]
fn a_full_read_doesnt_cost_the_next_minute() {
    let w = World::new(200);
    w.fake.seconds.set(5);
    w.tick().unwrap();
    let took = w.fake.now.get() - START;
    assert!((31..60).contains(&took), "{took}");
    w.fake.wait(SignedDuration::from_secs(59 - took));
    assert_eq!(w.tick().unwrap().kind, Kind::Quick);
}

#[test]
fn a_check_that_takes_too_long_gives_up() {
    let w = World::new(500);
    w.fake.seconds.set(30);
    let report = w.tick().unwrap();
    assert!(matches!(report.outcome, Outcome::Failed(e) if e.contains("too long")));
    // It stops in time for the next one.
    assert!(w.fake.now.get() - START < 180);
    assert!(w.status().list.is_none());
    w.fake.seconds.set(0);
    w.fake.wait(MINUTE);
    assert_eq!(w.tick().unwrap().outcome, Outcome::Ok);
}

#[test]
fn the_last_request_ends_in_time() {
    for threads in [200, 250, 300] {
        for seconds in 10..=30 {
            let w = World::new(threads);
            w.fake.seconds.set(seconds);
            w.tick().unwrap();
            let took = w.fake.now.get() - START;
            assert!(took <= 180, "{took}: {threads} threads, {seconds} seconds");
        }
    }
}

#[test]
fn a_check_that_was_cut_off_is_followed_by_a_full_one() {
    let w = World::new(200);
    w.tick().unwrap();
    w.fake.wait(MINUTE);
    (1000..1060).for_each(|id| w.fake.notify(id));
    // Cloudflare stops the check after it saved the first page.
    let time = w.fake.clock();
    ready(w.store.take_turn(time, MINUTE)).unwrap().unwrap();
    let check = ready(w.store.begin_check(Kind::Quick, time)).unwrap();
    let page = ready(
        w.fake
            .get("notifications?all=true&per_page=50&page=1", None),
    )
    .unwrap();
    ready(w.store.save_page(check, &page.body, time)).unwrap();

    w.fake.wait(MINUTE);
    let report = w.tick().unwrap();
    assert_eq!((report.kind, report.new_arrivals), (Kind::Full, 10));
}

#[test]
fn memory_that_cant_be_read_only_costs_a_full_check() {
    let w = World::new(5);
    let turn = ready(w.store.take_turn(w.fake.clock(), MINUTE))
        .unwrap()
        .unwrap();
    ready(w.store.end_turn(&turn, "{\"other\":1}", w.fake.clock())).unwrap();
    assert_eq!(w.tick().unwrap().kind, Kind::Full);
}

#[test]
fn it_knows_if_only_the_limit_makes_it_wait() {
    let waits = |left: i64, pause: Option<(&'static str, i64)>| {
        let fake = Fake::new(3);
        let store = Store::in_memory().unwrap();
        let mut headers = vec![
            ("x-ratelimit-limit", "5000".to_string()),
            ("x-ratelimit-remaining", left.to_string()),
            ("x-ratelimit-reset", (START + 1800).to_string()),
        ];
        headers.extend(pause.map(|(name, seconds)| (name, seconds.to_string())));
        *fake.refuse.borrow_mut() = Some(Response::new(403, &headers, String::new()));
        ready(run(fake.clone(), &store, || fake.clock())).unwrap();
        let after = |seconds| fake.clock() + SignedDuration::from_secs(seconds);
        [60, 180, 1800].map(|seconds| ready(is_limit_used_up(&store, after(seconds))).unwrap())
    };
    assert_eq!(
        waits(0, None),
        [true, true, false],
        "until the limit starts again"
    );
    assert_eq!(waits(0, Some(("retry-after", 120))), [false, true, false]);
    assert_eq!(
        waits(0, Some(("x-poll-interval", 120))),
        [false, true, false]
    );
    assert_eq!(waits(4000, None), [false, false, false]);
}

#[test]
fn lookups_wait_for_the_backoff_too() {
    let fake = Fake::new(3);
    let store = Store::in_memory().unwrap();
    let check = || ready(run(fake.clone(), &store, || fake.clock())).unwrap();
    fake.down.set(true);
    for minutes in [1, 2] {
        assert!(check().is_some());
        fake.wait(SignedDuration::from_mins(minutes));
    }
    // The third failure in a row is a wait of four minutes.
    fake.down.set(false);
    let headers = [
        ("x-ratelimit-limit", "5000".to_string()),
        ("x-ratelimit-remaining", "0".to_string()),
        ("x-ratelimit-reset", (START + 1800).to_string()),
    ];
    *fake.refuse.borrow_mut() = Some(Response::new(403, &headers, String::new()));
    assert!(check().is_some());
    let after = |minutes| fake.clock() + SignedDuration::from_mins(minutes);
    let goes_on = |minutes| ready(is_limit_used_up(&store, after(minutes))).unwrap();
    assert_eq!([3, 4].map(goes_on), [false, true]);
}

#[test]
fn a_pause_doesnt_begin_again_without_an_answer() {
    let fake = Fake::new(3);
    let store = Store::in_memory().unwrap();
    let check = || ready(run(fake.clone(), &store, || fake.clock())).unwrap();
    let pause = [("retry-after", "600".to_string())];
    *fake.refuse.borrow_mut() = Some(Response::new(403, &pause, String::new()));
    assert!(check().is_some());
    fake.wait(SignedDuration::from_secs(599));
    assert!(check().is_none());
    fake.wait(SignedDuration::from_secs(1));
    fake.down.set(true);
    assert!(check().is_some());
    // Two failures in a row are a wait of two minutes.
    fake.wait(SignedDuration::from_secs(120));
    assert!(check().is_some());
}
