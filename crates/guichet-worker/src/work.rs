//! What `guichet start`, `stop` and `list` ask for.

use eyre::{Result, WrapErr, bail};
use guichet_core::{Claim, Item, Link, Start, StartRequest, Started, StopRequest, Subject};
use guichet_github::GitHub;
use guichet_store::Store;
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

/// End the claim, whoever holds it. Returns that claim.
pub async fn stop(store: &Store, request: &StopRequest, now: Timestamp) -> Result<Option<Claim>> {
    match store.find(&link(&request.link)?).await? {
        Some(item) => store.stop(item.id, now).await,
        None => Ok(None),
    }
}

fn link(text: &str) -> Result<Link> {
    match Link::parse(text) {
        Some(link) => Ok(link),
        None => bail!("this isn't a link to an issue, pull request or discussion on GitHub"),
    }
}

/// The item a link is about. GitHub is only asked about what never sent a
/// notification.
async fn item(
    github: &impl GitHub,
    store: &Store,
    link: &Link,
    now: Timestamp,
) -> Result<Option<Item>> {
    if let Some(item) = store.find(link).await? {
        return Ok(Some(item));
    }
    match subject(github, link).await? {
        Some(subject) => Ok(Some(store.item(&subject, now).await?)),
        None => Ok(None),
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
            _ if url.contains("/pull/") => "PullRequest",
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

/// `None` if it doesn't exist, or doesn't anymore.
async fn get<T: DeserializeOwned>(github: &impl GitHub, path: &str) -> Result<Option<T>> {
    let res = github.get(path, None).await?;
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
    use guichet_github::Response;
    use guichet_store::ready;
    use std::cell::RefCell;

    /// Answers with these bodies, and with 404 to everything else.
    struct Fake(Vec<(&'static str, &'static str)>, RefCell<Vec<String>>);

    impl GitHub for Fake {
        async fn get(&self, path: &str, _: Option<&str>) -> Result<Response> {
            self.1.borrow_mut().push(path.into());
            let body = self.0.iter().find(|(p, _)| *p == path);
            Ok(match body {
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

        // GitHub follows an issue to where it was moved.
        let moved = (
            "repos/example/old/issues/3",
            r#"{"html_url":"https://github.com/example/widget/issues/9"}"#,
        );
        let found = kind_and_number(vec![moved, REPO], "example/old#3");
        assert_eq!(found, ("Issue".into(), 9));
    }

    #[test]
    fn two_sessions_ask_for_the_same_thing() {
        let fake = Fake(vec![ISSUE, REPO], Default::default());
        let store = Store::in_memory().unwrap();
        let now = Timestamp::UNIX_EPOCH;
        let ask = |link: &str, session: &str| {
            let by = Worker {
                agent: "claude".into(),
                session: session.into(),
            };
            let request = StartRequest {
                link: link.into(),
                by,
                take: false,
            };
            ready(start(&fake, &store, &request, now))
        };
        let first = ask("example/widget#7", "1").unwrap();
        assert!(matches!(first, Started::Started { .. }), "{first:?}");
        let second = ask("https://github.com/example/widget/pull/7", "2").unwrap();
        assert!(matches!(second, Started::Taken { .. }), "{second:?}");
        // GitHub was asked only once.
        assert_eq!(fake.1.borrow().len(), 2);

        assert_eq!(ask("example/widget#1", "1").unwrap(), Started::Unknown);
        fake.1.borrow_mut().clear();
        assert!(ask("example/..#1", "1").is_err());
        assert!(fake.1.borrow().is_empty());

        let request = StopRequest {
            link: "example/widget#7".into(),
        };
        let ended = ready(stop(&store, &request, now)).unwrap();
        assert_eq!(ended.unwrap().by.session, "1");
        assert_eq!(ready(stop(&store, &request, now)).unwrap(), None);
    }
}
