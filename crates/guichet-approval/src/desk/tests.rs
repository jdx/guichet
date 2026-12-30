use super::*;
use crate::github::Answer;
use futures_executor::block_on;
use jdx_err::err;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;

const REPOSITORY: &str = "example/app";

fn commit(letter: char) -> String {
    letter.to_string().repeat(40)
}

/// GitHub with a stack of three: #1, then #2, then #3.
struct Hub {
    pulls: RefCell<HashMap<u64, Value>>,
    stack: RefCell<Vec<u64>>,
    /// Commits that were marked, in their order.
    marks: RefCell<Vec<String>>,
    /// What happens when a mark for this commit is sent.
    broken: RefCell<HashMap<String, Broken>>,
}

#[derive(Clone, Copy)]
enum Broken {
    Refuses,
    LosesAnswer,
}

fn pull(number: u64, head: char, into: &str, base: char) -> Value {
    json!({
        "number": number,
        "title": "Change something",
        "state": "open",
        "merged_at": null,
        "updated_at": "2026-01-02T03:04:05Z",
        "user": {"login": "someone"},
        "head": {"ref": format!("part-{number}"), "sha": commit(head), "repo": repo()},
        "base": {"ref": into, "sha": commit(base), "repo": repo()},
        "stack": {"number": 7, "position": number, "base": {"ref": "main"}},
        "commits": 1,
    })
}

fn repo() -> Value {
    json!({"full_name": REPOSITORY, "default_branch": "main"})
}

impl Hub {
    fn new() -> Self {
        Self {
            pulls: RefCell::new(HashMap::from([
                (1, pull(1, 'a', "main", '0')),
                (2, pull(2, 'b', "part-1", 'a')),
                (3, pull(3, 'c', "part-2", 'b')),
            ])),
            stack: RefCell::new(vec![1, 2, 3]),
            marks: RefCell::default(),
            broken: RefCell::default(),
        }
    }

    fn change(&self, number: u64, change: impl Fn(&mut Value)) {
        change(self.pulls.borrow_mut().get_mut(&number).unwrap());
    }

    fn shown(&self, numbers: &[u64]) -> Vec<Shown> {
        block_on(async {
            let api = Api(self);
            let mut shown = Vec::new();
            for number in numbers {
                let pull = api.pull(REPOSITORY, *number).await.unwrap();
                let below = api.below(REPOSITORY, &pull).await.unwrap();
                shown.push(Shown::of(REPOSITORY, &pull, &below));
            }
            shown
        })
    }

    fn approve(&self, log: &Log, targets: &[Target], shown: &[Shown]) -> Vec<Outcome> {
        let confirmed = Confirmed {
            api: Api(self),
            keeper: log,
            action: Action::Approve,
            targets,
            shown: Some(shown),
            id: "confirmation",
            passkey: "phone",
            passkey_id: "id",
        };
        block_on(confirmed.settle_all())
    }

    /// Show `numbers`, let something change, and approve what was shown.
    fn after(&self, numbers: &[u64], change: impl Fn(&Self)) -> Vec<Outcome> {
        let shown = self.shown(numbers);
        change(self);
        self.approve(&Log::default(), &targets(&shown), &shown)
    }
}

fn targets(shown: &[Shown]) -> Vec<Target> {
    shown.iter().map(|shown| shown.target.clone()).collect()
}

fn done(outcomes: &[Outcome]) -> Vec<bool> {
    outcomes.iter().map(|outcome| outcome.done).collect()
}

impl Host for Hub {
    async fn query(&self, _: &str, _: &Value) -> Result<Answer> {
        unreachable!("an approval doesn't need it")
    }

    async fn read(&self, _: &str, path: &str) -> Result<Answer> {
        let path = path.strip_prefix("/repos/example/app/").unwrap();
        let path = path.split('?').next().unwrap();
        let parts: Vec<_> = path.split('/').collect();
        let pulls = self.pulls.borrow();
        let get = |number: &str| &pulls[&number.parse().unwrap()];
        let body = match parts[..] {
            ["pulls", number] => get(number).clone(),
            ["pulls", number, "commits"] => {
                let pull = get(number);
                json!([{"sha": pull["head"]["sha"], "parents": [{"sha": pull["base"]["sha"]}]}])
            }
            ["stacks", "7"] => {
                let entries = (self.stack.borrow().iter())
                    .map(|n| json!({"number": n, "state": pulls[n]["state"]}))
                    .collect::<Vec<_>>();
                json!({ "pull_requests": entries })
            }
            ["commits", sha, "check-runs"] => {
                let marked = self.marks.borrow().iter().any(|c| c == sha);
                let run = json!({
                    "id": 1, "name": "owner-approval", "head_sha": sha,
                    "conclusion": "success", "app": {"id": 5},
                });
                json!({
                    "total_count": usize::from(marked),
                    "check_runs": if marked { vec![run] } else { vec![] },
                })
            }
            ["commits", _, "status"] => json!({"state": "pending", "total_count": 0}),
            _ => return Err(err!("unexpected path {path}")),
        };
        Ok(Answer::new(200, None, serde_json::to_vec(&body)?))
    }

    async fn send_mark(&self, _: &str, body: &Value) -> Result<Answer, MarkError> {
        let sha = body["head_sha"].as_str().unwrap().to_string();
        let broken = self.broken.borrow().get(&sha).copied();
        match broken {
            Some(Broken::Refuses) => return Err(MarkError::Refused(err!("no"))),
            Some(Broken::LosesAnswer) => return Err(MarkError::Unconfirmed(err!("lost"))),
            None => {}
        }
        self.marks.borrow_mut().push(sha.clone());
        let mut answer = body.clone();
        answer["id"] = json!(9);
        answer["app"] = json!({"id": 5});
        Ok(Answer::new(201, None, serde_json::to_vec(&answer).unwrap()))
    }

    fn own_check(&self) -> (&str, u64) {
        ("owner-approval", 5)
    }
}

#[derive(Default)]
struct Log {
    entries: RefCell<Vec<Entry>>,
    full: bool,
}

impl Keeper for Log {
    fn now(&self) -> Timestamp {
        Timestamp::UNIX_EPOCH
    }

    async fn log(&self, entry: &Entry) -> Result<()> {
        ensure!(!self.full, "the disk is full");
        self.entries.borrow_mut().push(entry.clone());
        Ok(())
    }

    fn entries(&self) -> Result<Vec<Entry>> {
        Ok(self.entries.borrow().clone())
    }

    fn drop_go_ahead(&self, _: &Target, _: Option<&str>, _: &[Target]) -> Result<bool> {
        Ok(false)
    }
}

#[test]
fn a_stack_is_approved_from_the_lowest_one_up() {
    let hub = Hub::new();
    let outcomes = hub.after(&[3, 1, 2], |_| {});
    assert_eq!(done(&outcomes), [true; 3], "{outcomes:?}");
    assert_eq!(*hub.marks.borrow(), [commit('a'), commit('b'), commit('c')]);
}

#[test]
fn the_lowest_one_is_approved_without_those_above() {
    let hub = Hub::new();
    assert_eq!(done(&hub.after(&[1], |_| {})), [true]);
    assert_eq!(*hub.marks.borrow(), [commit('a')]);
}

#[test]
fn an_upper_one_needs_those_below() {
    let hub = Hub::new();
    let outcomes = hub.after(&[2], |_| {});
    assert_eq!(done(&outcomes), [false]);
    assert!(outcomes[0].message.contains("on top of #1"), "{outcomes:?}");
    assert!(hub.marks.borrow().is_empty());
}

/// Nothing that changed after it was shown may be approved.
#[test]
fn what_changed_after_the_page_is_not_approved() {
    type Case = (&'static str, u64, fn(&mut Value), [bool; 3]);
    let cases: [Case; 8] = [
        (
            "a new commit",
            3,
            |p| p["head"]["sha"] = json!(commit('d')),
            [true, true, false],
        ),
        // Then #2 isn't up to date with it, and #3 is on top of both.
        (
            "a new commit below",
            1,
            |p| p["head"]["sha"] = json!(commit('d')),
            [false; 3],
        ),
        (
            "it was closed",
            3,
            |p| p["state"] = json!("closed"),
            [true, true, false],
        ),
        (
            "it was merged",
            3,
            |p| p["merged_at"] = json!("2026-01-02T03:04:05Z"),
            [true, true, false],
        ),
        (
            "another base commit",
            1,
            |p| p["base"]["sha"] = json!(commit('e')),
            [false; 3],
        ),
        (
            "another branch",
            1,
            |p| p["base"]["ref"] = json!("release"),
            [false; 3],
        ),
        (
            "straight into the default branch",
            3,
            |p| {
                p["base"]["ref"] = json!("main");
                p["stack"] = Value::Null;
            },
            [true, true, false],
        ),
        (
            "out of the stack",
            3,
            |p| p["stack"] = Value::Null,
            [true, true, false],
        ),
    ];
    for (what, number, change, expected) in cases {
        let hub = Hub::new();
        let outcomes = hub.after(&[1, 2, 3], |hub| hub.change(number, change));
        assert_eq!(done(&outcomes), expected, "{what}: {outcomes:?}");
        let marked = expected.iter().filter(|done| **done).count();
        assert_eq!(hub.marks.borrow().len(), marked, "{what}");
    }
}

#[test]
fn another_one_put_into_the_stack_is_not_covered() {
    let hub = Hub::new();
    let outcomes = hub.after(&[1, 2, 3], |hub| {
        // #4 goes between #1 and #2, and everything is up to date again.
        hub.pulls
            .borrow_mut()
            .insert(4, pull(4, 'd', "part-1", 'a'));
        hub.change(2, |p| {
            p["base"]["ref"] = json!("part-4");
            p["base"]["sha"] = json!(commit('d'));
        });
        *hub.stack.borrow_mut() = vec![1, 4, 2, 3];
    });
    assert_eq!(done(&outcomes), [true, false, false], "{outcomes:?}");
    assert_eq!(*hub.marks.borrow(), [commit('a')]);
}

/// Even if what it goes into looks the same, and all of them have an approval.
#[test]
fn another_order_below_is_not_covered() {
    let hub = Hub::new();
    let mut shown = hub.shown(&[1, 2, 3]);
    shown[2].below.remove(0);
    let outcomes = hub.approve(&Log::default(), &targets(&shown), &shown);
    assert_eq!(done(&outcomes), [true, true, false], "{outcomes:?}");
    assert!(outcomes[2].message.contains("on top of has changed"));
}

/// The lower one has its approval already, so only the upper one is confirmed.
#[test]
fn another_base_of_the_stack_is_not_covered() {
    type Case = (&'static str, fn(&Hub), bool);
    let cases: [Case; 3] = [
        ("nothing", |_| {}, true),
        (
            "another commit",
            |hub| hub.change(1, |p| p["base"]["sha"] = json!(commit('e'))),
            false,
        ),
        (
            "another default branch",
            |hub| {
                for number in [1, 2, 3] {
                    hub.change(number, |p| {
                        p["base"]["repo"]["default_branch"] = json!("next");
                        p["stack"]["base"]["ref"] = json!("next");
                    });
                }
                hub.change(1, |p| p["base"]["ref"] = json!("next"));
            },
            false,
        ),
    ];
    for (what, change, approved) in cases {
        let hub = Hub::new();
        hub.marks.borrow_mut().push(commit('a'));
        let outcomes = hub.after(&[2], change);
        assert_eq!(done(&outcomes), [approved], "{what}: {outcomes:?}");
        assert_eq!(hub.marks.borrow().len(), 1 + usize::from(approved));
        if !approved {
            let message = &outcomes[0].message;
            assert!(message.contains("its stack goes into"), "{message}");
        }
    }
}

#[test]
fn what_was_not_shown_is_not_approved() {
    let hub = Hub::new();
    let shown = hub.shown(&[1, 2]);
    let outcomes = hub.approve(&Log::default(), &targets(&shown), &shown[1..]);
    assert_eq!(done(&outcomes), [false, false], "{outcomes:?}");
    assert!(hub.marks.borrow().is_empty());
}

#[test]
fn one_that_fails_stops_those_above_but_not_below() {
    for (broken, unclear, event) in [
        (Broken::Refuses, false, Event::Refused),
        (Broken::LosesAnswer, true, Event::Unconfirmed),
    ] {
        let hub = Hub::new();
        hub.broken.borrow_mut().insert(commit('b'), broken);
        let shown = hub.shown(&[1, 2, 3]);
        let log = Log::default();
        let outcomes = hub.approve(&log, &targets(&shown), &shown);
        assert_eq!(done(&outcomes), [true, false, false], "{outcomes:?}");
        assert_eq!(outcomes[1].unclear, unclear);
        assert_eq!(*hub.marks.borrow(), [commit('a')]);
        // The log says the same about each of them.
        let last = |number| {
            let entries = log.entries.borrow();
            let of = entries.iter().rfind(|entry| entry.number == Some(number));
            of.unwrap().event
        };
        assert_eq!(
            [last(1), last(2), last(3)],
            [Event::Approved, event, Event::Refused]
        );
    }
}

#[test]
fn nothing_is_marked_without_the_log() {
    let hub = Hub::new();
    let shown = hub.shown(&[1]);
    let log = Log {
        full: true,
        ..Log::default()
    };
    assert_eq!(done(&hub.approve(&log, &targets(&shown), &shown)), [false]);
    assert!(hub.marks.borrow().is_empty());
}

#[test]
fn a_list_that_is_not_clear_is_refused() {
    let one = Target {
        repository: REPOSITORY.into(),
        number: 1,
        commit: commit('a'),
    };
    let newer = Target {
        commit: commit('b'),
        ..one.clone()
    };
    let known = |name: &str| name == REPOSITORY;
    let both = [one.clone(), newer];
    assert!(check(Action::Approve, std::slice::from_ref(&one), known).is_ok());
    assert!(check(Action::Approve, &[], known).is_err());
    assert!(check(Action::Approve, &both, known).is_err());
    assert!(check(Action::Withdraw, &both, known).is_ok());
    assert!(check(Action::Withdraw, &[one.clone(), one.clone()], known).is_err());
    assert!(check(Action::Approve, std::slice::from_ref(&one), |_| false).is_err());
    let many: Vec<_> = (1..=51)
        .map(|number| Target {
            number,
            ..one.clone()
        })
        .collect();
    assert!(check(Action::Approve, &many[..50], known).is_ok());
    assert!(check(Action::Approve, &many, known).is_err());
}
