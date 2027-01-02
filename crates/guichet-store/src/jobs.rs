use crate::{Store, database::sql};
use jdx_err::Result;
use jiff::Timestamp;
use serde_json::Value;

impl Store {
    pub async fn sample_job(
        &self,
        repository: u64,
        job: u64,
        finished: Timestamp,
        sample: &Value,
    ) -> Result<()> {
        self.db
            .batch(&[
                sql!(
                    "INSERT INTO job_samples VALUES(?1,?2,?3,?4) ON CONFLICT DO NOTHING",
                    repository,
                    job,
                    finished.as_second(),
                    sample.to_string()
                ),
                Self::leaves_queue(repository, job),
                Self::has_jobs(repository, finished),
                Self::has_begun(
                    repository,
                    sample["run"].as_u64(),
                    sample["attempt"].as_u64(),
                ),
            ])
            .await?;
        Ok(())
    }

    pub async fn jobs(&self, now: Timestamp) -> Result<Value> {
        let mut rows = self
            .db
            .batch(&[sql!(
                "SELECT sample FROM job_samples WHERE finished>=?1
             ORDER BY finished DESC,rowid DESC LIMIT 1001",
                now.as_second() - 604800
            )])
            .await?
            .remove(0);
        let truncated = rows.len() > 1000;
        rows.truncate(1000);
        let jobs = rows
            .iter()
            .map(|row| {
                serde_json::from_value::<String>(row["sample"].clone())
                    .and_then(|s| serde_json::from_str::<Value>(&s))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(serde_json::json!({"jobs":jobs,"truncated":truncated}))
    }
}
