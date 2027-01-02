//! Completed workflows on main, observed through signed GitHub events.
use crate::{
    Row, Store,
    database::{Statement, sql},
    states::UNDO,
};
use jdx_err::{Result, bail};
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

/// A run or attempt after a failure that hasn't ended. That doesn't mean that it repeats the same
/// work, because a manual run can have other inputs.
pub struct NewerRun {
    pub run: u64,
    pub attempt: u64,
    /// As GitHub names it, such as `waiting`.
    pub status: String,
}

/// A run on main that has ended.
pub struct EndedRun {
    pub repo: String,
    pub workflow: u64,
    pub event: String,
    pub number: u64,
    pub run: u64,
    pub attempt: u64,
}

/// The failure that is known of a run on main.
#[derive(Debug, serde::Deserialize)]
pub struct Failure {
    /// An older Worker saved it, and nothing has looked at it since.
    item: Option<i64>,
    repository_id: u64,
    repo: String,
    workflow: u64,
    run: u64,
    pub attempt: u64,
    pub updated: i64,
    pub name: String,
    pub done_at: Option<i64>,
}

impl Store {
    // Keep the pre-upgrade ordering until the old row has a known trigger.
    // Otherwise a delayed failure can undo a recovery recorded before the upgrade.
    pub async fn workflow_completed(&self, run: &Completion) -> Result<()> {
        let mut batch=vec![sql!(
            "INSERT INTO replacing_failures SELECT item FROM main_failures
             WHERE repo=?1 AND workflow=?2 AND event IN (?3,'') AND item IS NOT NULL",
            run.repo,run.workflow,run.event
        ),sql!(
            "INSERT INTO workflow_results(repo,workflow,number,run,attempt,updated,name,failed,event)
             SELECT repo,?3,?4,?5,?6,?7,?8,?9,?10 FROM feed_repositories WHERE repo=?1 AND github_id=?2
               AND NOT EXISTS(SELECT 1 FROM workflow_results WHERE repo=?1 AND workflow=?3
                 AND event='' AND (number,attempt)>(?4,?6))
             ON CONFLICT(repo,workflow,event) DO UPDATE SET
               number=excluded.number, run=excluded.run, attempt=excluded.attempt, updated=excluded.updated,
               name=excluded.name, failed=excluded.failed, checked=NULL, retry_until=NULL, newer_run=NULL
             WHERE (excluded.number,excluded.attempt) > (workflow_results.number,workflow_results.attempt)",
            run.repo,run.repository_id,run.workflow,run.number,run.run,run.attempt,run.updated.as_second(),run.name,i64::from(run.failed),run.event
        ), sql!(
            "DELETE FROM workflow_results WHERE repo=?1 AND workflow=?2 AND event='' AND run=?3
             AND attempt<=?4 AND EXISTS(SELECT 1 FROM feed_repositories WHERE repo=?1 AND github_id=?5)",
            run.repo,run.workflow,run.run,run.attempt,run.repository_id
        ),sql!(
            "INSERT INTO provider_history(item,seq,state,title,received)
             SELECT w.item,2,?1,w.title,?2 FROM replacing_failures r JOIN provider_work w ON w.item=r.item
             WHERE w.state='open' AND NOT EXISTS(SELECT 1 FROM main_failures f
               WHERE f.repo=?3 AND f.workflow=?4 AND f.item=w.item)",
            if run.failed {"cancelled"} else {"resolved"},run.updated.as_second(),run.repo,run.workflow
        ),sql!(
            "UPDATE provider_work SET seq=2,state=?1,updated=?2
             WHERE item IN (SELECT item FROM replacing_failures) AND state='open'
             AND EXISTS(SELECT 1 FROM provider_history h WHERE h.item=provider_work.item AND h.seq=2)",
            if run.failed {"cancelled"} else {"resolved"},run.updated.as_second()
        ),sql!("DELETE FROM replacing_failures")];
        if run.failed {
            batch.extend(Self::offer(
                run.repository_id,
                run.run,
                run.attempt,
                &run.repo,
                run.workflow,
            ));
        }
        self.db.batch(&batch).await?;
        Ok(())
    }

    // Only the winning attempt can open a reservation. Keep all three rows
    // in the same D1 transaction as the workflow result and prior closure.
    fn offer(repository: u64, run: u64, attempt: u64, repo: &str, workflow: u64) -> [Statement; 3] {
        let resource = format!("{run}/{attempt}");
        let id = format!("{repository}/{resource}");
        let key = serde_json::json!(["@main", id]).to_string();
        [sql!("INSERT OR IGNORE INTO items(provider_key,created_at)
             SELECT ?1,w.updated FROM workflow_results w JOIN feed_repositories f USING(repo)
             WHERE repo=?2 AND f.github_id=?3 AND w.workflow=?4 AND run=?5 AND attempt=?6 AND failed=1",
             key,repo,repository,workflow,run,attempt),
         sql!("INSERT OR IGNORE INTO provider_work(item,provider,external_id,resource,kind,due,seq,state,title,updated,agent_until,shared)
             SELECT id,'@main',?2,?3,'workflow',created_at,1,'open',?4,created_at,created_at+604800,1
             FROM items WHERE provider_key=?1",key,id,resource,format!("Main workflow run {run}, attempt {attempt}")),
         sql!("INSERT OR IGNORE INTO provider_history(item,seq,state,title,received)
             SELECT item,seq,state,title,updated FROM provider_work WHERE item=(SELECT id FROM items WHERE provider_key=?1)",key)]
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
                self.db
                    .batch(&Self::offer(
                        job.repository_id,
                        job.run,
                        job.attempt,
                        &job.repo,
                        job.workflow,
                    ))
                    .await?;
            }
            due.push(job);
        }
        Ok(due)
    }

    // Never hide a new failure that arrived while the request was in flight, and never bring back
    // a newer run that ended since. `now` is when the check began.
    pub async fn checked_workflow(
        &self,
        due: &DueWorkflow,
        now: Timestamp,
        active: bool,
        newer: Option<&NewerRun>,
    ) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE workflow_results SET checked=?6,retry_until=?7,
               newer_run=?8,newer_attempt=?9,newer_status=?10,newer_seen=?6
             WHERE repo=?1 AND workflow=?2 AND event=?3 AND run=?4 AND attempt=?5
               AND failed=1 AND (checked IS NULL OR checked<?6)
               AND (newer_ended IS NULL OR newer_ended<?6)",
                due.repo,
                due.workflow,
                due.event,
                due.run,
                due.attempt,
                now.as_second(),
                active.then_some(now.as_second() + 600),
                newer.map(|newer| newer.run),
                newer.map(|newer| newer.attempt),
                newer.map(|newer| &newer.status)
            )])
            .await?;
        Ok(())
    }

    /// A run on main has ended without a result that replaces a failure. If it was the newer one
    /// of a failure, the failure needs attention again, and a check soon finds out what there is
    /// instead. What a check read before that no longer counts, whether the run is known or not.
    pub async fn newer_ended(&self, run: &EndedRun, now: Timestamp) -> Result<()> {
        self.db
            .batch(&[
                sql!(
                    "UPDATE workflow_results SET newer_ended=max(coalesce(newer_ended,0),?6)
             WHERE repo=?1 AND workflow=?2 AND event IN (?3,'') AND failed=1
               AND (number,attempt)<(?4,?5)",
                    run.repo,
                    run.workflow,
                    run.event,
                    run.number,
                    run.attempt,
                    now.as_second()
                ),
                sql!(
                    "UPDATE workflow_results SET checked=NULL,retry_until=NULL,newer_run=NULL
             WHERE repo=?1 AND workflow=?2 AND newer_run=?3 AND newer_attempt<=?4",
                    run.repo,
                    run.workflow,
                    run.run,
                    run.attempt
                ),
            ])
            .await?;
        Ok(())
    }

    // Check the session before spending an app request. The final write in
    // investigate checks it again after the lookup, including the deadline.
    pub async fn recovery_candidate(
        &self,
        request: &crate::provider::Investigation,
        now: Timestamp,
    ) -> Result<Option<(DueWorkflow, i64)>> {
        let Some((run, attempt, reference)) = request.target() else {
            return Ok(None);
        };
        // Publish the candidate before reading GitHub. A completion during
        // the lookup clears it, so the final compare-and-set cannot succeed.
        // Every lookup gets a new generation, even when the same session
        // switches away from a target and then back while a read is pending.
        let rows=self.db.batch(&[sql!(
            "UPDATE provider_work SET validation=validation+1,recovery=?5,recovery_attempt=?6,recovery_ref=?7
             WHERE item=?1 AND provider='@main' AND state='open' AND outcome IS NULL AND done_at IS NULL
               AND agent_until>?2 AND agent=?3 AND session=?4
               AND item IN (SELECT item FROM main_failures WHERE run<>?5)
               AND EXISTS(SELECT 1 FROM feed_catalog WHERE dirty IS NULL AND checked>=?8)
             RETURNING validation",
            request.item,now.as_second(),request.by.agent,request.by.session,run,attempt,reference,now.as_millisecond()-86_400_000
        ),sql!(
            "SELECT repo,github_id AS repository_id,workflow,event,number,run,attempt,updated,name,
             ?5 AS recovery,?6 AS recovery_attempt,?7 AS recovery_ref
             FROM main_failures JOIN feed_repositories USING(repo)
             WHERE item=?1 AND run<>?5 AND outcome IS NULL AND done_at IS NULL AND agent_until>?2 AND agent=?3
             AND item IN (SELECT item FROM provider_work WHERE item=?1 AND session=?4 AND state='open')
             AND EXISTS(SELECT 1 FROM feed_catalog WHERE dirty IS NULL AND checked>=?8)",
            request.item,now.as_second(),request.by.agent,request.by.session,run,attempt,reference,now.as_millisecond()-86_400_000)]).await?;
        let Some(generation) = rows[0].first().and_then(|row| row["validation"].as_i64()) else {
            return Ok(None);
        };
        Ok(Some((crate::one(&rows[1])?, generation)))
    }

    pub async fn verify_recovery(
        &self,
        due: &DueWorkflow,
        now: Timestamp,
        active: Option<bool>,
    ) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE provider_work SET recovery_checked=?9,verified_until=min(?1,activity+1800),
            recovery=CASE WHEN ?8 OR activity+1800<=?7 THEN NULL ELSE recovery END
            WHERE recovery=?2 AND recovery_attempt=?3 AND (recovery_checked IS NULL OR recovery_checked<?9) AND item IN
              (SELECT item FROM main_failures WHERE repo=?4 AND run=?5 AND attempt=?6)",
                (active == Some(true)).then_some(now.as_second() + 600),
                due.recovery,
                due.recovery_attempt,
                due.repo,
                due.run,
                due.attempt,
                now.as_second(),
                i64::from(active == Some(false)),now.as_millisecond()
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

    /// The failure of this run that can be listed, also if it is done. An error if guichet can't
    /// show failures now.
    pub async fn failure(&self, repo: &str, run: u64, now: Timestamp) -> Result<Option<Failure>> {
        let rows = self
            .db
            .batch(&[
                sql!(
                    "SELECT 1 FROM feed_catalog WHERE checked>=?1 AND dirty IS NULL",
                    now.as_millisecond() - 86_400_000
                ),
                sql!(
                    "SELECT item,github_id AS repository_id,repo,workflow,run,attempt,updated,name,done_at
                     FROM main_failures JOIN feed_repositories USING(repo)
                     WHERE failed=1 AND updated>=?1 AND run=?2 AND repo=?3 COLLATE NOCASE",
                    now.as_second() - 7 * 86400,
                    run,
                    repo
                ),
            ])
            .await?;
        if rows[0].is_empty() {
            bail!(
                "guichet has to check its access to repositories first, try again in some minutes"
            );
        }
        rows[1].first().map(crate::parse).transpose()
    }

    /// Take a failed attempt off the list. It changes nothing once a newer one has replaced it.
    /// Returns whether it was on the list.
    pub async fn failure_done(&self, failure: &Failure, now: Timestamp) -> Result<bool> {
        if let Some(item) = failure.item {
            return self.failure_item_done(item, now).await;
        }
        self.db
            .batch(&Self::offer(
                failure.repository_id,
                failure.run,
                failure.attempt,
                &failure.repo,
                failure.workflow,
            ))
            .await?;
        match self.failure(&failure.repo, failure.run, now).await? {
            Some(Failure {
                item: Some(item),
                attempt,
                ..
            }) if attempt == failure.attempt => self.failure_item_done(item, now).await,
            _ => Ok(false),
        }
    }

    /// The same, by the item of the attempt. This doesn't resolve the incident, because the
    /// workflow still fails.
    async fn failure_item_done(&self, item: i64, now: Timestamp) -> Result<bool> {
        let rows = self
            .db
            .batch(&[sql!(
                "UPDATE provider_work SET done_at=?2
                 WHERE item=?1 AND provider='@main' AND state='open' AND done_at IS NULL
                 RETURNING item",
                item,
                now.as_second()
            )])
            .await?;
        Ok(!rows[0].is_empty())
    }

    /// Take [`Store::failure_done`] back. Returns whether there was something to take back.
    pub async fn undo_failure(&self, failure: &Failure) -> Result<bool> {
        let rows = self
            .db
            .batch(&[sql!(
                "UPDATE provider_work SET done_at=NULL
                 WHERE item=?1 AND provider='@main' AND state='open' AND done_at IS NOT NULL
                 RETURNING item",
                failure.item
            )])
            .await?;
        Ok(!rows[0].is_empty())
    }

    pub async fn workflow_failures(&self, now: Timestamp) -> Result<Option<Vec<Row>>> {
        Ok(self.workflow_status(now).await?.map(|mut rows| {
            rows.retain(|r| r["quiet"] == 0 && r["done_at"].is_null());
            rows
        }))
    }

    /// None when recent failures cannot safely be shown until the next catalog refresh. What
    /// the user has just marked as done is there too, for Undo.
    pub async fn workflow_status(&self, now: Timestamp) -> Result<Option<Vec<Row>>> {
        let since = now.as_second() - 7 * 86400;
        let fresh = now.as_millisecond() - 86_400_000;
        let mut rows=self.db.batch(&[
            sql!("SELECT 1 FROM feed_catalog WHERE (checked IS NULL OR checked<?2 OR dirty IS NOT NULL)
                  AND EXISTS(SELECT 1 FROM workflow_results WHERE failed=1 AND updated>=?1)",since,fresh),
            sql!("SELECT repo,name,run,attempt,updated,item,agent,note,outcome,agent_until,recovery,recovery_attempt,verified_until,retry_until,quiet_until,done_at,quiet_until>?3 AS quiet,
                  event,newer_attempt,newer_status,CASE WHEN newer_seen=checked AND newer_seen>?3-600
                    AND (newer_run,newer_attempt)>(run,attempt) THEN newer_run END AS newer_run FROM main_failures
                  WHERE failed=1 AND updated>=?1 AND (done_at IS NULL OR done_at>?4)
                  AND EXISTS(SELECT 1 FROM feed_catalog WHERE checked>=?2 AND dirty IS NULL)
                  ORDER BY updated DESC,run DESC",since,fresh,now.as_second(),(now - UNDO).as_second())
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
    ready(store.checked_workflow(&old, now, true, None)).unwrap();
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
    let success = Completion {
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
    };
    ready(store.db.batch(&[sql!(
        "CREATE TRIGGER interrupted BEFORE INSERT ON provider_history
        BEGIN SELECT RAISE(ABORT,'interrupted'); END"
    )]))
    .unwrap();
    assert!(ready(store.workflow_completed(&success)).is_err());
    assert_eq!(
        ready(store.workflow_failures(now)).unwrap().unwrap().len(),
        1
    );
    ready(store.db.batch(&[sql!("DROP TRIGGER interrupted")])).unwrap();
    ready(store.workflow_completed(&success)).unwrap();
    ready(store.workflow_completed(&success)).unwrap();
    let history = ready(store.incident_history(100)).unwrap();
    assert_eq!(history[0]["state"], "resolved");
    assert_eq!(history[1]["state"], "open");
}

#[cfg(all(test, feature = "sqlite"))]
#[test]
fn a_failure_without_an_incident_can_be_done() {
    use crate::{Memory, ready};
    let db = Memory::new(Default::default()).unwrap();
    let store = ready(Store::open(Box::new(db))).unwrap();
    let now = Timestamp::UNIX_EPOCH;
    let failure = || ready(store.failure("Example/Widget", 22, now));
    assert!(failure().is_err(), "access isn't known yet");
    ready(store.db.batch(&[
        sql!("UPDATE feed_catalog SET checked=0"),
        sql!("INSERT INTO feed_repositories(repo,github_id) VALUES('example/widget',7)"),
        sql!("INSERT INTO workflow_results(repo,workflow,number,run,attempt,updated,name,failed,event) VALUES('example/widget',9,2,22,1,0,'Build',1,'push')"),
    ]))
    .unwrap();
    let found = failure().unwrap().unwrap();
    assert!(found.item.is_none());
    assert!(ready(store.failure_done(&found, now)).unwrap());
    assert!(!ready(store.failure_done(&found, now)).unwrap());
    let found = failure().unwrap().unwrap();
    assert_eq!(found.done_at, Some(0));
    assert!(ready(store.undo_failure(&found)).unwrap());
    assert_eq!(
        ready(store.workflow_failures(now)).unwrap().unwrap().len(),
        1
    );
}
