//! Giving a go-ahead, and what becomes of it. It never marks anything by itself.

use super::look::{check_run, comment};
use super::*;
use crate::pending::{self, Pending};
use std::os::unix::fs::PermissionsExt;

pub fn setup() -> Setup {
    let settings = "
        owner = 'octo-agent'
        [repositories.'example/widget']
        ci = ['github-actions:final']
        reviewers = ['coderabbitai']
    ";
    Setup::with(Some(toml::from_str(settings).unwrap())).add_passkey()
}

impl Setup {
    pub fn pending(&self) -> Option<Pending> {
        pending::get(self.dir.path(), REPOSITORY, 7).unwrap()
    }

    pub fn list(&self) -> String {
        self.app.listing.clear();
        self.get("/").text
    }

    /// What the program does if the go-ahead doesn't cover it anymore.
    fn ask(&self, why: &str) {
        let mut pending = self.pending().unwrap();
        pending.asks = vec![why.into()];
        pending::save(self.dir.path(), &pending).unwrap();
    }
}

const BUTTON: &str = "data-action=\"when-done\"";

#[test]
fn a_go_ahead_is_kept_and_marks_nothing() {
    let setup = setup();
    assert!(setup.list().contains(BUTTON));
    assert!(setup.get(CONFIRM_SEVEN).text.contains(BUTTON));
    let start = setup.start("when-done", &seven()).json();
    assert_eq!(start["covers"], json!([]));
    assert_eq!(setup.pending(), None);
    let credential = setup.passkey.get(&start["options"]);
    let answer = setup.finish(&start, &seven(), credential.clone()).json();
    let outcome = &answer["outcomes"][0];
    assert_eq!(outcome["done"], true);
    assert_eq!(outcome["message"], "Go-ahead given");

    let pending = setup.pending().unwrap();
    assert_eq!(pending.go.commit, commit('a'));
    assert_eq!(pending.passkey, "phone");
    assert_eq!(pending.confirmation, start["id"].as_str().unwrap());
    assert!(pending.asks.is_empty());
    assert!(setup.github.marks().is_empty());
    assert_eq!(setup.events()[1..], [Event::GoAhead]);
    let list = setup.list();
    assert!(list.contains("Merge when they're done"), "{list}");
    assert!(offered(&list).is_empty(), "{list}");

    // It works once.
    let again = setup.finish(&start, &seven(), credential);
    assert!(again.error().contains("expired or was used"));
}

#[test]
fn it_needs_the_passkey() {
    let mut setup = setup();
    let start = setup.start("when-done", &seven()).json();
    // Nobody's face, finger or code was checked.
    setup.passkey.verifies = false;
    let credential = setup.passkey.get(&start["options"]);
    assert_eq!(setup.finish(&start, &seven(), credential).status, 422);
    assert_eq!(setup.pending(), None);
    assert_eq!(setup.events(), [Event::PasskeyAdded]);
}

#[test]
fn it_covers_what_was_there_before_the_passkey() {
    let setup = setup();
    let someone = |n| comment(n, "User", "someone");
    (setup.github.world().talk).insert("comments", json!([someone(1)]));
    let start = setup.start("when-done", &seven()).json();
    assert_eq!(start["covers"], json!(["someone wrote something"]));
    // These come while the page waits for the passkey.
    (setup.github.world().talk).insert("comments", json!([someone(1), someone(2)]));
    setup.github.push(7, &commit('b'));
    let credential = setup.passkey.get(&start["options"]);
    setup.finish(&start, &seven(), credential);
    let go = setup.pending().unwrap().go;
    assert_eq!(go.commit, commit('a'));
    let known = |post: &str| {
        go.posts
            .iter()
            .any(|key| key.starts_with(&format!("{post}#")))
    };
    assert!(known("issuecomment-1") && !known("issuecomment-2"));
}

#[test]
fn it_is_refused_where_it_could_not_work() {
    let setup = setup();
    let refuses = |targets: &Value, why: &str| {
        let e = setup.start("when-done", targets).error();
        assert!(e.contains(why), "{e}");
    };
    setup.github.push(8, &commit('c'));
    let two = json!([target(7, &commit('a')), target(8, &commit('c'))]);
    refuses(&two, "one pull request at a time");
    refuses(&json!([target(7, &commit('b'))]), "has a new commit");
    setup.github.world().threads_are_free = true;
    refuses(&seven(), "review threads to be resolved");
    setup.github.world().threads_are_free = false;
    setup.github.world().broken = Some(503);
    refuses(&seven(), "503");
    setup.github.world().broken = None;
    setup.github.stack(&[7, 8]);
    refuses(&seven(), "can't be merged later");
    assert!(!setup.list().contains(BUTTON));

    let off = Setup::new();
    assert!(!off.list().contains(BUTTON));
    let e = off.start("when-done", &seven()).error();
    assert!(e.contains("isn't on for example/widget"), "{e}");
}

#[test]
fn it_ends_when_it_is_withdrawn_or_approved() {
    let setup = setup();
    setup.confirm("when-done", &seven());
    let page = setup.get(&format!("{CONFIRM_SEVEN}&action=withdraw")).text;
    assert_eq!(offered(&page), [seven()]);
    // It ends even if GitHub can't be asked.
    let start = setup.start("withdraw", &seven()).json();
    setup.github.world().broken = Some(503);
    let done = setup.finish(&start, &seven(), setup.passkey.get(&start["options"]));
    let message = done.json()["outcomes"][0]["message"].to_string();
    assert!(
        message.contains("go-ahead is over all the same"),
        "{message}"
    );
    setup.github.world().broken = None;
    assert_eq!(setup.pending(), None);

    setup.confirm("when-done", &seven());
    assert!(setup.pending().is_some());
    let done = setup.confirm("approve", &seven()).json();
    assert_eq!(done["outcomes"][0]["message"], "Approved");
    assert_eq!(setup.pending(), None);

    // An approval that doesn't work leaves it.
    let setup = self::setup();
    setup.confirm("when-done", &seven());
    setup.github.world().broken_marks = Some(422);
    setup.refused("approve", &seven());
    assert!(setup.pending().is_some());
}

#[test]
fn one_that_needs_the_owner_is_back_on_the_list() {
    let setup = setup();
    setup.confirm("when-done", &seven());
    setup.ask("a later change touches <Cargo.lock>");
    setup.github.push(7, &commit('b'));
    let list = setup.list();
    assert!(list.contains("doesn't cover it anymore"), "{list}");
    // Approving the others doesn't include it.
    assert_eq!(ticked(&list), json!([]));
    assert!(list.contains("Look closely"), "{list}");
    assert!(list.contains("touches &lt;Cargo.lock&gt;"), "{list}");
    let compare = format!("{REPOSITORY}/compare/{}..{}", commit('a'), commit('b'));
    assert!(list.contains(&compare), "{list}");
    assert!(!list.contains("Merge when they're done"), "{list}");

    // A new one takes its place.
    setup.confirm("when-done", &json!([target(7, &commit('b'))]));
    let pending = setup.pending().unwrap();
    assert_eq!((pending.go.commit, pending.asks), (commit('b'), vec![]));
}

#[test]
fn one_that_cannot_be_read_is_not_forgotten() {
    let setup = setup();
    setup.confirm("when-done", &seven());
    let dir = setup.dir.path().join("when-done");
    let file = std::fs::read_dir(dir).unwrap().next().unwrap().unwrap();
    std::fs::write(file.path(), "{").unwrap();
    let list = setup.list();
    assert!(list.contains("could not read"), "{list}");
    assert!(offered(&list).is_empty(), "{list}");
    assert!(list.contains("/confirm?action=withdraw&amp;pr="), "{list}");
    let page = setup.get(&format!("{CONFIRM_SEVEN}&action=withdraw")).text;
    assert_eq!(offered(&page), [seven()]);
    setup.confirm("withdraw", &seven());
    assert_eq!(setup.pending(), None);
}

#[test]
fn one_that_may_be_saved_is_not_called_a_failure() {
    let setup = setup();
    let dir = setup.dir.path().join("when-done");
    std::fs::create_dir(&dir).unwrap();
    // The file can be put there, but not the end of it confirmed.
    let mode = |mode| std::fs::set_permissions(&dir, PermissionsExt::from_mode(mode)).unwrap();
    mode(0o300);
    let done = setup.confirm("when-done", &seven()).json();
    mode(0o700);
    let outcome = &done["outcomes"][0];
    assert_eq!(
        (&outcome["done"], &outcome["unclear"]),
        (&false.into(), &true.into())
    );
    assert!(setup.pending().is_some());
}

#[test]
fn without_the_log_there_is_none() {
    let setup = setup();
    let start = setup.start("when-done", &seven()).json();
    let log = setup.dir.path().join(journal::FILE);
    std::fs::remove_file(&log).unwrap();
    std::fs::create_dir(&log).unwrap();
    let credential = setup.passkey.get(&start["options"]);
    let late = setup.finish(&start, &seven(), credential).error();
    let early = setup.start("when-done", &seven()).error();
    for e in [late, early] {
        assert!(e.contains("could not read"), "{e}");
    }
    assert_eq!(setup.pending(), None);
}

#[test]
fn a_finished_pull_request_still_waits_for_a_go_ahead() {
    let setup = setup();
    let checks = json!([
        check_run(Some("github-actions"), "final", Some("SUCCESS")),
        check_run(Some("coderabbitai"), "CodeRabbit", Some("SUCCESS")),
    ]);
    setup.github.world().talk.insert("checks", checks);
    setup.list();
    assert!(setup.github.marks().is_empty());
    assert_eq!(setup.pending(), None);
}

#[test]
fn a_late_passkey_does_not_undo_a_later_decision() {
    for (first, second) in [
        (None, "withdraw"),
        (None, "approve"),
        (Some("when-done"), "withdraw"),
        (None, "when-done"),
    ] {
        let setup = setup();
        if let Some(first) = first {
            setup.confirm(first, &seven());
        }
        let late = setup.start("when-done", &seven()).json();
        setup.confirm(second, &seven());
        let before = setup.pending();
        let credential = setup.passkey.get(&late["options"]);
        let e = setup.finish(&late, &seven(), credential).error();
        assert!(e.contains("decided about it meanwhile"), "{second}: {e}");
        assert_eq!(setup.pending(), before, "{second}");
        assert_eq!(before.is_some(), second == "when-done");
    }
}

#[test]
fn a_withdrawal_that_is_not_in_the_log_counts_too() {
    let setup = setup();
    setup.confirm("when-done", &seven());
    let late = setup.start("when-done", &seven()).json();
    let log = setup.dir.path().join(journal::FILE);
    let kept = std::fs::read(&log).unwrap();
    std::fs::remove_file(&log).unwrap();
    std::fs::create_dir(&log).unwrap();
    setup.confirm("withdraw", &seven());
    assert_eq!(setup.pending(), None);
    // The log works again, but knows nothing about that.
    std::fs::remove_dir(&log).unwrap();
    std::fs::write(&log, kept).unwrap();
    let credential = setup.passkey.get(&late["options"]);
    let e = setup.finish(&late, &seven(), credential).error();
    assert!(e.contains("decided about it meanwhile"), "{e}");
    assert_eq!(setup.pending(), None);
}

#[test]
fn it_is_only_over_if_that_survives_a_crash() {
    let setup = setup();
    setup.confirm("when-done", &seven());
    let dir = setup.dir.path().join("when-done");
    let mode = |mode| std::fs::set_permissions(&dir, PermissionsExt::from_mode(mode)).unwrap();
    // The file can be removed, but the directory can't be opened to make that last.
    mode(0o300);
    let failed = setup.confirm("withdraw", &seven()).json();
    mode(0o700);
    let outcome = &failed["outcomes"][0];
    assert_eq!(outcome["done"], false, "{outcome}");
    let message = outcome["message"].to_string();
    assert!(message.contains("couldn't be ended"), "{message}");
}

#[test]
fn it_can_be_withdrawn_without_the_log() {
    let setup = setup();
    setup.confirm("when-done", &seven());
    let log = setup.dir.path().join(journal::FILE);
    std::fs::remove_file(&log).unwrap();
    std::fs::create_dir(&log).unwrap();
    let page = setup.get(&format!("{CONFIRM_SEVEN}&action=withdraw")).text;
    assert_eq!(offered(&page), [seven()]);
    let done = setup.confirm("withdraw", &seven()).json();
    let message = done["outcomes"][0]["message"].to_string();
    assert!(
        message.contains("go-ahead is over all the same"),
        "{message}"
    );
    assert_eq!(setup.pending(), None);
}
