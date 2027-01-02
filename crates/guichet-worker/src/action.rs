//! Public workflow runs. Only the metadata-only app login reaches this reader.
use crate::copy::{Found, shared};
use crate::deploys::{Asked, Site};
use guichet_core::{
    Link,
    action::{Answer, Request, Run},
};
use guichet_github::GitHub;
use guichet_store::{Shared, Store};
use jdx_err::{Result, bail};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

const FRESH: SignedDuration = SignedDuration::from_secs(30);

#[derive(Deserialize)]
struct Repository {
    id: u64,
    full_name: String,
    private: bool,
    // The embedded repository can omit visibility. Always require private=false.
    visibility: Option<String>,
}

#[derive(Deserialize)]
struct Workflow {
    repository: Repository,
    id: u64,
    run_attempt: u64,
    status: String,
    conclusion: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Publication {
    read_at: Timestamp,
    published_at: Option<Timestamp>,
}

impl Shared for Publication {
    fn read_at(&self) -> Timestamp {
        self.read_at
    }
}

async fn read(
    github: &impl GitHub,
    site: &Asked<impl Site>,
    repo: &str,
    id: u64,
    read_at: Timestamp,
) -> Result<Found<Run>> {
    let path = format!("repos/{repo}/actions/runs/{id}");
    let (response, path) = crate::work::follow_to(github, &path, None).await?;
    if response.status != 200 {
        bail!("cannot read public workflow run (HTTP {})", response.status);
    }
    let Ok(workflow) = serde_json::from_str::<Workflow>(&response.body) else {
        bail!("unexpected workflow run response");
    };
    let repository = workflow.repository;
    let repo = &repository.full_name;
    let by_name = format!("repos/{repo}/actions/runs/{id}");
    let by_id = format!("repositories/{}/actions/runs/{id}", repository.id);
    let word = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    if repository.private
        || repository
            .visibility
            .as_deref()
            .is_some_and(|v| v != "public")
        || !guichet_core::action::valid_repository(repo)
        || !(path.eq_ignore_ascii_case(&by_name) || path == by_id)
        || workflow.id != id
        || workflow.run_attempt == 0
        || !word(&workflow.status)
        || workflow
            .conclusion
            .as_deref()
            .is_some_and(|value| !word(value))
    {
        bail!("cannot verify public workflow run");
    }
    let mut run = Run {
        repository: repo.clone(),
        read_at,
        attempt: workflow.run_attempt,
        status: workflow.status,
        conclusion: workflow.conclusion,
        approval: None,
        approval_unknown: false,
    };
    if run.status == "waiting" {
        match site
            .approval_for(repo, id, run.attempt)
            .await
            .map(|found| found.map(|release| release.url))
        {
            Ok(link) => run.approval = link,
            Err(_) => run.approval_unknown = true,
        }
        if run.approval.is_none() {
            let pending = github
                .get(&format!("{by_name}/pending_deployments"), None)
                .await;
            match pending
                .ok()
                .filter(|r| r.status == 200)
                .and_then(|r| serde_json::from_str::<Vec<serde_json::Value>>(&r.body).ok())
            {
                Some(items)
                    if items.iter().any(|p| {
                        p["reviewers"]
                            .as_array()
                            .is_some_and(|list| !list.is_empty())
                    }) =>
                {
                    run.approval = Some(format!("https://github.com/{repo}/actions/runs/{id}"));
                }
                None => run.approval_unknown = true,
                _ => {}
            }
        }
    }
    Ok(Found::Copy(Box::new(run)))
}

async fn publication(
    github: &impl GitHub,
    repo: &str,
    tag: &str,
    read_at: Timestamp,
) -> Result<Found<Publication>> {
    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
        draft: bool,
        published_at: Option<Timestamp>,
    }
    let path = format!("repos/{repo}/releases/tags/{}", crate::pulls::escape(tag));
    let response = github.get(&path, None).await?;
    let published_at = match response.status {
        404 => None,
        200 => {
            let Ok(release) = serde_json::from_str::<Release>(&response.body) else {
                bail!("unexpected release response")
            };
            if release.draft || release.tag_name != tag {
                None
            } else {
                release.published_at
            }
        }
        _ => bail!("cannot check release (HTTP {})", response.status),
    };
    Ok(Found::Copy(Box::new(Publication {
        read_at,
        published_at,
    })))
}

pub async fn answer(
    github: &impl GitHub,
    store: &Store,
    site: &Asked<impl Site>,
    request: &Request,
    clock: impl Fn() -> Timestamp,
) -> Result<Option<Answer>> {
    let Some((repo, id)) = request.target() else {
        bail!("invalid GitHub run URL or release tag")
    };
    // Neither namespace can collide with an issue, a PR or a discussion.
    let key = Link {
        repo: format!("run:{repo}"),
        number: id,
        discussion: false,
    };
    let found = shared(
        store,
        &key,
        &clock,
        |run: &Run, _, now| now < run.read_at + FRESH,
        async |_| read(github, site, &repo, id, clock()).await,
    )
    .await?;
    let Some(Found::Copy(run)) = found else {
        return Ok(None);
    };
    let repo = run.repository.clone();
    let mut answer = Answer {
        link: format!("https://github.com/{repo}/actions/runs/{id}"),
        release: request.release.clone(),
        run: *run,
        published_at: None,
        release_unavailable: false,
    };
    if let Some(tag) = &request.release {
        // Store keys fold case, but tags are case-sensitive.
        let encoded: String = tag.bytes().map(|b| format!("{b:02x}")).collect();
        let key = Link {
            repo: format!("release:{repo}:{encoded}"),
            number: 1,
            discussion: false,
        };
        let result = shared(
            store,
            &key,
            &clock,
            |p: &Publication, _, now| now < p.read_at + FRESH,
            async |_| publication(github, &repo, tag, clock()).await,
        )
        .await;
        match result {
            Ok(Some(Found::Copy(p))) => answer.published_at = p.published_at,
            Ok(None) => return Ok(None),
            _ => answer.release_unavailable = true,
        }
    }
    Ok(Some(answer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploys::tests::{Fake, Pages};
    use guichet_store::ready;
    use serde_json::{Value, json};

    const PATH: &str = "repos/example/widget/actions/runs/7";
    const TAG: &str = "repos/example/widget/releases/tags/v1";

    fn workflow(status: &str, attempt: u64) -> Value {
        json!({"repository":{"id":8,"full_name":"example/widget","private":false},
            "id":7,"run_attempt":attempt,"status":status})
    }

    fn ask(
        github: &Pages,
        store: &Store,
        site: &Fake,
        second: i64,
        tag: Option<&str>,
    ) -> Result<Option<Answer>> {
        let request = Request {
            link: "https://github.com/example/widget/actions/runs/7".into(),
            release: tag.map(String::from),
        };
        ready(answer(github, store, &Asked::new(site), &request, || {
            Timestamp::from_second(1800000000 + second).unwrap()
        }))
    }

    #[test]
    fn shares_even_terminal_results_then_sees_a_rerun() {
        let github = Pages::default();
        let store = Store::in_memory().unwrap();
        let read = |second| {
            ask(&github, &store, &Fake::default(), second, None)
                .unwrap()
                .unwrap()
                .run
        };
        for (i, status) in [
            "requested",
            "queued",
            "in_progress",
            "completed",
            "queued",
            "completed",
            "completed",
            "completed",
        ]
        .into_iter()
        .enumerate()
        {
            let mut page = workflow(status, if i < 4 { 1 } else { 2 });
            if status == "completed" {
                page["conclusion"] = json!(match i {
                    3 => "failure",
                    5 => "cancelled",
                    6 => "timed_out",
                    _ => "success",
                });
            }
            github.set(PATH, page.clone());
            let second = i as i64 * 30;
            let run = read(second);
            assert_eq!(run.status, status);
            assert_eq!(json!(run.conclusion), page["conclusion"]);
            assert_eq!(run.stop(1), status == "completed");
            assert_eq!(run.stop(2), i >= 5);
            assert_eq!(read(second + 29), run);
            assert_eq!(github.requests.borrow().len(), i + 1);
        }
    }

    #[test]
    fn approval_is_specific_to_the_attempt() {
        let github = Pages::default();
        let store = Store::in_memory().unwrap();
        let url = "https://releases.example.org/release?key=%5B7%2C%227%2F2%22%5D";
        let mut site = Fake::default();
        site.answer = Some(Ok(
            json!({"waiting":[{"repository":"example/widget","commit":"abc","url":url}]}),
        ));
        let read = |second| {
            ask(&github, &store, &site, second, None)
                .unwrap()
                .unwrap()
                .run
        };
        github.set(PATH, workflow("waiting", 1));
        let first = read(0);
        assert!(first.stop(1) && first.approval_unknown && first.approval.is_none());
        github.set(
            &format!("{PATH}/pending_deployments"),
            json!([{"reviewers":[{}]}]),
        );
        assert_eq!(
            read(30).approval.unwrap(),
            "https://github.com/example/widget/actions/runs/7"
        );
        github.set(PATH, workflow("waiting", 2));
        assert_eq!(read(60).approval.unwrap(), url);
    }

    #[test]
    fn publication_is_independent_of_success_and_tag_case_matters() {
        let github = Pages::default();
        let store = Store::in_memory().unwrap();
        let read = |second, tag| {
            ask(&github, &store, &Fake::default(), second, Some(tag))
                .unwrap()
                .unwrap()
        };
        let mut run = workflow("completed", 1);
        run["conclusion"] = json!("success");
        github.set(PATH, run.clone());
        assert!(read(0, "v1").published_at.is_none());
        let release = |tag, draft| json!({"tag_name":tag,"draft":draft,"published_at":"2026-01-01T00:00:00Z"});
        github.set(TAG, release("v1", true));
        assert!(read(30, "v1").published_at.is_none());
        github.set(TAG, release("other", false));
        assert!(read(60, "v1").published_at.is_none());
        run["conclusion"] = json!("failure");
        github.set(PATH, run);
        github.set(TAG, release("v1", false));
        assert!(read(90, "v1").published_at.is_some());
        assert!(read(90, "V1").published_at.is_none());
        assert_eq!(
            github
                .requests
                .borrow()
                .iter()
                .filter(|s| *s == PATH)
                .count(),
            4
        );
    }

    #[test]
    fn refuses_private_or_mismatched_runs_before_any_other_lookup() {
        for (field, value) in [
            ("private", json!(true)),
            ("private", json!(null)),
            ("visibility", json!("internal")),
            ("full_name", json!("example/other")),
        ] {
            let github = Pages::default();
            let mut run = workflow("waiting", 1);
            run["repository"][field] = value;
            github.set(PATH, run);
            let store = Store::in_memory().unwrap();
            assert!(ask(&github, &store, &Fake::default(), 0, Some("v1")).is_err());
            assert_eq!(github.requests.borrow().len(), 1);
        }
    }
}
