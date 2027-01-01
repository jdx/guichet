//! Recheck known failures. A retry can start without a requested event,
//! and a missed completion must not leave a retry hidden indefinitely.
use super::WorkflowRun;
use crate::{budget::Lookups, look::read};
use guichet_github::GitHub;
use guichet_store::{Completion, DueWorkflow, Store};
use jdx_err::Result;
use jiff::Timestamp;
use serde::Deserialize;

#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<WorkflowRun>,
}

pub async fn refresh(
    github: &Lookups<impl GitHub>,
    store: &Store,
    clock: impl Fn() -> Timestamp,
) -> Result<()> {
    if !github.has_app() {
        return Ok(());
    }
    let mut remaining = 5;
    for mut due in store.due_workflows(clock()).await? {
        let now = clock();
        if remaining == 0 || github.is_quarter_spent(now) {
            break;
        }
        remaining -= 1;
        let active = match recent(github, &due, &mut remaining, &clock).await {
            Ok(page) => reconcile(store, &mut due, page.workflow_runs).await?,
            Err(_) => false,
        };
        store.checked_workflow(&due, now, active).await?;
    }
    Ok(())
}

async fn recent(
    github: &Lookups<impl GitHub>,
    due: &DueWorkflow,
    remaining: &mut usize,
    clock: impl Fn() -> Timestamp,
) -> Result<Runs> {
    let path = format!(
        "repos/{}/actions/workflows/{}/runs?branch=main&per_page=100",
        due.repo, due.workflow
    );
    let mut page: Runs = read(&github.get(&path, None).await?)?;
    if due.event.is_empty()
        && !page.workflow_runs.iter().any(|r| r.id == due.run)
        && *remaining > 0
        && !github.is_quarter_spent(clock())
    {
        *remaining -= 1;
        let path = format!("repos/{}/actions/runs/{}", due.repo, due.run);
        let run: WorkflowRun = read(&github.get(&path, None).await?)?;
        if run.id == due.run {
            page.workflow_runs.push(run);
        }
    }
    Ok(page)
}

async fn reconcile(
    store: &Store,
    due: &mut DueWorkflow,
    mut runs: Vec<WorkflowRun>,
) -> Result<bool> {
    runs.retain(|r| {
        r.workflow_id == due.workflow
            && r.repository.as_ref().is_some_and(|repo| {
                repo.id == due.repository_id
                    && repo.full_name.eq_ignore_ascii_case(&due.repo)
                    && r.on_main(repo)
            })
    });
    // Before schema 32 the event wasn't recorded. Only the exact run can identify it.
    if due.event.is_empty() {
        let Some(original) = runs
            .iter()
            .find(|r| r.id == due.run && r.run_number == due.number)
        else {
            return Ok(false);
        };
        due.event.clone_from(&original.event);
        store
            .workflow_completed(&Completion {
                repo: due.repo.clone(),
                repository_id: due.repository_id,
                workflow: due.workflow,
                event: due.event.clone(),
                number: due.number,
                run: due.run,
                attempt: due.attempt,
                updated: Timestamp::from_second(due.updated)?,
                name: due.name.clone(),
                failed: true,
            })
            .await?;
    }
    let mut latest = (due.number, due.attempt);
    let mut active = false;
    let mut result: Option<Completion> = None;
    let mut uncertain = None;
    for run in runs.iter().filter(|r| r.event == due.event) {
        let position = (run.run_number, run.run_attempt);
        if position <= (due.number, due.attempt)
            || (run.run_number == due.number) != (run.id == due.run)
        {
            continue;
        }
        if position > latest {
            latest = position;
            active = run.conclusion.is_none()
                && matches!(
                    run.status.as_str(),
                    "queued" | "in_progress" | "pending" | "requested" | "waiting"
                );
        }
        match run.result(run.repository.as_ref().unwrap()) {
            Ok(Some(completed)) => {
                if result
                    .as_ref()
                    .is_none_or(|old| position > (old.number, old.attempt))
                {
                    result = Some(completed);
                }
            }
            // The list shows only the latest attempt. A cancelled retry can
            // conceal a missed failure, so an intervening success isn't proof
            // of recovery. Keep the known failure until a later result.
            Ok(None) if run.run_attempt == 1 => {}
            _ => uncertain = uncertain.max(Some(position)),
        }
    }
    if let Some(result) = result
        && (result.failed || uncertain < Some((result.number, result.attempt)))
    {
        store.workflow_completed(&result).await?;
        due.run = result.run;
        due.attempt = result.attempt;
    }
    Ok(active)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deploys::tests::Pages, event::take};
    use guichet_store::ready;
    use serde_json::{Value, json};

    fn time(seconds: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + seconds).unwrap()
    }

    fn run(number: u64, attempt: u64, status: &str, conclusion: Option<&str>) -> Value {
        json!({"id":100+number,"workflow_id":5,"run_number":number,"run_attempt":attempt,
            "event":"schedule","head_branch":"main","head_repository":{"id":1},
            "repository":{"id":1,"full_name":"Example/Widget","private":false},
            "status":status,"conclusion":conclusion,"updated_at":time(0)})
    }

    fn send(store: &Store, run: Value) {
        let body = json!({"action":"completed","repository":run["repository"],"workflow_run":run});
        ready(take(store, "workflow_run", &body.to_string(), time(0))).unwrap();
    }

    fn failed() -> Store {
        let store = Store::in_memory().unwrap();
        ready(store.catalog(&[("example/widget".into(), 1)], time(0))).unwrap();
        ready(store.feed(
            &guichet_core::feed::FeedRequest {
                repo: Some("example/widget".into()),
                ..Default::default()
            },
            time(0),
        ))
        .unwrap();
        for job in ready(store.due_feeds(time(0), false)).unwrap() {
            ready(store.save_feed(&job, &[], 0, Some(job.attempted), None)).unwrap();
        }
        send(&store, run(2, 1, "completed", Some("failure")));
        store
    }

    fn check(store: &Store, seconds: i64, runs: Option<Value>) {
        let pages = Pages::default();
        if let Some(runs) = runs {
            pages.set(
                "repos/example/widget/actions/workflows/5/runs?branch=main&per_page=100",
                json!({"workflow_runs":runs}),
            );
        }
        let github = Lookups::new(Pages::default(), Some(pages), time(seconds));
        ready(refresh(&github, store, || time(seconds))).unwrap();
    }

    fn visible(store: &Store, seconds: i64) -> Vec<Value> {
        let rows = ready(store.workflow_failures(time(seconds)))
            .unwrap()
            .unwrap();
        let request = guichet_core::feed::FeedRequest {
            kind: Some("workflow".into()),
            ..Default::default()
        };
        assert_eq!(
            ready(store.feed(&request, time(seconds)))
                .unwrap()
                .entries
                .len(),
            rows.len()
        );
        rows.into_iter()
            .map(|r| json!([r["run"], r["attempt"]]))
            .collect()
    }

    #[test]
    fn legacy_run_outside_the_page_needs_a_verified_lookup() {
        let store = failed();
        let mut due = ready(store.due_workflows(time(0))).unwrap().pop().unwrap();
        due.event.clear();
        let pages = Pages::default();
        pages.set(
            "repos/example/widget/actions/workflows/5/runs?branch=main&per_page=100",
            json!({"workflow_runs":[run(105,1,"completed",Some("success"))]}),
        );
        pages.set(
            "repos/example/widget/actions/runs/102",
            run(2, 1, "completed", Some("failure")),
        );
        let github = Lookups::new(Pages::default(), Some(pages), time(0));
        for budget in [0, 1] {
            let mut remaining = budget;
            let page = ready(recent(&github, &due, &mut remaining, || time(0))).unwrap();
            assert_eq!(remaining, 0);
            ready(reconcile(&store, &mut due, page.workflow_runs)).unwrap();
            assert_eq!(visible(&store, 0).is_empty(), budget == 1);
        }
    }

    #[test]
    fn retry_requires_fresh_evidence_and_success_can_arrive_without_a_webhook() {
        let store = failed();
        let retry = run(2, 2, "in_progress", None);
        check(&store, 0, Some(json!([retry])));
        assert!(visible(&store, 0).is_empty());
        assert_eq!(visible(&store, 600), [json!([102, 1])]);
        check(&store, 600, Some(json!([retry])));
        check(&store, 900, None);
        assert_eq!(visible(&store, 900), [json!([102, 1])]);
        check(
            &store,
            1200,
            Some(json!([run(2, 2, "completed", Some("success"))])),
        );
        send(&store, run(2, 1, "completed", Some("failure")));
        assert!(visible(&store, 1200).is_empty());
    }

    #[test]
    fn newer_run_can_pause_replace_or_clear_a_failure() {
        let store = failed();
        check(&store, 0, Some(json!([run(3, 1, "queued", None)])));
        assert!(visible(&store, 0).is_empty());
        check(
            &store,
            300,
            Some(json!([run(3, 1, "completed", Some("cancelled"))])),
        );
        assert_eq!(visible(&store, 300), [json!([102, 1])]);
        check(
            &store,
            600,
            Some(json!([
                run(4, 1, "completed", Some("failure")),
                run(3, 2, "completed", Some("success"))
            ])),
        );
        assert_eq!(visible(&store, 600), [json!([104, 1])]);
        send(&store, run(4, 2, "completed", Some("timed_out")));
        assert_eq!(visible(&store, 600), [json!([104, 2])]);
        send(&store, run(5, 1, "completed", Some("success")));
        assert!(visible(&store, 600).is_empty());
    }

    #[test]
    fn an_intervening_success_does_not_clear_an_unknown_retry_history() {
        let store = failed();
        let retry = run(4, 2, "completed", Some("cancelled"));
        check(
            &store,
            0,
            Some(json!([retry, run(3, 1, "completed", Some("success"))])),
        );
        assert_eq!(visible(&store, 0), [json!([102, 1])]);
        check(
            &store,
            300,
            Some(json!([run(5, 1, "completed", Some("success")), retry])),
        );
        assert!(visible(&store, 300).is_empty());
    }

    #[test]
    fn other_triggers_branches_repositories_and_older_runs_do_not_resolve_a_failure() {
        let store = failed();
        let mut others = vec![run(1, 3, "in_progress", None), run(2, 1, "queued", None)];
        for (path, value) in [
            ("/event", json!("workflow_dispatch")),
            ("/head_branch", json!("dev")),
            ("/repository/id", json!(9)),
            ("/repository/private", json!(true)),
            ("/head_repository/id", json!(9)),
            ("/workflow_id", json!(8)),
        ] {
            let mut different = run(3, 1, "completed", Some("success"));
            *different.pointer_mut(path).unwrap() = value;
            send(&store, different.clone());
            others.push(different);
        }
        for conclusion in ["cancelled", "skipped", "stale", "neutral"] {
            send(&store, run(3, 1, "completed", Some(conclusion)));
        }
        check(&store, 0, Some(json!(others)));
        assert_eq!(visible(&store, 0), [json!([102, 1])]);
        let mut manual = run(4, 1, "completed", Some("failure"));
        manual["event"] = json!("workflow_dispatch");
        send(&store, manual);
        assert_eq!(visible(&store, 0).len(), 2);
    }
}
