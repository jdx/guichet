use serde_json::{Value, json};
use std::collections::BTreeMap;

fn percentiles(mut times: Vec<i64>) -> Value {
    times.sort_unstable();
    if times.is_empty() {
        return Value::Null;
    }
    let n = times.len();
    json!({"samples":n,"p50":times[(n-1)/2],"p95":times[(95*n-1)/100]})
}
pub fn groups(jobs: &Value) -> Value {
    let mut groups = BTreeMap::<String, Vec<&Value>>::new();
    for job in jobs.as_array().into_iter().flatten() {
        groups
            .entry(json!([job["repo"], job["profile"], job["workload"]]).to_string())
            .or_default()
            .push(job);
    }
    let summaries = groups.values().map(|rows| {
        let first = rows[0];
        let metric = |key: &str| percentiles(rows.iter().filter_map(|j| j[key].as_i64()).collect());
        let cancelled = |assigned: bool| {
            rows.iter()
                .filter(|j| j["assigned"] == assigned && j["conclusion"] == "cancelled")
                .count()
        };
        json!({
            "repo": first["repo"], "profile": first["profile"], "workload": first["workload"],
            "total": rows.len(), "queue": metric("queue"), "execution": metric("execution"),
            "cancelled_before_assignment": cancelled(false),
            "cancelled_after_assignment": cancelled(true)
        })
    });
    Value::Array(summaries.collect())
}

#[test]
fn cancelled_jobs_do_not_lower_queue_times() {
    let report = groups(
        &json!([{"assigned":false,"conclusion":"cancelled"},{"assigned":true,"queue":12,"execution":9},{"assigned":true,"queue":50,"execution":2}]),
    );
    assert_eq!(report[0]["queue"], json!({"samples":2,"p50":12,"p95":50}));
    assert_eq!(report[0]["cancelled_before_assignment"], 1);
}
