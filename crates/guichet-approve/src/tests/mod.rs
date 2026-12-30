//! The whole flow over HTTP, against a stand-in for GitHub and with a passkey
//! in software. Whatever goes wrong, no commit may be marked.

mod github;
mod later;
mod look;
mod passkey;
mod when_done;

use crate::Clock;
use crate::config::{Config, WhenDone};
use crate::desk::Desk;
use crate::journal::{self, Event};
use crate::view::Cache;
use crate::web::{self, App};
use github::{APP, FakeGitHub, REPOSITORY, commit};
use jiff::Timestamp;
use passkey::SoftPasskey;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

const ORIGIN: &str = "https://approve.example";
const HOST: &str = "approve.example";

struct Setup {
    github: FakeGitHub,
    app: Arc<App>,
    base: String,
    agent: ureq::Agent,
    /// Seconds that the program's clock is ahead.
    ahead: Arc<AtomicI64>,
    passkey: SoftPasskey,
    dir: tempfile::TempDir,
    _runtime: tokio::runtime::Runtime,
}

struct Reply {
    status: u16,
    headers: ureq::http::HeaderMap,
    text: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap()
    }

    fn error(&self) -> String {
        assert!(self.status >= 400, "{}", self.text);
        self.json()["error"].as_str().unwrap().to_string()
    }
}

impl Setup {
    /// The program with one open pull request, #7, and one passkey.
    fn new() -> Self {
        Self::without_passkey().add_passkey()
    }

    fn add_passkey(self) -> Self {
        let setup = self;
        let code = setup.app.desk.passkeys.invite("phone").unwrap();
        let start = setup
            .post("/api/passkeys/start", &json!({ "code": code }))
            .json();
        let body = json!({
            "id": start["id"],
            "credential": setup.passkey.create(&start["options"]),
        });
        let added = setup.post("/api/passkeys/finish", &body);
        assert_eq!(added.json(), json!({ "name": "phone" }), "{}", added.text);
        setup
    }

    fn without_passkey() -> Self {
        Self::with(None)
    }

    fn with(when_done: Option<WhenDone>) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let serve = |router| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let address = listener.local_addr().unwrap();
            runtime.spawn(async move {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                axum::serve(listener, router).await.unwrap();
            });
            format!("http://{address}")
        };
        let github = FakeGitHub::default();
        github.push(7, &commit('a'));

        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), PermissionsExt::from_mode(0o700)).unwrap();
        let config = Config {
            dir: dir.path().to_path_buf(),
            url: ORIGIN.parse().unwrap(),
            listen: ([127, 0, 0, 1], 0).into(),
            app_id: APP,
            repositories: vec![REPOSITORY.into()],
            check_name: "owner-approval".into(),
            guichet: Some("https://guichet.example/".parse().unwrap()),
            when_done,
            api: serve(github.router()),
        };
        let ahead = Arc::new(AtomicI64::new(0));
        let clock: Clock = {
            let ahead = ahead.clone();
            Arc::new(move || {
                Timestamp::now() + jiff::SignedDuration::from_secs(ahead.load(Ordering::SeqCst))
            })
        };
        let mut desk = Desk::new(config, &test_key(), clock.clone()).unwrap();
        desk.pace = Duration::from_millis(1);
        let app = Arc::new(App {
            desk,
            clock,
            listing: Cache::default(),
        });
        let base = serve(web::router(app.clone()));
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            // Long, because a busy computer can take a while for many requests.
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .into();
        Self {
            github,
            app,
            base,
            agent,
            ahead,
            passkey: SoftPasskey::new(ORIGIN, HOST),
            dir,
            _runtime: runtime,
        }
    }

    fn request(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        let mut request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut response = match method {
            "GET" => self.agent.run(request.body(()).unwrap()),
            _ => self.agent.run(request.body(body.to_string()).unwrap()),
        }
        .unwrap();
        Reply {
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            text: response.body_mut().read_to_string().unwrap(),
        }
    }

    fn get(&self, path: &str) -> Reply {
        self.request("GET", path, &[("host", HOST)], "")
    }

    fn post(&self, path: &str, body: &Value) -> Reply {
        let headers = [
            ("host", HOST),
            ("origin", ORIGIN),
            ("sec-fetch-site", "same-origin"),
            ("content-type", "application/json"),
        ];
        self.request("POST", path, &headers, &body.to_string())
    }

    fn start(&self, action: &str, targets: &Value) -> Reply {
        let body = json!({ "action": action, "targets": targets });
        self.post("/api/confirm/start", &body)
    }

    fn finish(&self, start: &Value, targets: &Value, credential: Value) -> Reply {
        let body = json!({ "id": start["id"], "targets": targets, "credential": credential });
        self.post("/api/confirm/finish", &body)
    }

    /// Do what the page does.
    fn confirm(&self, action: &str, targets: &Value) -> Reply {
        let start = self.start(action, targets).json();
        self.finish(&start, targets, self.passkey.get(&start["options"]))
    }

    /// Confirm one pull request that has to be refused. Returns why.
    fn refused(&self, action: &str, targets: &Value) -> String {
        let outcome = self.confirm(action, targets).json()["outcomes"][0].clone();
        assert_eq!(outcome["done"], false, "{outcome}");
        outcome["message"].as_str().unwrap().to_string()
    }

    fn events(&self) -> Vec<Event> {
        let lines = journal::read(self.dir.path()).unwrap();
        lines.into_iter().map(|l| l.unwrap().event).collect()
    }
}

/// A new RSA key for each run. `ring` can't make one, and none belongs in the
/// repository.
fn test_key() -> Vec<u8> {
    use std::sync::OnceLock;
    static KEY: OnceLock<Vec<u8>> = OnceLock::new();
    KEY.get_or_init(|| {
        let made = std::process::Command::new("openssl")
            .args(["genrsa", "-traditional", "2048"])
            .output()
            .unwrap();
        // LibreSSL on macOS doesn't know `-traditional` and always does it.
        let made = if made.status.success() {
            made
        } else {
            std::process::Command::new("openssl")
                .args(["genrsa", "2048"])
                .output()
                .unwrap()
        };
        assert!(made.status.success(), "openssl is needed to make a key");
        made.stdout
    })
    .clone()
}

fn target(number: u64, commit: &str) -> Value {
    json!({ "repository": REPOSITORY, "number": number, "commit": commit })
}

fn seven() -> Value {
    json!([target(7, &commit('a'))])
}

const CONFIRM_SEVEN: &str = "/confirm?pr=https://github.com/example/widget/pull/7";

#[test]
fn approves_exactly_the_commits_that_were_shown() {
    let setup = Setup::new();
    setup.github.push(8, &commit('b'));
    let list = setup.get("/").text;
    assert!(
        list.contains("https://github.com/example/widget/pull/7"),
        "{list}"
    );

    let page = setup
        .get(&format!(
            "{CONFIRM_SEVEN}&pr=https://github.com/example/widget/pull/8"
        ))
        .text;
    assert!(
        page.contains(&commit('a')) && page.contains(&commit('b')),
        "{page}"
    );
    let targets = json!([target(7, &commit('a')), target(8, &commit('b'))]);
    assert_eq!(ticked(&page), targets);
    let answer = setup.confirm("approve", &targets).json();
    for outcome in answer["outcomes"].as_array().unwrap() {
        assert_eq!(
            (&outcome["done"], &outcome["message"]),
            (&json!(true), &json!("Approved"))
        );
    }
    let mut marks = setup.github.marks();
    marks.sort_by_key(|m| m["head_sha"].to_string());
    assert_eq!(marks.len(), 2);
    for (mark, digit) in marks.iter().zip(['a', 'b']) {
        assert_eq!(mark["name"], "owner-approval");
        assert_eq!(mark["head_sha"], commit(digit));
        assert_eq!(mark["status"], "completed");
        assert_eq!(mark["conclusion"], "success");
    }
    assert!(!setup.github.marks()[0].to_string().contains(HOST));

    let log = journal::read(setup.dir.path()).unwrap();
    let approved: Vec<_> = (log.into_iter().map(Result::unwrap))
        .filter(|e| e.event == Event::Approved)
        .collect();
    assert_eq!(approved.len(), 2);
    assert!(
        approved
            .iter()
            .all(|e| e.passkey == "phone" && e.check_run.is_some())
    );
    let list = setup.get("/").text;
    assert!(list.contains("Approved, not merged yet"), "{list}");
    assert!(list.contains("Nothing waits for your approval"), "{list}");
    assert!(
        offered(&list).is_empty() && boxes(&list).is_empty(),
        "{list}"
    );
    let page = setup.get(CONFIRM_SEVEN).text;
    assert!(page.contains("Already approved"), "{page}");
    assert!(offered(&page).is_empty(), "{page}");
}

#[test]
fn only_marking_uses_a_token_that_can_write() {
    let setup = Setup::new();
    setup.get("/");
    setup.get(CONFIRM_SEVEN);
    let read = json!({
        "repositories": ["widget"],
        "permissions": { "checks": "read", "pull_requests": "read", "statuses": "read" },
    });
    assert_eq!(setup.github.world().tokens, std::slice::from_ref(&read));
    setup.confirm("approve", &seven());
    let write = json!({ "repositories": ["widget"], "permissions": { "checks": "write" } });
    assert_eq!(setup.github.world().tokens, [read, write]);
}

#[test]
fn takes_an_approval_back() {
    let setup = Setup::new();
    setup.confirm("approve", &seven());
    let withdraw = || setup.get(&format!("{CONFIRM_SEVEN}&action=withdraw")).text;
    let page = withdraw();
    assert!(
        page.contains("Withdraw this approval?") && page.contains("the newest"),
        "{page}"
    );

    // The old commit could come back, so its approval is still offered.
    setup.github.push(7, &commit('b'));
    setup.app.listing.clear();
    assert!(
        setup
            .get("/")
            .text
            .contains("An earlier commit is still approved")
    );
    let page = withdraw();
    assert!(
        page.contains(&commit('a')) && !page.contains(&commit('b')),
        "{page}"
    );
    let answer = setup.confirm("withdraw", &seven()).json();
    assert_eq!(answer["outcomes"][0]["message"], "Approval withdrawn");
    let marks = setup.github.marks();
    assert_eq!(marks[1]["conclusion"], "failure");
    assert_eq!(marks[1]["head_sha"], commit('a'));
    assert_eq!(
        setup.events()[1..],
        [
            Event::Approving,
            Event::Approved,
            Event::Withdrawing,
            Event::Withdrawn
        ]
    );

    setup
        .github
        .change(7, |pull| pull["state"] = "closed".into());
    assert!(
        setup
            .refused("withdraw", &seven())
            .contains("already merged or closed")
    );
    assert_eq!(setup.github.marks().len(), 2);
}

#[test]
fn a_challenge_works_once() {
    let setup = Setup::new();
    let start = setup.start("approve", &seven()).json();
    let credential = setup.passkey.get(&start["options"]);
    assert_eq!(
        setup.finish(&start, &seven(), credential.clone()).status,
        200
    );
    let again = setup.finish(&start, &seven(), credential.clone());
    assert!(again.error().contains("expired or was used"));

    // An old answer doesn't fit a new challenge either.
    let start = setup.start("approve", &seven()).json();
    let replayed = setup.finish(&start, &seven(), credential);
    assert!(replayed.error().contains("passkey wasn't accepted"));
    // A failed attempt uses the challenge up too.
    let retried = setup.finish(&start, &seven(), setup.passkey.get(&start["options"]));
    assert!(retried.error().contains("expired or was used"));
    assert_eq!(setup.github.marks().len(), 1);
}

#[test]
fn a_challenge_expires() {
    let setup = Setup::new();
    let start = setup.start("approve", &seven()).json();
    setup.ahead.store(121, Ordering::SeqCst);
    let late = setup.finish(&start, &seven(), setup.passkey.get(&start["options"]));
    assert!(late.error().contains("expired"));
    assert!(setup.github.marks().is_empty());
}

#[test]
fn a_swapped_list_is_refused() {
    let setup = Setup::new();
    setup.github.push(8, &commit('b'));
    let eight = json!([target(8, &commit('b'))]);
    let both = json!([target(7, &commit('a')), target(8, &commit('b'))]);
    for shown in [&eight, &both, &json!([]), &json!([target(7, &commit('b'))])] {
        let start = setup.start("approve", &seven()).json();
        let swapped = setup.finish(&start, shown, setup.passkey.get(&start["options"]));
        assert!(swapped.error().contains("isn't the one"), "{shown}");
    }
    // Nor does the answer to one challenge confirm another list.
    let start = setup.start("approve", &seven()).json();
    let other = setup.start("approve", &eight).json();
    let mixed = setup.finish(&other, &eight, setup.passkey.get(&start["options"]));
    assert!(mixed.error().contains("passkey wasn't accepted"));
    assert!(setup.github.marks().is_empty());
}

#[test]
fn a_new_commit_is_refused_and_the_others_go_on() {
    let setup = Setup::new();
    setup.github.push(8, &commit('b'));
    let targets = json!([target(7, &commit('a')), target(8, &commit('b'))]);
    let start = setup.start("approve", &targets).json();
    setup.github.push(7, &commit('c'));
    let answer = setup
        .finish(&start, &targets, setup.passkey.get(&start["options"]))
        .json();
    assert_eq!(answer["outcomes"][0]["done"], false);
    assert_eq!(answer["outcomes"][0]["unclear"], false);
    let message = answer["outcomes"][0]["message"].as_str().unwrap();
    assert!(message.contains("new commit, cccccccccc"), "{message}");
    assert_eq!(answer["outcomes"][1]["done"], true);
    let marks = setup.github.marks();
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0]["head_sha"], commit('b'));
}

#[test]
fn a_change_while_the_page_is_made_is_noticed() {
    let setup = Setup::new();
    setup.github.world().push_after_files = Some(commit('c'));
    let page = setup.get(CONFIRM_SEVEN).text;
    assert!(page.contains("changed while it was being read"), "{page}");
    assert!(!page.contains("data-targets"), "{page}");

    // The commit is the same before and after, but the files are of another.
    let url = format!("https://api.github.com/x?ref={}", commit('d'));
    setup.github.world().files =
        vec![json!({ "filename": "a", "status": "modified", "contents_url": url })];
    let page = setup.get(CONFIRM_SEVEN).text;
    assert!(page.contains("changed while it was being read"), "{page}");
}

#[test]
fn as_many_files_as_github_lists_can_be_approved() {
    let setup = Setup::new();
    let names: Vec<_> = (0..3001).map(|n| format!("src/{n}.rs")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    setup.github.files(7, &names[..3000]);
    let page = setup.get(CONFIRM_SEVEN).text;
    assert_eq!(offered(&page), [seven()]);
    assert!(page.contains("src/2999.rs"));

    setup.github.files(7, &names);
    let page = setup.get(CONFIRM_SEVEN).text;
    assert!(page.contains("3001 files changed, but lists 3000"));
    assert!(offered(&page).is_empty());
}

#[test]
fn a_base_that_changes_after_the_list_is_noticed() {
    // Its files would be compared with the other branch, which can have the rest.
    let setup = Setup::new();
    setup.github.world().retarget_after_list = Some((7, "next".into()));
    let page = setup.get("/").text;
    assert!(
        page.contains("doesn't go into the default branch"),
        "{page}"
    );
    assert!(page.contains("This isn't everything"), "{page}");
    assert!(offered(&page).is_empty(), "{page}");
}

#[test]
fn withdraws_several_commits_of_one_pull_request() {
    let setup = Setup::new();
    setup.confirm("approve", &seven());
    setup.github.push(7, &commit('b'));
    setup.confirm("approve", &json!([target(7, &commit('b'))]));
    let page = setup.get(&format!("{CONFIRM_SEVEN}&action=withdraw")).text;
    assert!(page.contains("Withdraw 2<"), "{page}");
    let both = json!([target(7, &commit('a')), target(7, &commit('b'))]);
    assert!(setup.start("approve", &both).error().contains("twice"));
    let answer = setup.confirm("withdraw", &both).json();
    assert_eq!(answer["outcomes"].as_array().unwrap().len(), 2);
    let marks = setup.github.marks();
    assert!(marks[2..].iter().all(|m| m["conclusion"] == "failure"));
    assert_eq!(marks.len(), 4);
}

#[test]
fn withdraws_without_knowing_what_ci_says() {
    let setup = Setup::new();
    setup.confirm("approve", &seven());
    setup.github.push(7, &commit('b'));
    setup.github.world().broken_checks = true;
    let page = setup.get(&format!("{CONFIRM_SEVEN}&action=withdraw")).text;
    assert!(page.contains("Withdraw 2<"), "{page}");
    let position = |digit| page.find(&commit(digit)).unwrap();
    assert!(position('b') < position('a'), "{page}");
    // The list leads there, even if the log doesn't know of any approval.
    std::fs::remove_file(setup.dir.path().join(journal::FILE)).unwrap();
    setup.app.listing.clear();
    let list = setup.get("/").text;
    assert!(list.contains("It may already be approved"), "{list}");
    assert!(list.contains("action=withdraw"), "{list}");
    assert_eq!(
        setup.confirm("withdraw", &seven()).json()["outcomes"][0]["done"],
        true
    );
}

#[test]
fn withdraws_more_than_fit_at_once() {
    let setup = Setup::new();
    for n in 0..60 {
        let commit = format!("{n:040x}");
        setup.github.push(7, &commit);
        setup.confirm("approve", &json!([target(7, &commit)]));
    }
    let page = || setup.get(&format!("{CONFIRM_SEVEN}&action=withdraw")).text;
    let first = page();
    assert!(first.contains("Withdraw 50<"), "{first}");
    assert!(first.contains("data-more>10 more didn't fit"), "{first}");
    let targets: Vec<_> = (std::iter::once(59).chain(0..49))
        .map(|n| target(7, &format!("{n:040x}")))
        .collect();
    assert!(
        targets
            .iter()
            .all(|t| first.contains(t["commit"].as_str().unwrap()))
    );
    setup.confirm("withdraw", &json!(targets));
    let second = page();
    assert!(second.contains("Withdraw 10<"), "{second}");
    assert!(!second.contains("didn't fit"), "{second}");
}

#[test]
fn the_list_of_files_only_counts_if_nothing_changed_meanwhile() {
    let setup = Setup::new();
    let noticed = || {
        let page = setup.get(CONFIRM_SEVEN).text;
        let noticed = page.contains("changed while it was being read");
        assert_eq!(noticed, !page.contains("data-targets"), "{page}");
        noticed
    };
    assert!(!noticed());

    // Another base for a moment. The commit is the same, but against that base,
    // GitHub's list lacks the workflow.
    let workflow = json!({ "filename": ".github/workflows/ci.yml", "status": "modified" });
    let other = json!({ "filename": "src/lib.rs", "status": "modified" });
    setup.github.world().files = vec![other.clone()];
    setup.github.world().change_and_restore = Some(7);
    assert!(noticed());
    setup.github.world().change_and_restore = None;
    setup.github.push(7, &commit('a'));
    setup.github.world().files = vec![other, workflow];
    setup
        .github
        .change(7, |pull| pull["changed_files"] = 2.into());
    assert!(!noticed());
    assert!(
        setup
            .get(CONFIRM_SEVEN)
            .text
            .contains("<strong>workflows</strong>")
    );

    setup.github.push(7, &commit('a'));

    // Another commit for a moment. A deleted file doesn't name the commit.
    let url = format!("https://api.github.com/x?ref={}", commit('f'));
    let removed = json!({ "filename": "old", "status": "removed", "contents_url": url });
    setup.github.world().files = vec![removed];
    assert!(!noticed());
    setup.github.world().change_and_restore = Some(7);
    assert!(noticed());
    setup.github.world().change_and_restore = None;

    // GitHub's times have no fractions, so it also must not have changed just now.
    let now = Timestamp::now().to_string();
    setup
        .github
        .change(7, |pull| pull["updated_at"] = now.clone().into());
    assert!(noticed());
    // The program's own clock doesn't matter, and a slow answer doesn't make the
    // change any older.
    setup.ahead.store(60, Ordering::SeqCst);
    assert!(noticed());
    setup.github.world().slow_files = true;
    assert!(noticed());
    // Ten seconds have passed for GitHub now.
    assert!(!noticed());
    setup.github.world().no_date = true;
    assert!(noticed());
}

#[test]
fn confirmations_are_carried_out_one_at_a_time() {
    let setup = Setup::new();
    setup.github.world().slow_approvals = true;
    let started: Vec<_> = (["approve", "withdraw"].iter().cycle().take(8))
        .map(|action| setup.start(action, &seven()).json())
        .collect();
    std::thread::scope(|scope| {
        for start in &started {
            let credential = setup.passkey.get(&start["options"]);
            let setup = &setup;
            scope.spawn(move || setup.finish(start, &seven(), credential));
        }
    });
    assert_eq!(setup.github.world().most_marking, 1);
    let log = journal::read(setup.dir.path()).unwrap();
    let runs: Vec<_> = (log.into_iter())
        .filter_map(|entry| entry.unwrap().check_run)
        .collect();
    assert_eq!(runs.len(), 8);
    assert!(runs.is_sorted(), "{runs:?}");
}

#[test]
fn the_passkey_has_to_verify_the_user_on_this_site() {
    type Change = fn(&mut SoftPasskey);
    let changes: [(&str, Change); 5] = [
        ("no user verification", |p| p.verifies = false),
        ("wrong origin", |p| {
            p.origin = "https://approve.example.evil.example".into()
        }),
        ("wrong port", |p| {
            p.origin = "https://approve.example:8443".into()
        }),
        ("in a frame of another site", |p| p.cross_origin = true),
        ("made for another host", |p| p.host = "evil.example".into()),
    ];
    for (what, change) in changes {
        let mut setup = Setup::new();
        change(&mut setup.passkey);
        let reply = setup.confirm("approve", &seven());
        assert!(
            reply.text.contains("passkey wasn't accepted"),
            "{what}: {}",
            reply.text
        );
        assert!(setup.github.marks().is_empty(), "{what}");
    }
}

#[test]
fn unknown_and_removed_passkeys_are_refused() {
    let mut setup = Setup::new();
    let start = setup.start("approve", &seven()).json();
    let credential = setup.passkey.get(&start["options"]);
    setup.app.desk.passkeys.remove("phone").unwrap();
    let removed = setup.finish(&start, &seven(), credential);
    assert!(removed.error().contains("this passkey was removed"));
    assert!(
        setup
            .start("approve", &seven())
            .error()
            .contains("no passkey")
    );

    let mut setup2 = Setup::new();
    std::mem::swap(&mut setup.passkey, &mut setup2.passkey);
    let error = setup2.confirm("approve", &seven()).error();
    assert!(error.contains("passkey wasn't accepted"), "{error}");
    assert!(setup.github.marks().is_empty() && setup2.github.marks().is_empty());
}

#[test]
fn a_passkey_that_is_removed_while_it_waits_is_refused() {
    let setup = Setup::new();
    setup.github.world().hold_marks = true;
    let started = [(); 2].map(|()| setup.start("approve", &seven()).json());
    let replies = std::thread::scope(|scope| {
        let replies = started.each_ref().map(|start| {
            let credential = setup.passkey.get(&start["options"]);
            let setup = &setup;
            scope.spawn(move || setup.finish(start, &seven(), credential))
        });
        // One is held by GitHub, and the other one waits for its turn.
        let asked = || setup.app.desk.asked_for_turn.load(Ordering::SeqCst);
        let limit = Instant::now() + Duration::from_secs(10);
        let ready = || !setup.github.marks().is_empty() && asked() == 2;
        while !ready() && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(1));
        }
        let in_time = ready();
        let removed = setup.app.desk.passkeys.remove("phone");
        // Before anything can panic, because the scope waits for the requests.
        setup.github.world().hold_marks = false;
        assert!(in_time, "the confirmations didn't get to their turn");
        removed.unwrap();
        replies.map(|reply| reply.join().unwrap())
    });
    assert_eq!(setup.github.marks().len(), 1);
    let refused = replies.iter().find(|r| r.status >= 400).unwrap();
    assert!(refused.error().contains("was removed"), "{}", refused.text);
}

#[test]
fn a_copied_passkey_is_noticed() {
    let mut setup = Setup::new();
    setup.passkey.counter = 5;
    assert_eq!(setup.confirm("approve", &seven()).status, 200);
    setup.passkey.counter = 4;
    let error = setup.confirm("approve", &seven()).error();
    assert!(error.contains("passkey wasn't accepted"), "{error}");
    assert_eq!(setup.github.marks().len(), 1);
}

#[test]
fn a_passkey_needs_the_code_from_the_machine() {
    let setup = Setup::without_passkey();
    let start = |code: &str| setup.post("/api/passkeys/start", &json!({ "code": code }));
    assert!(start("").error().contains("wrong or has expired"));

    let code = setup.app.desk.passkeys.invite("phone").unwrap();
    assert!(
        start("0000-0000-0000")
            .error()
            .contains("wrong or has expired")
    );
    let spelled = crate::passkeys::grouped(&code).to_lowercase();
    let first = start(&spelled).json();
    let second = start(&code).json();
    let finish = |start: &Value, passkey: &SoftPasskey| {
        let credential = passkey.create(&start["options"]);
        let body = json!({ "id": start["id"], "credential": credential });
        setup.post("/api/passkeys/finish", &body)
    };
    assert_eq!(finish(&first, &setup.passkey).status, 200);
    // The code is used up, even for someone who started before.
    let other = SoftPasskey::new(ORIGIN, HOST);
    assert!(finish(&second, &other).error().contains("was used"));
    assert!(start(&code).error().contains("wrong or has expired"));

    let code = setup.app.desk.passkeys.invite("laptop").unwrap();
    let begun = start(&code).json();
    setup.ahead.store(601, Ordering::SeqCst);
    assert!(start(&code).error().contains("expired"));
    assert!(finish(&begun, &other).error().contains("too long"));
    setup.ahead.store(0, Ordering::SeqCst);

    let mut careless = SoftPasskey::new(ORIGIN, HOST);
    careless.verifies = false;
    let begun = start(&code).json();
    assert!(
        finish(&begun, &careless)
            .error()
            .contains("wasn't accepted")
    );
    let saved = setup.app.desk.passkeys.load().unwrap();
    let names: Vec<_> = saved.passkeys.iter().map(|p| &p.name).collect();
    assert_eq!(names, ["phone"]);
}

#[test]
fn titles_are_only_text() {
    let setup = Setup::new();
    setup.github.change(7, |pull| {
        pull["title"] = "<script>alert(1)</script>\" onload=\"x \u{202e}evil\nApproved #8".into();
        pull["head"]["ref"] = "<img src=x onerror=alert(2)>".into();
    });
    setup.github.world().files = vec![json!({
        "filename": "src/<b>\u{200b}.rs", "status": "added",
    })];
    setup.github.world().check_runs = vec![json!({
        "id": 1, "name": "<i>ci</i>", "head_sha": commit('a'),
        "conclusion": "failure", "app": { "id": 1 },
    })];
    for path in [
        "/",
        CONFIRM_SEVEN,
        "/confirm?pr=%3Cscript%3Ealert(3)%3C/script%3E",
    ] {
        let page = setup.get(path).text;
        for bad in [
            "<script>alert",
            "<img",
            "<b>",
            "<i>",
            "\u{202e}",
            "\u{200b}",
            "\" onload",
        ] {
            assert!(!page.contains(bad), "{path} has {bad:?}: {page}");
        }
    }
    let page = setup.get(CONFIRM_SEVEN).text;
    assert!(page.contains("&lt;script&gt;alert(1)"), "{page}");
    assert!(page.contains("⟨U+202E⟩evil⟨U+000A⟩Approved"), "{page}");
}

#[test]
fn points_out_what_needs_a_closer_look() {
    let setup = Setup::new();
    setup.github.world().files = vec![
        json!({ "filename": "src/lib.rs", "status": "modified" }),
        json!({ "filename": "Cargo.lock", "status": "modified" }),
        json!({
            "filename": "old.yml", "previous_filename": ".github/workflows/ci.yml",
            "status": "renamed",
        }),
    ];
    // GitHub said that one file changed, so this list can't be right.
    let page = setup.get(CONFIRM_SEVEN).text;
    assert!(
        page.contains("GitHub says that 1 file changed, but lists 3."),
        "{page}"
    );
    assert!(offered(&page).is_empty(), "{page}");

    setup
        .github
        .change(7, |pull| pull["changed_files"] = 3.into());
    let page = setup.get(CONFIRM_SEVEN).text;
    assert!(
        page.contains("<strong>workflows, dependencies</strong>"),
        "{page}"
    );
    let position = |name| page.find(name).expect(name);
    assert!(position("Cargo.lock") < position("src/lib.rs"), "{page}");
}

/// What can be ticked on the page, and whether it is.
fn boxes(page: &str) -> Vec<(Value, bool)> {
    page.split("<input type=\"checkbox\"")
        .skip(1)
        .map(|rest| rest.split_once('>').unwrap().0)
        .map(|tag| {
            let json = tag.split("data-target=\"").nth(1).unwrap();
            let json = json.split_once('"').unwrap().0.replace("&quot;", "\"");
            (
                serde_json::from_str(&json).unwrap(),
                tag.contains(" checked"),
            )
        })
        .collect()
}

/// What is ticked when the page is opened.
fn ticked(page: &str) -> Value {
    (boxes(page).into_iter())
        .filter_map(|(target, ticked)| ticked.then_some(target))
        .collect()
}

/// The lists that the buttons on the page ask to approve.
fn offered(page: &str) -> Vec<Value> {
    page.split("data-targets=\"")
        .skip(1)
        .map(|rest| rest.split_once('"').unwrap().0.replace("&quot;", "\""))
        .map(|json| serde_json::from_str(&json).unwrap())
        .collect()
}

#[test]
fn the_list_approves_each_pull_request_by_itself() {
    let setup = Setup::new();
    let page = setup.get("/").text;
    assert_eq!(offered(&page), [seven()]);
    assert_eq!(ticked(&page), seven());
    assert!(
        page.contains("1 pull request waits for your approval"),
        "{page}"
    );
    assert!(page.contains("+3 −1"), "{page}");

    setup.github.push(8, &commit('b'));
    setup.app.listing.clear();
    let page = setup.get("/").text;
    let eight = json!([target(8, &commit('b'))]);
    assert_eq!(offered(&page), [eight, seven()]);
    assert_eq!(boxes(&page).len(), 2);

    // It approves the commit that the list showed, or nothing.
    setup.github.push(7, &commit('c'));
    let message = setup.refused("approve", &offered(&page)[1]);
    assert!(message.contains("new commit, cccccccccc"), "{message}");
    setup.confirm("approve", &offered(&page)[0]);
    assert_eq!(setup.github.marks().len(), 1);
    assert_eq!(setup.github.marks()[0]["head_sha"], commit('b'));
    // What is approved isn't offered again.
    assert_eq!(
        offered(&setup.get("/").text),
        [json!([target(7, &commit('c'))])]
    );
}

#[test]
fn the_list_points_out_what_needs_a_closer_look() {
    let setup = Setup::new();
    let workflow =
        |n| json!({ "filename": format!(".github/workflows/{n}.yml"), "status": "added" });
    setup.github.world().files = (1..=12).map(workflow).collect();
    setup
        .github
        .change(7, |pull| pull["changed_files"] = 12.into());
    let page = setup.get("/").text;
    assert_eq!(offered(&page), [seven()]);
    assert!(page.contains("<strong>workflows</strong>"), "{page}");
    let (before, behind) = page.split_once("and 2 more like these").unwrap();
    assert!(before.contains(".github/workflows/10.yml"), "{page}");
    assert!(!before.contains(".github/workflows/11.yml"), "{page}");
    // Nothing is hidden, only behind a line.
    assert!(behind.contains(".github/workflows/12.yml"), "{page}");
}

#[test]
fn the_list_offers_nothing_that_it_cannot_show() {
    let setup = Setup::new();
    let not_offered = |reason: &str| {
        setup.app.listing.clear();
        let page = setup.get("/").text;
        assert!(page.contains(reason), "{page}");
        assert!(
            offered(&page).is_empty() && boxes(&page).is_empty(),
            "{page}"
        );
        assert!(page.contains("This isn't everything"), "{page}");
        assert!(page.contains("It isn't certain what waits"), "{page}");
        assert!(!page.contains("Nothing waits"), "{page}");
    };
    // GitHub doesn't list every file.
    setup
        .github
        .change(7, |pull| pull["changed_files"] = 2.into());
    not_offered("What is missing can be anything");
    // The pull request changes while its files are read.
    setup.github.push(7, &commit('a'));
    setup.github.world().push_after_files = Some(commit('c'));
    not_offered("changed while it was being read");
    // It changes after the list was read, but before its files are.
    setup.github.push(7, &commit('a'));
    setup.github.world().push_after_list = Some((7, commit('c')));
    not_offered("it has a new commit");
}

#[test]
fn the_list_reads_the_files_of_the_newest_ones_only() {
    let setup = Setup::new();
    let commit = |number: u64| format!("{number:040x}");
    for number in 101..=135 {
        setup.github.push(number, &commit(number));
    }
    let page = setup.get("/").text;
    let newest: Vec<_> = ((106..=135).rev())
        .map(|number| json!([target(number, &commit(number))]))
        .collect();
    assert_eq!(offered(&page), newest);
    assert_eq!(boxes(&page).len(), 30);
    assert!(page.contains("At least 30 pull requests wait"), "{page}");
    assert!(page.contains("6 that this page didn't read"), "{page}");
    assert_eq!(page.matches("Look at it and approve").count(), 6);
    let unread = r#"data-why="This page didn't read it""#;
    assert_eq!(page.matches(unread).count(), 6, "{page}");

    // What is on top of an older one is only complete on its own page.
    setup.github.stack(&[7, 135]);
    setup.app.listing.clear();
    let page = setup.get("/").text;
    assert_eq!(boxes(&page).len(), 29);
    assert!(!page.contains("This isn't everything"), "{page}");
    let own = "/confirm?pr=https://github.com/example/widget/pull/135";
    assert!(page.contains(&format!("href=\"{own}\"")), "{page}");
    let both = json!([target(7, &"a".repeat(40)), target(135, &commit(135))]);
    assert_eq!(offered(&setup.get(own).text), [both]);
}

#[test]
fn says_at_once_what_it_reads() {
    use std::io::Read;
    let setup = Setup::new();
    for (path, reading) in [
        ("/", "Reading the open pull requests from GitHub"),
        (CONFIRM_SEVEN, "Reading this pull request from GitHub"),
    ] {
        setup.github.world().hold_files = true;
        let request = ureq::http::Request::get(format!("{}{path}", setup.base));
        let request = request.header("host", HOST).body(()).unwrap();
        let mut reply = setup.agent.run(request).unwrap().into_body().into_reader();
        // It can arrive in pieces.
        let mut start = Vec::new();
        let mut piece = [0; 4096];
        let start = loop {
            let n = reply.read(&mut piece).unwrap_or(0);
            start.extend_from_slice(&piece[..n]);
            let text = String::from_utf8_lossy(&start).into_owned();
            if n == 0 || text.contains(reading) || text.contains("<main>") {
                break text;
            }
        };
        // Before anything can panic, because the server waits for it.
        let held = std::mem::take(&mut setup.github.world().hold_files);
        assert!(held && start.contains(reading), "{start}");
        assert!(!start.contains("<main>"), "{start}");
        let mut rest = String::new();
        reply.read_to_string(&mut rest).unwrap();
        assert!(rest.contains("<main>") && rest.ends_with("</html>"));
        assert_eq!(offered(&rest), [seven()], "{rest}");
    }
}

#[test]
fn reads_nothing_without_a_link() {
    let setup = Setup::new();
    for path in ["/confirm", "/confirm?pr=", "/confirm?pr=&action=withdraw"] {
        let page = setup.get(path).text;
        assert!(
            page.contains("<h1 tabindex=\"-1\">Nothing is selected</h1>"),
            "{page}"
        );
        assert!(page.contains("Back to guichet"), "{page}");
        assert!(!page.contains("Reading"), "{page}");
    }
    // Something that isn't a link is still named.
    let page = setup.get("/confirm?pr=&pr=nothing").text;
    assert!(page.contains("Nothing can be approved here"), "{page}");
}

#[test]
fn leads_back_to_guichet_only_if_it_knows_where_that_is() {
    let setup = Setup::new();
    let button = r#"href="https://guichet.example/">Back to guichet<"#;
    assert!(setup.get(CONFIRM_SEVEN).text.contains(button));
    let site = guichet_approval::page::Site {
        reach: "",
        first: "Back to the list",
        guichet: None,
        repositories: Vec::new(),
    };
    let (_, after) = guichet_approval::page::around("nothing", &site);
    assert!(after.contains("Back to the list") && !after.contains("guichet.example"));
}

#[test]
fn an_approval_does_not_wait_for_a_slow_list() {
    let setup = Setup::new();
    setup.github.world().hold_files = true;
    let answer = std::thread::scope(|scope| {
        let list = scope.spawn(|| setup.get("/"));
        let until = Instant::now() + Duration::from_secs(10);
        while !setup.github.world().holding_files {
            assert!(Instant::now() < until, "the list never asked for files");
            std::thread::sleep(Duration::from_millis(1));
        }
        let start = setup.start("approve", &seven()).json();
        let credential = setup.passkey.get(&start["options"]);
        let setup = &setup;
        let approval = scope.spawn(move || setup.finish(&start, &seven(), credential));
        let until = Instant::now() + Duration::from_secs(5);
        while !approval.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(1));
        }
        let in_time = approval.is_finished();
        setup.github.world().hold_files = false;
        assert!(in_time, "the approval waited for the list");
        list.join().unwrap();
        approval.join().unwrap().json()
    });
    assert_eq!(answer["outcomes"][0]["done"], true, "{answer}");
    // The list that was read meanwhile doesn't know about it, so it isn't kept.
    assert!(offered(&setup.get("/").text).is_empty());
}

const WORKFLOW: &str = ".github/workflows/ci.yml";

#[test]
fn what_deserves_a_closer_look_is_not_ticked() {
    let setup = Setup::new();
    setup.github.push(8, &commit('b'));
    setup.github.files(8, &["src/lib.rs", WORKFLOW]);
    let seven_and_eight = [
        (target(8, &commit('b')), false),
        (target(7, &commit('a')), true),
    ];
    let both = format!("{CONFIRM_SEVEN}&pr=https://github.com/example/widget/pull/8");
    for path in ["/", &both] {
        let page = setup.get(path).text;
        assert_eq!(boxes(&page), seven_and_eight, "{page}");
        let place = |text| page.find(text).unwrap();
        let order = [
            place("Look closely"),
            place("example/widget #8"),
            place("Ordinary files"),
            place("example/widget #7"),
        ];
        assert!(order.is_sorted(), "{page}");
    }

    // Only what is ticked is marked.
    let page = setup.get(&both).text;
    setup.confirm("approve", &ticked(&page));
    assert_eq!(marked(&setup), [commit('a')]);

    // Someone who comes for just this one has nothing to tick.
    let page = setup
        .get("/confirm?pr=https://github.com/example/widget/pull/8")
        .text;
    assert!(boxes(&page).is_empty(), "{page}");
    assert_eq!(offered(&page), [json!([target(8, &commit('b'))])]);
    assert!(page.contains("<strong>workflows</strong>"), "{page}");
    assert!(page.contains("<details open>"), "{page}");
}

#[test]
fn a_stack_is_only_ticked_if_all_of_it_is_ordinary() {
    // What is on top of something risky contains it.
    let setup = stack();
    setup.github.files(8, &[WORKFLOW]);
    let expected: Vec<_> = (lowest(3).as_array().unwrap().iter().cloned())
        .zip([true, false, false])
        .collect();
    let mut found = boxes(&setup.get("/").text);
    found.sort_by_key(|(target, _)| target["number"].as_u64());
    assert_eq!(found, expected);

    // Once that is approved, only its own files count.
    setup.confirm("approve", &lowest(2));
    assert_eq!(
        boxes(&setup.get("/").text),
        [(target(9, &commit('c')), true)]
    );
}

#[test]
fn no_more_are_ticked_than_fit() {
    let setup = Setup::new();
    let links: Vec<_> = (101..=150)
        .map(|n| {
            setup.github.push(n, &format!("{n:040x}"));
            format!("pr=https://github.com/example/widget/pull/{n}")
        })
        .collect();
    // With what is below, there are 51.
    setup.github.stack(&[7, 101]);
    let page = setup.get(&format!("/confirm?{}", links.join("&"))).text;
    assert_eq!(boxes(&page).len(), 51);
    let ticked = ticked(&page);
    assert_eq!(ticked.as_array().unwrap().len(), 50);
    assert!(page.contains("Only the first 50 are ticked"), "{page}");
    // What was ticked can be approved, so nothing in it is without what is below.
    let answer = setup.confirm("approve", &ticked).json();
    let outcomes = answer["outcomes"].as_array().unwrap();
    assert!(outcomes.iter().all(|o| o["done"] == true), "{answer}");
}

#[test]
fn what_is_not_ready_is_behind_a_line() {
    let setup = stack();
    let ci = |conclusion: Value| {
        json!({
            "id": 1, "name": "test (windows)", "head_sha": commit('b'),
            "conclusion": conclusion, "app": { "id": 1 },
        })
    };
    for conclusion in [json!("failure"), Value::Null] {
        setup.github.world().check_runs = vec![ci(conclusion)];
        setup.app.listing.clear();
        let page = setup.get("/").text;
        // #9 contains #8, so it isn't ready either.
        assert_eq!(ticked(&page), lowest(1));
        assert_eq!(boxes(&page).len(), 1);
        let (_, behind) = page.split_once("2 that aren't ready").unwrap();
        assert!(page.contains("1 pull request waits"), "{page}");
        // They can still be approved.
        assert_eq!(offered(behind), [lowest(2), lowest(3)]);
        let why = r#"data-why="It isn't ready""#;
        assert_eq!(behind.matches(why).count(), 2, "{page}");
        assert!(!page.contains("CI has passed"), "{page}");
    }
    // If nothing else is left, the page doesn't say that nothing waits.
    setup.confirm("approve", &lowest(1));
    let page = setup.get("/").text;
    assert!(
        page.contains("Nothing is ready for your approval"),
        "{page}"
    );
    assert_eq!(offered(&page).len(), 2, "{page}");
    setup.confirm("withdraw", &lowest(1));

    // Someone who asked for them sees them right away.
    let link = "https://github.com/example/widget/pull";
    let page = setup
        .get(&format!("/confirm?pr={link}/7&pr={link}/8&pr={link}/9"))
        .text;
    assert_eq!(boxes(&page).len(), 3);
    assert!(page.contains("CI is still running, 1 left"), "{page}");
}

#[test]
fn says_only_what_is_true_for_all() {
    let setup = Setup::new();
    setup.github.push(8, &commit('b'));
    let both = format!("{CONFIRM_SEVEN}&pr=https://github.com/example/widget/pull/8");
    let passed = |digit| {
        json!({
            "id": 1, "name": "test", "head_sha": commit(digit),
            "conclusion": "success", "app": { "id": 1 },
        })
    };
    setup.github.world().check_runs = vec![passed('a'), passed('b')];
    let page = setup.get(&both).text;
    let all = "CI has passed on all 2, and nobody has asked for changes.";
    assert!(page.contains(all), "{page}");

    setup.github.world().check_runs = vec![passed('a')];
    setup.github.world().reviews =
        vec![json!({ "user": { "login": "octo-reviewer" }, "state": "CHANGES_REQUESTED" })];
    let page = setup.get(&both).text;
    assert!(
        page.contains("CI hasn't passed on 1 of these 2. "),
        "{page}"
    );
    assert!(!page.contains("nobody has asked"), "{page}");
    assert!(page.contains("Changes requested by"), "{page}");
}

/// #7 with #8 and #9 on top.
fn stack() -> Setup {
    let setup = Setup::new();
    setup.github.push(8, &commit('b'));
    setup.github.push(9, &commit('c'));
    setup.github.stack(&[7, 8, 9]);
    setup
}

/// The first so many of [`stack`].
fn lowest(count: usize) -> Value {
    let all = [(7, 'a'), (8, 'b'), (9, 'c')];
    (all[..count].iter())
        .map(|(number, digit)| target(*number, &commit(*digit)))
        .collect()
}

#[test]
fn a_stack_is_approved_at_once() {
    let setup = stack();
    // This one is newer than the stack, and stays above it.
    setup.github.push(10, &commit('d'));
    let page = setup.get("/").text;
    let ten = json!([target(10, &commit('d'))]);
    assert_eq!(offered(&page), [ten, lowest(1), lowest(2), lowest(3)]);
    assert!(page.contains("Approve just these 2"), "{page}");
    assert!(page.contains("Approve just these 3"), "{page}");
    assert!(
        page.contains("On top of #7, #8, so all 3 go together"),
        "{page}"
    );
    assert!(
        page.contains(r#"data-with="example/widget#7 example/widget#8""#),
        "{page}"
    );

    let answer = setup.confirm("approve", &lowest(3)).json();
    for outcome in answer["outcomes"].as_array().unwrap() {
        assert_eq!(outcome["message"], "Approved", "{answer}");
    }
    assert_eq!(marked(&setup), [commit('a'), commit('b'), commit('c')]);
}

/// The commits that were marked, in this order.
fn marked(setup: &Setup) -> Vec<String> {
    (setup.github.marks().iter())
        .map(|mark| mark["head_sha"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn what_is_on_top_waits_for_what_is_below() {
    let mut upside_down = lowest(3);
    upside_down.as_array_mut().unwrap().reverse();
    let setup = stack();
    let answer = setup.confirm("approve", &upside_down).json();
    assert_eq!(marked(&setup), [commit('a'), commit('b'), commit('c')]);
    // The page gets the answers in the order it asked in.
    assert_eq!(answer["outcomes"][0]["number"], 9, "{answer}");

    // If one doesn't work, nothing on top of it is approved either.
    let setup = stack();
    setup.github.world().broken_marks = Some(422);
    let answer = setup.confirm("approve", &lowest(3)).json();
    assert_eq!(marked(&setup), [commit('a')]);
    for (i, reason) in ["GitHub didn't take it", "on top of #7", "on top of #7"]
        .iter()
        .enumerate()
    {
        let outcome = &answer["outcomes"][i];
        assert_eq!(outcome["done"], false, "{answer}");
        assert!(
            outcome["message"].as_str().unwrap().contains(reason),
            "{answer}"
        );
    }
}

#[test]
fn a_stack_stays_together_on_the_list() {
    let setup = stack();
    setup.github.push(10, &commit('d'));
    setup.github.push(11, &commit('e'));
    setup.confirm("approve", &lowest(2));
    setup.confirm("approve", &json!([target(11, &commit('e'))]));
    let page = setup.get("/").text;
    let place = |n: u64| page.find(&format!("example/widget #{n}<")).unwrap();
    // Everything that waits is before what is approved, and the lowest one is first.
    let order = [10, 9, 11, 7, 8].map(place);
    assert!(order.is_sorted(), "{page}");
    assert!(
        page.contains("On top of #7, #8, which are approved already"),
        "{page}"
    );
}

#[test]
fn the_page_of_one_shows_everything_below() {
    let setup = stack();
    let link = |n| format!("pr=https://github.com/example/widget/pull/{n}");
    let page = setup.get(&format!("/confirm?{}", link(9))).text;
    assert_eq!(offered(&page), [lowest(3)]);
    // One was asked for, so there is nothing to choose.
    assert!(page.contains(">Approve 3<"), "{page}");
    assert!(boxes(&page).is_empty(), "{page}");
    // In whichever order they were asked for.
    let page = setup.get(&format!("/confirm?{}&{}", link(8), link(7))).text;
    assert_eq!(ticked(&page), lowest(2));

    // What is on top of something that can't be read isn't offered.
    setup.github.world().broken_files = Some(8);
    let page = setup.get(&format!("/confirm?{}&{}", link(9), link(7))).text;
    assert_eq!(boxes(&page), [(lowest(1)[0].clone(), true)]);
    assert!(
        page.contains("#8, which can't be included")
            || page.contains("#8, which can&#39;t be included"),
        "{page}"
    );
    setup.github.world().broken_files = None;

    // If not every file of one is known, the list doesn't offer it either.
    setup.github.change(8, |p| p["changed_files"] = 2.into());
    let page = setup.get("/").text;
    assert_eq!(offered(&page), [lowest(1)]);
}

#[test]
fn nothing_is_approved_without_what_is_below() {
    let setup = stack();
    let on_top = |digit| json!([target(9, &commit(digit))]);
    let message = setup.refused("approve", &on_top('c'));
    assert!(
        message.contains("on top of #7, which isn't approved"),
        "{message}"
    );
    // Neither with another commit of it, nor with only some of it.
    let mut targets = lowest(3);
    targets[0]["commit"] = commit('e').into();
    let answer = setup.confirm("approve", &targets).json();
    assert!(
        (answer["outcomes"].as_array().unwrap().iter()).all(|o| o["done"] == false),
        "{answer}"
    );
    assert!(setup.github.marks().is_empty());

    // It can also be approved before.
    setup.confirm("approve", &lowest(2));
    setup.app.listing.clear();
    assert_eq!(offered(&setup.get("/").text), [on_top('c')]);
    let answer = setup.confirm("approve", &on_top('c')).json();
    assert_eq!(answer["outcomes"][0]["done"], true, "{answer}");
}

#[test]
fn a_stack_has_to_show_everything_it_contains() {
    let nine = || json!([target(9, &commit('c'))]);
    type Change = fn(&FakeGitHub);
    let cases: [(&str, Change); 8] = [
        ("lists only 2 of the 300 commits", |github| {
            github.change(9, |p| p["commits"] = 300.into());
            github.world().parents.insert(9, commit('d'));
        }),
        // #8 has a commit that #9 wasn't made on top of.
        ("doesn't have the newest commits of #8 yet", |github| {
            github.change(8, |p| p["head"]["sha"] = commit('d').into());
            github.change(9, |p| p["base"]["sha"] = commit('d').into());
            github.world().parents.insert(9, commit('b'));
        }),
        // GitHub still compares #9 with an older commit of #8. What only that one
        // has isn't shown.
        ("doesn't have the newest commits of #8 yet", |github| {
            github.change(9, |p| p["base"]["sha"] = commit('d').into());
            github.world().parents.insert(9, commit('b'));
        }),
        ("its stack changed", |github| {
            github.change(9, |p| p["base"]["ref"] = "other".into());
        }),
        ("its stack changed", |github| {
            github.change(7, |p| p["state"] = "closed".into());
        }),
        ("its stack changed", |github| {
            github.change(8, |p| {
                p["head"]["repo"]["full_name"] = "someone/widget".into()
            });
        }),
        ("isn't in a stack that does", |github| {
            github.change(9, |p| p["stack"]["base"]["ref"] = "other".into());
        }),
        ("isn't in a stack that does", |github| {
            github.change(9, |p| p["stack"] = Value::Null);
        }),
    ];
    for (reason, change) in cases {
        let setup = stack();
        setup.confirm("approve", &lowest(2));
        change(&setup.github);
        let page = setup.get("/").text;
        assert!(
            page.contains(&maud::html! { (reason) }.into_string()),
            "{page}"
        );
        assert!(!offered(&page).contains(&nine()), "{page}");
        let message = setup.refused("approve", &nine());
        assert!(message.contains(reason), "{message}");
        assert_eq!(setup.github.marks().len(), 2);
    }
}

/// That is normal for a while after a push, and nothing that needs the owner.
#[test]
fn what_is_behind_after_a_push_below_calmly_waits() {
    let setup = stack();
    setup
        .github
        .change(7, |p| p["head"]["sha"] = commit('d').into());
    let page = setup.get("/").text;
    let behind = "Not ready: #8 doesn't have the newest commits of #7 yet.";
    let text = |text: &str| maud::html! { (text) }.into_string();
    assert!(page.contains(&text(behind)), "{page}");
    assert!(page.contains("Waits for #8."), "{page}");
    assert_eq!(page.matches("the newest commits of #7").count(), 1);
    // It is known what waits, so there is no warning. Only #7 can be approved.
    assert!(page.contains("1 pull request waits for your"), "{page}");
    assert!(!page.contains("class=\"doubt\""), "{page}");
    let seven = json!([target(7, &commit('d'))]);
    assert_eq!(ticked(&page), seven);
    assert_eq!((offered(&page), boxes(&page).len()), (vec![seven], 1));

    // Its own page says all of it.
    let page = setup
        .get("/confirm?pr=https://github.com/example/widget/pull/9")
        .text;
    assert!(page.contains("Not ready for your approval yet"), "{page}");
    let why = "#9 waits for #8, which doesn't have the newest commits of #7 yet.";
    assert!(page.contains(&text(why)), "{page}");
    assert!(!page.contains("class=\"doubt\""), "{page}");
    assert!(offered(&page).is_empty(), "{page}");

    let targets = json!([
        target(7, &commit('d')),
        target(8, &commit('b')),
        target(9, &commit('c')),
    ]);
    let answer = setup.confirm("approve", &targets).json();
    let done: Vec<_> = (answer["outcomes"].as_array().unwrap().iter())
        .map(|o| o["done"] == true)
        .collect();
    assert_eq!(done, [true, false, false], "{answer}");
    assert_eq!(setup.github.marks().len(), 1);
}

#[test]
fn a_push_below_while_files_are_read_is_noticed() {
    let setup = stack();
    setup.github.world().change_and_restore = Some(8);
    let page = setup
        .get("/confirm?pr=https://github.com/example/widget/pull/9")
        .text;
    assert!(page.contains("changed while it was being read"), "{page}");
    assert!(offered(&page).is_empty(), "{page}");
}

#[test]
fn withdrawing_includes_what_is_on_top() {
    let setup = stack();
    setup.confirm("approve", &lowest(3));
    // It is about the approvals, however the pull requests are stacked by now.
    for number in [8, 9] {
        setup.github.change(number, |p| {
            p["stack"] = Value::Null;
            p["base"]["ref"] = "main".into();
        });
    }
    let page = |number: u64| {
        let link = format!("https://github.com/example/widget/pull/{number}");
        setup
            .get(&format!("/confirm?action=withdraw&pr={link}"))
            .text
    };
    assert_eq!(offered(&page(7)), [lowest(3)]);
    assert!(page(7).contains("Included because it is on top of #7"));
    assert_eq!(offered(&page(9)), [json!([target(9, &commit('c'))])]);
    assert!(!page(9).contains("Included because"));
    // An approval from after it was on top isn't part of that.
    setup
        .github
        .change(9, |p| p["head"]["sha"] = commit('d').into());
    setup.confirm("approve", &json!([target(9, &commit('d'))]));
    assert_eq!(offered(&page(7)), [lowest(3)]);
    let both = json!([target(9, &commit('d')), target(9, &commit('c'))]);
    assert_eq!(offered(&page(9)), [both]);
    // Once it is withdrawn, it isn't offered again.
    setup.confirm("withdraw", &json!([target(9, &commit('c'))]));
    assert_eq!(offered(&page(7)), [lowest(2)]);
}

#[test]
fn withdrawing_says_that_even_if_the_go_ahead_stays() {
    let setup = stack();
    setup.confirm("approve", &lowest(1));
    let start = setup.start("withdraw", &lowest(1)).json();
    setup.confirm("approve", &lowest(3));
    // It can neither be read nor removed.
    let go_ahead = setup.dir.path().join("when-done/example+widget+7.json");
    std::fs::create_dir_all(go_ahead).unwrap();
    let credential = setup.passkey.get(&start["options"]);
    let answer = setup.finish(&start, &lowest(1), credential).json();
    let outcome = &answer["outcomes"][0];
    assert_eq!(outcome["done"], false, "{answer}");
    let message = outcome["message"].as_str().unwrap();
    assert!(message.contains("couldn't be ended"), "{answer}");
    assert!(message.contains("Withdraw these too: #8, #9"), "{answer}");
}

#[test]
fn withdrawing_says_what_still_covers_it() {
    let setup = stack();
    setup.confirm("approve", &lowest(1));
    // Someone approves what is on top while the page is open.
    let start = setup.start("withdraw", &lowest(1)).json();
    setup.confirm("approve", &lowest(3));
    let credential = setup.passkey.get(&start["options"]);
    let answer = setup.finish(&start, &lowest(1), credential).json();
    let outcome = &answer["outcomes"][0];
    assert_eq!(outcome["done"], true, "{answer}");
    let message = outcome["message"].as_str().unwrap();
    assert!(message.contains("Withdraw these too: #8, #9"), "{answer}");

    // One of them can't be taken back.
    setup.github.world().refused_mark = Some(commit('b'));
    let answer = setup.confirm("withdraw", &lowest(3)).json();
    let message = |i: usize| answer["outcomes"][i]["message"].as_str().unwrap();
    assert!(message(0).ends_with("Withdraw these too: #8"), "{answer}");
    assert!(message(1).contains("GitHub didn't take it"), "{answer}");
    assert_eq!(message(2), "Approval withdrawn");
}

#[test]
fn only_open_pull_requests_into_the_default_branch() {
    let setup = Setup::new();
    type Change = fn(&mut Value);
    let cases: [(&str, Change); 3] = [
        ("doesn't go into the default branch", |p| {
            p["base"]["ref"] = "other".into()
        }),
        ("closed", |p| p["state"] = "closed".into()),
        ("already merged", |p| {
            p["merged_at"] = "2027-01-04T09:00:12Z".into()
        }),
    ];
    for (reason, change) in cases {
        setup.github.push(7, &commit('a'));
        setup.github.change(7, change);
        let page = setup.get(CONFIRM_SEVEN).text;
        assert!(
            page.contains(&maud::html! { (reason) }.into_string()),
            "{page}"
        );
        assert!(!page.contains("data-targets"), "{page}");
        assert!(setup.refused("approve", &seven()).contains(reason));
    }
    // GitHub answers with something else than what was asked for.
    setup.github.push(7, &commit('a'));
    setup.github.change(7, |p| {
        p["base"]["repo"]["full_name"] = "example/other".into()
    });
    assert!(
        setup
            .refused("approve", &seven())
            .contains("another pull request")
    );
    assert!(setup.github.marks().is_empty());
}

#[test]
fn links_and_lists_from_outside_are_checked() {
    let setup = Setup::new();
    let page = setup
        .get("/confirm?pr=https://github.com/example/other/pull/7&pr=https://evil.example/")
        .text;
    assert!(page.contains("a configured repository"), "{page}");
    assert!(!page.contains("data-targets"), "{page}");
    assert_eq!(setup.get("/confirm?merge=yes").status, 400);

    let many: Vec<_> = (1..=51).map(|n| target(n, &commit('a'))).collect();
    for targets in [
        json!([]),
        json!(many),
        json!([target(7, &commit('a')), target(7, &commit('b'))]),
        json!([target(7, "main")]),
        json!([target(0, &commit('a'))]),
        json!([{ "repository": "example/other", "number": 7, "commit": commit('a') }]),
        json!([{ "repository": "example/widget/..", "number": 7, "commit": commit('a') }]),
    ] {
        let reply = setup.start("approve", &targets);
        assert!(!reply.error().is_empty(), "{targets}");
    }
    assert!(setup.start("merge", &seven()).status >= 400);
}

#[test]
fn other_sites_cannot_use_it() {
    let setup = Setup::new();
    let body = json!({ "action": "approve", "targets": seven() }).to_string();
    let json = ("content-type", "application/json");
    let post = |headers: &[(&str, &str)]| {
        setup
            .request("POST", "/api/confirm/start", headers, &body)
            .status
    };
    assert_eq!(post(&[("host", HOST), ("origin", ORIGIN), json]), 200);
    for headers in [
        vec![("host", HOST), json],
        vec![("host", HOST), ("origin", "null"), json],
        vec![("host", HOST), ("origin", "https://evil.example"), json],
        vec![("host", HOST), ("origin", "http://approve.example"), json],
        vec![
            ("host", HOST),
            ("origin", ORIGIN),
            ("sec-fetch-site", "cross-site"),
            json,
        ],
        vec![("host", "evil.example"), ("origin", ORIGIN), json],
        vec![
            ("host", "evil.example"),
            ("origin", "https://evil.example"),
            json,
        ],
        vec![
            ("host", HOST),
            ("origin", ORIGIN),
            ("tailscale-funnel-request", "?1"),
            json,
        ],
    ] {
        assert_eq!(post(&headers), 403, "{headers:?}");
    }
    let form = ("content-type", "text/plain");
    assert_eq!(post(&[("host", HOST), ("origin", ORIGIN), form]), 415);

    let get = |headers: &[(&str, &str)]| setup.request("GET", "/", headers, "").status;
    let cross = ("sec-fetch-site", "cross-site");
    assert_eq!(
        get(&[("host", HOST), cross, ("sec-fetch-dest", "document")]),
        200
    );
    assert_eq!(
        get(&[("host", HOST), cross, ("sec-fetch-dest", "iframe")]),
        403
    );
    assert_eq!(
        get(&[("host", HOST), cross, ("sec-fetch-dest", "image")]),
        403
    );
    assert_eq!(get(&[("host", "127.0.0.1")]), 403);

    for path in ["/", "/page.js", "/nothing", CONFIRM_SEVEN] {
        let headers = setup.get(path).headers;
        let policy = headers["content-security-policy"].to_str().unwrap();
        assert!(policy.contains("default-src 'none'") && policy.contains("frame-ancestors 'none'"));
        assert_eq!(headers["x-frame-options"], "DENY");
        assert_eq!(headers["cache-control"], "no-store");
    }
}

#[test]
fn nothing_is_approved_while_github_is_down() {
    let setup = Setup::new();
    // First without a token yet, then with one that worked before.
    for _ in 0..2 {
        let start = setup.start("approve", &seven()).json();
        setup.github.world().broken = Some(503);
        let page = setup.get(CONFIRM_SEVEN);
        assert!(page.text.contains("GitHub answered 503"), "{}", page.text);
        assert!(
            page.text.contains("GitHub can't be read now"),
            "{}",
            page.text
        );
        assert!(!page.text.contains("data-targets"));
        setup.app.listing.clear();
        assert!(
            setup
                .get("/")
                .text
                .contains("Could not read this repository")
        );

        let credential = setup.passkey.get(&start["options"]);
        let outcome = setup.finish(&start, &seven(), credential).json()["outcomes"][0].clone();
        assert_eq!(outcome["done"], false);
        let message = outcome["message"].as_str().unwrap();
        assert!(message.contains("Not sent to GitHub"), "{message}");
        assert!(setup.github.marks().is_empty());
        setup.github.world().broken = None;
        setup.get(CONFIRM_SEVEN);
    }
    assert_eq!(setup.events()[1..3], [Event::Approving, Event::Refused]);
}

#[test]
fn an_unclear_answer_is_not_called_approved() {
    let setup = Setup::new();
    setup.github.world().broken_marks = Some(502);
    let answer = setup.confirm("approve", &seven()).json();
    let outcome = &answer["outcomes"][0];
    let message = outcome["message"].as_str().unwrap();
    assert!(message.contains("may or may not be there"), "{message}");
    assert_eq!(
        (&outcome["done"], &outcome["unclear"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(setup.events()[1..], [Event::Approving, Event::Unconfirmed]);

    setup.github.world().broken_marks = Some(422);
    assert!(
        setup
            .refused("approve", &seven())
            .contains("didn't take it")
    );
    assert_eq!(setup.events().last(), Some(&Event::Refused));
}

#[test]
fn nothing_is_approved_without_the_log() {
    let setup = Setup::new();
    let log = setup.dir.path().join(journal::FILE);
    std::fs::remove_file(&log).unwrap();
    std::fs::create_dir(&log).unwrap();
    let message = setup.refused("approve", &seven());
    assert!(
        message.contains("Not sent to GitHub: could not write"),
        "{message}"
    );
    assert!(setup.github.marks().is_empty());
    setup.app.listing.clear();
    let list = setup.get("/").text;
    assert!(
        list.contains("Earlier commits can have approvals"),
        "{list}"
    );
}

/// A run of a workflow for #7, and the check suite that it has.
fn workflow_run(suite: u64, workflow: u64, number: u64) -> Value {
    json!({
        "check_suite_id": suite, "workflow_id": workflow, "event": "pull_request",
        "run_number": number, "head_sha": commit('a'), "head_branch": "fix-7",
        "pull_requests": [{ "number": 7 }],
    })
}

#[test]
fn a_newer_run_takes_the_place_of_a_cancelled_one() {
    let setup = Setup::new();
    let run = |suite: u64, conclusion: Value| {
        json!({
            "id": suite, "name": "test", "head_sha": commit('a'), "conclusion": conclusion,
            "app": { "id": 1 }, "check_suite": { "id": suite },
        })
    };
    // How many passed, are running and failed.
    let counts = |new: Option<Value>, workflows: Option<Vec<Value>>| {
        let mut world = setup.github.world();
        world.check_runs = vec![run(1, json!("cancelled"))];
        world.check_runs.extend(new.map(|new| run(2, new)));
        world.workflow_runs = workflows;
        drop(world);
        let checks = (setup.app.desk.github)
            .checks(REPOSITORY, &commit('a'))
            .unwrap();
        (checks.passed, checks.running, checks.failed.len())
    };
    let both = || Some(vec![workflow_run(1, 5, 10), workflow_run(2, 5, 11)]);
    assert_eq!(counts(Some(json!("success")), both()), (1, 0, 0));
    assert_eq!(counts(Some(json!("failure")), both()), (0, 0, 1));
    assert_eq!(counts(Some(Value::Null), both()), (0, 1, 0));
    assert_eq!(counts(None, both()), (0, 0, 1));
    // The same name in another workflow, and if GitHub doesn't say.
    let others = Some(vec![workflow_run(1, 5, 10), workflow_run(2, 6, 11)]);
    assert_eq!(counts(Some(json!("success")), others), (1, 0, 1));
    assert_eq!(counts(Some(json!("success")), None), (1, 0, 1));
}

#[test]
fn a_mark_with_the_same_name_from_another_app_does_not_count() {
    let setup = Setup::new();
    let run = |id: u64, app: u64, conclusion: &str| {
        json!({
            "id": id, "name": "owner-approval", "head_sha": commit('a'),
            "conclusion": conclusion, "app": { "id": app },
        })
    };
    let checks = || {
        setup
            .app
            .desk
            .github
            .checks(REPOSITORY, &commit('a'))
            .unwrap()
    };
    setup.github.world().check_runs = vec![run(1, 999, "success")];
    assert_eq!(checks().mark, None);
    // The newest one of the app counts, in whatever order they are listed.
    setup.github.world().check_runs = vec![run(3, APP, "failure"), run(2, APP, "success")];
    assert_eq!(checks().mark, Some(crate::github::Conclusion::Failure));
}
