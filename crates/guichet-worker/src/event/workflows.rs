//! Recheck known failures. A retry can start without a requested event,
//! and a missed completion must not leave a retry hidden indefinitely.
use super::WorkflowRun;
use crate::{budget::Lookups, look::read};
use guichet_github::GitHub;
use guichet_store::{Completion, DueWorkflow, NewerRun, Store};
use jdx_err::Result;
use jiff::Timestamp;
use serde::Deserialize;

#[derive(Deserialize)]
struct Runs {
    workflow_runs: Vec<WorkflowRun>,
}

// Only the session holding the incident can attest to the relationship.
// The app independently verifies identity, origin, attempt and live state.
pub async fn link_active(github: &impl GitHub, due: &DueWorkflow, now: Timestamp) -> Option<bool> {
    if let (Some(id), Some(attempt)) = (due.recovery, due.recovery_attempt) {
        let path = format!("repos/{}/actions/runs/{id}", due.repo);
        return github
            .get(&path, None)
            .await
            .ok()
            .and_then(|response| read::<WorkflowRun>(&response).ok())
            .map(|run| {
                run.id == id
                    && run.run_attempt == attempt
                    && run.workflow_id != due.workflow
                    && run.repository.as_ref().is_some_and(|repo| {
                        repo.id == due.repository_id
                            && repo.full_name.eq_ignore_ascii_case(&due.repo)
                            && !repo.private
                            && run
                                .head_repository
                                .as_ref()
                                .is_some_and(|head| head.id == repo.id)
                            && run.head_branch.is_some()
                            && run.head_branch == due.recovery_ref
                    })
                    && run.event == "workflow_dispatch"
                    && run.active(now)
            });
    }
    None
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
        // Leave both checks due for the next tick if only one request
        // remains. Neither source nor link evidence should be discarded.
        if due.recovery.is_some() {
            if remaining < 2 {
                break;
            }
            remaining -= 1;
            let active = link_active(github, &due, now).await;
            store.verify_recovery(&due, now, active).await?;
        }
        remaining -= 1;
        let (active, newer) = match recent(github, &due, &mut remaining, &clock).await {
            Ok(page) => reconcile(store, &mut due, page.workflow_runs, now).await?,
            Err(_) => (false, None),
        };
        store
            .checked_workflow(&due, now, active, newer.as_ref())
            .await?;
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

impl WorkflowRun {
    /// Whether it still has to end, however long it has been like that. It can wait for an approval.
    fn is_unfinished(&self) -> bool {
        self.conclusion.is_none()
            && matches!(
                self.status.as_str(),
                "queued" | "in_progress" | "pending" | "requested" | "waiting"
            )
    }

    fn active(&self, now: Timestamp) -> bool {
        self.conclusion.is_none()
            && matches!(
                self.status.as_str(),
                "queued" | "in_progress" | "pending" | "requested"
            )
            && self.updated_at.as_second() > now.as_second() - 1800
            && self.updated_at.as_second() <= now.as_second() + 30
    }
}

/// Returns whether the newest run or attempt is confirmed to be active, and the newest one that
/// hasn't ended.
async fn reconcile(
    store: &Store,
    due: &mut DueWorkflow,
    mut runs: Vec<WorkflowRun>,
    now: Timestamp,
) -> Result<(bool, Option<NewerRun>)> {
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
            return Ok((false, None));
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
    let mut newer: Option<&WorkflowRun> = None;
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
            active = run.active(now);
        }
        if run.is_unfinished()
            && newer.is_none_or(|old| position > (old.run_number, old.run_attempt))
        {
            newer = Some(run);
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
        // It was before the failure that is listed now.
        newer =
            newer.filter(|run| (run.run_number, run.run_attempt) > (result.number, result.attempt));
    }
    let newer = newer.map(|run| NewerRun {
        run: run.id,
        attempt: run.run_attempt,
        status: run.status.clone(),
    });
    Ok((active, newer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{deploys::tests::Pages, event::take};
    use guichet_core::Done;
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
            ready(reconcile(&store, &mut due, page.workflow_runs, time(0))).unwrap();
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

    /// The newer run that is shown with the only failure, and if that one is being handled.
    fn newer(store: &Store, seconds: i64) -> (Value, bool) {
        let rows = ready(store.workflow_status(time(seconds)))
            .unwrap()
            .unwrap();
        let [row] = &rows[..] else { panic!("{rows:?}") };
        let newer = match &row["newer_run"] {
            Value::Null => Value::Null,
            run => json!([run, row["newer_attempt"], row["newer_status"]]),
        };
        (newer, row["quiet"] == 1)
    }

    #[test]
    fn a_failure_shows_the_newer_run_until_that_ends() {
        // One that waits for an approval, or is long silent, doesn't take the failure off the list.
        let mut silent = run(3, 1, "in_progress", None);
        silent["updated_at"] = json!(time(-3600));
        for (next, status, quiet) in [
            (run(3, 1, "waiting", None), "waiting", false),
            (silent, "in_progress", false),
            (run(3, 1, "in_progress", None), "in_progress", true),
        ] {
            let store = failed();
            assert_eq!(newer(&store, 0), (Value::Null, false));
            check(&store, 0, Some(json!([next])));
            assert_eq!(newer(&store, 0), (json!([103, 1, status]), quiet));
            // Another run or workflow that ends changes nothing.
            send(&store, run(1, 1, "completed", Some("cancelled")));
            let mut other = run(3, 1, "completed", Some("cancelled"));
            other["workflow_id"] = json!(6);
            send(&store, other);
            assert_eq!(newer(&store, 0).0, json!([103, 1, status]));
            send(&store, run(3, 1, "completed", Some("cancelled")));
            assert_eq!(newer(&store, 0), (Value::Null, false));
            // It is checked again at once.
            check(&store, 60, Some(json!([run(4, 1, "waiting", None)])));
            assert_eq!(newer(&store, 60), (json!([104, 1, "waiting"]), false));
            send(&store, run(4, 1, "completed", Some("failure")));
            assert_eq!(newer(&store, 60), (Value::Null, false));
            assert_eq!(visible(&store, 60), [json!([104, 1])]);
        }
    }

    #[test]
    fn a_check_that_began_before_doesnt_bring_back_a_newer_run() {
        let send_at = |store: &Store, run: Value, seconds| {
            let body =
                json!({"action":"completed","repository":run["repository"],"workflow_run":run});
            ready(take(
                store,
                "workflow_run",
                &body.to_string(),
                time(seconds),
            ))
            .unwrap();
        };
        let save = |store: &Store, due: &DueWorkflow, began| {
            let newer = NewerRun {
                run: 103,
                attempt: 1,
                status: "in_progress".into(),
            };
            ready(store.checked_workflow(due, time(began), true, Some(&newer))).unwrap();
        };
        // Whether guichet knew the newer run already or not.
        for is_known in [true, false] {
            let store = failed();
            if is_known {
                check(&store, 0, Some(json!([run(3, 1, "in_progress", None)])));
            }
            let due = ready(store.due_workflows(time(300))).unwrap().remove(0);
            // What ends before the failure, for another trigger or on another branch is no reason.
            let mut push = run(3, 1, "completed", Some("cancelled"));
            push["event"] = json!("push");
            let mut branch = run(3, 1, "completed", Some("cancelled"));
            branch["head_branch"] = json!("other");
            let older = run(1, 1, "completed", Some("cancelled"));
            for other in [push, branch, older] {
                send_at(&store, other, 305);
            }
            save(&store, &due, 301);
            assert_eq!(newer(&store, 301).0, json!([103, 1, "in_progress"]));

            let ended = run(3, 1, "completed", Some("cancelled"));
            send_at(&store, ended, 602);
            save(&store, &due, 602);
            assert_eq!(newer(&store, 602), (Value::Null, false), "{is_known}");
            save(&store, &due, 603);
            assert_eq!(newer(&store, 603).0, json!([103, 1, "in_progress"]));
        }
        let store = failed();
        let due = ready(store.due_workflows(time(300))).unwrap().remove(0);
        send_at(&store, run(3, 1, "completed", Some("cancelled")), 301);
        save(&store, &due, 300);
        assert_eq!(newer(&store, 301), (Value::Null, false));
        // An event that is saved late doesn't let an older check through.
        send_at(&store, run(4, 1, "completed", Some("cancelled")), 303);
        send_at(&store, run(3, 1, "completed", Some("cancelled")), 300);
        save(&store, &due, 302);
        assert_eq!(newer(&store, 303), (Value::Null, false));

        // A failure can be checked in the same second as it came.
        let store = failed();
        send_at(&store, run(3, 1, "completed", Some("failure")), 300);
        check(&store, 300, Some(json!([run(4, 1, "waiting", None)])));
        assert_eq!(newer(&store, 300).0, json!([104, 1, "waiting"]));

        // The check itself finds out that another run failed in between.
        let store = failed();
        send_at(&store, run(4, 1, "completed", Some("cancelled")), 305);
        let between = run(3, 1, "completed", Some("failure"));
        let page = json!([between, run(4, 1, "in_progress", None)]);
        check(&store, 300, Some(page));
        assert_eq!(visible(&store, 305), [json!([103, 1])]);
        assert_eq!(newer(&store, 305), (Value::Null, false));
        // A check that begins later counts.
        check(
            &store,
            306,
            Some(json!([between, run(4, 1, "waiting", None)])),
        );
        assert_eq!(newer(&store, 306).0, json!([104, 1, "waiting"]));

        // An older Worker can leave a link that is about the failure before this one.
        let store = failed();
        let due = ready(store.due_workflows(time(300))).unwrap().remove(0);
        let before = NewerRun {
            run: 101,
            attempt: 1,
            status: "waiting".into(),
        };
        ready(store.checked_workflow(&due, time(300), false, Some(&before))).unwrap();
        assert_eq!(newer(&store, 300).0, Value::Null);
    }

    #[test]
    fn a_newer_run_needs_fresh_evidence() {
        let store = failed();
        let waits = json!([run(3, 1, "waiting", None)]);
        check(&store, 0, Some(waits.clone()));
        assert_eq!(newer(&store, 599).0, json!([103, 1, "waiting"]));
        assert_eq!(newer(&store, 600).0, Value::Null);
        check(&store, 600, Some(waits));
        assert_eq!(newer(&store, 600).0, json!([103, 1, "waiting"]));
        check(&store, 900, None);
        assert_eq!(newer(&store, 900).0, Value::Null);
    }

    #[test]
    fn the_newest_unfinished_run_after_the_failure_counts() {
        let store = failed();
        let older = run(3, 1, "waiting", None);
        // A cancelled one in between doesn't end the one before it.
        let cancelled = run(4, 1, "completed", Some("cancelled"));
        check(&store, 0, Some(json!([cancelled, older])));
        assert_eq!(newer(&store, 0).0, json!([103, 1, "waiting"]));
        // But a newer failure replaces the one that it came after.
        let failure = run(5, 1, "completed", Some("failure"));
        check(&store, 300, Some(json!([failure, cancelled, older])));
        assert_eq!(visible(&store, 300), [json!([105, 1])]);
        assert_eq!(newer(&store, 300).0, Value::Null);
        // A retry of the failed run itself.
        check(&store, 600, Some(json!([run(5, 2, "waiting", None)])));
        assert_eq!(newer(&store, 600).0, json!([105, 2, "waiting"]));
    }

    #[test]
    fn runs_that_cant_be_compared_are_not_shown() {
        let store = failed();
        let mut others = vec![run(1, 3, "waiting", None)];
        for (path, value) in [
            ("/event", json!("workflow_dispatch")),
            ("/head_branch", json!("dev")),
            ("/head_repository/id", json!(9)),
            ("/workflow_id", json!(8)),
        ] {
            let mut different = run(3, 1, "waiting", None);
            *different.pointer_mut(path).unwrap() = value;
            others.push(different);
        }
        check(&store, 0, Some(json!(others)));
        assert_eq!(newer(&store, 0), (Value::Null, false));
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
    fn act(
        store: &Store,
        item: i64,
        session: &str,
        action: &str,
        note: Option<&str>,
        second: i64,
    ) -> bool {
        let request = guichet_store::provider::Investigation {
            item,
            by: guichet_core::Worker {
                agent: "agent".into(),
                session: session.into(),
            },
            action: action.into(),
            note: note.map(String::from),
        };
        if action == "recovery" {
            let Some((_, validation)) =
                ready(store.recovery_candidate(&request, time(second))).unwrap()
            else {
                return false;
            };
            return ready(store.investigate_after_lookup(&request, time(second), Some(validation)))
                .unwrap();
        }
        ready(store.investigate(&request, time(second))).unwrap()
    }

    #[test]
    fn completion_during_validation_preserves_the_claim() {
        let store = failed();
        let item = claim(&store);
        let request = guichet_store::provider::Investigation {
            item,
            by: guichet_core::Worker {
                agent: "agent".into(),
                session: "a".into(),
            },
            action: "recovery".into(),
            note: Some("103/1".into()),
        };
        let (_, validation) = ready(store.recovery_candidate(&request, time(1)))
            .unwrap()
            .unwrap();
        assert!(
            ready(store.due_workflows(time(1))).unwrap()[0]
                .recovery
                .is_none()
        );
        let mut done = dispatch();
        done["status"] = json!("completed");
        done["conclusion"] = json!("cancelled");
        send(&store, done);
        let finish =
            || ready(store.investigate_after_lookup(&request, time(2), Some(validation))).unwrap();
        assert!(!finish());
        ready(store.recovery_candidate(&request, time(2)))
            .unwrap()
            .unwrap();
        assert!(!finish(), "a newer lookup restored the same target");
        assert!(act(&store, item, "a", "check", None, 3));
        assert!(act(
            &store,
            item,
            "a",
            "escalated",
            Some("Retry still needed"),
            4
        ));
        assert_eq!(visible(&store, 4).len(), 1);
    }

    fn claim(store: &Store) -> i64 {
        let available = ready(store.agent_inbox(time(0))).unwrap();
        assert_eq!(available.len(), 1);
        assert_eq!(available[0]["resource"], "102/1");
        assert_eq!(available[0]["repo"], "example/widget");
        let item = available[0]["item"].as_i64().unwrap();
        assert!(act(store, item, "a", "claim", None, 0));
        assert!(visible(store, 0).is_empty());
        assert!(ready(store.incidents(time(0))).unwrap().is_empty());
        assert!(ready(store.agent_inbox(time(0))).unwrap().is_empty());
        item
    }

    #[test]
    fn only_the_current_attempt_can_be_reserved_and_escalation_wins() {
        let store = failed();
        let item = claim(&store);
        assert!(!act(&store, item, "b", "claim", None, 1));
        assert!(act(&store, item, "a", "progress", Some("Reading logs"), 2));
        assert!(act(&store, item, "a", "claim", None, 100));
        assert_eq!(visible(&store, 900).len(), 1);
        assert!(!act(&store, item, "a", "check", None, 900));
        send(&store, run(2, 2, "completed", Some("failure")));
        assert_eq!(visible(&store, 1), [json!([102, 2])]);
        assert!(!act(&store, item, "a", "check", None, 2));
        let next = ready(store.agent_inbox(time(2))).unwrap()[0]["item"]
            .as_i64()
            .unwrap();
        assert_ne!(next, item);
        assert!(act(&store, next, "b", "claim", None, 2));
        check(&store, 3, Some(json!([run(2, 3, "in_progress", None)])));
        assert!(act(
            &store,
            next,
            "b",
            "escalated",
            Some("Needs approval"),
            4
        ));
        assert_eq!(visible(&store, 4).len(), 1);
        assert_eq!(
            ready(store.workflow_status(time(4))).unwrap().unwrap()[0]["note"],
            "Needs approval"
        );
    }

    fn mark(store: &Store, path: &str, seen: Option<i64>, undo: bool) -> Done {
        let request = guichet_core::DoneRequest {
            link: format!("https://github.com/Example/widget/actions/runs/{path}"),
            seen: seen.map(time),
            undo,
        };
        let github = Lookups::new(Pages::default(), None, time(0));
        ready(crate::work::done(&github, store, &request, time(1))).unwrap()
    }

    #[test]
    fn done_covers_one_failed_attempt() {
        let store = failed();
        let ask = |path: &str, seen, undo| mark(&store, path, seen, undo);
        let listed = |second| ready(store.workflow_status(time(second))).unwrap().unwrap();
        let shown = |second| {
            ready(store.workflow_failures(time(second)))
                .unwrap()
                .unwrap()
        };
        let off = |attempt| Done::FailureDone {
            name: "Workflow 5".into(),
            attempt,
            since: time(0),
        };
        let other = |attempt| Done::OtherFailure {
            name: "Workflow 5".into(),
            attempt,
            since: time(0),
        };
        assert_eq!(ask("999", None, false), Done::NotWaiting);
        assert_eq!(ask("102/attempts/2", None, false), other(1));
        assert_eq!(ask("102", Some(-1), false), other(1));
        assert_eq!(ask("102", None, true), Done::NotDone);
        assert_eq!(shown(1).len(), 1);

        assert_eq!(ask("102/attempts/1", Some(0), false), off(1));
        assert_eq!(ask("102/attempts/1", None, false), Done::NotWaiting);
        assert!(shown(1).is_empty());
        // For Undo, as long as what waits.
        assert_eq!(listed(600).len(), 1);
        assert!(listed(601).is_empty());
        assert_eq!(ask("102/attempts/2", None, true), Done::NotDone);
        assert_eq!(ask("102/attempts/1", None, true), Done::Undone);
        assert_eq!(shown(1).len(), 1);

        // The next attempt is another failure, and so is the next run.
        assert_eq!(ask("102", None, false), off(1));
        send(&store, run(2, 2, "completed", Some("failure")));
        assert_eq!(visible(&store, 1), [json!([102, 2])]);
        assert_eq!(ask("102/attempts/1", None, true), Done::NotDone);
        assert_eq!(ask("102/attempts/1", None, false), other(2));
        assert_eq!(ask("102", None, false), off(2));
        send(&store, run(3, 1, "completed", Some("failure")));
        assert_eq!(visible(&store, 1), [json!([103, 1])]);
        assert_eq!(ask("102", None, true), Done::NotDone);
        // Nothing is left to bring back after a success.
        assert_eq!(ask("103", None, false), off(1));
        send(&store, run(3, 2, "completed", Some("success")));
        assert_eq!(ask("103", None, true), Done::NotDone);
        assert!(listed(1).is_empty());
    }

    #[test]
    fn done_withdraws_the_investigation_until_undo() {
        let store = failed();
        let done = || {
            matches!(
                mark(&store, "102/attempts/1", None, false),
                Done::FailureDone { .. }
            )
        };
        let undone = || mark(&store, "102/attempts/1", None, true) == Done::Undone;
        let offered = || ready(store.agent_inbox(time(1))).unwrap().len();
        let item = ready(store.agent_inbox(time(0))).unwrap()[0]["item"]
            .as_i64()
            .unwrap();
        assert!(done());
        assert!(!done());
        assert_eq!(offered(), 0);
        assert!(!act(&store, item, "a", "claim", None, 1));
        assert!(undone());
        assert!(!undone());
        assert_eq!(offered(), 1);

        assert!(act(&store, item, "a", "claim", None, 1));
        assert!(done());
        for (action, note) in [
            ("claim", None),
            ("check", None),
            ("progress", Some("Reading logs")),
            ("escalated", Some("Needs approval")),
            ("recovery", Some("103/1")),
        ] {
            assert!(!act(&store, item, "a", action, note, 3), "{action}");
        }
        // The claim goes on after Undo, until its old deadline.
        assert!(undone());
        assert!(act(&store, item, "a", "check", None, 4));
        assert!(!act(&store, item, "a", "check", None, 901));
        // A successful retry still resolves the incident.
        assert!(done());
        send(&store, run(2, 2, "completed", Some("success")));
        assert_eq!(
            ready(store.incident_history(100)).unwrap()[0]["state"],
            "resolved"
        );
    }

    fn dispatch() -> Value {
        let mut other = run(3, 1, "in_progress", None);
        other["event"] = json!("workflow_dispatch");
        other["workflow_id"] = json!(6);
        other
    }

    fn lookup(store: &Store, second: i64, other: Value) {
        let pages = Pages::default();
        pages.set("repos/example/widget/actions/runs/103", other);
        let github = Lookups::new(Pages::default(), Some(pages), time(second));
        ready(refresh(&github, store, || time(second))).unwrap();
    }

    #[test]
    fn cross_workflow_requires_a_link_and_success_never_clears_the_source() {
        let store = failed();
        lookup(&store, 0, dispatch());
        assert_eq!(visible(&store, 0).len(), 1);
        let item = claim(&store);
        assert!(!act(&store, item, "b", "recovery", Some("103/1"), 1));
        assert!(act(&store, item, "a", "recovery", Some("103/1"), 1));
        lookup(&store, 300, dispatch());
        assert!(visible(&store, 300).is_empty());
        assert_eq!(visible(&store, 900).len(), 1);
        let mut done = dispatch();
        done["status"] = json!("completed");
        done["conclusion"] = json!("success");
        lookup(&store, 901, done);
        assert_eq!(visible(&store, 901), [json!([102, 1])]);
        send(&store, run(2, 2, "completed", Some("success")));
        assert!(visible(&store, 902).is_empty());
    }

    #[test]
    fn the_last_request_cannot_displace_a_retry_check() {
        let store = failed();
        let item = claim(&store);
        assert!(act(&store, item, "a", "recovery", Some("103/1"), 1));
        let due = ready(store.due_workflows(time(2))).unwrap().pop().unwrap();
        ready(store.checked_workflow(&due, time(2), true, None)).unwrap();
        for id in 6..10 {
            let mut other = run(id, 1, "completed", Some("failure"));
            other["workflow_id"] = json!(id);
            send(&store, other);
        }
        check(&store, 302, None);
        let due = ready(store.due_workflows(time(303))).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].run, 102);
        assert_eq!(visible(&store, 303).len(), 4);
        lookup(&store, 303, dispatch());
        assert!(ready(store.due_workflows(time(304))).unwrap().is_empty());
    }

    #[test]
    fn a_transient_lookup_error_shows_the_failure_but_rechecks_the_link() {
        let store = failed();
        let item = claim(&store);
        assert!(act(&store, item, "a", "recovery", Some("103/1"), 1));
        lookup(&store, 2, dispatch());
        assert!(visible(&store, 2).is_empty());
        let stale = ready(store.due_workflows(time(302)))
            .unwrap()
            .pop()
            .unwrap();
        check(&store, 302, None);
        ready(store.verify_recovery(&stale, time(301), Some(true))).unwrap();
        assert_eq!(visible(&store, 302).len(), 1);
        lookup(&store, 602, dispatch());
        ready(store.verify_recovery(&stale, time(601), None)).unwrap();
        assert!(visible(&store, 602).is_empty());
        let mut fresh = dispatch();
        fresh["updated_at"] = json!(time(1799));
        lookup(&store, 1799, fresh);
        assert_eq!(
            ready(store.workflow_failures(time(1801)))
                .unwrap()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn unrelated_or_stalled_recovery_and_terminal_events_cannot_hide_work() {
        for (path, value) in [
            ("/repository/id", json!(2)),
            ("/head_branch", json!("dev")),
            ("/run_attempt", json!(2)),
            ("/id", json!(104)),
            ("/status", json!("waiting")),
            ("/updated_at", json!(time(-1800))),
        ] {
            let store = failed();
            let item = claim(&store);
            assert!(act(&store, item, "a", "recovery", Some("103/1"), 1));
            let mut other = dispatch();
            *other.pointer_mut(path).unwrap() = value;
            lookup(&store, 2, other);
            assert_eq!(visible(&store, 2).len(), 1, "{path}");
        }
        let store = failed();
        let item = claim(&store);
        assert!(act(&store, item, "a", "recovery", Some("103/1"), 1));
        lookup(&store, 2, dispatch());
        let stale = ready(store.due_workflows(time(302)))
            .unwrap()
            .pop()
            .unwrap();
        let mut done = dispatch();
        done["status"] = json!("completed");
        done["conclusion"] = json!("cancelled");
        send(&store, done);
        ready(store.verify_recovery(&stale, time(302), Some(true))).unwrap();
        assert_eq!(visible(&store, 303).len(), 1);
    }
}
