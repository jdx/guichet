//! What becomes of a go-ahead. Whatever is new has to stop the merge every time.

use super::look::{check_run, comment};
use super::when_done::setup as empty;
use super::*;
use crate::github::{Api, until, wait};
use crate::pending;
use guichet_approval::pending::Memory;
use jiff::SignedDuration;

/// A pull request that has a go-ahead, with everything done except its CI.
fn setup() -> Setup {
    let setup = empty();
    setup.checks(None);
    let given = setup.confirm("when-done", &seven()).json();
    assert_eq!(given["outcomes"][0]["done"], true, "{given}");
    setup.round();
    assert!(setup.waits("final is still running"));
    setup
}

impl Setup {
    fn checks(&self, ci: Option<&str>) {
        let checks = json!([
            check_run(Some("github-actions"), "final", ci),
            check_run(Some("coderabbitai"), "CodeRabbit", Some("SUCCESS")),
        ]);
        self.talk("checks", checks);
    }

    fn pass(&self) {
        self.checks(Some("SUCCESS"));
    }

    fn later(&self, time: SignedDuration) {
        self.ahead.fetch_add(time.as_secs(), Ordering::SeqCst);
    }

    /// The next look, after enough time that it isn't too soon for a mark.
    fn round(&self) {
        self.later(SignedDuration::from_mins(3));
        self.app.desk.round();
    }

    fn waits(&self, why: &str) -> bool {
        let Some(pending) = self.pending() else {
            return false;
        };
        let waits = self.app.desk.known(&pending).waits;
        pending.asks.is_empty() && waits.iter().any(|w| w.contains(why))
    }

    fn asks(&self, why: &str) -> bool {
        (self.pending()).is_some_and(|p| p.asks.iter().any(|a| a.contains(why)))
    }

    /// The results of the marks on GitHub, in order.
    fn conclusions(&self) -> Vec<String> {
        let marks = self.github.marks().into_iter();
        marks
            .map(|m| m["conclusion"].as_str().unwrap().to_string())
            .collect()
    }

    fn last_entry(&self) -> journal::Entry {
        let mut lines = journal::read(self.dir.path()).unwrap();
        lines.pop().unwrap().unwrap()
    }

    /// Say as an agent that commit `b` is covered.
    fn vouch(&self) {
        let mut word = comment(50, "User", "octo-agent");
        let body = format!(
            "guichet: {} is covered by the go-ahead\nIt fixes a typo.",
            commit('b')
        );
        word["body"] = body.into();
        self.talk("comments", json!([word]));
    }
}

#[test]
fn it_is_marked_once_everything_is_done() {
    let setup = setup();
    assert!(setup.github.marks().is_empty());
    let list = setup.list();
    assert!(list.contains("Waits for: "), "{list}");
    assert!(list.contains("final is still running"), "{list}");
    assert!(list.contains("Approve it right away"), "{list}");

    setup.pass();
    setup.github.world().merges_after = Some(2);
    setup.round();
    assert_eq!(setup.conclusions(), ["success"]);
    let mark = &setup.github.marks()[0];
    assert_eq!(mark["head_sha"], commit('a'));
    let summary = mark["output"]["summary"].as_str().unwrap();
    assert!(!summary.contains("exactly this commit"), "{summary}");
    assert_eq!(setup.pending(), None);
    let expected = [
        Event::GoAhead,
        Event::Approving,
        Event::Approved,
        Event::Merged,
    ];
    assert_eq!(setup.events()[1..], expected);
    assert_eq!(setup.last_entry().detail, None);
    let list = setup.list();
    assert!(list.contains("1 merged when done"), "{list}");
    assert!(!list.contains("Look at these again"), "{list}");
}

#[test]
fn a_later_harmless_fix_needs_no_second_approval() {
    let setup = setup();
    let fixed = json!({
        "filename": "src/lib.rs", "status": "modified", "patch": "@@ -1 +1 @@\n-one\n+three",
    });
    setup.github.push(7, &commit('b'));
    (setup.github.world().files_of).insert(7, vec![fixed]);
    setup.pass();
    setup.round();
    assert!(setup.waits("no agent has said"));
    assert!(setup.github.marks().is_empty());
    setup.vouch();
    setup.github.world().merges_after = Some(0);
    setup.round();
    assert_eq!(setup.conclusions(), ["success"]);
    assert_eq!(setup.github.marks()[0]["head_sha"], commit('b'));
    let list = setup.list();
    let compare = format!("{REPOSITORY}/compare/{}..{}", commit('a'), commit('b'));
    assert!(list.contains(&compare), "{list}");
}

/// Why the owner is asked, and what to do for that.
type Stop = (&'static str, fn(&Setup));

/// Everything that has to stop a merge.
fn stops() -> Vec<Stop> {
    vec![
        ("someone wrote something", |setup| {
            setup.talk("comments", json!([comment(1, "User", "someone")]));
        }),
        ("an unknown bot", |setup| {
            setup.talk("comments", json!([comment(1, "Bot", "stranger")]));
        }),
        ("touches Cargo.lock", |setup| {
            setup.github.push(7, &commit('b'));
            setup.github.files(7, &["src/lib.rs", "Cargo.lock"]);
            setup.vouch();
        }),
        ("the go-ahead has expired", |setup| {
            setup.later(SignedDuration::from_hours(72));
        }),
        ("the passkey that it was given with was removed", |setup| {
            setup.app.desk.passkeys.remove("phone").unwrap();
        }),
        ("closed without a fix", |setup| {
            let mut remark = comment(3, "Bot", "coderabbitai");
            remark["originalCommit"] = json!({ "oid": commit('a') });
            let thread = json!({
                "id": "T", "isResolved": true, "resolvedBy": { "login": "octo-agent" },
                "comments": { "totalCount": 1, "nodes": [remark] },
            });
            setup.talk("threads", json!([thread]));
        }),
        ("review threads to be resolved", |setup| {
            setup.github.world().threads_are_free = true;
        }),
    ]
}

#[test]
fn whatever_needs_the_owner_stops_it_for_good() {
    for (why, stop) in stops() {
        let setup = setup();
        setup.pass();
        stop(&setup);
        setup.round();
        assert!(setup.asks(why), "{why}: {:?}", setup.pending());
        // Also if the reason goes away again.
        for name in ["comments", "threads"] {
            setup.talk(name, json!([]));
        }
        setup.github.world().threads_are_free = false;
        setup.github.push(7, &commit('a'));
        setup.github.files(7, &["src/lib.rs"]);
        for _ in 0..3 {
            setup.round();
        }
        assert!(setup.github.marks().is_empty(), "{why}");
        assert_eq!(setup.last_entry().event, Event::Asked, "{why}");
        let list = setup.list();
        assert!(list.contains("doesn't cover it anymore"), "{why}: {list}");
        assert!(list.contains("Look closely"), "{why}: {list}");
    }
}

#[test]
fn what_is_new_after_the_mark_takes_it_back() {
    let someone = json!([comment(1, "User", "someone")]);
    let finding = json!([{
        "id": "T", "isResolved": false, "resolvedBy": null,
        "comments": { "totalCount": 1, "nodes": [comment(3, "Bot", "coderabbitai")] },
    }]);
    let running = json!([check_run(Some("github-actions"), "final", None)]);
    for (name, value, asks) in [
        ("comments", someone, vec!["someone wrote something"]),
        ("threads", finding, vec![]),
        ("checks", running, vec![]),
    ] {
        let setup = setup();
        setup.pass();
        setup.github.world().after_mark = Some((name, value));
        setup.round();
        assert_eq!(setup.conclusions(), ["success", "failure"], "{name}");
        let pending = setup.pending().unwrap();
        assert_eq!(pending.marked, None);
        assert_eq!(pending.asks, asks, "{name}");
        assert_eq!(setup.last_entry().event, Event::Withdrawn);
        // It isn't marked again while it is there.
        setup.round();
        assert_eq!(setup.conclusions().len(), 2, "{name}");
    }
}

#[test]
fn a_new_commit_after_the_mark_takes_it_back() {
    let setup = setup();
    setup.pass();
    setup.github.world().push_after_mark = Some(commit('b'));
    setup.round();
    assert_eq!(setup.conclusions(), ["success", "failure"]);
    // The next look decides about the new one.
    let pending = setup.pending().unwrap();
    assert_eq!((pending.marked, pending.asks), (None, vec![]));
    let marks = setup.github.marks();
    assert!(marks.iter().all(|m| m["head_sha"] == commit('a')));
}

#[test]
fn what_slips_through_is_reported() {
    let setup = setup();
    setup.pass();
    {
        let mut world = setup.github.world();
        // GitHub merges before the program looks the next time.
        world.merges_after = Some(0);
        let mut late = comment(2, "User", "later");
        late["createdAt"] = "2099-01-01T00:00:00Z".into();
        world.after_mark = Some(("comments", json!([comment(1, "User", "someone"), late])));
    }
    // The first look after the mark sees the comment, and GitHub merges with that answer.
    setup.round();
    assert_eq!(setup.last_entry().event, Event::Merged);
    let list = setup.list();
    assert!(list.contains("Look at these again"), "{list}");
    assert!(setup.pending().is_none_or(|p| p.marked.is_none()));

    // It was merged before the first look.
    let setup = self::setup();
    setup.pass();
    setup
        .github
        .change(7, |pull| pull["merged_at"] = Value::Null);
    let mut pending = setup.pending().unwrap();
    pending.marked = Some(commit('a'));
    pending::save(setup.dir.path(), &pending).unwrap();
    let mut late = comment(2, "User", "later");
    late["createdAt"] = "2099-01-01T00:00:00Z".into();
    setup.talk("comments", json!([comment(1, "User", "someone"), late]));
    setup.github.change(7, |pull| {
        pull["state"] = "closed".into();
        pull["merged_at"] = "2026-12-01T00:00:00Z".into();
    });
    setup.round();
    let entry = setup.last_entry();
    assert_eq!(entry.event, Event::Merged);
    // What came after the merge isn't in there.
    assert_eq!(entry.detail.as_deref(), Some("someone wrote something"));
    assert_eq!(setup.pending(), None);
    let list = setup.list();
    assert!(list.contains("Look at these again"), "{list}");
    // The log knows that, whatever GitHub does.
    setup.github.world().broken = Some(503);
    let list = setup.list();
    assert!(list.contains("GitHub can't be read now"), "{list}");
    assert!(list.contains("Look at these again"), "{list}");
    assert!(list.contains("someone wrote something"), "{list}");
}

#[test]
fn a_mark_does_not_stay_if_github_does_not_merge() {
    let setup = setup();
    setup.pass();
    setup.round();
    assert_eq!(setup.conclusions(), ["success", "failure"]);
    assert!(setup.asks("didn't merge it within a minute"));
}

#[test]
fn a_forgotten_mark_is_taken_back() {
    // The program was stopped between saving and marking, or right after the mark.
    let setup = setup();
    let mut pending = setup.pending().unwrap();
    pending.marked = Some(commit('a'));
    pending::save(setup.dir.path(), &pending).unwrap();
    setup.round();
    assert_eq!(setup.conclusions(), ["failure"]);
    assert_eq!(setup.pending().unwrap().marked, None);
    // The go-ahead still counts.
    setup.pass();
    setup.github.world().merges_after = Some(0);
    setup.round();
    assert_eq!(setup.conclusions(), ["failure", "success"]);
    assert_eq!(setup.pending(), None);
}

#[test]
fn an_unclear_mark_is_taken_back_until_that_works() {
    let setup = setup();
    setup.pass();
    setup.github.world().broken_marks = Some(502);
    setup.round();
    assert!(setup.events().contains(&Event::Unconfirmed));
    assert_eq!(setup.pending().unwrap().marked, Some(commit('a')));
    setup.github.world().broken_marks = None;
    setup.round();
    assert_eq!(setup.pending().unwrap().marked, None);
    assert_eq!(setup.conclusions().last().unwrap(), "failure");

    // If GitHub says no, there is nothing to take back.
    let setup = self::setup();
    setup.pass();
    setup.github.world().refused_mark = Some(commit('a'));
    setup.round();
    assert_eq!(setup.last_entry().event, Event::Refused);
    assert_eq!(setup.pending().unwrap().marked, None);
}

#[test]
fn withdrawing_stops_it() {
    let setup = setup();
    setup.pass();
    setup.confirm("withdraw", &seven());
    setup.round();
    assert_eq!(setup.conclusions(), ["failure"]);

    // An old mark that the owner doesn't see goes too, and with a new go-ahead as well.
    for action in ["withdraw", "when-done"] {
        let setup = self::setup();
        let mut pending = setup.pending().unwrap();
        pending.marked = Some(commit('c'));
        pending::save(setup.dir.path(), &pending).unwrap();
        setup.confirm(action, &seven());
        assert_eq!(setup.pending().unwrap().marked, Some(commit('c')));
        setup.round();
        let last = setup.github.marks().pop().unwrap();
        assert_eq!(last["conclusion"], "failure");
        assert_eq!(last["head_sha"], commit('c'));
        let gone = setup.pending().is_none();
        assert_eq!(gone, action == "withdraw");
    }
}

/// Look, and do something right after the first look, before the one that comes with the mark.
fn between_looks(setup: &Setup, change: impl FnOnce()) {
    let desk = &setup.app.desk;
    setup.later(SignedDuration::from_mins(3));
    let before = setup.github.world().queries;
    std::thread::scope(|scope| {
        // Without the turn, it can't go on to the mark.
        let turn = desk.turn();
        let looking = scope.spawn(|| desk.round());
        let known = || {
            let pending = setup.pending().unwrap();
            desk.known(&pending).waits.is_empty()
        };
        let until = Instant::now() + Duration::from_secs(30);
        while setup.github.world().queries == before || !known() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(1));
        }
        change();
        drop(turn);
        looking.join().unwrap();
    });
}

#[test]
fn it_looks_again_right_before_the_mark() {
    let setup = setup();
    setup.pass();
    between_looks(&setup, || {
        setup.talk("comments", json!([comment(1, "User", "someone")]));
    });
    assert!(setup.github.marks().is_empty());
    // Also if the comment is gone by the next round.
    setup.talk("comments", json!([]));
    setup.round();
    assert!(setup.asks("someone wrote something"));
    assert!(setup.github.marks().is_empty());

    // A withdrawal at that time counts too.
    let setup = self::setup();
    setup.pass();
    between_looks(&setup, || {
        pending::remove(setup.dir.path(), REPOSITORY, 7).unwrap();
    });
    assert!(setup.github.marks().is_empty());
    assert_eq!(setup.pending(), None);
}

/// Look, and do something when GitHub has a mark but hasn't answered yet.
fn during_mark(setup: &Setup, change: impl FnOnce()) {
    setup.github.world().hold_marks = true;
    setup.later(SignedDuration::from_mins(3));
    std::thread::scope(|scope| {
        let looking = scope.spawn(|| setup.app.desk.round());
        let until = Instant::now() + Duration::from_secs(10);
        while setup.github.marks().is_empty() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(1));
        }
        change();
        assert!(setup.github.world().hold_marks, "it took too long");
        setup.github.world().hold_marks = false;
        looking.join().unwrap();
    });
}

#[test]
fn a_withdrawal_after_the_mark_takes_it_back() {
    let setup = setup();
    setup.pass();
    during_mark(&setup, || {
        let mut pending = setup.pending().unwrap();
        assert_eq!(pending.marked, Some(commit('a')));
        pending.over = true;
        pending::save(setup.dir.path(), &pending).unwrap();
    });
    assert_eq!(setup.conclusions(), ["success", "failure"]);
    assert_eq!(setup.pending(), None);
    // It didn't wait for the end of the minute, which would ask.
    assert!(!setup.events().contains(&Event::Asked));
}

#[test]
fn a_github_that_cannot_be_read_marks_nothing() {
    let setup = setup();
    setup.pass();
    setup.github.world().broken = Some(503);
    setup.round();
    assert!(setup.waits("couldn't be looked at"));
    setup.later(SignedDuration::from_hours(1));
    setup.round();
    assert!(setup.pending().unwrap().asks.is_empty());
    setup.later(SignedDuration::from_hours(1));
    setup.round();
    assert!(setup.asks("couldn't be looked at for too long"));
    setup.github.world().broken = None;
    setup.round();
    assert!(setup.github.marks().is_empty());

    // It expires without GitHub too.
    let setup = self::setup();
    setup.github.world().broken = Some(503);
    setup.later(SignedDuration::from_hours(72));
    setup.round();
    assert!(setup.asks("the go-ahead has expired"));

    // One that works in between starts that again.
    let setup = self::setup();
    for _ in 0..3 {
        setup.github.world().broken = Some(503);
        setup.later(SignedDuration::from_mins(90));
        setup.round();
        setup.github.world().broken = None;
        setup.round();
    }
    assert!(setup.pending().unwrap().asks.is_empty());
}

#[test]
fn nothing_is_marked_without_the_log_or_a_place_to_save() {
    let setup = setup();
    setup.pass();
    let log = setup.dir.path().join(journal::FILE);
    let text = std::fs::read(&log).unwrap();
    std::fs::remove_file(&log).unwrap();
    std::fs::create_dir(&log).unwrap();
    setup.round();
    assert!(setup.github.marks().is_empty());
    assert_eq!(setup.pending().unwrap().marked, None);
    std::fs::remove_dir(&log).unwrap();
    std::fs::write(&log, text).unwrap();

    // The new version of the file can't be written.
    let dir = setup.dir.path().join("when-done");
    let file = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap();
    std::fs::create_dir(file.path().with_extension("new")).unwrap();
    setup.round();
    assert!(setup.github.marks().is_empty());
}

#[test]
fn a_mark_goes_even_if_nothing_can_be_logged() {
    let setup = setup();
    setup.pass();
    let log = setup.dir.path().join(journal::FILE);
    let mut text = Vec::new();
    during_mark(&setup, || {
        text = std::fs::read(&log).unwrap();
        std::fs::remove_file(&log).unwrap();
        std::fs::create_dir(&log).unwrap();
        setup.talk("comments", json!([comment(1, "User", "someone")]));
    });
    assert_eq!(setup.conclusions(), ["success", "failure"]);
    assert!(setup.asks("someone wrote something"));
    std::fs::remove_dir(&log).unwrap();
    std::fs::write(&log, text).unwrap();
    setup.round();
    assert_eq!(setup.pending().unwrap().marked, None);
    assert_eq!(setup.last_entry().event, Event::Withdrawn);
}

#[test]
fn a_mark_goes_even_if_its_file_cannot_be_read() {
    let setup = setup();
    setup.pass();
    let file = setup.dir.path().join("when-done/example+widget+7.json");
    during_mark(&setup, || std::fs::write(&file, "{").unwrap());
    assert_eq!(setup.conclusions(), ["success", "failure"]);
    assert_eq!(setup.last_entry().event, Event::Withdrawn);
}

#[test]
fn a_late_merge_is_reported_even_if_its_file_cannot_be_read() {
    let setup = setup();
    setup.pass();
    let file = setup.dir.path().join("when-done/example+widget+7.json");
    during_mark(&setup, || {
        std::fs::write(&file, "{").unwrap();
        setup.github.change(7, |pull| {
            pull["state"] = "closed".into();
            pull["merged_at"] = Timestamp::now().to_string().into();
        });
    });
    assert_eq!(setup.conclusions(), ["success", "failure"]);
    let entry = setup.last_entry();
    assert_eq!(entry.event, Event::Merged);
    assert!(entry.detail.is_some());
}

#[test]
fn a_withdrawal_reaches_github_even_if_its_go_ahead_stays() {
    let setup = setup();
    setup.confirm("approve", &seven());
    setup.confirm("when-done", &seven());
    // The new version of the file can't be written.
    let mut pending = setup.pending().unwrap();
    pending.marked = Some(commit('c'));
    pending::save(setup.dir.path(), &pending).unwrap();
    let file = setup.dir.path().join("when-done/example+widget+7.json");
    std::fs::create_dir(file.with_extension("new")).unwrap();
    let done = setup.confirm("withdraw", &seven()).json();
    let last = setup.github.marks().pop().unwrap();
    assert_eq!(last["conclusion"], "failure");
    assert_eq!(last["head_sha"], commit('a'));
    let outcome = &done["outcomes"][0];
    assert_eq!(outcome["done"], false, "{done}");
    let message = outcome["message"].to_string();
    assert!(
        message.contains("Approval withdrawn, but its go-ahead couldn't be ended"),
        "{message}"
    );

    // Once the file can be written again, it doesn't count anymore.
    std::fs::remove_dir(file.with_extension("new")).unwrap();
    setup.pass();
    let before = setup.github.marks().len();
    for _ in 0..3 {
        setup.round();
    }
    let new = setup.github.marks().split_off(before);
    assert!(new.iter().all(|m| m["conclusion"] == "failure"), "{new:?}");
    assert!(setup.asks("you approved or withdrew it after the go-ahead"));
}

#[test]
fn what_the_owner_does_later_ends_it() {
    let later = |event| {
        let mut entry = setup().last_entry();
        assert_eq!(entry.event, Event::GoAhead);
        entry.event = event;
        entry.confirmation = Some("another".into());
        entry
    };
    for (event, over) in [
        (Event::Withdrawing, true),
        (Event::Approved, true),
        (Event::Unconfirmed, true),
        // GitHub didn't take it.
        (Event::Refused, false),
    ] {
        // Before a mark.
        let setup = setup();
        setup.pass();
        setup.github.world().merges_after = Some(0);
        journal::append(setup.dir.path(), &later(event)).unwrap();
        setup.round();
        assert_eq!(setup.github.marks().is_empty(), over, "{event:?}");
    }

    // Right before it, and right after it.
    let setup = setup();
    setup.pass();
    between_looks(&setup, || {
        journal::append(setup.dir.path(), &later(Event::Withdrawing)).unwrap();
    });
    assert!(setup.github.marks().is_empty());
    let setup = self::setup();
    setup.pass();
    during_mark(&setup, || {
        journal::append(setup.dir.path(), &later(Event::Withdrawing)).unwrap();
    });
    assert_eq!(setup.conclusions(), ["success", "failure"]);
    assert!(setup.asks("you approved or withdrew it"));

    // One that the log doesn't have isn't sure either.
    let setup = self::setup();
    setup.pass();
    std::fs::write(setup.dir.path().join(journal::FILE), "").unwrap();
    setup.round();
    assert!(setup.github.marks().is_empty());
}

#[test]
fn a_merge_with_another_commit_is_reported() {
    let setup = setup();
    setup.pass();
    during_mark(&setup, || {
        setup.github.change(7, |pull| {
            pull["head"]["sha"] = commit('b').into();
            pull["state"] = "closed".into();
            pull["merged_at"] = Timestamp::now().to_string().into();
        });
    });
    let entry = setup.last_entry();
    assert_eq!(entry.event, Event::Merged);
    let detail = entry.detail.unwrap();
    assert!(
        detail.contains("another commit than the marked"),
        "{detail}"
    );
}

#[test]
fn what_is_over_is_forgotten() {
    let setup = setup();
    let pending = setup.pending().unwrap();
    let known = || setup.app.desk.known(&pending).looked_at.is_some();
    setup.round();
    assert!(known());
    setup.confirm("withdraw", &seven());
    setup.round();
    assert!(!known());
}

#[test]
fn a_damaged_one_does_not_hide_a_mark() {
    let setup = setup();
    setup.pass();
    setup.github.world().broken_marks = Some(502);
    setup.round();
    setup.github.world().broken_marks = None;
    assert_eq!(setup.pending().unwrap().marked, Some(commit('a')));
    setup.github.push(7, &commit('b'));
    let file = setup.dir.path().join("when-done/example+widget+7.json");
    std::fs::write(&file, "{").unwrap();
    // A page from before the mark only knows the newest commit.
    let newest = json!([target(7, &commit('b'))]);
    let done = setup.confirm("withdraw", &newest).json();
    let message = done["outcomes"][0]["message"].to_string();
    assert!(
        message.contains("another commit still has an approval"),
        "{message}"
    );
    assert!(file.exists());
    let page = setup.get(&format!("{CONFIRM_SEVEN}&action=withdraw")).text;
    let both = offered(&page).pop().unwrap();
    assert_eq!(both.as_array().unwrap().len(), 2, "{both}");
    let done = setup.confirm("withdraw", &both).json();
    assert!(!file.exists(), "{done}");
    let last = |digit| {
        let mut marks = setup.github.marks().into_iter();
        marks.rfind(|m| m["head_sha"] == commit(digit)).unwrap()["conclusion"].clone()
    };
    assert_eq!(last('a'), "failure");
}

#[test]
fn the_page_says_why_it_ended() {
    // Although its mark is still there.
    let setup = setup();
    setup.pass();
    setup.round();
    let mut pending = setup.pending().unwrap();
    pending.asks = vec!["someone wrote something".into()];
    pending.marked = Some(commit('a'));
    pending::save(setup.dir.path(), &pending).unwrap();
    setup.confirm("approve", &seven());
    pending::save(setup.dir.path(), &pending).unwrap();
    let list = setup.list();
    assert!(list.contains("Approved, not merged yet"), "{list}");
    assert!(list.contains("Your go-ahead ended: "), "{list}");
    assert!(list.contains("someone wrote something"), "{list}");

    // And if GitHub can't be read.
    setup.github.world().broken = Some(503);
    let can_merge = "It may still count as approved, so GitHub can merge it";
    let list = setup.list();
    assert!(list.contains(can_merge), "{list}");
    assert!(list.contains("GitHub can't be read now"), "{list}");
    assert!(list.contains("These need you"), "{list}");
    assert!(list.contains("someone wrote something"), "{list}");
}

#[test]
fn the_reason_to_stop_is_never_forgotten() {
    let why = "someone wrote something";
    for (log_works, restart) in [(true, false), (false, false), (true, true)] {
        let setup = setup();
        setup.pass();
        let log = setup.dir.path().join(journal::FILE);
        let new = (setup.dir.path()).join("when-done/example+widget+7.new");
        let mut text = Vec::new();
        during_mark(&setup, || {
            setup.talk("comments", json!([comment(1, "User", "someone")]));
            // Nothing can be saved, and perhaps not logged either.
            std::fs::create_dir(&new).unwrap();
            if !log_works {
                text = std::fs::read(&log).unwrap();
                std::fs::remove_file(&log).unwrap();
                std::fs::create_dir(&log).unwrap();
            }
        });
        assert_eq!(setup.conclusions(), ["success", "failure"]);
        assert!(setup.pending().unwrap().asks.is_empty());
        // All of it works again, and the comment is gone.
        std::fs::remove_dir(&new).unwrap();
        if !log_works {
            std::fs::remove_dir(&log).unwrap();
            std::fs::write(&log, text).unwrap();
        }
        setup.talk("comments", json!([]));
        if restart {
            let config = setup.app.desk.config.clone();
            let mut desk = Desk::new(config, &test_key(), setup.app.clock.clone()).unwrap();
            desk.pace = Duration::from_millis(1);
            for _ in 0..3 {
                setup.later(SignedDuration::from_mins(3));
                desk.round();
            }
        } else {
            for _ in 0..3 {
                setup.round();
            }
        }
        assert!(setup.asks(why), "{log_works} {restart}");
        let approvals = setup
            .conclusions()
            .iter()
            .filter(|c| *c == "success")
            .count();
        assert_eq!(approvals, 1, "{log_works} {restart}");
    }
}

#[test]
fn a_reason_that_could_not_be_kept_is_kept_later_and_shown() {
    let why = "someone wrote something";
    let setup = setup();
    setup.pass();
    let log = setup.dir.path().join(journal::FILE);
    let new = (setup.dir.path()).join("when-done/example+widget+7.new");
    let text = std::fs::read(&log).unwrap();
    setup.talk("comments", json!([comment(1, "User", "someone")]));
    // It can neither be saved nor logged.
    std::fs::create_dir(&new).unwrap();
    std::fs::remove_file(&log).unwrap();
    std::fs::create_dir(&log).unwrap();
    // The log is read before the comment, so this is what a look would do then.
    let pending = setup.pending().unwrap();
    assert!(wait(setup.app.desk.later().ask(&pending, vec![why.into()])).is_err());
    setup.talk("comments", json!([]));
    assert!(setup.pending().unwrap().asks.is_empty());
    // The pages know it, and the list also without GitHub.
    let page = setup.get(CONFIRM_SEVEN).text;
    assert!(page.contains(why), "{page}");
    let list = setup.list();
    assert!(list.contains(why), "{list}");
    setup.github.world().broken = Some(503);
    let list = setup.list();
    assert!(list.contains(why), "{list}");
    setup.github.world().broken = None;

    // Only the log works again. It gets the reason once.
    std::fs::remove_dir(&log).unwrap();
    std::fs::write(&log, text).unwrap();
    setup.round();
    setup.round();
    let asked = setup
        .events()
        .into_iter()
        .filter(|e| *e == Event::Asked)
        .count();
    assert_eq!(asked, 1);
    // So a restart still knows it.
    let config = setup.app.desk.config.clone();
    let desk = Desk::new(config, &test_key(), setup.app.clock.clone()).unwrap();
    assert_eq!(desk.with_reasons(setup.pending().unwrap()).asks, [why]);
    for _ in 0..3 {
        setup.later(SignedDuration::from_mins(3));
        desk.round();
    }
    assert!(setup.github.marks().is_empty());
}

#[test]
fn a_merge_is_reported_once_with_the_reason_to_stop() {
    let setup = setup();
    let mut pending = setup.pending().unwrap();
    pending.asks = vec!["someone wrote something".into()];
    pending.marked = Some(commit('a'));
    pending::save(setup.dir.path(), &pending).unwrap();
    setup.github.change(7, |pull| {
        pull["state"] = "closed".into();
        pull["merged_at"] = Timestamp::now().to_string().into();
    });
    // The go-ahead can't be removed at first.
    let dir = setup.dir.path().join("when-done");
    let mode = |mode| std::fs::set_permissions(&dir, PermissionsExt::from_mode(mode)).unwrap();
    mode(0o500);
    setup.round();
    setup.round();
    mode(0o700);
    assert!(setup.pending().is_some());
    setup.round();
    assert_eq!(setup.pending(), None);
    let merges: Vec<_> = (journal::read(setup.dir.path())
        .unwrap()
        .into_iter()
        .flatten())
    .filter(|entry| entry.event == Event::Merged)
    .collect();
    assert_eq!(merges.len(), 1);
    let detail = merges[0].detail.as_ref().unwrap();
    assert!(detail.contains("someone wrote something"), "{detail}");
}

#[test]
fn a_late_merge_names_the_commit_that_was_merged() {
    let setup = setup();
    setup.pass();
    during_mark(&setup, || {
        // Nothing that the program looks at right after the mark can be read, so it only
        // sees the merge once it has taken the mark back.
        let file = setup.dir.path().join("when-done/example+widget+7.json");
        std::fs::write(file, "{").unwrap();
        setup.github.change(7, |pull| {
            pull["head"]["sha"] = commit('b').into();
            pull["state"] = "closed".into();
            pull["merged_at"] = Timestamp::now().to_string().into();
        });
        setup.talk("comments", json!([comment(1, "User", "someone")]));
    });
    let entry = setup.last_entry();
    assert_eq!(entry.event, Event::Merged);
    assert_eq!(entry.commit, Some(commit('b')));
    let detail = entry.detail.unwrap();
    // It is looked at like any other merge.
    assert!(detail.contains("someone wrote something"), "{detail}");
    assert!(
        detail.contains("another commit than the marked one"),
        "{detail}"
    );
}

#[test]
fn a_merge_is_reported_with_a_reason_that_only_the_log_has() {
    let setup = setup();
    let mut pending = setup.pending().unwrap();
    pending.marked = Some(commit('a'));
    pending::save(setup.dir.path(), &pending).unwrap();
    let mut entry = setup.last_entry();
    entry.event = Event::Asked;
    entry.detail = Some("someone wrote something".into());
    journal::append(setup.dir.path(), &entry).unwrap();
    setup.github.change(7, |pull| {
        pull["state"] = "closed".into();
        pull["merged_at"] = Timestamp::now().to_string().into();
    });
    setup.round();
    let entry = setup.last_entry();
    assert_eq!(entry.event, Event::Merged);
    let detail = entry.detail.unwrap();
    assert!(detail.contains("someone wrote something"), "{detail}");
}

#[test]
fn reasons_from_everywhere_are_put_together() {
    let setup = setup();
    let mut pending = setup.pending().unwrap();
    let mut entry = setup.last_entry();
    entry.event = Event::Asked;
    entry.detail = Some("the first, the second".into());
    journal::append(setup.dir.path(), &entry).unwrap();
    let reasons = |pending: &pending::Pending| setup.app.desk.with_reasons(pending.clone()).asks;
    assert_eq!(reasons(&pending), ["the first, the second"]);
    // The same ones aren't there twice.
    pending.asks = vec!["the first".into(), "the second".into()];
    assert_eq!(reasons(&pending), ["the first", "the second"]);
    pending.asks = vec!["another".into()];
    assert_eq!(reasons(&pending), ["another", "the first, the second"]);
}

#[test]
fn a_withdrawal_does_not_hide_an_earlier_reason() {
    // Only the log or only this process has the reason, and then the owner withdraws, but
    // GitHub merges all the same.
    for in_log in [true, false] {
        let setup = setup();
        let mut pending = setup.pending().unwrap();
        pending.marked = Some(commit('a'));
        pending::save(setup.dir.path(), &pending).unwrap();
        let why = "someone wrote something";
        if in_log {
            let mut entry = setup.last_entry();
            entry.event = Event::Asked;
            entry.detail = Some(why.into());
            journal::append(setup.dir.path(), &entry).unwrap();
        } else {
            let new = (setup.dir.path()).join("when-done/example+widget+7.new");
            let log = setup.dir.path().join(journal::FILE);
            let text = std::fs::read(&log).unwrap();
            std::fs::create_dir(&new).unwrap();
            std::fs::remove_file(&log).unwrap();
            std::fs::create_dir(&log).unwrap();
            assert!(wait(setup.app.desk.later().ask(&pending, vec![why.into()])).is_err());
            std::fs::remove_dir(&new).unwrap();
            std::fs::remove_dir(&log).unwrap();
            std::fs::write(&log, text).unwrap();
        }
        // The page that the owner has open only knows another commit.
        setup.github.push(7, &commit('b'));
        setup.confirm("withdraw", &json!([target(7, &commit('b'))]));
        let saved = setup.pending().unwrap();
        assert!(saved.over && saved.asks.is_empty());
        setup.github.change(7, |pull| {
            pull["state"] = "closed".into();
            pull["merged_at"] = Timestamp::now().to_string().into();
        });
        setup.round();
        let entry = setup.last_entry();
        assert_eq!(entry.event, Event::Merged);
        let detail = entry.detail.unwrap();
        assert!(detail.contains(why), "{in_log}: {detail}");
    }
}

#[test]
fn slow_answers_do_not_keep_a_mark_longer() {
    let setup = setup();
    setup.pass();
    setup.github.world().hold_queries = true;
    let config = setup.app.desk.config.clone();
    let mut desk = Desk::new(config, &test_key(), setup.app.clock.clone()).unwrap();
    desk.pace = Duration::from_millis(1);
    desk.to_merge = Duration::from_millis(300);
    desk.round();
    assert!(setup.github.marks().is_empty());
    setup.later(SignedDuration::from_mins(3));
    desk.round();
    assert_eq!(setup.conclusions(), ["success", "failure"]);
    // It didn't wait for the answer.
    assert!(!setup.github.world().held_too_long);
}

/// Each of these is sent from a thread of its own.
#[test]
fn no_request_starts_after_the_deadline() {
    let setup = setup();
    let github = &setup.app.desk.github;
    let pull = || github.pull("example/widget", 7);
    assert!(pull().is_ok());
    let late = wait(until(Instant::now(), Api(github).pull("example/widget", 7))).unwrap_err();
    assert!(format!("{late:#}").contains("no time left"), "{late:#}");
    assert!(pull().is_ok());
}

#[test]
fn the_page_says_if_nothing_looks_at_an_approved_one() {
    let setup = setup();
    setup.confirm("approve", &seven());
    setup.confirm("when-done", &seven());
    let mut pending = setup.pending().unwrap();
    pending.marked = Some(commit('a'));
    pending::save(setup.dir.path(), &pending).unwrap();
    let warning = "Nothing has looked at it for more than 10 minutes, but it can still merge";
    assert!(!setup.list().contains(warning));
    setup.later(SignedDuration::from_mins(11));
    let list = setup.list();
    assert!(list.contains(warning), "{list}");

    // If it isn't known whether it is approved, the page doesn't say that it can't merge.
    setup.github.world().broken_checks = true;
    setup.later(SignedDuration::from_mins(11));
    let list = setup.list();
    assert!(
        list.contains("It may still count as approved, so it can merge"),
        "{list}"
    );
}

#[test]
fn a_closed_one_is_over() {
    for merged_at in [Value::Null, json!("2026-12-01T00:00:00Z")] {
        let setup = setup();
        setup.pass();
        setup.github.change(7, |pull| {
            pull["state"] = "closed".into();
            pull["merged_at"] = merged_at.clone();
        });
        setup.round();
        assert_eq!(setup.pending(), None);
        assert_eq!(setup.last_entry().event, Event::Ended);
        assert!(setup.github.marks().is_empty());
    }
}

#[test]
fn a_damaged_one_does_not_stop_the_others() {
    let setup = setup();
    setup.pass();
    let damaged = setup.dir.path().join("when-done/example+widget+8.json");
    std::fs::write(damaged, "{").unwrap();
    setup.github.world().merges_after = Some(0);
    setup.round();
    assert_eq!(setup.conclusions(), ["success"]);
}

#[test]
fn the_page_says_if_nothing_looks() {
    let setup = setup();
    let list = setup.list();
    assert!(!list.contains("Nothing has looked at it"), "{list}");
    setup.later(SignedDuration::from_mins(11));
    let list = setup.list();
    assert!(list.contains("Nothing has looked at it"), "{list}");

    // A restart gets the same time for its first look.
    let config = setup.app.desk.config.clone();
    let desk = Desk::new(config, &test_key(), setup.app.clock.clone()).unwrap();
    let stuck = || {
        let now = (setup.app.clock)();
        Cache::default().get(&desk, now).going[0].one.stuck
    };
    assert!(!stuck());
    setup.later(SignedDuration::from_mins(11));
    assert!(stuck());
}

#[test]
fn whatever_needs_the_owner_takes_the_mark_back() {
    for (why, stop) in stops() {
        let setup = setup();
        setup.pass();
        during_mark(&setup, || stop(&setup));
        assert_eq!(setup.conclusions(), ["success", "failure"], "{why}");
        // Only a new commit has to be looked at first.
        let new = setup.github.world().pulls[&7]["head"]["sha"] == commit('b');
        assert!(new || setup.asks(why), "{why}: {:?}", setup.pending());
        setup.round();
        assert!(setup.asks(why), "{why}: {:?}", setup.pending());
        assert_eq!(setup.github.marks().len(), 2, "{why}");
    }
}

#[test]
fn github_going_away_after_the_mark_asks() {
    let setup = setup();
    setup.pass();
    during_mark(&setup, || setup.github.world().broken = Some(503));
    assert!(setup.asks("didn't merge it within a minute"));
    assert_eq!(setup.pending().unwrap().marked, Some(commit('a')));
    // It is taken back when GitHub is there again, and never marked again.
    setup.github.world().broken = None;
    setup.round();
    setup.round();
    assert_eq!(setup.conclusions(), ["success", "failure"]);
}

#[test]
fn a_merge_that_was_faster_is_reported_later() {
    let setup = setup();
    let mut pending = setup.pending().unwrap();
    pending.marked = Some(commit('a'));
    pending::save(setup.dir.path(), &pending).unwrap();
    // The mark is taken back, but then GitHub doesn't say whether it had merged.
    during_mark(&setup, || setup.github.world().broken = Some(503));
    assert_eq!(setup.conclusions(), ["failure"]);
    assert_eq!(setup.pending().unwrap().marked, Some(commit('a')));
    setup.github.world().broken = None;
    setup.github.change(7, |pull| {
        pull["state"] = "closed".into();
        pull["merged_at"] = "2026-12-01T00:00:00Z".into();
    });
    setup.round();
    let entry = setup.last_entry();
    assert_eq!(entry.event, Event::Merged);
    assert!(
        entry
            .detail
            .unwrap()
            .contains("while the mark was taken back")
    );
    assert_eq!(setup.pending(), None);
}

#[test]
fn an_unclear_approval_ends_the_go_ahead() {
    let setup = setup();
    setup.github.world().broken_marks = Some(502);
    let done = setup.confirm("approve", &seven()).json();
    assert_eq!(done["outcomes"][0]["unclear"], true, "{done}");
    assert_eq!(setup.pending(), None);
}

#[test]
fn a_new_go_ahead_does_not_replace_one_that_cannot_be_read() {
    let setup = setup();
    let start = setup.start("when-done", &seven()).json();
    let dir = setup.dir.path().join("when-done");
    let file = std::fs::read_dir(dir).unwrap().next().unwrap().unwrap();
    std::fs::write(file.path(), "{").unwrap();
    let credential = setup.passkey.get(&start["options"]);
    let done = setup.finish(&start, &seven(), credential).json();
    let outcome = &done["outcomes"][0];
    assert_eq!(outcome["done"], false);
    let message = outcome["message"].to_string();
    assert!(message.contains("Withdraw it to be sure"), "{message}");
    assert_eq!(std::fs::read(file.path()).unwrap(), b"{");
}

#[test]
fn an_earlier_approval_is_still_pointed_out() {
    let setup = empty();
    setup.confirm("approve", &seven());
    setup.github.push(7, &commit('b'));
    setup.confirm("when-done", &json!([target(7, &commit('b'))]));
    let list = setup.list();
    assert!(list.contains("Merge when they're done"), "{list}");
    assert!(
        list.contains("An earlier commit is still approved"),
        "{list}"
    );
}
