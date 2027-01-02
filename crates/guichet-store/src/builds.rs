//! A build can arrive already finished. A retry never refreshes a stale reporter.
use crate::{Store, database::sql};
use jdx_err::Result;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Deserialize, Serialize)]
pub struct Build {
    pub id: String,
    pub seq: u32,
    pub repo: String,
    pub task: String,
    pub state: String,
    #[serde(flatten)]
    pub details: serde_json::Map<String, Value>,
}

impl Store {
    pub async fn record_build(
        &self,
        provider: &str,
        build: &Build,
        now: Timestamp,
    ) -> Result<bool> {
        let report = serde_json::to_string(build)?;
        let rows = self
            .db
            .batch(&[
                sql!(
                    "INSERT INTO builds(provider,id,repo,task,seq,state,first_seen,updated,report)
                  VALUES(?1,?2,?3,?4,?5,?6,?7,?7,?8)
                  ON CONFLICT(provider,id) DO UPDATE SET seq=excluded.seq,state=excluded.state,
                    updated=excluded.updated,report=excluded.report
                  WHERE builds.seq<excluded.seq AND builds.state IN ('queued','running')
                    AND builds.repo=excluded.repo AND builds.task=excluded.task",
                    provider,
                    build.id,
                    build.repo,
                    build.task,
                    build.seq,
                    build.state,
                    now.as_second(),
                    report
                ),
                sql!(
                    "SELECT 1 FROM builds WHERE provider=?1 AND id=?2 AND report=?3",
                    provider,
                    build.id,
                    report
                ),
            ])
            .await?;
        Ok(!rows[1].is_empty())
    }

    pub async fn builds(&self, now: Timestamp) -> Result<Value> {
        let mut rows = self
            .db
            .batch(&[sql!(
                "SELECT provider,first_seen,updated,report FROM builds
             ORDER BY updated DESC,provider,id LIMIT 101"
            )])
            .await?
            .remove(0);
        let truncated = rows.len() > 100;
        rows.truncate(100);
        for row in &mut rows {
            let report: Build =
                serde_json::from_value::<String>(row.remove("report").unwrap_or_default())
                    .and_then(|s| serde_json::from_str(&s))?;
            let stale = matches!(report.state.as_str(), "queued" | "running")
                && row["updated"].as_i64().unwrap_or_default() <= now.as_second() - 120;
            row.insert("stale".into(), json!(stale));
            row.insert("build".into(), json!(report));
        }
        Ok(json!({"rows":rows,"truncated":truncated}))
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ready;

    #[test]
    fn ordered_snapshots_and_terminal_attempts() {
        let store = Store::in_memory().unwrap();
        let at = |t| Timestamp::from_second(t).unwrap();
        let send = |provider, seq, state, task, t| {
            let build = serde_json::from_value(json!({
                "id":"run-1","seq":seq,"state":state,"repo":"example/widget","task":task
            }))
            .unwrap();
            ready(store.record_build(provider, &build, at(t))).unwrap()
        };
        assert!(send("ci", 2, "running", "test", 10));
        assert!(send("ci", 2, "running", "test", 30));
        assert!(!send("ci", 2, "failed", "test", 35));
        assert!(!send("ci", 1, "queued", "test", 40));
        assert!(!send("ci", 3, "failed", "lint", 50));
        assert!(send("other", 1, "cancelled", "test", 60));
        let rows = ready(store.builds(at(130))).unwrap();
        assert_eq!(rows["rows"][0]["provider"], "other");
        assert_eq!(rows["rows"][1]["stale"], true);
        assert!(send("ci", 4, "succeeded", "test", 140));
        assert!(send("ci", 4, "succeeded", "test", 150));
        assert!(!send("ci", 5, "running", "test", 160));
        let rows = ready(store.builds(at(300))).unwrap();
        assert_eq!(rows["rows"][0]["first_seen"], 10);
        assert_eq!(rows["rows"][0]["updated"], 140);
        assert_eq!(rows["rows"][0]["stale"], false);
    }
}
