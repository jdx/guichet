//! What `guichet start`, `stop` and `list` ask for.

use guichet_core::{Item, Link, Start, StartRequest, Started, StopRequest, Stopped, Subject};
use guichet_github::{GitHub, Response};
use guichet_store::Store;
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
    let mut res = github.get(path, etag).await?;
    // GitHub redirects from the old name of a repository, and from where an issue
    // was before it was moved.
    for _ in 0..3 {
        if !matches!(res.status, 301 | 302 | 307 | 308) {
            break;
        }
        let location = res.header("location").unwrap_or_default();
        let Some(path) = location.strip_prefix("https://api.github.com/") else {
            bail!("GitHub redirected to somewhere else");
        };
        let path = path.to_string();
        res = github.get(&path, etag).await?;
    }
    Ok(res)
}

/// `None` if it doesn't exist, or doesn't anymore.
async fn get<T: DeserializeOwned>(github: &impl GitHub, path: &str) -> Result<Option<T>> {
    let res = follow(github, path, None).await?;
    match res.status {
        200 => serde_json::from_str(&res.body)
            .map(Some)
            .wrap_err("GitHub's answer is unreadable"),
        404 | 410 => Ok(None),
        status => bail!("GitHub answered {status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use guichet_core::Worker;
    use guichet_store::ready;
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
