//! From a link to the work item it is about.

use eyre::{Result, WrapErr, bail, eyre};
use guichet_core::{Item, Link, Subject, Worker};
use guichet_github::GitHub;
use guichet_store::Store;
use jiff::Timestamp;
use serde::Deserialize;
use serde::de::DeserializeOwned;

pub fn link(text: &str) -> Result<Link> {
    Link::parse(text).ok_or_else(|| {
        eyre!("this isn't a link to an issue, pull request or discussion on GitHub: {text}")
    })
}

/// The item a link is about. GitHub is only asked about what never sent a
/// notification.
pub fn item(github: &impl GitHub, store: &Store, link: &Link, now: Timestamp) -> Result<Item> {
    match store.find(link)? {
        Some(item) => Ok(item),
        None => store.item(&subject(github, link)?, now),
    }
}

/// Ask GitHub what a link is about. It may have moved, or be of another kind.
fn subject(github: &impl GitHub, link: &Link) -> Result<Subject> {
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
        let Some(found) = get::<Found>(github, &path)? else {
            continue;
        };
        let url = found.html_url;
        let Some(real) = Link::parse(&url) else {
            bail!("GitHub answered with a link that guichet doesn't know: {url}");
        };
        let kind = match url {
            _ if real.discussion => "Discussion",
            _ if url.contains("/pull/") => "PullRequest",
            _ => "Issue",
        };
        let Some(repo) = get::<Repository>(github, &format!("repos/{}", real.repo))? else {
            break;
        };
        return Ok(Subject {
            repo_id: repo.id,
            repo: repo.full_name,
            private: repo.private,
            kind: kind.into(),
            number: real.number,
        });
    }
    bail!(
        "GitHub has no {}#{}, or doesn't show it to this login",
        link.repo,
        link.number
    )
}

/// `None` if it doesn't exist, or doesn't anymore.
fn get<T: DeserializeOwned>(github: &impl GitHub, path: &str) -> Result<Option<T>> {
    let res = github.get(path, None)?;
    match res.status {
        200 => serde_json::from_str(&res.body)
            .map(Some)
            .wrap_err("GitHub's answer is unreadable"),
        404 | 410 => Ok(None),
        status => bail!("GitHub answered {status}"),
    }
}

/// Who runs this command. Agents say so in their environment.
pub fn worker(agent: Option<&str>, var: impl Fn(&str) -> Option<String>) -> Result<Worker> {
    let var = |name| var(name).filter(|value| !value.is_empty());
    let (known, session) = if let Some(session) = var("CODEX_THREAD_ID") {
        (Some("codex"), session)
    } else if let Some(session) = var("CLAUDE_CODE_SESSION_ID") {
        (Some("claude"), session)
    } else {
        (None, String::new())
    };
    let Some(agent) = agent.or(known) else {
        bail!("guichet can't tell who is asking; say it with --agent");
    };
    Ok(Worker {
        agent: agent.into(),
        session,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use guichet_github::Response;
    use std::cell::RefCell;

    /// Answers with these bodies, and with 404 to everything else.
    struct Fake(Vec<(&'static str, &'static str)>, RefCell<Vec<String>>);

    impl GitHub for Fake {
        fn get(&self, path: &str, _: Option<&str>) -> Result<Response> {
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

    fn kind_and_number(answers: Vec<(&'static str, &'static str)>, text: &str) -> (String, u64) {
        let subject = subject(&Fake(answers, Default::default()), &link(text).unwrap()).unwrap();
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
    fn github_is_asked_only_once() {
        let answer = (
            "repos/example/widget/issues/7",
            r#"{"html_url":"https://github.com/example/widget/issues/7"}"#,
        );
        let fake = Fake(vec![answer, REPO], Default::default());
        let store = Store::in_memory().unwrap();
        let link = link("example/widget#7").unwrap();
        let first = item(&fake, &store, &link, Timestamp::UNIX_EPOCH).unwrap();
        let second = item(&fake, &store, &link, Timestamp::UNIX_EPOCH).unwrap();
        assert_eq!(first, second);
        assert_eq!(fake.1.borrow().len(), 2);

        let error = item(
            &fake,
            &store,
            &super::link("example/widget#1").unwrap(),
            Timestamp::UNIX_EPOCH,
        );
        assert!(
            error
                .unwrap_err()
                .to_string()
                .contains("no example/widget#1")
        );
    }

    #[test]
    fn agents_are_recognized() {
        let env = |name: &'static str| move |n: &str| (n == name).then(|| "abc".to_string());
        let worker = |agent, var| worker(agent, env(var)).map(|w| (w.agent, w.session));
        let who = |agent: &str, session: &str| (agent.to_string(), session.to_string());
        assert_eq!(
            worker(None, "CLAUDE_CODE_SESSION_ID").unwrap(),
            who("claude", "abc")
        );
        assert_eq!(
            worker(None, "CODEX_THREAD_ID").unwrap(),
            who("codex", "abc")
        );
        assert_eq!(worker(Some("me"), "OTHER").unwrap(), who("me", ""));
        assert!(worker(None, "OTHER").is_err());
    }
}
