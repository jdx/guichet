//! Repository summaries. A late page cannot advance a newer scan or restore deleted rows.
use crate::{Store, database::sql, one, parse};
use guichet_core::{
    TopicKind,
    feed::{Entry, Feed, FeedRequest},
};
use jdx_err::{Result, bail};
use jiff::Timestamp;
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Scan {
    pub repo: String,
    pub kind: TopicKind,
    pub attempted: i64,
    pub started: Option<i64>,
    pub cursor: Option<String>,
    pub total: Option<usize>,
    pub reconciled: Option<i64>,
}

impl Store {
    pub async fn needs_catalog(&self, now: Timestamp) -> Result<bool> {
        let rows = self.db.batch(&[sql!(
            "SELECT 1 FROM feed_catalog WHERE dirty IS NOT NULL OR checked IS NULL OR checked<=?1-600000",
            now.as_millisecond()
        )]).await?;
        Ok(!rows[0].is_empty())
    }

    /// Replace membership atomically. A reused repository name starts with no history.
    pub async fn catalog(&self, repos: &[(String, u64)], now: Timestamp) -> Result<()> {
        let at = now.as_millisecond();
        let list = serde_json::to_string(repos)?;
        self.db
            .batch(&[
                sql!(
                    "UPDATE feed_catalog SET checked=?1,dirty=iif(dirty>=?1,dirty,NULL)
                  WHERE checked IS NULL OR checked<?1",
                    at
                ),
                sql!(
                    "DELETE FROM feed_repositories WHERE (SELECT checked FROM feed_catalog)=?2
                     AND (repo NOT IN (SELECT value->>0 FROM json_each(?1))
                     OR repo IN (SELECT f.repo FROM json_each(?1) j JOIN feed_repositories f
                       ON f.repo=(j.value->>0) WHERE f.github_id<>(j.value->>1)))",
                    list,
                    at
                ),
                sql!(
                    "INSERT OR IGNORE INTO feed_repositories(repo,github_id,seed_at)
                  SELECT value->>0,value->>1,?2+60000 FROM json_each(?1)
                  WHERE (SELECT checked FROM feed_catalog)=?2",
                    list,
                    at
                ),
            ])
            .await?;
        Ok(())
    }

    /// A queue delivery can only advance urgent work. Cron also starts one
    /// quiet repository per tick and reconciles old lists.
    pub async fn due_feeds(&self, now: Timestamp, urgent: bool) -> Result<Vec<Scan>> {
        let at = now.as_millisecond();
        let rows = self.db.batch(&[
            sql!("INSERT INTO feeds(repo,kind,dirty)
                  SELECT w.repo,k.kind,iif(w.kind=k.kind,w.dirty,0)
                  FROM feed_wakes w JOIN feed_repositories USING(repo)
                  CROSS JOIN (SELECT 'issue' AS kind UNION ALL SELECT 'discussion') k
                  WHERE true
                  ON CONFLICT(repo,kind) DO UPDATE SET dirty=max(coalesce(dirty,0),excluded.dirty)
                  WHERE excluded.dirty>0"),
            sql!("UPDATE feed_repositories SET seed_at=NULL WHERE seed_at IS NOT NULL
                  AND repo IN (SELECT repo FROM feed_wakes)"),
            sql!("DELETE FROM feed_wakes WHERE repo IN (SELECT repo FROM feed_repositories) OR dirty<?1-3600000",at),
            sql!("INSERT OR IGNORE INTO feeds(repo,kind)
                  SELECT repo,kind FROM
                    (SELECT repo FROM feed_repositories WHERE NOT ?2 AND seed_at<=?1 ORDER BY seed_at,repo LIMIT 1)
                  CROSS JOIN (SELECT 'issue' AS kind UNION ALL SELECT 'discussion')",at,urgent),
            sql!("UPDATE feed_repositories SET seed_at=NULL WHERE NOT ?2 AND repo IN
                    (SELECT repo FROM feed_repositories WHERE seed_at<=?1 ORDER BY seed_at,repo LIMIT 1)",at,urgent),
            sql!("UPDATE feeds SET attempted=?1 WHERE (repo,kind) IN (
                    SELECT repo,kind FROM feeds WHERE (SELECT checked FROM feed_catalog)>=?1-1200000
                    AND (attempted < ?1-45000 OR (attempted=checked AND attempted<?1 AND dirty IS NOT NULL))
                    AND (dirty IS NOT NULL OR (NOT ?2 AND
                      (checked IS NULL OR failed OR started IS NOT NULL OR checked<=?1-43200000)))
                    ORDER BY attempted,repo,kind LIMIT 4)
                  RETURNING repo,kind,attempted,started,cursor,total,reconciled",at,urgent),
        ]).await?;
        rows[5].iter().map(parse).collect()
    }

    /// Retry the unfinished page on the next run, including after a timeout.
    pub async fn retry_feed(&self, scan: &Scan) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE feeds SET failed=1 WHERE repo=?1 AND kind=?2 AND attempted=?3",
                scan.repo,
                scan.kind,
                scan.attempted
            )])
            .await?;
        Ok(())
    }

    pub async fn restart_feed(&self, scan: &Scan, inaccessible: bool) -> Result<()> {
        // Invalidate both in-flight reads when the repository disappears. A later
        // successful check must start over, even if the totals happen to match.
        self.db
            .batch(&[
                sql!(
                    "DELETE FROM feed_entries WHERE repo=?1 AND ?2 AND EXISTS
                  (SELECT 1 FROM feeds WHERE repo=?1 AND kind=?3 AND attempted=?4)
                  AND NOT EXISTS(SELECT 1 FROM feeds WHERE repo=?1 AND attempted>?4)",
                    scan.repo,
                    inaccessible,
                    scan.kind,
                    scan.attempted
                ),
                sql!(
                    "UPDATE feeds SET failed=1, started=NULL, cursor=NULL, total=NULL,
                    reconciled=iif(?4,NULL,reconciled),checked=iif(?4,NULL,checked),
                    attempted=iif(?4,?3+1,attempted)
                  WHERE repo=?1 AND (kind=?2 OR ?4) AND attempted<=?3",
                    scan.repo,
                    scan.kind,
                    scan.attempted,
                    inaccessible
                ),
            ])
            .await?;
        Ok(())
    }

    /// Only remove unseen entries after reading every page and checking the distinct count.
    pub async fn save_feed(
        &self,
        scan: &Scan,
        entries: &[Entry],
        total: usize,
        started: Option<i64>,
        cursor: Option<&str>,
    ) -> Result<()> {
        let rows: Vec<_> = entries
            .iter()
            .map(|e| (e.number, e.updated.as_millisecond(), e.closed, &e.title))
            .collect();
        let finished = started.is_some() && cursor.is_none();
        self.db.batch(&[
            sql!("INSERT INTO feed_entries(repo,kind,number,updated,closed,title,seen)
                  SELECT ?1,?2,value->>0,value->>1,value->>2,value->>3,?4 FROM json_each(?3)
                  WHERE EXISTS(SELECT 1 FROM feeds WHERE repo=?1 AND kind=?2 AND attempted=?5)
                  ON CONFLICT(repo,kind,number) DO UPDATE SET updated=excluded.updated,
                  closed=excluded.closed,title=excluded.title,seen=coalesce(excluded.seen,seen)
                  WHERE (excluded.seen IS NOT NULL AND seen IS NOT excluded.seen) OR updated<>excluded.updated
                     OR closed<>excluded.closed OR title<>excluded.title",
                  scan.repo, scan.kind, serde_json::to_string(&rows)?, started, scan.attempted),
            sql!("UPDATE feeds SET checked=?3,dirty=iif(dirty>?3-10000,dirty,NULL),
                    started=iif(?5 IS NULL,NULL,?4),cursor=?5,total=?6,
                    failed=CASE WHEN ?7 THEN
                      (SELECT count(*) FROM feed_entries WHERE repo=?1 AND kind=?2 AND seen=?4)<>?6
                      ELSE 0 END
                  WHERE repo=?1 AND kind=?2 AND attempted=?3",
                  scan.repo, scan.kind, scan.attempted, started, cursor, total, finished),
            sql!("UPDATE feeds SET total=NULL WHERE repo=?1 AND kind=?2 AND attempted=?3 AND failed",
                  scan.repo, scan.kind, scan.attempted),
            sql!("UPDATE feeds SET reconciled=?3 WHERE repo=?1 AND kind=?2 AND attempted=?3 AND ?4 AND NOT failed",
                  scan.repo, scan.kind, scan.attempted, finished),
            sql!("DELETE FROM feed_entries WHERE repo=?1 AND kind=?2 AND seen IS NOT ?3 AND ?4
                  AND EXISTS(SELECT 1 FROM feeds WHERE repo=?1 AND kind=?2 AND reconciled=?5)",
                  scan.repo, scan.kind, started, finished, scan.attempted),
        ]).await?;
        Ok(())
    }

    pub async fn feed(&self, request: &FeedRequest, now: Timestamp) -> Result<Feed> {
        let mut before = (9_007_199_254_740_991_i64, 9_007_199_254_740_991_i64, "");
        if let Some(after) = &request.after {
            let parts: Vec<_> = after.split('.').collect();
            let [time, number, kind] = parts.as_slice() else {
                bail!("invalid feed cursor")
            };
            before = (time.parse()?, number.parse()?, kind);
        }
        let rows = self
            .db
            .batch(&[
                sql!(
                    "INSERT INTO feeds(repo,kind,dirty)
                      SELECT repo,kind,0 FROM feed_repositories CROSS JOIN
                        (SELECT 'issue' AS kind UNION ALL SELECT 'discussion') WHERE repo=?1
                      ON CONFLICT(repo,kind) DO UPDATE SET dirty=0
                      WHERE (checked IS NULL OR checked<=?2-300000) AND dirty IS NULL",
                    request.repo,
                    now.as_millisecond()
                ),
                sql!("UPDATE feed_repositories SET seed_at=NULL WHERE repo=?1 AND seed_at IS NOT NULL", request.repo),
                sql!(
                    "SELECT count(*) AS lists,(SELECT checked FROM feed_catalog) AS catalog,
                  CASE WHEN count(checked)=2 THEN min(checked) END AS checked,
                  CASE WHEN count(reconciled)=2 THEN min(reconciled) END AS reconciled,
                  (coalesce(max(started IS NOT NULL OR dirty IS NOT NULL),0)
                   OR EXISTS(SELECT 1 FROM feed_wakes WHERE repo=?1)) AS scanning,
                  coalesce(max(failed),0) AS failed FROM feeds WHERE repo=?1",
                    request.repo
                ),
                sql!(
                    if request.open {
                        "SELECT kind,number,updated,closed,title FROM feed_entries WHERE repo=?1
                         AND (updated,number,kind)<(?2,?3,?4) AND closed=0
                         ORDER BY updated DESC, number DESC, kind DESC LIMIT 101"
                    } else {
                        "SELECT kind,number,updated,closed,title FROM feed_entries WHERE repo=?1
                         AND (updated,number,kind)<(?2,?3,?4)
                         ORDER BY updated DESC, number DESC, kind DESC LIMIT 101"
                    },
                    request.repo,
                    before.0,
                    before.1,
                    before.2
                ),
            ])
            .await?;
        #[derive(Deserialize)]
        struct State {
            lists: i64,
            catalog: Option<i64>,
            checked: Option<i64>,
            reconciled: Option<i64>,
            scanning: i64,
            failed: i64,
        }
        let state: State = one(&rows[2])?;
        if state
            .catalog
            .is_none_or(|at| now.as_millisecond() - at > 1_200_000)
        {
            bail!("the GitHub App repository list is unavailable or overdue");
        }
        if state.lists != 2 {
            bail!("the GitHub App hasn't listed this public repository")
        }

        let checked = state
            .checked
            .filter(|t| now.as_millisecond() - t <= 900_000)
            .map(Timestamp::from_millisecond)
            .transpose()?;
        if state.failed != 0 {
            bail!("the repository check failed or is overdue. Check the Worker and its GitHub App");
        }
        let mut entries = Vec::new();
        let mut next = None;
        if checked.is_some() {
            for row in rows[3].iter().take(100) {
                #[derive(Deserialize)]
                struct Item {
                    kind: TopicKind,
                    number: u64,
                    updated: i64,
                    closed: i64,
                    title: String,
                }
                let item: Item = parse(row)?;
                entries.push(Entry {
                    kind: item.kind,
                    number: item.number,
                    title: item.title,
                    closed: item.closed != 0,
                    updated: Timestamp::from_millisecond(item.updated)?,
                });
                if entries.len() == 100 && rows[3].len() > 100 {
                    next = Some(format!(
                        "{}.{}.{}",
                        item.updated,
                        item.number,
                        row["kind"].as_str().unwrap_or_default()
                    ));
                }
            }
        }
        Ok(Feed {
            checked,
            reconciled: state
                .reconciled
                .map(Timestamp::from_millisecond)
                .transpose()?,
            scanning: state.scanning != 0 || state.reconciled.is_none(),
            entries,
            next,
        })
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::{Ring, ready};

    #[test]
    fn cron_advances_old_work_while_events_keep_arriving() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let repos: Vec<_> = (1..=3).map(|id| (format!("example/r{id}"), id)).collect();
        ready(store.catalog(&repos, now)).unwrap();
        let ask = |repo: &str| {
            ready(store.feed(
                &FeedRequest {
                    repo: repo.into(),
                    open: false,
                    after: None,
                },
                now,
            ))
            .unwrap()
        };
        ask("example/r3");
        let old = ready(store.due_feeds(now, false)).unwrap();
        ready(store.retry_feed(&old[0])).unwrap();
        ready(store.save_feed(&old[1], &[], 1, Some(old[1].attempted), Some("next"))).unwrap();
        ask("example/r1");
        ask("example/r2");
        let later = now + jiff::SignedDuration::from_mins(1);
        let busy = ready(store.due_feeds(later, true)).unwrap();
        // The failed job is still eligible for retries. Simulate four newer dirty jobs.
        assert_eq!(busy.len(), 4);
        assert!(busy.iter().all(|job| job.repo != "example/r3"));
        let next =
            ready(store.due_feeds(later + jiff::SignedDuration::from_mins(1), false)).unwrap();
        assert_eq!(
            next.iter().filter(|job| job.repo == "example/r3").count(),
            2
        );
    }

    #[test]
    fn reading_a_seeded_repository_promotes_it_to_the_queue() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let repos: Vec<_> = (1..=3).map(|id| (format!("example/r{id}"), id)).collect();
        ready(store.catalog(&repos[2..], now)).unwrap();
        let at = now + jiff::SignedDuration::from_mins(1);
        ready(store.catalog(&repos, at)).unwrap();
        let request = |repo: &str| FeedRequest {
            repo: repo.into(),
            open: false,
            after: None,
        };
        // Cron seeds r3 while its four slots are occupied by r1 and r2.
        for repo in ["example/r1", "example/r2"] {
            ready(store.feed(&request(repo), at)).unwrap();
        }
        let batch = ready(store.due_feeds(at, false)).unwrap();
        assert_eq!(batch.len(), 4);
        assert!(batch.iter().all(|job| job.repo != "example/r3"));
        assert!(ready(store.due_feeds(at, true)).unwrap().is_empty());
        assert!(
            ready(store.feed(&request("example/r3"), at))
                .unwrap()
                .checked
                .is_none()
        );
        let jobs = ready(store.due_feeds(at, true)).unwrap();
        assert_eq!(jobs.len(), 2);
        assert!(jobs.iter().all(|job| job.repo == "example/r3"));
    }

    #[test]
    fn a_thousand_grants_start_with_activity_then_sweep_slowly() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let later = now + jiff::SignedDuration::from_mins(1);
        let mut repos = (1..=1000)
            .map(|id| (format!("example/repo{id}"), id))
            .collect::<Vec<_>>();
        let ring = Ring {
            repo: "example/repo999".into(),
            numbers: vec![1],
            commit: None,
        };
        // A delivery before discovery survives until we know the repository.
        ready(store.event("discussion_comment", Some(&[ring]), now)).unwrap();
        assert!(ready(store.due_feeds(now, false)).unwrap().is_empty());
        ready(store.catalog(&repos, later)).unwrap();
        let jobs = ready(store.due_feeds(later, false)).unwrap();
        assert_eq!(jobs.len(), 2);
        assert!(jobs.iter().all(|job| job.repo == "example/repo999"));
        for job in &jobs {
            ready(store.save_feed(job, &[], 0, Some(job.attempted), None)).unwrap();
        }
        let request = FeedRequest {
            repo: "example/repo999".into(),
            open: false,
            after: None,
        };
        let refresh = later + jiff::SignedDuration::from_mins(1);
        ready(store.catalog(&repos, refresh)).unwrap();
        assert!(ready(store.due_feeds(refresh, true)).unwrap().is_empty());
        let first = FeedRequest {
            repo: "example/repo1".into(),
            open: false,
            after: None,
        };
        ready(store.feed(&first, refresh)).unwrap();
        let active = ready(store.due_feeds(refresh, true)).unwrap();
        assert_eq!(active.len(), 2);
        let quiet = ready(store.due_feeds(refresh, false)).unwrap();
        assert_eq!(quiet.len(), 2);
        assert!(quiet.iter().all(|job| job.repo == "example/repo10"));
        assert!(
            ready(store.feed(&request, refresh))
                .unwrap()
                .checked
                .is_some()
        );
        repos[998].1 = 1001;
        let replaced = refresh + jiff::SignedDuration::from_mins(1);
        ready(store.catalog(&repos, replaced)).unwrap();
        assert!(
            ready(store.feed(&request, replaced))
                .unwrap()
                .checked
                .is_none()
        );
        ready(store.catalog(&[], replaced + jiff::SignedDuration::from_mins(1))).unwrap();
        assert!(ready(store.feed(&request, replaced)).is_err());
    }
}
