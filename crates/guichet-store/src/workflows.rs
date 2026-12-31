//! Completed workflows on main, observed through signed GitHub events.
use crate::{Row, Store, database::sql};
use jdx_err::Result;
use jiff::Timestamp;

pub struct Completion {
    pub repo: String,
    pub repository_id: u64,
    pub workflow: u64,
    pub number: u64,
    pub run: u64,
    pub attempt: u64,
    pub updated: Timestamp,
    pub name: String,
    pub failed: bool,
}

impl Store {
    pub async fn workflow_completed(&self, run: &Completion) -> Result<()> {
        self.db.batch(&[sql!(
            "INSERT INTO workflow_results(repo,workflow,number,run,attempt,updated,name,failed)
             SELECT repo,?3,?4,?5,?6,?7,?8,?9 FROM feed_repositories WHERE repo=?1 AND github_id=?2
             ON CONFLICT(repo,workflow) DO UPDATE SET
               number=excluded.number, run=excluded.run, attempt=excluded.attempt, updated=excluded.updated,
               name=excluded.name, failed=excluded.failed
             WHERE (excluded.number,excluded.attempt) > (workflow_results.number,workflow_results.attempt)",
            run.repo,run.repository_id,run.workflow,run.number,run.run,run.attempt,run.updated.as_second(),run.name,i64::from(run.failed)
        )]).await?;
        Ok(())
    }

    pub async fn workflow_failures(&self, now: Timestamp) -> Result<Vec<Row>> {
        let mut rows = self
            .db
            .batch(&[sql!(
                "SELECT repo,name,run,attempt,updated FROM workflow_results
             WHERE failed=1 AND updated>=?1
             AND EXISTS(SELECT 1 FROM feed_catalog WHERE checked>=?2 AND dirty IS NULL)
             ORDER BY updated DESC,run DESC",
                now.as_second() - 7 * 86400,
                now.as_millisecond() - 86400000
            )])
            .await?;
        Ok(rows.remove(0))
    }
}
