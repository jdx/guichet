//! GitHub's events. guichet only takes from one which pull requests have changed, and then
//! reads them itself. So a late, repeated or wrong one can do no harm.

use guichet_store::{Ring, Store};
use jdx_err::{Result, WrapErr};
use jiff::Timestamp;
use serde::Deserialize;

#[derive(Deserialize)]
struct Event {
    repository: Option<Repository>,
    pull_request: Option<Pull>,
    issue: Option<Issue>,
    check_run: Option<CheckRun>,
    /// The commit that a `status` is about.
    sha: Option<String>,
}

#[derive(Deserialize)]
struct Repository {
    id: u64,
    full_name: String,
    private: bool,
}

#[derive(Deserialize)]
struct Pull {
    number: u64,
}

#[derive(Deserialize)]
struct Issue {
    number: u64,
    /// Only there if it is a pull request.
    pull_request: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct CheckRun {
    head_sha: String,
    /// Those with this commit, except from forks. Some can be in other repositories.
    #[serde(default)]
    pull_requests: Vec<Checked>,
}

#[derive(Deserialize)]
struct Checked {
    number: u64,
    base: Base,
}

#[derive(Deserialize)]
struct Base {
    repo: BaseRepository,
}

#[derive(Deserialize)]
struct BaseRepository {
    id: u64,
}

/// The pull requests that an event is about. Empty if it is about something else, or if the
/// repository is private.
fn rings(body: &str) -> Result<Vec<Ring>> {
    let event: Event = serde_json::from_str(body).wrap_err("the event is unreadable")?;
    let Some(repository) = event.repository.filter(|repository| !repository.private) else {
        return Ok(Vec::new());
    };
    let issue = event.issue.filter(|issue| issue.pull_request.is_some());
    let numbers = (event.pull_request.map(|pull| pull.number).into_iter())
        .chain(issue.map(|issue| issue.number));
    let (commit, checked) = match event.check_run {
        Some(run) => (Some(run.head_sha), run.pull_requests),
        None => (event.sha, Vec::new()),
    };
    // After a push, a check can be the first to tell, and the copy has another commit then.
    let checked = checked
        .iter()
        .filter(|pull| pull.base.repo.id == repository.id);
    let numbers = numbers
        .chain(checked.map(|pull| pull.number))
        .collect::<Vec<_>>();
    if numbers.is_empty() && commit.is_none() {
        return Ok(Vec::new());
    }
    Ok(vec![Ring {
        repo: repository.full_name,
        numbers,
        commit,
    }])
}

/// Take an event whose signature is right. One that guichet doesn't understand is counted
/// too, and then an error, so that GitHub shows it as failed.
pub async fn take(store: &Store, name: &str, body: &str, now: Timestamp) -> Result<()> {
    let rings = rings(body);
    store.event(name, rings.as_deref().ok(), now).await?;
    rings.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use guichet_store::ready;
    use serde_json::{Value, json};

    #[test]
    fn events_name_their_pull_requests() {
        let ring = |numbers: &[u64], commit: Option<&str>| {
            vec![Ring {
                repo: "example/widget".into(),
                numbers: numbers.into(),
                commit: commit.map(Into::into),
            }]
        };
        let cases: [(Value, Vec<Ring>); 6] = [
            (
                json!({ "pull_request": { "number": 7 }, "action": "closed" }),
                ring(&[7], None),
            ),
            (
                json!({ "issue": { "number": 7, "pull_request": {} } }),
                ring(&[7], None),
            ),
            (json!({ "issue": { "number": 7 } }), vec![]),
            (
                json!({ "check_run": { "head_sha": "abc", "pull_requests": [
                    { "number": 8, "base": { "repo": { "id": 1 } } },
                    { "number": 9, "base": { "repo": { "id": 2 } } },
                ] } }),
                ring(&[8], Some("abc")),
            ),
            (
                json!({ "sha": "abc", "state": "success" }),
                ring(&[], Some("abc")),
            ),
            (json!({ "zen": "Example" }), vec![]),
        ];
        for (mut event, expected) in cases {
            event["repository"] =
                json!({ "id": 1, "full_name": "example/widget", "private": false });
            assert_eq!(rings(&event.to_string()).unwrap(), expected, "{event}");
            event["repository"]["private"] = true.into();
            assert_eq!(rings(&event.to_string()).unwrap(), vec![], "{event}");
        }
        assert_eq!(rings("{}").unwrap(), vec![]);
        assert!(rings(r#"{ "repository": { "full_name": "example/widget" } }"#).is_err());
    }

    #[test]
    fn one_that_is_unreadable_is_counted() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::UNIX_EPOCH;
        ready(take(&store, "ping", "{}", now)).unwrap();
        assert!(ready(take(&store, "ping", "[", now)).is_err());
        let events = ready(guichet_store::status(&store, now)).unwrap().events;
        let count = events.unwrap().counts.remove(0);
        assert_eq!((count.arrived, count.unreadable), (2, 1));
    }
}
