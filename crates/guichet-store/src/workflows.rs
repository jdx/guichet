//! Completed workflows on main, observed through signed GitHub events.
use crate::{Row, Store, database::sql};
use jdx_err::Result;
use jiff::Timestamp;

#[derive(serde::Deserialize)]
pub struct DueWorkflow {
    pub recovery: Option<u64>,
    pub recovery_ref: Option<String>,
    pub recovery_attempt: Option<u64>,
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
        let results=self.db.batch(&[sql!(
            "SELECT run,attempt FROM workflow_results WHERE repo=?1 AND workflow=?2 AND event=?3 AND failed=1",
            run.repo,run.workflow,run.event
        ),sql!(
            "INSERT INTO workflow_results(repo,workflow,number,run,attempt,updated,name,failed,event)
             SELECT repo,?3,?4,?5,?6,?7,?8,?9,?10 FROM feed_repositories WHERE repo=?1 AND github_id=?2
               AND NOT EXISTS(SELECT 1 FROM workflow_results WHERE repo=?1 AND workflow=?3
                 AND event='' AND (number,attempt)>(?4,?6))
             ON CONFLICT(repo,workflow,event) DO UPDATE SET
               number=excluded.number, run=excluded.run, attempt=excluded.attempt, updated=excluded.updated,
               name=excluded.name, failed=excluded.failed, checked=NULL, retry_until=NULL
             WHERE (excluded.number,excluded.attempt) > (workflow_results.number,workflow_results.attempt) RETURNING run",
            run.repo,run.repository_id,run.workflow,run.number,run.run,run.attempt,run.updated.as_second(),run.name,i64::from(run.failed),run.event
        ), sql!(
            "DELETE FROM workflow_results WHERE repo=?1 AND workflow=?2 AND event='' AND run=?3
             AND attempt<=?4 AND EXISTS(SELECT 1 FROM feed_repositories WHERE repo=?1 AND github_id=?5) RETURNING run,attempt",
            run.repo,run.workflow,run.run,run.attempt,run.repository_id
        )]).await?;
        let accepted = !results[1].is_empty();
        // Identifying the trigger can remove a legacy attempt even if a
        // newer result already occupies the identified trigger's slot.
        for previous in results[0].iter().filter(|_| accepted).chain(&results[2]) {
            if previous["run"] == run.run
                && previous["attempt"] == run.attempt
                && run.failed
                && accepted
            {
                continue;
            }
            let state = if run.failed { "cancelled" } else { "resolved" };
            self.failure_event(
                run.repository_id,
                serde_json::from_value(previous["run"].clone())?,
                serde_json::from_value(previous["attempt"].clone())?,
                run.updated,
                state,
            )
            .await?;
        }
        if accepted && run.failed {
            self.failure_event(run.repository_id, run.run, run.attempt, run.updated, "open")
                .await?;
        }
        Ok(())
    }

    // A delayed delivery cannot grant ownership: discovery and every mutation
    // also require this exact attempt to still be the current failure.
    async fn failure_event(
        &self,
        repository: u64,
        run: u64,
        attempt: u64,
        updated: Timestamp,
        state: &str,
    ) -> Result<()> {
        use crate::provider::{Dispatch, Incident};
        let resource = format!("{run}/{attempt}");
        self.route_incident(
            "@main",
            0,
            Some(Dispatch {
                seconds: 7 * 86400,
                shared: true,
            }),
            &Incident {
                id: format!("{repository}/{resource}"),
                resource,
                kind: "workflow".into(),
                seq: if state == "open" { 1 } else { 2 },
                state: state.into(),
                title: format!("Main workflow run {run}, attempt {attempt}"),
            },
            updated,
        )
        .await?;
        Ok(())
    }

    pub async fn due_workflows(&self, now: Timestamp) -> Result<Vec<DueWorkflow>> {
        let rows = self
            .db
            .batch(&[sql!(
                "SELECT repo,github_id AS repository_id,workflow,event,number,run,attempt,updated,name,recovery,recovery_ref,recovery_attempt,item
             FROM main_failures JOIN feed_repositories USING(repo)
             WHERE failed=1 AND updated>=?1 AND (checked IS NULL OR checked<=?2)
               AND EXISTS(SELECT 1 FROM feed_catalog WHERE checked>=?3 AND dirty IS NULL)
             ORDER BY checked,updated LIMIT 5",
                now.as_second() - 7 * 86400,
                now.as_second() - 300,
                now.as_millisecond() - 86_400_000
            )])
            .await?;
        let mut due = vec![];
        for row in &rows[0] {
            let job: DueWorkflow = crate::parse(row)?;
            if row["item"].is_null() {
                self.failure_event(
                    job.repository_id,
                    job.run,
                    job.attempt,
                    Timestamp::from_second(job.updated)?,
                    "open",
                )
                .await?;
            }
            due.push(job);
        }
        Ok(due)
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

    pub async fn linked_failure(&self, item: i64, now: Timestamp) -> Result<Option<DueWorkflow>> {
        let rows=self.db.batch(&[sql!(
            "SELECT repo,github_id AS repository_id,workflow,event,number,run,attempt,updated,name,recovery,recovery_ref,recovery_attempt
             FROM main_failures JOIN feed_repositories USING(repo)
             WHERE item=?1 AND recovery IS NOT NULL AND EXISTS
              (SELECT 1 FROM feed_catalog WHERE dirty IS NULL AND checked>=?2)",
            item,now.as_millisecond()-86_400_000)]).await?;
        rows[0].first().map(crate::parse).transpose()
    }

    pub async fn verify_recovery(
        &self,
        due: &DueWorkflow,
        now: Timestamp,
        active: Option<bool>,
    ) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE provider_work SET verified_until=min(?1,activity+1800),
            recovery=CASE WHEN ?8 OR activity+1800<=?7 THEN NULL ELSE recovery END
            WHERE recovery=?2 AND recovery_attempt=?3 AND item IN
              (SELECT item FROM main_failures WHERE repo=?4 AND run=?5 AND attempt=?6)",
                (active == Some(true)).then_some(now.as_second() + 600),
                due.recovery,
                due.recovery_attempt,
                due.repo,
                due.run,
                due.attempt,
                now.as_second(),
                i64::from(active == Some(false))
            )])
            .await?;
        Ok(())
    }

    pub async fn end_recovery(&self, run: u64, attempt: u64) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE provider_work SET verified_until=NULL,recovery=NULL
            WHERE recovery=?1 AND recovery_attempt<=?2",
                run,
                attempt
            )])
            .await?;
        Ok(())
    }

    pub async fn workflow_failures(&self, now: Timestamp) -> Result<Option<Vec<Row>>> {
        Ok(self.workflow_status(now).await?.map(|mut rows| {
            rows.retain(|r| r["quiet"] == 0);
            rows
        }))
    }

    /// None when recent failures cannot safely be shown until the next catalog refresh.
    pub async fn workflow_status(&self, now: Timestamp) -> Result<Option<Vec<Row>>> {
        let since = now.as_second() - 7 * 86400;
        let fresh = now.as_millisecond() - 86_400_000;
        let mut rows=self.db.batch(&[
            sql!("SELECT 1 FROM feed_catalog WHERE (checked IS NULL OR checked<?2 OR dirty IS NOT NULL)
                  AND EXISTS(SELECT 1 FROM workflow_results WHERE failed=1 AND updated>=?1)",since,fresh),
            sql!("SELECT repo,name,run,attempt,updated,item,agent,note,outcome,agent_until,recovery,recovery_attempt,verified_until,retry_until,quiet_until,quiet_until>?3 AS quiet FROM main_failures
                  WHERE failed=1 AND updated>=?1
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

#[cfg(all(test, feature = "sqlite"))]
#[test]
fn identifying_a_later_attempt_closes_the_legacy_incident() {
    use crate::{Memory, ready};
    let db = Memory::new(Default::default()).unwrap();
    let store = ready(Store::open(Box::new(db))).unwrap();
    ready(store.db.batch(&[
        sql!("UPDATE feed_catalog SET checked=0"),
        sql!("INSERT INTO feed_repositories(repo,github_id) VALUES('example/widget',7)"),
        sql!("INSERT INTO workflow_results(repo,workflow,number,run,attempt,updated,name,failed,event) VALUES('example/widget',9,2,22,1,0,'Build',1,'')"),
    ])).unwrap();
    let now = Timestamp::UNIX_EPOCH;
    ready(store.due_workflows(now)).unwrap();
    ready(store.workflow_completed(&Completion {
        repo: "example/widget".into(),
        repository_id: 7,
        workflow: 9,
        number: 2,
        run: 22,
        attempt: 2,
        updated: now,
        name: "Build".into(),
        failed: false,
        event: "push".into(),
    }))
    .unwrap();
    let history = ready(store.incident_history(100)).unwrap();
    assert_eq!(history[0]["state"], "resolved");
    assert_eq!(history[1]["state"], "open");
}
