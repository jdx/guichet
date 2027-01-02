//! What `guichet start`, `stop`, `list`, `done`, `ignore` and `park` ask for.

use guichet_core::{
    Done, DoneRequest, IgnoreRequest, Ignored, Item, Link, ParkRequest, Parked, RunLink, Start,
    StartRequest, Started, StopRequest, Stopped, Subject,
};
use guichet_github::{GitHub, Response};
use guichet_store::{Failure, Store};
use jdx_err::{Result, WrapErr, bail};
use jiff::Timestamp;
use serde::Deserialize;
use serde::de::DeserializeOwned;

pub async fn start(
    github: &impl GitHub,
    store: &Store,
    request: &StartRequest,
    now: Timestamp,
) -> Result<Started> {
    let Some(item) = item(github, store, &link(&request.link)?, now).await? else {
        return Ok(Started::Unknown);
    };
    let start = store.start(item.id, &request.by, request.take, now).await?;
    Ok(match start {
        Start::Started => Started::Started { item },
        Start::AlreadyYours => Started::AlreadyYours { item },
        Start::Taken(claim) => Started::Taken { item, claim },
    })
}

pub async fn stop(
    github: &impl GitHub,
    store: &Store,
    request: &StopRequest,
    now: Timestamp,
) -> Result<Stopped> {
    match item(github, store, &link(&request.link)?, now).await? {
        Some(item) => store.stop(item.id, request.by.as_ref(), now).await,
        None => Ok(Stopped::Nobody),
    }
}

/// Do what "Done" and "Undo" on the page do.
pub async fn done(
    github: &impl GitHub,
    store: &Store,
    request: &DoneRequest,
    now: Timestamp,
) -> Result<Done> {
    if let Some(run) = RunLink::parse(&request.link) {
        return failure_done(store, &run, request, now).await;
    }
    let link = link(&request.link)?;
    // What waits is in the database. Only a new name of a repository may not be there yet.
    let item = match store.find(&link).await? {
        Some(item) => Some(item),
        None => item(github, store, &link, now).await?,
    };
    if request.undo {
        return Ok(match item {
            Some(item) if store.undo(item.id, now).await? => Done::Undone,
            _ => Done::NotDone,
        });
    }
    let Some(item) = item else {
        return Ok(Done::NotWaiting);
    };
    let Some((by, since)) = store.last_word(item.id).await? else {
        return Ok(Done::NotWaiting);
    };
    if request.seen.is_some_and(|seen| since > seen) {
        return Ok(Done::Newer { by, since });
    }
    store.nothing_to_do(item.id, since, now).await?;
    // Someone can have written since the first question to the database.
    Ok(match store.last_word(item.id).await? {
        Some((by, since)) => Done::Newer { by, since },
        None => Done::Done { by, since },
    })
}

/// The same for a failed workflow on main. Everything about it is in the database.
pub async fn failure_done(
    store: &Store,
    link: &RunLink,
    request: &DoneRequest,
    now: Timestamp,
) -> Result<Done> {
    let is_this = |attempt| link.attempt.is_none_or(|asked| asked == attempt);
    let failure = store.failure(&link.repo, link.run, now).await?;
    if request.undo {
        return Ok(match failure {
            Some(it) if is_this(it.attempt) && store.undo_failure(&it).await? => Done::Undone,
            _ => Done::NotDone,
        });
    }
    let listed = |it: Option<Failure>| it.filter(|it| it.done_at.is_none());
    let Some(failure) = listed(failure) else {
        return Ok(Done::NotWaiting);
    };
    let since = Timestamp::from_second(failure.updated)?;
    let is_seen = request.seen.is_none_or(|seen| since <= seen);
    if is_this(failure.attempt) && is_seen && store.failure_done(&failure, now).await? {
        return Ok(Done::FailureDone {
            name: failure.name,
            attempt: failure.attempt,
            since,
        });
    }
    // A newer attempt can have replaced it meanwhile.
    Ok(
        match listed(store.failure(&link.repo, link.run, now).await?) {
            Some(other) => Done::OtherFailure {
                name: other.name,
                attempt: other.attempt,
                since: Timestamp::from_second(other.updated)?,
            },
            None => Done::NotWaiting,
        },
    )
}

/// Do what "Ignore" on the page does, also for what isn't on the page now.
pub async fn ignore(
    github: &impl GitHub,
    store: &Store,
    request: &IgnoreRequest,
    now: Timestamp,
) -> Result<Ignored> {
    let Some(item) = item(github, store, &link(&request.link)?, now).await? else {
        return Ok(Ignored::Unknown);
    };
    if request.undo {
        store.unignore(item.id, now).await?;
        return Ok(Ignored::NotIgnored { item });
    }
    store.ignore(item.id, now).await?;
    Ok(Ignored::Ignored { item })
}

/// Do what "Park" and "Unpark" on the page do.
pub async fn park(
    github: &impl GitHub,
    store: &Store,
    request: &ParkRequest,
    now: Timestamp,
) -> Result<Parked> {
    let change = async |repo: &str, number| match request.undo {
        true => store.unpark_pull(repo, number).await,
        false => store.park_pull(repo, number, now).await,
    };
    let link = link(&request.park)?;
    let mut name = change(&link.repo, link.number).await?;
    // The repository may have a new name.
    if name.is_none()
        && let Some(subject) = subject(github, &link).await?
    {
        if subject.kind == "PullRequest" {
            store
                .remember_pull_repo(&subject.repo, subject.number, subject.repo_id)
                .await?;
        }
        name = change(&subject.repo, subject.number).await?;
        // GitHub may already redirect the link while the search still lists the old name.
        if name.is_none()
            && subject.kind == "PullRequest"
            && subject.number == link.number
            && !subject.repo.eq_ignore_ascii_case(&link.repo)
        {
            store
                .remember_pull_repo(&link.repo, link.number, subject.repo_id)
                .await?;
            name = change(&link.repo, link.number).await?;
        }
        // It may be a draft now, or closed.
        if request.undo && name.is_none() {
            let Subject {
                repo_id,
                repo,
                number,
                ..
            } = subject;
            store.unpark_unlisted_pull(repo_id, number).await?;
            name = Some(format!("{repo}#{number}"));
        }
    }
    Ok(match name {
        Some(name) if request.undo => Parked::NotParked { name },
        Some(name) => Parked::Parked { name },
        None => Parked::Unknown,
    })
}

fn link(text: &str) -> Result<Link> {
    match Link::parse(text) {
        Some(link) => Ok(link),
        None => bail!("this isn't a link to an issue, pull request or discussion on GitHub"),
    }
}

/// The item a link is about.
///
/// GitHub is asked first, because only it knows where a renamed repository or a
/// moved issue is now. Otherwise the old and the new link would be two items. The
/// database helps with what GitHub doesn't show to guichet, such as an issue in a
/// private repository that sent a notification, and while GitHub is down.
async fn item(
    github: &impl GitHub,
    store: &Store,
    link: &Link,
    now: Timestamp,
) -> Result<Option<Item>> {
    let found = subject(github, link).await;
    if let Ok(Some(subject)) = &found {
        let item = store.item(subject, now).await?;
        let same = subject.number == link.number && subject.repo.eq_ignore_ascii_case(&link.repo);
        if !same {
            store.moved(link, item.id, now).await?;
        }
        return Ok(Some(item));
    }
    match store.find(link).await? {
        Some(item) => Ok(Some(item)),
        None => found.map(|_| None),
    }
}

/// Ask GitHub what a link is about. It may have moved, or be of another kind.
async fn subject(github: &impl GitHub, link: &Link) -> Result<Option<Subject>> {
    #[derive(Deserialize)]
    struct Found {
        html_url: String,
    }
    #[derive(Deserialize)]
    struct Repository {
        id: i64,
        full_name: String,
        private: bool,
    }
    let mut paths = ["issues", "discussions"];
    if link.discussion {
        paths.reverse();
    }
    for path in paths {
        let path = format!("repos/{}/{path}/{}", link.repo, link.number);
        let Some(found) = get::<Found>(github, &path).await? else {
            continue;
        };
        let url = found.html_url;
        let Some(real) = Link::parse(&url) else {
            bail!("GitHub answered with a link that guichet doesn't know");
        };
        let kind = match url {
            _ if real.discussion => "Discussion",
            // https://github.com/OWNER/REPOSITORY/pull/7
            _ if url.split('/').nth(5) == Some("pull") => "PullRequest",
            _ => "Issue",
        };
        let Some(repo) = get::<Repository>(github, &format!("repos/{}", real.repo)).await? else {
            return Ok(None);
        };
        return Ok(Some(Subject {
            repo_id: repo.id,
            repo: repo.full_name,
            private: repo.private,
            kind: kind.into(),
            number: real.number,
        }));
    }
    Ok(None)
}

/// Read `path`, or where GitHub says that it is now.
pub(crate) async fn follow(
    github: &impl GitHub,
    path: &str,
    etag: Option<&str>,
) -> Result<Response> {
    Ok(follow_to(github, path, etag).await?.0)
}

/// The same, and the path that the answer is from.
pub(crate) async fn follow_to(
    github: &impl GitHub,
    path: &str,
    etag: Option<&str>,
) -> Result<(Response, String)> {
    let mut path = path.to_string();
    let mut res = github.get(&path, etag).await?;
    // GitHub redirects from the old name of a repository, and from where an issue
    // was before it was moved.
    for _ in 0..3 {
        if !matches!(res.status, 301 | 302 | 307 | 308) {
            break;
        }
        let location = res.header("location").unwrap_or_default();
        let Some(place) = location.strip_prefix("https://api.github.com/") else {
            bail!("GitHub redirected to somewhere else");
        };
        path = place.to_string();
        res = github.get(&path, etag).await?;
    }
    Ok((res, path))
}

/// GitHub refuses because the token has no access to it. A rate limit and a suspended app are
/// 403 too, but have another message.
pub(crate) fn is_inaccessible(res: &Response) -> bool {
    #[derive(Deserialize)]
    struct Refusal {
        message: String,
    }
    let is_limit =
        res.header("retry-after").is_some() || res.number("x-ratelimit-remaining") == Some(0);
    let refusal = serde_json::from_str::<Refusal>(&res.body);
    res.status == 403
        && !is_limit
        && refusal.is_ok_and(|it| it.message.starts_with("Resource not accessible"))
}

/// `None` if it doesn't exist, or doesn't anymore.
async fn get<T: DeserializeOwned>(github: &impl GitHub, path: &str) -> Result<Option<T>> {
    let res = follow(github, path, None).await?;
    match res.status {
        200 => serde_json::from_str(&res.body)
            .map(Some)
            .wrap_err("GitHub's answer is unreadable"),
        404 | 410 => Ok(None),
        // The same for a private repository, if the app is installed there.
        403 if is_inaccessible(&res) => Ok(None),
        status => bail!("GitHub answered {status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use guichet_core::{Kind, Worker};
    use guichet_store::{Found, Look, State, ready};
    use std::cell::RefCell;

    /// Answers with these bodies, and with 404 to everything else.
    struct Fake(Vec<(&'static str, &'static str)>, RefCell<Vec<String>>);

    impl GitHub for Fake {
        async fn get(&self, path: &str, _: Option<&str>) -> Result<Response> {
            self.1.borrow_mut().push(path.into());
            let body = self.0.iter().find(|(p, _)| *p == path);
            Ok(match body {
                Some((_, "down")) => Response::new(503, &[], "{}".into()),
                Some((_, to)) if to.starts_with("https:") => {
                    Response::new(301, &[("Location", to.to_string())], "{}".into())
                }
                Some((_, body)) => Response::new(200, &[], body.to_string()),
                None => Response::new(404, &[], "{}".into()),
            })
        }
    }

    const REPO: (&str, &str) = (
        "repos/example/widget",
        r#"{"id":5,"full_name":"example/widget","private":true}"#,
    );
    const ISSUE: (&str, &str) = (
        "repos/example/widget/issues/7",
        r#"{"html_url":"https://github.com/example/widget/issues/7"}"#,
    );

    fn kind_and_number(answers: Vec<(&'static str, &'static str)>, text: &str) -> (String, u64) {
        let fake = Fake(answers, Default::default());
        let subject = ready(subject(&fake, &link(text).unwrap()));
        let subject = subject.unwrap().unwrap();
        assert_eq!((subject.repo_id, subject.private), (5, true));
        assert_eq!(subject.repo, "example/widget");
        (subject.kind, subject.number)
    }

    /// Someone wrote last in this issue, at `since`.
    fn waits(store: &Store, number: u64, since: Timestamp) {
        let check = ready(store.begin_check(Kind::Quick, since)).unwrap();
        let body = format!(
            r#"[{{"id":"{number}","updated_at":"{since}","reason":"mention","subject":{{
              "title":"x","type":"Issue",
              "url":"https://api.github.com/repos/example/widget/issues/{number}"}},
              "repository":{{"id":5,"full_name":"example/widget"}}}}]"#
        );
        ready(store.save_page(check, &body, since)).unwrap();
        let due = ready(store.due(since, 1)).unwrap().remove(0);
        let look = Look::Seen(State {
            word: Some(("someone".into(), since)),
            waiting: true,
            ..State::default()
        });
        ready(store.looked(&due, &look, None, since)).unwrap();
    }

    #[test]
    fn done_covers_only_what_the_user_has_seen() {
        let at = |second| Timestamp::from_second(second).unwrap();
        let store = Store::in_memory().unwrap();
        // The repository has a new name now.
        let renamed = (
            "repos/example/renamed/issues/7",
            r#"{"html_url":"https://github.com/example/renamed/issues/7"}"#,
        );
        let repo = (
            "repos/example/renamed",
            r#"{"id":5,"full_name":"example/renamed","private":false}"#,
        );
        let github = Fake(vec![renamed, repo], Default::default());
        let ask = |link: &str, seen: Option<i64>, undo| {
            let request = DoneRequest {
                link: link.into(),
                seen: seen.map(at),
                undo,
            };
            ready(done(&github, &store, &request, at(900))).unwrap()
        };
        let widget = "example/widget#7";
        assert_eq!(ask(widget, None, false), Done::NotWaiting);
        assert_eq!(ask(widget, None, true), Done::NotDone);
        waits(&store, 7, at(500));
        let (by, since) = ("someone".to_string(), at(500));
        let newer = Done::Newer {
            by: by.clone(),
            since,
        };
        assert_eq!(ask(widget, Some(499), false), newer);
        assert_eq!(ask("example/widget#8", None, false), Done::NotWaiting);
        assert_eq!(ask(widget, None, true), Done::NotDone);
        for seen in [Some(500), None] {
            let off = Done::Done {
                by: by.clone(),
                since,
            };
            assert_eq!(ask(widget, seen, false), off);
            assert_eq!(ask(widget, seen, false), Done::NotWaiting);
            assert_eq!(ask(widget, None, true), Done::Undone);
        }
        let asked = |link| matches!(ask(link, None, false), Done::Done { .. });
        assert!(asked("example/renamed#7"));
    }

    #[test]
    fn an_older_worker_doesnt_take_parking_for_ignoring() {
        let ask = ParkRequest {
            park: "example/widget#7".into(),
            undo: false,
        };
        let ask = serde_json::to_string(&ask).unwrap();
        assert!(serde_json::from_str::<IgnoreRequest>(&ask).is_err());
    }

    #[test]
    fn a_draft_can_be_unparked() {
        let store = Store::in_memory().unwrap();
        let at = |second| Timestamp::from_second(second).unwrap();
        let search = |found: &[Found], now| {
            ready(store.searched(found, false, at(now), at(now))).unwrap();
            for due in ready(store.due_pulls(at(now), 9)).unwrap() {
                let facts = serde_json::json!({
                    "repo_id": 5, "head": "abc", "head_at": at(0), "looked_at": at(now),
                    "updated_at": at(0), "onto": null, "finished": true, "approved": false,
                    "reviewers": {}, "checks": [{ "kind": "conflict" }],
                    "talk": { "read_at": at(now), "blockers": [], "reviewers": {}, "threads": 0 },
                });
                let facts = serde_json::from_value(facts).unwrap();
                ready(store.looked_at_pull(&due, &facts, at(now))).unwrap();
            }
            let pulls = ready(store.pulls(jiff::SignedDuration::ZERO, at(now))).unwrap();
            (pulls.stuck.len(), pulls.parked.len())
        };
        let found = [Found {
            repo: "example/widget".into(),
            number: 7,
            title: "Example 7".into(),
            created_at: None,
            updated_at: at(0),
        }];
        let github = Fake(vec![ISSUE, REPO], Default::default());
        let ask = |undo| {
            let request = ParkRequest {
                park: "example/widget#7".into(),
                undo,
            };
            ready(park(&github, &store, &request, at(1000))).unwrap()
        };
        assert_eq!(search(&found, 1000), (1, 0));
        let name = "example/widget#7".to_string();
        assert_eq!(ask(false), Parked::Parked { name: name.clone() });
        assert_eq!(search(&found, 1100), (0, 1));
        assert_eq!(search(&[], 1200), (0, 0));
        assert_eq!(ask(false), Parked::Unknown);
        assert_eq!(ask(true), Parked::NotParked { name });
        assert_eq!(search(&found, 1300), (1, 0));
    }

    #[test]
    fn github_says_what_a_link_is_about() {
        let pull = (
            "repos/example/widget/issues/7",
            r#"{"html_url":"https://github.com/example/widget/pull/7"}"#,
        );
        let found = kind_and_number(vec![pull, REPO], "example/widget#7");
        assert_eq!(found, ("PullRequest".into(), 7));

        let discussion = (
            "repos/example/widget/discussions/8",
            r#"{"html_url":"https://github.com/example/widget/discussions/8"}"#,
        );
        for text in [
            "example/widget#8",
            "https://github.com/example/widget/discussions/8",
        ] {
            let found = kind_and_number(vec![discussion, REPO], text);
            assert_eq!(found, ("Discussion".into(), 8));
        }

        // GitHub redirects to where an issue was moved.
        let moved = (
            "repos/example/old/issues/3",
            "https://api.github.com/repositories/5/issues/9",
        );
        let there = (
            "repositories/5/issues/9",
            r#"{"html_url":"https://github.com/example/widget/issues/9"}"#,
        );
        let found = kind_and_number(vec![moved, there, REPO], "example/old#3");
        assert_eq!(found, ("Issue".into(), 9));
    }

    #[test]
    fn a_repository_can_be_called_pull() {
        let issue = (
            "repos/pull/pull/issues/7",
            r#"{"html_url":"https://github.com/pull/pull/issues/7"}"#,
        );
        let repo = (
            "repos/pull/pull",
            r#"{"id":6,"full_name":"pull/pull","private":false}"#,
        );
        let fake = Fake(vec![issue, repo], Default::default());
        let found = ready(subject(&fake, &link("pull/pull#7").unwrap()));
        assert_eq!(found.unwrap().unwrap().kind, "Issue");
    }

    #[test]
    fn redirects_only_lead_to_github() {
        for (to, asked) in [
            ("https://api.github.com.example/x", 1),
            ("https://api.github.com/repos/example/widget/issues/7", 4),
        ] {
            let fake = Fake(
                vec![("repos/example/widget/issues/7", to)],
                Default::default(),
            );
            assert!(ready(subject(&fake, &link("example/widget#7").unwrap())).is_err());
            assert_eq!(fake.1.borrow().len(), asked, "{to}");
        }
    }

    fn by(session: &str) -> Worker {
        Worker {
            agent: "claude".into(),
            session: session.into(),
        }
    }

    fn ask(fake: &Fake, store: &Store, link: &str, session: &str) -> Result<Started> {
        let request = StartRequest {
            link: link.into(),
            by: by(session),
            take: false,
        };
        ready(start(fake, store, &request, Timestamp::UNIX_EPOCH))
    }

    fn end(fake: &Fake, store: &Store, link: &str, session: &str) -> Result<Stopped> {
        let request = StopRequest {
            link: link.into(),
            by: Some(by(session)),
        };
        ready(stop(fake, store, &request, Timestamp::UNIX_EPOCH))
    }

    #[test]
    fn two_sessions_ask_for_the_same_thing() {
        let fake = Fake(vec![ISSUE, REPO], Default::default());
        let store = Store::in_memory().unwrap();
        let first = ask(&fake, &store, "example/widget#7", "1").unwrap();
        assert!(matches!(first, Started::Started { .. }), "{first:?}");
        let link = "https://github.com/example/widget/pull/7";
        let second = ask(&fake, &store, link, "2").unwrap();
        assert!(matches!(second, Started::Taken { .. }), "{second:?}");
        let unknown = ask(&fake, &store, "example/widget#1", "1").unwrap();
        assert_eq!(unknown, Started::Unknown);
        // Even if the second one didn't notice that it doesn't have it.
        let other = end(&fake, &store, link, "2").unwrap();
        assert!(matches!(other, Stopped::NotYours { .. }), "{other:?}");
        let own = end(&fake, &store, link, "1").unwrap();
        assert!(matches!(own, Stopped::Stopped { .. }), "{own:?}");
        assert_eq!(end(&fake, &store, link, "1").unwrap(), Stopped::Nobody);

        fake.1.borrow_mut().clear();
        assert!(ask(&fake, &store, "example/..#1", "1").is_err());
        assert!(fake.1.borrow().is_empty());
    }

    #[test]
    fn the_old_and_the_new_link_are_one_item() {
        let store = Store::in_memory().unwrap();
        // It is saved under its old address, as after a notification.
        let before = Subject {
            repo_id: 4,
            repo: "example/old".into(),
            private: false,
            kind: "Issue".into(),
            number: 3,
        };
        ready(store.item(&before, Timestamp::UNIX_EPOCH)).unwrap();
        // It is claimed before it is moved.
        let down = Fake(
            vec![("repos/example/old/issues/3", "down")],
            Default::default(),
        );
        let early = ask(&down, &store, "example/old#3", "1").unwrap();
        assert!(matches!(early, Started::Started { .. }), "{early:?}");
        let moved = (
            "repos/example/old/issues/3",
            "https://api.github.com/repos/example/widget/issues/7",
        );
        let fake = Fake(vec![moved, ISSUE, REPO], Default::default());
        let old = ask(&fake, &store, "example/old#3", "1").unwrap();
        assert!(matches!(old, Started::AlreadyYours { .. }), "{old:?}");
        // The database remembers the move while GitHub is down.
        let late = ask(&down, &store, "example/old#3", "2").unwrap();
        assert!(matches!(late, Started::Taken { .. }), "{late:?}");
        let new = ask(&fake, &store, "example/widget#7", "2").unwrap();
        assert!(matches!(new, Started::Taken { .. }), "{new:?}");
        let ended = end(&down, &store, "example/old#3", "1").unwrap();
        assert!(matches!(ended, Stopped::Stopped { .. }), "{ended:?}");
        assert_eq!(ready(store.in_progress()).unwrap(), []);
    }

    #[test]
    fn the_database_helps_when_github_doesnt() {
        let store = Store::in_memory().unwrap();
        let known = Fake(vec![ISSUE, REPO], Default::default());
        ask(&known, &store, "example/widget#7", "1").unwrap();
        end(&known, &store, "example/widget#7", "1").unwrap();

        let hidden = Fake(vec![], Default::default());
        let down = Fake(
            vec![
                ("repos/example/widget/issues/7", "down"),
                ("repos/example/widget/issues/8", "down"),
            ],
            Default::default(),
        );
        for fake in [&hidden, &down] {
            let start = ask(fake, &store, "example/widget#7", "1").unwrap();
            assert!(matches!(start, Started::Started { .. }), "{start:?}");
            let ended = end(fake, &store, "example/widget#7", "1").unwrap();
            assert!(matches!(ended, Stopped::Stopped { .. }), "{ended:?}");
        }
        // Down is not the same as unknown.
        assert!(ask(&down, &store, "example/widget#8", "1").is_err());
        assert!(end(&down, &store, "example/widget#8", "1").is_err());
    }
}
