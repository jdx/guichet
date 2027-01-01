use super::{Repository, Store, Timestamp};
use jdx_err::Result;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
struct Delivery {
    action: String,
    repository: Repository,
    workflow_job: serde_json::Value,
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
fn parse(body: &str) -> Result<Option<(Repository, Job)>> {
    let event: Delivery = serde_json::from_str(body)?;
    if event.repository.private || event.action != "completed" {
        return Ok(None);
    }
    Ok(Some((
        event.repository,
        serde_json::from_value(event.workflow_job)?,
    )))
}

pub(super) async fn take(store: &Store, body: &str, now: Timestamp) -> Result<bool> {
    let parsed = parse(body);
    store
        .event("workflow_job", parsed.as_ref().ok().map(|_| &[][..]), now)
        .await?;
    if let Some((repo, mut j)) = parsed? {
        let finished = j.completed_at.as_second();
        if !(now.as_second() - 604800..=now.as_second() + 300).contains(&finished) {
            return Ok(false);
        }
        let assigned = j.runner_id.unwrap_or_default() > 0;
        let created = j.created_at.as_second();
        let start = j
            .started_at
            .map(|s| s.as_second())
            .filter(|s| assigned && (created..=finished).contains(s));
        j.labels.sort_unstable();
        let short = |s: &str| s.chars().take(100).collect::<String>();
        let profile = j
            .labels
            .iter()
            .take(8)
            .map(|s| short(s))
            .collect::<Vec<_>>();
        let sample = json!({
            "repo": repo.full_name, "job": j.id, "run": j.run_id, "attempt": j.run_attempt,
            "workload": [j.workflow_name.as_deref().map(short), short(&j.name)],
            "profile": profile, "created": created, "assigned": assigned,
            "start": start, "finished": finished, "queue": start.map(|s| s-created),
            "execution": start.map(|s| finished-s), "conclusion": j.conclusion
        });
        store
            .sample_job(repo.id, j.id, j.completed_at, &sample)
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
