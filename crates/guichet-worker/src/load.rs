//! A hundred open pull requests for some hours, to see that the looks keep up.

use crate::budget::Lookups;
use crate::pulls::{APPROVAL_CHECK, REVIEWERS, Settings, run};
use guichet_core::CHANGE_SETTLES;
use guichet_github::{GitHub, Response};
use guichet_store::{Pull, Pulls, Store, ready};
use jdx_err::Result;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};

const START: i64 = 1_800_000_000;
const PULLS: u64 = 100;
const LIMIT: i64 = 5000;
/// GitHub takes about so long for an answer.
const ANSWER_MS: i64 = 330;
const DAY: i64 = 24 * 60;

/// All times are minutes since the start.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    /// A commit every hour, and a comment 20 and 40 minutes after it.
    Active,
    Ready,
    Failed,
    /// Failed too, and nothing has changed for days.
    Old,
    /// No check shows up until [`SHOWS_UP`]. GitHub doesn't count that as a change.
    Slow,
}

const SHOWS_UP: i64 = 60;

/// The first `active` are active, and the others are shared out.
fn kind(number: u64, active: u64) -> Kind {
    match number {
        n if n <= active => Kind::Active,
        n if n > PULLS - 5 => Kind::Slow,
        n => [Kind::Ready, Kind::Failed, Kind::Old][n as usize % 3],
    }
}

/// The newest commit of a pull request at that time, and when something last changed.
fn state(number: u64, active: u64, minute: i64) -> (i64, i64) {
    let n = number as i64;
    match kind(number, active) {
        Kind::Active => {
            let commit = (minute - n * 3).div_euclid(60) * 60 + n * 3;
            (commit, commit + (minute - commit) / 20 * 20)
        }
        Kind::Ready | Kind::Failed => (-n * 10, -n * 5),
        Kind::Old => (-n * DAY, -n * DAY / 10),
        Kind::Slow => (-n, -n),
    }
}

/// The checks of a new commit take so many minutes.
const CHECKS: i64 = 10;

struct World {
    active: u64,
    now: Cell<i64>,
    left: Cell<i64>,
    /// How many requests counted in the last minute.
    paid: Cell<i64>,
    /// When each one was looked at the last time.
    looks: RefCell<BTreeMap<u64, Timestamp>>,
    store: Store,
}

fn time(ms: i64) -> Timestamp {
    Timestamp::from_millisecond(START * 1000 + ms).unwrap()
}

fn at(minute: i64) -> Timestamp {
    time(minute * 60_000)
}

fn repo(number: u64) -> u64 {
    number % 10
}

impl World {
    fn new(active: u64) -> Self {
        Self {
            active,
            now: Cell::new(0),
            left: Cell::new(LIMIT),
            paid: Cell::new(0),
            looks: RefCell::default(),
            store: Store::in_memory().unwrap(),
        }
    }

    fn body(&self, path: &str) -> Value {
        let minute = self.now.get() / 60_000;
        if path == "user" {
            return json!({ "login": "me", "type": "User" });
        }
        if path.starts_with("search") {
            // One page is full, so guichet asks for the next one.
            let is_first = path.ends_with("&page=1");
            let items = (1..=PULLS).filter(|_| is_first).map(|n| {
                json!({ "repository_url": format!("https://api.github.com/repos/example/r{}", repo(n)),
                    "number": n, "title": "Example", "updated_at": at(state(n, self.active, minute).1) })
            });
            return json!({ "total_count": PULLS, "incomplete_results": false,
                "items": items.collect::<Vec<_>>() });
        }
        let parts: Vec<&str> = path.split(['/', '?']).collect();
        match parts[3..] {
            ["pulls", number] => {
                let number: u64 = number.parse().unwrap();
                let (commit, updated) = state(number, self.active, minute);
                // Half of the repositories require the user's approval.
                let merge = if repo(number) < 5 { "blocked" } else { "clean" };
                json!({ "state": "open", "draft": false, "updated_at": at(updated),
                    "author_association": "OWNER", "mergeable": true, "mergeable_state": merge,
                    "additions": 5, "deletions": 2, "labels": [],
                    "head": { "sha": format!("{number}x{commit}") },
                    "base": { "ref": "main", "sha": "low",
                        "repo": { "id": repo(number) + 1, "full_name": parts[1..3].join("/"), "default_branch": "main" } } })
            }
            ["commits", sha, "check-runs", _] => {
                let (number, commit) = sha.split_once('x').unwrap();
                let mut commit: i64 = commit.parse().unwrap();
                let kind = kind(number.parse().unwrap(), self.active);
                if kind == Kind::Slow {
                    if minute < SHOWS_UP {
                        return json!({ "total_count": 0, "check_runs": [] });
                    }
                    commit = SHOWS_UP;
                }
                let ends = |name: &str, app: &str, minutes, result: &str| {
                    let is_done = minute >= commit + minutes;
                    json!({ "name": name, "head_sha": sha, "started_at": at(commit),
                        "conclusion": is_done.then_some(result), "app": { "id": 1, "slug": app },
                        "output": { "title": null, "summary": null } })
                };
                let result = match kind {
                    Kind::Active | Kind::Ready | Kind::Slow => "success",
                    Kind::Failed | Kind::Old => "failure",
                };
                let runs = [
                    ends("test", "github-actions", CHECKS, result),
                    ends("CodeRabbit", "coderabbitai", CHECKS / 2, "success"),
                ];
                json!({ "total_count": 2, "check_runs": runs })
            }
            ["commits", _, "status", _] => json!({ "total_count": 0, "statuses": [] }),
            ["rules", ..] => json!([{ "type": "required_status_checks", "parameters":
                { "required_status_checks": [{ "context": APPROVAL_CHECK }] } }]),
            ["branches", _] => {
                json!({ "protection": { "required_status_checks": { "checks": [] } } })
            }
            ["pulls" | "issues", _, "comments" | "reviews", _] => json!([]),
            _ => panic!("{path}"),
        }
    }

    /// What happens in one minute.
    fn run(&self, minute: i64) {
        self.now.set(minute * 60_000 + 3000);
        self.paid.set(0);
        if minute % 60 == 0 {
            self.left.set(LIMIT);
        }
        // Catching, who is waiting, and whatever else uses the limit.
        self.left.set(self.left.get() - 15);
        self.now.set(self.now.get() + 5000);
        let settings = Settings {
            machines: "",
            reviewers: REVIEWERS,
            approval_check: APPROVAL_CHECK,
        };
        let clock = || time(self.now.get());
        let github = Lookups::new(self, None, clock());
        ready(run(&github, &self.store, &settings, clock)).unwrap();
        assert!(
            self.now.get() < minute * 60_000 + 57_000,
            "the next run begins"
        );
    }

    fn pulls(&self, minute: i64) -> Pulls {
        let hours = SignedDuration::from_hours(4);
        ready(self.store.pulls(hours, time(minute * 60_000 + 59_000))).unwrap()
    }
}

impl GitHub for World {
    async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        // A look begins with this. The same request at its end has an ETag.
        if let ["repos", _, _, "pulls", number] = path.split('/').collect::<Vec<_>>()[..]
            && etag.is_none()
        {
            let number = number.parse().unwrap();
            self.looks.borrow_mut().insert(number, time(self.now.get()));
        }
        self.now.set(self.now.get() + ANSWER_MS);
        let body = self.body(path).to_string();
        let mut hash = DefaultHasher::new();
        body.hash(&mut hash);
        let new = hash.finish().to_string();
        let is_same = etag == Some(&new);
        let is_search = path.starts_with("search");
        if !is_same && !is_search {
            self.left.set(self.left.get() - 1);
            self.paid.set(self.paid.get() + 1);
        }
        let hour = 3600 * 1000;
        let reset = START + (self.now.get().div_euclid(hour) + 1) * 3600;
        let resource = if is_search { "search" } else { "core" };
        let headers = [
            ("etag", new),
            ("x-ratelimit-limit", LIMIT.to_string()),
            ("x-ratelimit-remaining", self.left.get().to_string()),
            ("x-ratelimit-reset", reset.to_string()),
            ("x-ratelimit-resource", resource.into()),
        ];
        let (status, body) = if is_same {
            (304, String::new())
        } else {
            (200, body)
        };
        Ok(Response::new(status, &headers, body))
    }
}

fn number(pull: &Pull) -> u64 {
    pull.name.split_once('#').unwrap().1.parse().unwrap()
}

/// Some hours. Returns when all were seen for the first time, how many requests counted in
/// an hour after that, and what went wrong.
fn hours(active: u64) -> (Option<i64>, i64, BTreeMap<String, u32>) {
    const WARM: i64 = 30;
    const END: i64 = 150;
    let world = World::new(active);
    let kind = |n| kind(n, active);
    let mut problems: BTreeMap<String, u32> = BTreeMap::new();
    let mut problem = |text: String| *problems.entry(text).or_default() += 1;
    let (mut first, mut paid) = (None, 0);
    for minute in 0..END {
        world.run(minute);
        let pulls = world.pulls(minute);
        let is_ready = |n: u64| pulls.ready.iter().any(|pull| number(pull) == n);
        let unseen = |pull: &Pull| pull.why.iter().any(|why| why.contains("hasn't looked"));
        let mut quiet = (1..=PULLS).filter(|n| kind(*n) == Kind::Ready);
        if first.is_none() && !pulls.rest.iter().any(unseen) && quiet.all(is_ready) {
            first = Some(minute);
        }
        let all = (pulls.ready.iter().chain(&pulls.ci))
            .chain(&pulls.unreviewed)
            .chain(&pulls.stuck)
            .chain(&pulls.rest);
        let all: BTreeSet<_> = all.map(number).collect();
        if !all.into_iter().eq(1..=PULLS) {
            problem("some are gone".into());
        }
        for pull in &pulls.ready {
            let n = number(pull);
            let looked = world.looks.borrow()[&n];
            let then = (looked.as_second() - START) / 60;
            if looked.duration_since(at(state(n, active, then).1)) < CHANGE_SETTLES {
                problem("listed as ready after a look that was too early".into());
            }
            let age = minute - state(n, active, minute).0;
            // The search finds a new commit within five minutes.
            let is_wrong = match kind(n) {
                Kind::Active | Kind::Ready => (7..CHECKS).contains(&age),
                Kind::Slow => minute < SHOWS_UP + CHECKS,
                Kind::Failed | Kind::Old => true,
            };
            if is_wrong {
                problem("listed as ready too early".into());
            }
        }
        if minute < WARM {
            continue;
        }
        paid += world.paid.get();
        if pulls.behind > 0 {
            problem("late".into());
        }
        for n in 1..=PULLS {
            let (commit, updated) = state(n, active, minute);
            let should = match kind(n) {
                Kind::Active | Kind::Ready => {
                    minute >= commit + CHECKS + 8 && minute >= updated + 8
                }
                Kind::Slow => {
                    // A look comes after a sixth of the time without a change.
                    let looked = (world.looks.borrow()[&n].as_second() - START) / 60;
                    if minute < SHOWS_UP && minute - looked > (looked - updated) / 6 + 2 {
                        problem("without checks, and not looked at in time".into());
                    }
                    let ends = SHOWS_UP + CHECKS;
                    minute >= ends + (ends - updated) / 6 + 2
                }
                Kind::Failed | Kind::Old => false,
            };
            if should && !is_ready(n) {
                problem(format!("{:?} isn't listed as ready", kind(n)));
            }
        }
        if pulls.rest.iter().chain(&pulls.stuck).any(unseen) {
            problem("not looked at for a while".into());
        }
    }
    (first, paid * 60 / (END - WARM), problems)
}

#[test]
fn a_hundred_pull_requests_are_looked_at_in_time() {
    let (first, paid, problems) = hours(20);
    println!("steady: {first:?} {paid} {problems:?}");
    assert!(problems.is_empty(), "{problems:?}");
    assert!(first.is_some_and(|minute| minute <= 10), "{first:?}");
    assert!(paid < LIMIT / 2, "{paid}");
}

#[test]
fn a_very_busy_day_stays_below_the_limit() {
    let (first, paid, problems) = hours(60);
    println!("busy: {first:?} {paid} {problems:?}");
    // Some looks are a few minutes late, but nothing is wrong or forgotten.
    let is_late = |text: &String| text == "late" || text == "Active isn't listed as ready";
    assert!(problems.keys().all(is_late), "{problems:?}");
    assert!(first.is_some_and(|minute| minute <= 10), "{first:?}");
    assert!(paid <= LIMIT * 2 / 3, "{paid}");
}
