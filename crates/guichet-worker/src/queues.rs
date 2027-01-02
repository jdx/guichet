//! Compare the CI queues with GitHub. Events keep them current, but one can get lost. Only
//! repositories that had a job lately are read, because an app can see a thousand others.

use crate::budget::Lookups;
use crate::event::jobs::{Unfinished, ended};
use crate::look::read;
use crate::work::follow;
use guichet_core::visible_line;
use guichet_github::GitHub;
use guichet_store::Store;
use guichet_store::queues::{HeldRun, QueueCheck};
use jdx_err::{Result, WrapErr};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;
use std::cell::Cell;
use std::collections::HashSet;

/// So many requests may one pass make.
const MOST_REQUESTS: usize = 40;
/// In one repository, so that the others have a turn too.
const MOST_RUNS: usize = 30;
/// Of a hundred jobs each.
const MOST_PAGES: usize = 3;

#[derive(Deserialize)]
struct Runs {
    total_count: usize,
    workflow_runs: Vec<Run>,
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    run_attempt: Option<u64>,
    name: Option<String>,
    head_branch: Option<String>,
    created_at: Timestamp,
}

#[derive(Deserialize)]
struct Jobs {
    total_count: usize,
    jobs: Vec<Value>,
}

/// What the check of one repository has used.
struct Budget<F> {
    asked: Cell<usize>,
    may_ask: F,
}

impl<F: Fn(usize) -> bool> Budget<F> {
    fn may_ask(&self) -> bool {
        (self.may_ask)(self.asked.get())
    }

    fn asked(&self) {
        self.asked.set(self.asked.get() + 1);
    }
}

/// Check the repositories that are due. What can't be read is saved, for the page to say so.
pub async fn refresh(
    github: &Lookups<impl GitHub>,
    store: &Store,
    clock: impl Fn() -> Timestamp,
) -> Result<()> {
    if !github.has_app() {
        return Ok(());
    }
    store.refresh_usual_waits(clock()).await?;
    let mut left = MOST_REQUESTS;
    for due in store.due_queues(clock()).await? {
        // The lists of runs take three.
        if left < 4 || github.is_spent(clock()) {
            break;
        }
        let started = clock();
        let known = store.queued_runs(due.repository).await?;
        let mut found = QueueCheck::default();
        let may_ask = |asked: usize| asked < left && !github.is_spent(clock());
        let budget = Budget {
            asked: Cell::new(0),
            may_ask,
        };
        let looked = look(github, &due.repo, known, &budget, &mut found).await;
        left = left.saturating_sub(budget.asked.get());
        if let Err(err) = looked {
            found.error = Some(format!("{err:#}"));
        }
        store.checked_queue(due.repository, &found, started).await?;
    }
    store.refresh_queue_charts(clock()).await
}

async fn look(
    github: &impl GitHub,
    repo: &str,
    known: Vec<u64>,
    budget: &Budget<impl Fn(usize) -> bool>,
    found: &mut QueueCheck,
) -> Result<()> {
    let mut incomplete = false;
    let mut listed = Vec::new();
    for status in ["pending", "queued", "in_progress"] {
        budget.asked();
        let path = format!("repos/{repo}/actions/runs?status={status}&per_page=100");
        let page: Runs = read(&follow(github, &path, None).await?)?;
        incomplete |= page.total_count > page.workflow_runs.len();
        if status == "pending" {
            let short =
                |text: &String| -> String { visible_line(text).chars().take(100).collect() };
            let held = page.workflow_runs.iter().map(|run| HeldRun {
                run: run.id,
                attempt: run.run_attempt.unwrap_or(1),
                workflow: run.name.as_ref().map(short),
                branch: run.head_branch.as_ref().map(short),
                created: run.created_at.as_second(),
            });
            found.held = Some(held.collect());
        } else {
            listed.extend(page.workflow_runs.iter().map(|run| run.id));
        }
    }
    // One that isn't listed has probably ended, but it can also change its status between two
    // lists. Only its own jobs tell.
    let mut seen: HashSet<u64> = known.iter().copied().collect();
    let new: Vec<u64> = listed.into_iter().filter(|run| seen.insert(*run)).collect();
    let runs = new.iter().map(|run| (*run, true));
    // Events cover those that are known already, so they can wait for the next check.
    let runs = runs.chain(known.iter().map(|run| (*run, false)));
    incomplete |= new.len() > MOST_RUNS;
    for (run, is_new) in runs.take(MOST_RUNS) {
        if !budget.may_ask() {
            incomplete |= is_new;
        } else if jobs(github, repo, run, budget, found).await? {
            found.read.push(run);
        } else {
            incomplete = true;
        }
    }
    if incomplete {
        found.error = Some("there is more than guichet reads at once".into());
    }
    Ok(())
}

/// Returns whether all of them were read.
async fn jobs(
    github: &impl GitHub,
    repo: &str,
    run: u64,
    budget: &Budget<impl Fn(usize) -> bool>,
    found: &mut QueueCheck,
) -> Result<bool> {
    let mut count = 0;
    for page in 1..=MOST_PAGES {
        if !budget.may_ask() {
            return Ok(false);
        }
        budget.asked();
        let path = format!("repos/{repo}/actions/runs/{run}/jobs?per_page=100&page={page}");
        let response = follow(github, &path, None).await?;
        // Someone deleted the run.
        if response.status == 404 {
            return Ok(true);
        }
        let Jobs { total_count, jobs } = read(&response)?;
        count += jobs.len();
        let is_last = jobs.is_empty();
        for job in jobs {
            found.ended.extend(ended(&job));
            let job = serde_json::from_value::<Unfinished>(job);
            let job = job.wrap_err("GitHub's answer is unreadable")?;
            found.jobs.extend(job.live());
        }
        if count >= total_count || is_last {
            return Ok(count >= total_count);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploys::tests::Pages;
    use guichet_store::ready;
    use serde_json::json;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + second).unwrap()
    }

    fn list(github: &Pages, status: &str, runs: &[u64]) {
        let runs: Vec<_> = runs
            .iter()
            .map(|id| json!({"id": id, "name": "CI", "head_branch": "main", "created_at": at(0)}))
            .collect();
        github.set(
            &format!("repos/example/widget/actions/runs?status={status}&per_page=100"),
            json!({"total_count": runs.len(), "workflow_runs": runs}),
        );
    }

    fn jobs_of(github: &Pages, run: u64, jobs: &[(u64, &str)]) {
        let jobs: Vec<Value> = jobs
            .iter()
            .map(|(id, status)| {
                json!({"id": id, "run_id": run, "status": status, "name": "test",
                    "labels": ["large"], "created_at": at(0), "started_at": at(1), "runner_id": 4,
                    "completed_at": (*status == "completed").then(|| at(3)), "conclusion": "success",
                    "html_url": format!("https://github.com/Example/widget/actions/runs/{run}/job/{id}")})
            })
            .collect();
        github.set(
            &format!("repos/example/widget/actions/runs/{run}/jobs?per_page=100&page=1"),
            json!({"total_count": jobs.len(), "jobs": jobs}),
        );
    }

    fn check(github: Pages, store: &Store, second: i64) {
        let github = Lookups::new(Pages::default(), Some(github), at(second));
        ready(refresh(&github, store, || at(second))).unwrap();
    }

    #[test]
    fn a_check_finds_what_the_events_missed() {
        let store = Store::in_memory().unwrap();
        ready(store.catalog(&[("example/widget".into(), 1)], at(0))).unwrap();
        let sample = json!({"profile": ["small"], "created": at(0).as_second(), "assigned": false});
        ready(store.sample_job(1, 1, at(0), &sample)).unwrap();
        let github = Pages::default();
        list(&github, "pending", &[5]);
        list(&github, "queued", &[6]);
        list(&github, "in_progress", &[7]);
        jobs_of(&github, 6, &[(60, "queued")]);
        jobs_of(
            &github,
            7,
            &[(70, "completed"), (71, "in_progress"), (72, "waiting")],
        );
        check(github, &store, 10);
        let found = ready(store.queues(at(11))).unwrap();
        assert_eq!((found.behind, found.problems.len()), (0, 0));
        assert_eq!(
            found.held[0].url,
            "https://github.com/example/widget/actions/runs/5"
        );
        let [runner] = &found.runners[..] else {
            panic!("{found:?}");
        };
        assert_eq!((runner.waiting.len(), runner.running.len()), (1, 1));
        assert_eq!(runner.running[0].since, at(1).as_second());

        // Run 6 isn't listed for a moment but still waits. Run 7 was deleted.
        let github = Pages::default();
        for status in ["pending", "queued", "in_progress"] {
            list(&github, status, &[]);
        }
        jobs_of(&github, 6, &[(60, "queued")]);
        check(github, &store, 400);
        let found = ready(store.queues(at(401))).unwrap();
        assert!(found.held.is_empty());
        assert_eq!(found.runners[0].waiting.len(), 1);
        assert!(found.runners[0].running.is_empty());

        // The event about the end of job 60 got lost.
        let github = Pages::default();
        for status in ["pending", "queued", "in_progress"] {
            list(&github, status, &[]);
        }
        jobs_of(&github, 6, &[(60, "completed")]);
        check(github, &store, 800);
        assert!(ready(store.queues(at(801))).unwrap().runners.is_empty());
        let samples = ready(store.jobs(at(801))).unwrap();
        let sample = &samples["jobs"][0];
        assert_eq!(
            (&sample["repo"], &sample["queue"]),
            (&json!("Example/widget"), &json!(1))
        );
    }

    #[test]
    fn what_cannot_be_read_is_named_and_stays() {
        let store = Store::in_memory().unwrap();
        ready(store.catalog(&[("example/widget".into(), 1)], at(0))).unwrap();
        let sample = json!({"profile": ["small"], "created": at(0).as_second(), "assigned": false});
        ready(store.sample_job(1, 1, at(0), &sample)).unwrap();
        check(Pages::default(), &store, 10);
        let found = ready(store.queues(at(11))).unwrap();
        assert_eq!(found.problems[0].why, "GitHub answered 404");

        let github = Pages::default();
        list(&github, "pending", &[]);
        list(&github, "in_progress", &[]);
        let many: Vec<u64> = (1..=31).collect();
        list(&github, "queued", &many);
        for run in many {
            jobs_of(&github, run, &[(run * 10, "queued")]);
        }
        check(github, &store, 1000);
        let found = ready(store.queues(at(1001))).unwrap();
        assert_eq!(found.runners[0].waiting.len(), MOST_RUNS);
        assert_eq!(found.problems.len(), 1);
    }
}
