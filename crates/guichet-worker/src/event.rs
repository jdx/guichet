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
        .chain(issue.map(|issue| issue.number))
        .collect::<Vec<_>>();
    // A check can name pull requests of other repositories, so only its commit counts.
    let commit = event.check_run.map(|run| run.head_sha).or(event.sha);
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
                json!({ "check_run": { "head_sha": "abc", "pull_requests": [{ "number": 9 }] } }),
                ring(&[], Some("abc")),
            ),
            (
                json!({ "sha": "abc", "state": "success" }),
                ring(&[], Some("abc")),
            ),
            (json!({ "zen": "Example" }), vec![]),
        ];
        for (mut event, expected) in cases {
            event["repository"] = json!({ "full_name": "example/widget", "private": false });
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
