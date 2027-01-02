//! Signed pull request summaries populate the timeline. Workflow completions update the main branch inbox directly.
//! For other events, guichet tracks which issues, pull requests and discussions have
//! changed, and then reads them itself. So a late, repeated or wrong one can do no harm.

use guichet_store::{Completion, EndedRun, Ring, Store};
use jdx_err::{Result, WrapErr};
use jiff::Timestamp;
use serde::Deserialize;
use serde::de::IgnoredAny;

#[derive(Deserialize)]
struct Event {
    #[serde(default)]
    action: Option<String>,
    repository: Option<Repository>,
    pull_request: Option<Pull>,
    /// A pull request too, if someone wrote a comment there.
    issue: Option<Numbered>,
    comment: Option<Comment>,
    review: Option<Comment>,
    discussion: Option<Numbered>,
    check_run: Option<CheckRun>,
    release: Option<BaseRepository>,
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
    title: Option<String>,
    state: Option<String>,
    draft: Option<bool>,
    created_at: Option<Timestamp>,
    updated_at: Option<Timestamp>,
    comments: Option<u64>,
    review_comments: Option<u64>,
    user: Option<User>,
    labels: Option<Vec<Label>>,
    assignees: Option<Vec<User>>,
}

#[derive(Deserialize)]
struct User {
    login: String,
    r#type: Option<String>,
}

#[derive(Deserialize)]
struct Label {
    name: String,
}

#[derive(Deserialize)]
struct Comment {
    user: Option<Author>,
    body: Option<String>,
    updated_at: Option<Timestamp>,
    submitted_at: Option<Timestamp>,
}

#[derive(Deserialize)]
struct Author {
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct Numbered {
    updated_at: Option<Timestamp>,
    number: u64,
    // GitHub also sends issue_comment for conversations on pull requests.
    pull_request: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct CheckRun {
    head_sha: String,
    /// Those with this commit, except from forks. Some can be in other repositories.
    #[serde(default)]
    pull_requests: Vec<Checked>,
    #[serde(default)]
    status: Option<String>,
    /// Only a job that uses an environment has one.
    #[serde(default)]
    deployment: Option<IgnoredAny>,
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

/// The repository where a job that uses an environment has begun to wait, or has ended. GitHub
/// has no event for all that can happen to it in between.
fn deploys(event: &Event) -> Option<&str> {
    let run = event.check_run.as_ref()?;
    let repository = event.repository.as_ref().filter(|r| !r.private)?;
    let is_deploy = run.deployment.is_some() || run.status.as_deref() == Some("waiting");
    is_deploy.then_some(&repository.full_name)
}

/// The pull request whose auto-merge was turned on or off. That doesn't count as an update of it, so
/// the search doesn't find it.
fn auto_merge(event: &Event) -> Option<(&str, u64)> {
    let action = event.action.as_deref()?;
    let repository = event.repository.as_ref().filter(|r| !r.private)?;
    let is_it = matches!(action, "auto_merge_enabled" | "auto_merge_disabled");
    let pull = event.pull_request.as_ref().filter(|_| is_it)?;
    Some((&repository.full_name, pull.number))
}

/// The repository and number where this can change who had the last word, what it says or whether it
/// is closed. Labels, pushes and checks can't. `None` for a machine's comment, which GitHub
/// marks in the event in the same way as where guichet looks.
fn talk(name: &str, event: &Event) -> Option<(u64, u64)> {
    let action = event.action.as_deref()?;
    let repository = event.repository.as_ref().filter(|r| !r.private)?;
    let pull = || event.pull_request.as_ref().map(|p| p.number);
    let issue = || event.issue.as_ref().map(|i| i.number);
    let discussion = || event.discussion.as_ref().map(|d| d.number);
    let is_edit = matches!(action, "created" | "edited" | "deleted");
    // Closing, and what the opening post says. A new one is found by its notification.
    let is_state = matches!(
        action,
        "closed" | "reopened" | "edited" | "deleted" | "transferred" | "answered" | "unanswered"
    );
    let number = match name {
        "issue_comment" if is_edit => issue(),
        "pull_request_review_comment" if is_edit => pull(),
        "discussion_comment" if is_edit => discussion(),
        "pull_request_review" if matches!(action, "submitted" | "edited") => pull(),
        "issues" if is_state => issue(),
        "pull_request" if is_state => pull(),
        "discussion" if is_state => discussion(),
        _ => None,
    }?;
    let post = event.comment.as_ref().or(event.review.as_ref());
    let author = post.and_then(|post| post.user.as_ref());
    // The account of who wrote it can be deleted.
    let kind = author.and_then(|author| author.kind.as_deref());
    let is_machine = kind.is_some_and(|kind| kind != "User");
    (!is_machine).then_some((repository.id, number))
}

/// What an event is about. Empty if it is about something else, or if the
/// repository is private.
fn rings(event: Event) -> Vec<Ring> {
    let Some(repository) = event.repository.filter(|repository| !repository.private) else {
        return Vec::new();
    };
    let pull_request = event
        .issue
        .as_ref()
        .is_some_and(|issue| issue.pull_request.is_some());
    let numbers = [
        event.pull_request.map(|p| p.number),
        event.issue.map(|i| i.number),
        event.discussion.map(|d| d.number),
    ]
    .into_iter()
    .flatten();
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
        return Vec::new();
    }
    vec![Ring {
        repo: repository.full_name,
        numbers,
        pull_request,
        commit,
    }]
}

#[derive(Deserialize)]
struct WorkflowEvent {
    action: String,
    repository: Repository,
    workflow_run: WorkflowRun,
}

#[derive(Deserialize)]
struct WorkflowRun {
    head_sha: Option<String>,
    repository: Option<Repository>,
    id: u64,
    workflow_id: u64,
    name: Option<String>,
    event: String,
    head_branch: Option<String>,
    head_repository: Option<BaseRepository>,
    status: String,
    conclusion: Option<String>,
    run_number: u64,
    run_attempt: u64,
    updated_at: Timestamp,
}

fn completion(event: &WorkflowEvent) -> Result<Option<Completion>> {
    let WorkflowEvent {
        action,
        repository,
        workflow_run: run,
    } = event;
    if action != "completed" || !run.on_main(repository) {
        return Ok(None);
    }
    run.result(repository)
}

pub(crate) mod jobs;
pub mod workflows;

impl WorkflowRun {
    fn on_main(&self, repository: &Repository) -> bool {
        // A pull request can also have a head branch called main.
        !repository.private
            && self.head_branch.as_deref() == Some("main")
            && matches!(
                self.event.as_str(),
                "push" | "schedule" | "workflow_dispatch"
            )
            && self
                .head_repository
                .as_ref()
                .is_some_and(|head| head.id == repository.id)
    }

    fn result(&self, repository: &Repository) -> Result<Option<Completion>> {
        if self.status != "completed" {
            return Ok(None);
        }
        let run = self;
        let Some(result) = &run.conclusion else {
            jdx_err::bail!("the completed workflow has no conclusion")
        };
        Ok(Some(Completion {
            event: run.event.clone(),
            repo: repository.full_name.to_ascii_lowercase(),
            repository_id: repository.id,
            workflow: run.workflow_id,
            number: run.run_number,
            run: run.id,
            attempt: run.run_attempt,
            updated: run.updated_at,
            name: run
                .name
                .as_deref()
                .map(guichet_core::visible_line)
                .unwrap_or_else(|| format!("Workflow {}", run.workflow_id)),
            failed: match result.as_str() {
                "failure" | "timed_out" | "startup_failure" | "action_required" => true,
                "success" => false,
                "neutral" | "skipped" | "cancelled" | "stale" => return Ok(None),
                _ => jdx_err::bail!("the workflow conclusion is unknown"),
            },
        }))
    }
}
fn event(body: &str) -> Result<Event> {
    serde_json::from_str(body).wrap_err("the event is unreadable")
}

/// Take an event whose signature is right. One that guichet doesn't understand is counted
/// too, and then an error, so that GitHub shows it as failed. Return whether to wake the feed queue.
pub async fn take(store: &Store, name: &str, body: &str, now: Timestamp) -> Result<bool> {
    if name == "workflow_job" {
        return jobs::take(store, body, now).await;
    }
    if name == "workflow_run" {
        let delivery = serde_json::from_str::<WorkflowEvent>(body)
            .wrap_err("the workflow event is unreadable");
        let parsed = delivery.and_then(|event| Ok((completion(&event)?, event)));
        store
            .event(name, parsed.as_ref().ok().map(|_| &[][..]), now)
            .await?;
        let (completed, event) = parsed?;
        let run = event.workflow_run;
        if !event.repository.private && event.action == "completed" {
            store.end_recovery(run.id, run.run_attempt).await?;
            // With a result, it takes the place of the failure itself.
            if completed.is_none() && run.on_main(&event.repository) {
                let ended = EndedRun {
                    repo: event.repository.full_name.to_ascii_lowercase(),
                    workflow: run.workflow_id,
                    event: run.event.clone(),
                    number: run.run_number,
                    run: run.id,
                    attempt: run.run_attempt,
                };
                store.newer_ended(&ended, now).await?;
            }
        }
        let phase = match event.action.as_str() {
            "requested" => Some(1),
            "in_progress" => Some(2),
            "completed" => Some(3),
            _ => None,
        };
        if !event.repository.private
            && let (Some(head), Some(phase)) = (run.head_sha, phase)
        {
            store
                .run_signal(
                    &event.repository.full_name,
                    run.id,
                    &head,
                    run.run_attempt,
                    phase,
                    now,
                )
                .await?;
        }
        if let Some(run) = completed {
            store.workflow_completed(&run).await?;
        }
        return Ok(false);
    }
    let mut event = event(body);
    if name == "release"
        && let Ok(e) = &mut event
        && e.action.as_deref() == Some("published")
    {
        e.sha = e.release.as_ref().map(|r| format!("release:{}", r.id));
    }
    let opened = event.as_ref().ok().and_then(|event| {
        if name != "pull_request"
            || !matches!(
                event.action.as_deref()?,
                "opened" | "reopened" | "ready_for_review"
            )
        {
            return None;
        }
        let repo = event.repository.as_ref().filter(|repo| !repo.private)?;
        let pull = event.pull_request.as_ref()?;
        if pull.state.as_deref()? != "open" || pull.draft? {
            return None;
        }
        Some((
            pull.user.as_ref()?.login.clone(),
            guichet_store::Found {
                repo: repo.full_name.clone(),
                number: pull.number,
                title: guichet_core::visible_line(pull.title.as_ref()?),
                created_at: pull.created_at.map(Timestamp::as_second),
                updated_at: pull.updated_at?,
            },
        ))
    });
    let closed = event.as_ref().ok().and_then(|event| {
        if name != "pull_request" {
            return None;
        }
        let repo = event.repository.as_ref().filter(|repo| !repo.private)?;
        let pull = event.pull_request.as_ref()?;
        let gone = match event.action.as_deref()? {
            "closed" => pull.state.as_deref() == Some("closed"),
            "converted_to_draft" => pull.draft == Some(true),
            _ => false,
        };
        gone.then_some((
            pull.user.as_ref().map(|u| u.login.clone()),
            repo.full_name.clone(),
            pull.number,
            pull.updated_at?,
        ))
    });
    let summary = if name == "pull_request" {
        event.as_ref().ok().and_then(|event| {
            let repo = event.repository.as_ref().filter(|repo| !repo.private)?;
            let pull = event.pull_request.as_ref()?;
            let closed = match pull.state.as_deref()? {
                "closed" => true,
                "open" => false,
                _ => return None,
            };
            Some((
                repo.id,
                guichet_core::feed::Entry {
                    receipt: None,
                    metadata: Some(guichet_core::feed::Metadata {
                        author: pull.user.as_ref().map(|u| u.login.clone()),
                        bot: pull
                            .user
                            .as_ref()
                            .and_then(|u| u.r#type.as_ref())
                            .map(|t| t == "Bot"),
                        labels: pull
                            .labels
                            .as_ref()
                            .map(|ls| ls.iter().map(|l| l.name.clone()).collect()),
                        assignees: pull
                            .assignees
                            .as_ref()
                            .map(|us| us.iter().map(|u| u.login.clone()).collect()),
                    }),
                    repo: repo.full_name.to_ascii_lowercase(),
                    number: pull.number,
                    title: guichet_core::visible_line(pull.title.as_ref()?),
                    kind: guichet_core::feed::EntryKind::PullRequest,
                    updated: pull.updated_at?,
                    closed,
                    comments: pull
                        .comments
                        .zip(pull.review_comments)
                        .and_then(|(a, b)| a.checked_add(b)),
                },
            ))
        })
    } else {
        None
    };
    let comment = event.as_ref().ok().and_then(|event| {
        let number = match name {
            "issue_comment" => {
                event
                    .issue
                    .as_ref()
                    .filter(|i| i.pull_request.is_some())?
                    .number
            }
            "pull_request_review_comment" | "pull_request_review" => {
                event.pull_request.as_ref()?.number
            }
            _ => return None,
        };
        let repo = event.repository.as_ref().filter(|repo| !repo.private)?;
        // A deletion's comment timestamp can predate the deletion itself.
        // Prefer GitHub's latest timestamp over local delivery time on retries.
        let changed = event
            .comment
            .as_ref()
            .and_then(|c| c.updated_at)
            .max(event.review.as_ref().and_then(|r| r.submitted_at))
            .max(event.issue.as_ref().and_then(|i| i.updated_at))
            .max(event.pull_request.as_ref().and_then(|p| p.updated_at))
            .unwrap_or(now);
        Some((
            repo.full_name.to_ascii_lowercase(),
            repo.id,
            number,
            changed,
            // GitHub counts inline comments separately and omits the review body.
            name == "pull_request_review"
                && event
                    .review
                    .as_ref()
                    .and_then(|r| r.body.as_deref())
                    .is_some_and(|body| !body.trim().is_empty()),
        ))
    });
    let deploys = event.as_ref().ok().and_then(deploys).map(String::from);
    let talk = event.as_ref().ok().and_then(|event| talk(name, event));
    let auto_merge = event.as_ref().ok().and_then(auto_merge);
    let auto_merge = auto_merge.map(|(repo, number)| (repo.to_string(), number));
    let (rings, unreadable) = match event.map(rings) {
        Ok(rings) => (Some(rings), None),
        Err(err) => (None, Some(err)),
    };
    store.event(name, rings.as_deref(), now).await?;
    if matches!(name, "installation" | "installation_repositories") {
        store.access_changed(now).await?;
    }
    if let Some((author, pull)) = opened {
        store.pull_opened(&author, &pull, now).await?;
    }
    if let Some((author, repo, number, updated_at)) = closed {
        store
            .pull_closed(author.as_deref(), &repo, number, updated_at, now)
            .await?;
    }
    if let Some((id, entry)) = summary {
        store.activity_pull(id, &entry).await?;
    }
    if let Some((repo, id, number, changed, reviewed)) = comment {
        store
            .pull_comments_changed(&repo, id, number, changed, reviewed)
            .await?;
    }
    if let Some(repo) = deploys {
        store.deploy_changed(&repo, now).await?;
    }
    if let Some((repo, number)) = auto_merge {
        store.look_again(&repo, number, now).await?;
    }
    if let Some((repo_id, number)) = talk {
        store.look_soon(repo_id, number, now).await?;
    }
    if let Some(err) = unreadable {
        return Err(err);
    }
    Ok(rings
        .iter()
        .flatten()
        .any(|ring| ring.feed_kind(name).is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use guichet_store::ready;
    use serde_json::{Value, json};

    fn rings(body: &str) -> Result<Vec<Ring>> {
        event(body).map(super::rings)
    }

    #[test]
    fn events_name_what_has_changed() {
        let ring = |numbers: &[u64], commit: Option<&str>| {
            vec![Ring {
                repo: "example/widget".into(),
                numbers: numbers.into(),
                pull_request: false,
                commit: commit.map(Into::into),
            }]
        };
        let cases: [(Value, Vec<Ring>); 7] = [
            (
                json!({ "pull_request": { "number": 7 }, "action": "closed" }),
                ring(&[7], None),
            ),
            (
                json!({ "issue": { "number": 7, "pull_request": {} } }),
                vec![Ring {
                    pull_request: true,
                    ..ring(&[7], None).remove(0)
                }],
            ),
            (json!({ "issue": { "number": 7 } }), ring(&[7], None)),
            (json!({ "discussion": { "number": 7 } }), ring(&[7], None)),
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
    fn a_job_with_an_environment_makes_guichet_look() {
        for (check, expected) in [
            (json!({ "status": "waiting" }), true),
            (
                json!({ "status": "completed", "deployment": { "id": 1 } }),
                true,
            ),
            (json!({ "status": "queued", "deployment": null }), false),
            (json!({}), false),
        ] {
            for private in [false, true] {
                let mut check = check.clone();
                check["head_sha"] = "abc".into();
                let body = json!({ "check_run": check,
                    "repository": { "id": 1, "full_name": "example/widget", "private": private } });
                let store = Store::in_memory().unwrap();
                let now = Timestamp::from_second(1000).unwrap();
                ready(take(&store, "check_run", &body.to_string(), now)).unwrap();
                let due = ready(store.due_deploys(now + jiff::SignedDuration::from_mins(1), 9));
                let repos: Vec<_> = due.unwrap().into_iter().map(|due| due.repo).collect();
                let expected: &[&str] = if expected && !private {
                    &["example/widget"]
                } else {
                    &[]
                };
                assert_eq!(repos, expected, "{body}");
            }
        }
    }

    #[test]
    fn ship_gets_our_new_pull_before_search_catches_up() {
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let minute = jiff::SignedDuration::from_mins(1);
        for action in ["opened", "reopened", "ready_for_review"] {
            let store = Store::in_memory().unwrap();
            let body = json!({"action":action,
                "repository":{"id":1,"full_name":"Example/Widget","private":false},
                "pull_request":{"number":7,"title":"Example","updated_at":now,"created_at":now - minute,
                    "user":{"login":"Alex"},"state":"open","draft":false}});
            let send = |event: &Value| {
                ready(take(&store, "pull_request", &event.to_string(), now)).unwrap()
            };
            let ship = || ready(store.pulls(minute * 240, now)).unwrap();
            send(&body);
            ready(store.save_me("alex", now)).unwrap();
            for (path, value) in [
                ("/repository/private", json!(true)),
                ("/pull_request/user/login", json!("someone")),
                ("/pull_request/draft", json!(true)),
                ("/pull_request/draft", Value::Null),
                ("/pull_request/state", json!("closed")),
                ("/action", json!("edited")),
                ("/pull_request/updated_at", json!(now - minute * 10)),
            ] {
                let mut other = body.clone();
                *other.pointer_mut(path).unwrap() = value;
                send(&other);
            }
            assert!(ship().rest.is_empty());
            send(&body);
            send(&body);
            assert_eq!(ship().rest[0].name, "Example/Widget#7");
            assert_eq!(ship().rest[0].created_at, Some((now - minute).as_second()));
            assert!(ship().ready.is_empty());
            ready(store.searched(&[], false, now, now + minute * 5)).unwrap();
            assert_eq!(ship().rest.len(), 1);
            assert!(ready(store.due_pulls(now, 9)).unwrap().is_empty());
            assert_eq!(
                ready(store.due_pulls(now + minute * 2, 9)).unwrap().len(),
                1
            );
            ready(store.searched(&[], false, now + minute * 5, now + minute * 10)).unwrap();
            assert!(ship().rest.is_empty());
        }
    }

    #[test]
    fn ship_drops_closed_and_draft_pulls_on_event() {
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let minute = jiff::SignedDuration::from_mins(1);
        for (action, state, draft) in [
            ("closed", "closed", false),
            ("converted_to_draft", "open", true),
        ] {
            let store = Store::in_memory().unwrap();
            ready(store.save_me("alex", now)).unwrap();
            let opened = json!({"action":"opened",
                "repository":{"id":1,"full_name":"Example/Widget","private":false},
                "pull_request":{"number":7,"title":"Example","updated_at":now,
                    "user":{"login":"Alex"},"state":"open","draft":false}});
            let send = |event: &Value, at: Timestamp| {
                ready(take(&store, "pull_request", &event.to_string(), at)).unwrap()
            };
            let ship = |at: Timestamp| ready(store.pulls(minute * 240, at)).unwrap();
            send(&opened, now);
            assert_eq!(ship(now).rest.len(), 1);

            let close = json!({"action":action,
                "repository":{"id":1,"full_name":"Example/Widget","private":false},
                "pull_request":{"number":7,"title":"Example","updated_at":now + minute,
                    "user":{"login":"Alex"},"state":state,"draft":draft}});
            // Private repo or mismatched state/draft does not drop it.
            for (path, value) in [
                ("/repository/private", json!(true)),
                ("/pull_request/updated_at", json!(now - minute)),
            ] {
                let mut other = close.clone();
                *other.pointer_mut(path).unwrap() = value;
                send(&other, now + minute);
                assert_eq!(ship(now + minute).rest.len(), 1, "{action} {path}");
            }
            send(&close, now + minute);
            assert!(ship(now + minute).rest.is_empty(), "{action}");

            // A lagging search returning the pre-close entry does not put it back.
            let stale = guichet_store::Found {
                repo: "Example/Widget".into(),
                number: 7,
                title: "Example".into(),
                created_at: None,
                updated_at: now,
            };
            ready(store.searched(&[stale], false, now + minute * 2, now + minute * 7)).unwrap();
            assert!(ship(now + minute * 2).rest.is_empty(), "{action}");

            // Reopening / marking ready with a newer timestamp brings it right back.
            let reopen = json!({"action": if action == "closed" { "reopened" } else { "ready_for_review" },
                "repository":{"id":1,"full_name":"Example/Widget","private":false},
                "pull_request":{"number":7,"title":"Example","updated_at":now + minute * 3,
                    "user":{"login":"Alex"},"state":"open","draft":false}});
            send(&reopen, now + minute * 3);
            assert_eq!(ship(now + minute * 3).rest.len(), 1, "{action}");
        }
    }

    #[test]
    fn auto_merge_makes_guichet_look() {
        use guichet_store::Found;
        let at = |second| Timestamp::from_second(second).unwrap();
        for (action, private, expected) in [
            ("auto_merge_enabled", false, 1),
            ("auto_merge_disabled", false, 1),
            ("auto_merge_enabled", true, 0),
            ("labeled", false, 0),
        ] {
            let store = Store::in_memory().unwrap();
            let found = Found {
                repo: "example/widget".into(),
                number: 7,
                title: "Example".into(),
                created_at: None,
                updated_at: at(100),
            };
            ready(store.searched(&[found], false, at(1000), at(9000))).unwrap();
            let due = |second| ready(store.due_pulls(at(second), 9)).unwrap();
            ready(store.pull_failed(&due(1000)[0], "made up", at(5000))).unwrap();
            let body = json!({ "action": action, "pull_request": { "number": 7 },
                "repository": { "id": 1, "full_name": "example/widget", "private": private } });
            ready(take(&store, "pull_request", &body.to_string(), at(2000))).unwrap();
            assert_eq!(due(2060).len(), expected, "{body}");
        }
    }

    #[test]
    fn only_issue_comments_wake_the_issue_feed_but_both_invalidate_copies() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let repo = "example/widget";
        ready(store.catalog(&[(repo.into(), 1)], now)).unwrap();
        ready(store.begin_read(repo, 7, Timestamp::UNIX_EPOCH, now)).unwrap();
        let comment = |issue: Value| {
            let body =
                json!({"repository": {"full_name":repo, "id":1, "private":false}, "issue":issue});
            ready(take(&store, "issue_comment", &body.to_string(), now)).unwrap()
        };
        assert!(!comment(json!({"number":7, "pull_request":{}})));
        assert!(ready(store.due_feeds(now, true)).unwrap().is_empty());
        let copy =
            ready(store.copy::<guichet_core::PullCopy>(repo, 7, Timestamp::UNIX_EPOCH)).unwrap();
        assert_eq!(copy.rung.pull, Some(now));
        assert!(comment(json!({"number":8})));
        assert!(!ready(store.due_feeds(now, true)).unwrap().is_empty());
        let events = ready(guichet_store::status(&store, now))
            .unwrap()
            .events
            .unwrap();
        assert_eq!(events.counts[0].arrived, 2);
    }

    #[test]
    fn latest_public_main_workflow_completion_wins() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::UNIX_EPOCH;
        let mut body = json!({"action":"completed","repository":{"id":1,"full_name":"Example/Widget","private":false},
            "workflow_run":{"id":10,"name":"Build","workflow_id":5,"head_branch":"main","head_repository":{"id":1},
              "event":"schedule","status":"completed","run_number":2,"run_attempt":1,"conclusion":"failure",
              "updated_at":now}});
        let send =
            |body: &Value| ready(take(&store, "workflow_run", &body.to_string(), now)).unwrap();
        let failures = || ready(store.workflow_failures(now)).unwrap().unwrap();
        send(&body);
        ready(store.catalog(&[("example/widget".into(), 1)], now)).unwrap();
        assert!(failures().is_empty());
        for (path, bad) in [
            ("/repository/private", json!(true)),
            ("/repository/id", json!(2)),
            ("/workflow_run/head_branch", json!("feature")),
            ("/workflow_run/head_repository/id", json!(2)),
            ("/workflow_run/event", json!("pull_request")),
            ("/action", json!("requested")),
            ("/workflow_run/status", json!("in_progress")),
        ] {
            let mut other = body.clone();
            *other.pointer_mut(path).unwrap() = bad;
            send(&other);
            assert!(failures().is_empty(), "{path}");
        }
        send(&body);
        send(&body);
        assert_eq!(failures().len(), 1);
        let old = body.clone();
        body["workflow_run"]["run_attempt"] = json!(2);
        body["workflow_run"]["conclusion"] = json!("success");
        send(&body);
        send(&old);
        assert!(failures().is_empty());
        body["workflow_run"]["run_number"] = json!(3);
        body["workflow_run"]["run_attempt"] = json!(1);
        body["workflow_run"]["conclusion"] = json!("timed_out");
        send(&body);
        assert_eq!(failures().len(), 1);
        ready(take(&store, "installation_repositories", "{}", now)).unwrap();
        assert!(ready(store.workflow_failures(now)).unwrap().is_none());
        ready(store.catalog(
            &[("example/widget".into(), 2)],
            Timestamp::from_second(1).unwrap(),
        ))
        .unwrap();
        send(&old);
        assert!(failures().is_empty());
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

#[test]
fn only_newer_attempts_reopen_workflows() {
    use guichet_store::ready;
    use serde_json::json;
    let store = Store::in_memory().unwrap();
    let now = Timestamp::now() - jiff::SignedDuration::from_secs(60);
    for (action, attempt, private) in [
        ("completed", 1, false),
        ("requested", 2, false),
        ("completed", 1, false),
        ("completed", 2, true),
        ("requested", 2, false),
    ] {
        let body = json!({"action":action,"repository":{"private":private,"id":1,"full_name":"example/widget"},"workflow_run":{"id":4,"workflow_id":2,"event":"pull_request","head_sha":"abc","run_number":8,"run_attempt":attempt,"updated_at":now,"status":action}});
        ready(take(&store, "workflow_run", &body.to_string(), now)).unwrap();
    }
    let signals = ready(store.signals(now)).unwrap();
    assert_eq!(signals["runs"][0]["attempt"], 2);
    assert_eq!(signals["runs"][0]["phase"], 1);
    assert_eq!(signals["rings"][0]["what"], "abc");

    let before = signals["rings"][0]["rung_at"].as_i64().unwrap();
    // A request queued for a minute must invalidate a copy read while it waited.
    assert!(before >= (now + jiff::SignedDuration::from_secs(50)).as_millisecond());
    let early = now - jiff::SignedDuration::from_secs(10);
    ready(store.run_signal("example/widget", 4, "abc", 2, 3, early)).unwrap();
    let after = ready(store.signals(now)).unwrap();
    assert!(after["rings"][0]["rung_at"].as_i64().unwrap() > before);
    ready(store.run_signal("example/widget", 4, "abc", 2, 3, now)).unwrap();
    assert_eq!(ready(store.signals(now)).unwrap(), after);
}
