//! Completed workflows on main, observed through signed GitHub events.
use crate::{Row, Store, database::sql};
use jdx_err::Result;
use jiff::Timestamp;

#[derive(serde::Deserialize)]
pub struct DueWorkflow {
    pub repo: String,
    pub repository_id: u64,
    pub workflow: u64,
    pub event: String,
    pub number: u64,
    pub run: u64,
    pub attempt: u64,
    pub updated: i64,
    pub name: String,
}

pub struct Completion {
    pub event: String,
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
    // Keep the pre-upgrade ordering until the old row has a known trigger.
    // Otherwise a delayed failure can undo a recovery recorded before the upgrade.
    pub async fn workflow_completed(&self, run: &Completion) -> Result<()> {
        self.db.batch(&[sql!(
            "INSERT INTO workflow_results(repo,workflow,number,run,attempt,updated,name,failed,event)
             SELECT repo,?3,?4,?5,?6,?7,?8,?9,?10 FROM feed_repositories WHERE repo=?1 AND github_id=?2
               AND NOT EXISTS(SELECT 1 FROM workflow_results WHERE repo=?1 AND workflow=?3
                 AND event='' AND (number,attempt)>(?4,?6))
             ON CONFLICT(repo,workflow,event) DO UPDATE SET
               number=excluded.number, run=excluded.run, attempt=excluded.attempt, updated=excluded.updated,
               name=excluded.name, failed=excluded.failed, checked=NULL, retry_until=NULL
             WHERE (excluded.number,excluded.attempt) > (workflow_results.number,workflow_results.attempt)",
            run.repo,run.repository_id,run.workflow,run.number,run.run,run.attempt,run.updated.as_second(),run.name,i64::from(run.failed),run.event
        ), sql!(
            "DELETE FROM workflow_results WHERE repo=?1 AND workflow=?2 AND event='' AND run=?3
             AND attempt<=?4 AND EXISTS(SELECT 1 FROM feed_repositories WHERE repo=?1 AND github_id=?5)",
            run.repo,run.workflow,run.run,run.attempt,run.repository_id
        )]).await?;
        Ok(())
    }

    pub async fn due_workflows(&self, now: Timestamp) -> Result<Vec<DueWorkflow>> {
        let rows = self
            .db
            .batch(&[sql!(
                "SELECT repo,github_id AS repository_id,workflow,event,number,run,attempt,updated,name
             FROM workflow_results JOIN feed_repositories USING(repo)
             WHERE failed=1 AND updated>=?1 AND (checked IS NULL OR checked<=?2)
               AND EXISTS(SELECT 1 FROM feed_catalog WHERE checked>=?3 AND dirty IS NULL)
             ORDER BY checked,updated LIMIT 5",
                now.as_second() - 7 * 86400,
                now.as_second() - 300,
                now.as_millisecond() - 86_400_000
            )])
            .await?;
        rows[0].iter().map(crate::parse).collect()
    }

    // Never hide a new failure that arrived while the request was in flight.
    pub async fn checked_workflow(
        &self,
        due: &DueWorkflow,
        now: Timestamp,
        active: bool,
    ) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE workflow_results SET checked=?6,retry_until=?7
             WHERE repo=?1 AND workflow=?2 AND event=?3 AND run=?4 AND attempt=?5
               AND failed=1 AND (checked IS NULL OR checked<?6)",
                due.repo,
                due.workflow,
                due.event,
                due.run,
                due.attempt,
                now.as_second(),
                active.then_some(now.as_second() + 600)
            )])
            .await?;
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
                  AND (retry_until IS NULL OR retry_until<=?3)
                  AND EXISTS(SELECT 1 FROM feed_catalog WHERE checked>=?2 AND dirty IS NULL)
                  ORDER BY updated DESC,run DESC",since,fresh,now.as_second())
        ]).await?;
        Ok(if rows[0].is_empty() { rows.pop() } else { None })
    }
}

#[cfg(all(test, feature = "sqlite"))]
#[test]
fn old_failures_keep_their_identity_until_the_trigger_is_known() {
    use crate::{Database, MIGRATIONS, Memory, ready, statements};
    let db = Memory::new(Default::default()).unwrap();
    let mut batch: Vec<_> = MIGRATIONS[..31]
        .iter()
        .flat_map(|m| statements(m))
        .collect();
    batch.extend([
        sql!("CREATE TABLE schema (version INTEGER NOT NULL) STRICT"),
        sql!("INSERT INTO schema VALUES (31)"),
        sql!("UPDATE feed_catalog SET checked=0"),
        sql!("INSERT INTO feed_repositories(repo,github_id) VALUES('example/widget',7)"),
        sql!("INSERT INTO workflow_results VALUES('example/widget',9,2,22,2,0,'Build',1)"),
    ]);
    ready(db.batch(&batch)).unwrap();
    let store = ready(Store::open(Box::new(db))).unwrap();
    let now = Timestamp::UNIX_EPOCH;
    let due = || ready(store.due_workflows(now)).unwrap();
    assert!(due()[0].event.is_empty());
    let mut result = Completion {
        repo: "example/widget".into(),
        repository_id: 7,
        workflow: 9,
        number: 2,
        run: 22,
        attempt: 1,
        updated: now,
        name: "Build".into(),
        event: "schedule".into(),
        failed: true,
    };
    ready(store.workflow_completed(&result)).unwrap();
    assert_eq!(due().len(), 1);
    assert_eq!(due()[0].attempt, 2);
    result.number = 1;
    result.run = 11;
    result.attempt = 9;
    ready(store.workflow_completed(&result)).unwrap();
    assert_eq!(due().len(), 1);
    assert_eq!(due()[0].run, 22);
    result.number = 2;
    result.run = 22;
    result.attempt = 2;
    ready(store.workflow_completed(&result)).unwrap();
    assert_eq!(due().len(), 1);
    assert_eq!(due()[0].event, "schedule");
    let old = due().pop().unwrap();
    result.attempt = 3;
    ready(store.workflow_completed(&result)).unwrap();
    ready(store.checked_workflow(&old, now, true)).unwrap();
    assert_eq!(
        ready(store.workflow_failures(now)).unwrap().unwrap()[0]["attempt"],
        3
    );
}
