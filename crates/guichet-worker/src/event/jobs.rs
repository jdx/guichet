use super::{Repository, Store, Timestamp};
use guichet_core::visible_line;
use guichet_store::queues::{EndedJob, JobDetails, JobState, LiveJob};
use jdx_err::Result;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Delivery {
    action: String,
    repository: Repository,
    workflow_job: Value,
}

#[derive(Deserialize)]
struct Job {
    id: u64,
    run_id: u64,
    run_attempt: Option<u64>,
    name: String,
    workflow_name: Option<String>,
    labels: Vec<String>,
    created_at: Timestamp,
    started_at: Option<Timestamp>,
    completed_at: Timestamp,
    runner_id: Option<u64>,
    conclusion: String,
}

impl Job {
    /// What is kept of it.
    fn sample(&self, repo: &str) -> Value {
        let assigned = self.runner_id.unwrap_or_default() > 0;
        let created = self.created_at.as_second();
        let finished = self.completed_at.as_second();
        let start = self
            .started_at
            .map(|s| s.as_second())
            .filter(|s| assigned && (created..=finished).contains(s));
        let mut labels: Vec<_> = self.labels.iter().collect();
        labels.sort_by_key(|label| label.to_lowercase());
        let short = |s: &str| s.chars().take(100).collect::<String>();
        let profile: Vec<_> = labels.iter().take(8).map(|s| short(s)).collect();
        json!({
            "repo": repo, "job": self.id, "run": self.run_id, "attempt": self.run_attempt,
            "workload": [self.workflow_name.as_deref().map(short), short(&self.name)],
            "profile": profile, "created": created, "assigned": assigned,
            "start": start, "finished": finished, "queue": start.map(|s| s-created),
            "execution": start.map(|s| finished-s), "conclusion": self.conclusion
        })
    }
}

/// What GitHub lists as a job that has ended. `None` if it hasn't.
pub(crate) fn ended(job: &Value) -> Option<EndedJob> {
    if job["status"] != "completed" {
        return None;
    }
    // Only the link has the repository's name as its owner writes it, as events do.
    let link = job["html_url"].as_str()?;
    let path = link.strip_prefix("https://github.com/")?;
    let (repo, _) = path.split_once("/actions/")?;
    let job = Job::deserialize(job).ok()?;
    Some(EndedJob {
        job: job.id,
        finished: job.completed_at.as_second(),
        sample: job.sample(repo).to_string(),
    })
}

/// One that hasn't ended.
#[derive(Deserialize)]
pub(crate) struct Unfinished {
    pub id: u64,
    run_id: u64,
    run_attempt: Option<u64>,
    status: String,
    #[serde(default)]
    name: String,
    workflow_name: Option<String>,
    head_branch: Option<String>,
    #[serde(default)]
    labels: Vec<String>,
    created_at: Timestamp,
    started_at: Option<Timestamp>,
}

impl Unfinished {
    /// `None` if it has ended, or waits for something other than a runner.
    pub fn live(mut self) -> Option<LiveJob> {
        let state = JobState::of(&self.status)?;
        // The same eight as in the sample that is saved when it ends.
        self.labels.sort_by_key(|label| label.to_lowercase());
        let short = |text: &str| -> String { visible_line(text).chars().take(100).collect() };
        Some(LiveJob {
            job: self.id,
            run: self.run_id,
            attempt: self.run_attempt,
            state,
            created: self.created_at,
            // GitHub gives a time for jobs that still wait too.
            started: self.started_at.filter(|_| state == JobState::Running),
            details: JobDetails {
                workflow: self.workflow_name.as_deref().map(short),
                name: short(&self.name),
                branch: self.head_branch.as_deref().map(short),
                labels: self
                    .labels
                    .iter()
                    .take(8)
                    .map(|label| short(label))
                    .collect(),
            },
        })
    }
}

enum Parsed {
    Private,
    Ended(Repository, Job),
    Unfinished(Repository, Unfinished),
}

fn parse(body: &str) -> Result<Parsed> {
    let event: Delivery = serde_json::from_str(body)?;
    let job = event.workflow_job;
    Ok(if event.repository.private {
        Parsed::Private
    } else if event.action == "completed" {
        Parsed::Ended(event.repository, serde_json::from_value(job)?)
    } else {
        Parsed::Unfinished(event.repository, serde_json::from_value(job)?)
    })
}

pub(super) async fn take(store: &Store, body: &str, now: Timestamp) -> Result<bool> {
    let parsed = parse(body);
    store
        .event("workflow_job", parsed.as_ref().ok().map(|_| &[][..]), now)
        .await?;
    let parsed = match parsed? {
        Parsed::Private => None,
        Parsed::Ended(repo, job) => Some((repo, job)),
        Parsed::Unfinished(repo, job) => {
            let id = job.id;
            match job.live() {
                Some(job) => store.queue_job(repo.id, job, now).await?,
                None => store.unqueue_job(repo.id, id, now).await?,
            }
            None
        }
    };
    if let Some((repo, j)) = parsed {
        let finished = j.completed_at.as_second();
        if !(now.as_second() - 604800..=now.as_second() + 300).contains(&finished) {
            store.unqueue_job(repo.id, j.id, now).await?;
            return Ok(false);
        }
        store
            .sample_job(repo.id, j.id, j.completed_at, &j.sample(&repo.full_name))
            .await?;
    }
    Ok(false)
}

#[test]
fn retries_private_and_unassigned() {
    use guichet_store::ready;
    let db = Store::in_memory().unwrap();
    let now = Timestamp::now();
    let mut event = json!({"action":"completed","repository":{"id":1,"full_name":"example/widget","private":true},"workflow_job":{"id":1,"run_id":2,"name":"test","labels":["large"],"created_at":now,"started_at":now,"completed_at":now,"conclusion":"cancelled"}});
    for private in [true, false, false] {
        event["repository"]["private"] = json!(private);
        ready(take(&db, &event.to_string(), now)).unwrap();
        let rows = ready(db.jobs(now)).unwrap();
        assert_eq!(
            rows["jobs"].as_array().unwrap().len(),
            usize::from(!private)
        );
        if !private {
            assert_eq!(rows["jobs"][0]["assigned"], false);
            assert!(rows["jobs"][0]["queue"].is_null());
        }
    }
}

#[test]
fn a_job_is_in_the_queue_until_it_ends() {
    use guichet_store::ready;
    let db = Store::in_memory().unwrap();
    let now = Timestamp::now();
    ready(db.catalog(&[("example/widget".into(), 1)], now)).unwrap();
    let send = |action: &str, status: &str, private: bool| {
        let event = json!({"action":action,"repository":{"id":1,"full_name":"example/widget","private":private},
            "workflow_job":{"id":1,"run_id":2,"name":"test","labels":["large"],"status":status,"head_branch":"main",
            "created_at":now,"started_at":now,"completed_at":(action == "completed").then_some(now),"conclusion":"success"}});
        ready(take(&db, &event.to_string(), now)).unwrap();
        let found = ready(db.queues(now)).unwrap();
        assert!(found.events);
        let at = found
            .runners
            .first()
            .map(|r| (r.waiting.len(), r.running.len()));
        at.unwrap_or_default()
    };
    assert_eq!(send("queued", "queued", true), (0, 0));
    assert_eq!(send("queued", "queued", false), (1, 0));
    // It waits for an approval, which the page shows elsewhere.
    assert_eq!(send("waiting", "waiting", false), (0, 0));
    assert_eq!(send("queued", "queued", false), (1, 0));
    assert_eq!(send("in_progress", "in_progress", false), (0, 1));
    // This one is late.
    assert_eq!(send("waiting", "waiting", false), (0, 1));
    assert_eq!(send("completed", "completed", false), (0, 0));
    assert_eq!(send("in_progress", "in_progress", false), (0, 0));
}
