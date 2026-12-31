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
    pub async fn clear_feeds(&self) -> Result<()> {
        self.db.batch(&[sql!("DELETE FROM feeds")]).await?;
        Ok(())
    }

    /// Remove subscriptions that left the allowlist. Oldest attempts first so a broken
    /// repository cannot hold up the other ones.
    pub async fn due_feeds(&self, repos: &[String], now: Timestamp) -> Result<Vec<Scan>> {
        let list = serde_json::to_string(repos)?;
        let at = now.as_millisecond();
        let rows = self.db.batch(&[
            sql!("DELETE FROM feeds WHERE repo NOT IN (SELECT value FROM json_each(?1))",list),
            sql!("INSERT OR IGNORE INTO feeds(repo,kind)
                  SELECT value,kind FROM json_each(?1) CROSS JOIN
                  (SELECT 'issue' AS kind UNION ALL SELECT 'discussion')",list),
            sql!("UPDATE feeds SET attempted=?1 WHERE (repo,kind) IN (
                    SELECT repo,kind FROM feeds WHERE attempted < ?1-45000 AND
                    (checked IS NULL OR failed OR started IS NOT NULL OR dirty IS NOT NULL OR checked <= ?1-300000)
                    ORDER BY attempted,repo,kind LIMIT 4)
                  RETURNING repo,kind,attempted,started,cursor,total,reconciled",at),
        ]).await?;
        rows[2].iter().map(parse).collect()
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
                    "SELECT CASE WHEN count(checked)=2 THEN min(checked) END AS checked,
                  CASE WHEN count(reconciled)=2 THEN min(reconciled) END AS reconciled,
                  coalesce(max(started IS NOT NULL OR dirty IS NOT NULL),0) AS scanning,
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
            checked: Option<i64>,
            reconciled: Option<i64>,
            scanning: i64,
            failed: i64,
        }
        let state: State = one(&rows[0])?;
        let checked = state.checked.map(Timestamp::from_millisecond).transpose()?;
        if state.failed != 0
            || state
                .checked
                .is_some_and(|t| now.as_millisecond() - t > 900_000)
        {
            bail!("the repository check failed or is overdue. Check the Worker and its GitHub App");
        }
        let mut entries = Vec::new();
        let mut next = None;
        if checked.is_some() {
            for row in rows[1].iter().take(100) {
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
                if entries.len() == 100 && rows[1].len() > 100 {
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
