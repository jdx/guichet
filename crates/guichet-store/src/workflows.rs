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

    /// None when recent failures cannot safely be shown until the next catalog refresh.
    pub async fn workflow_failures(&self, now: Timestamp) -> Result<Option<Vec<Row>>> {
        let since = now.as_second() - 7 * 86400;
        let fresh = now.as_millisecond() - 86_400_000;
        let mut rows=self.db.batch(&[
            sql!("SELECT 1 FROM feed_catalog WHERE (checked IS NULL OR checked<?2 OR dirty IS NOT NULL)
                  AND EXISTS(SELECT 1 FROM workflow_results WHERE failed=1 AND updated>=?1)",since,fresh),
            sql!("SELECT repo,name,run,attempt,updated FROM workflow_results
                  WHERE failed=1 AND updated>=?1
                  AND EXISTS(SELECT 1 FROM feed_catalog WHERE checked>=?2 AND dirty IS NULL)
                  ORDER BY updated DESC,run DESC",since,fresh)
        ]).await?;
        Ok(if rows[0].is_empty() { rows.pop() } else { None })
    }
}
