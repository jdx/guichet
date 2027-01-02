//! Repository summaries. A late page cannot advance a newer scan or restore deleted rows.
use crate::{Store, database::sql, one, parse};
use guichet_core::{
    TopicKind,
    feed::{Coverage, Entry, EntryKind, Feed, FeedRequest, Freshness, Receipt},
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

#[derive(Deserialize)]
pub struct PullRepair {
    pub repo: String,
    pub id: u64,
    pub number: u64,
    pub updated: i64,
}

impl Store {
    /// Match both the repository identity and exact update. An older tab can
    /// never acknowledge a newer version. One transaction for the whole page.
    pub async fn mark_feed_read(&self, page: &[Receipt]) -> Result<usize> {
        if page.is_empty() || page.len() > 100 {
            bail!("mark between one and 100 activity entries");
        }
        let entries = serde_json::to_string(page)?;
        let rows = self
            .db
            .batch(&[sql!(
                "WITH marks AS (
               SELECT r.repo, j.value->>'kind' AS kind, j.value->>'number' AS number,
                      j.value->>'updated' AS updated
               FROM json_each(?1) j JOIN feed_repositories r
                 ON r.repo=(j.value->>'repo') AND r.github_id=(j.value->>'id'))
             INSERT INTO feed_reads(repo,kind,number,updated)
             SELECT repo,kind,number,updated FROM marks m WHERE
               (kind IN ('issue','discussion') AND EXISTS (
                 SELECT 1 FROM feed_entries e WHERE e.repo=m.repo AND e.kind=m.kind
                   AND e.number=m.number AND e.updated=m.updated))
               OR (kind='pull_request' AND EXISTS (
                 SELECT 1 FROM activity_pulls p WHERE p.repo=m.repo AND p.number=m.number
                   AND p.updated=m.updated AND p.closed IS NOT NULL))
               OR (kind='workflow' AND EXISTS (
                 SELECT 1 FROM workflow_results w WHERE w.repo=m.repo AND w.run=m.number
                   AND w.updated*1000=m.updated AND w.failed=1))
             ON CONFLICT(repo,kind,number) DO UPDATE SET updated=excluded.updated
             WHERE feed_reads.updated<>excluded.updated RETURNING 1",
                entries
            )])
            .await?;
        Ok(rows[0].len())
    }

    pub async fn needs_catalog(&self, now: Timestamp) -> Result<bool> {
        let rows = self.db.batch(&[sql!(
            "SELECT 1 FROM feed_catalog WHERE dirty IS NOT NULL OR checked IS NULL OR checked<=?1-600000",
            now.as_millisecond()
        )]).await?;
        Ok(!rows[0].is_empty())
    }

    #[cfg(feature = "sqlite")]
    pub async fn catalog(&self, repos: &[(String, u64)], now: Timestamp) -> Result<()> {
        self.update_catalog(repos, &[], &[], now).await
    }

    /// Replace membership atomically. A reused repository name starts with no history.
    pub async fn update_catalog(
        &self,
        repos: &[(String, u64)],
        archived: &[(String, u64)],
        nonpublic: &[u64],
        now: Timestamp,
    ) -> Result<()> {
        let ids: Vec<_> = repos
            .iter()
            .chain(archived)
            .map(|(_, id)| *id)
            .chain(nonpublic.iter().copied())
            .collect();
        let ids = serde_json::to_string(&ids)?;
        let archived = serde_json::to_string(archived)?;
        let at = now.as_millisecond();
        let list = serde_json::to_string(repos)?;
        self.db
            .batch(&[
                // Retired conversations still have a pending notification.
                // Look up only newly installed IDs before replacing the catalog.
                sql!(
                    "UPDATE states SET due_at=?3
                     WHERE subject_id IN (
                       SELECT s.id FROM (
                         SELECT value FROM json_each(?2)
                         EXCEPT SELECT value FROM feed_catalog, json_each(listed_ids)
                       ) added CROSS JOIN subjects s ON s.repo_id=added.value
                     ) AND due_at IS NULL AND notified=1
                       AND EXISTS (SELECT 1 FROM feed_catalog WHERE checked IS NULL OR checked<?1)",
                    at, ids, now.as_second()
                ),
                sql!(
                    "UPDATE feed_catalog SET checked=?1,listed_ids=?2,dirty=iif(dirty>=?1,dirty,NULL)
                  WHERE checked IS NULL OR checked<?1",
                    at, ids
                ),
                sql!(
                    "DELETE FROM archived WHERE (SELECT checked FROM feed_catalog)=?2
                     AND NOT EXISTS (SELECT 1 FROM archive_checks c
                       WHERE c.repo_id=archived.repo_id AND c.requested>?2)
                     AND repo_id IN (SELECT value->>1 FROM json_each(?1)
                                     UNION ALL SELECT value FROM json_each(?3))",
                    list,
                    at,
                    serde_json::to_string(nonpublic)?
                ),
                sql!(
                    "INSERT OR IGNORE INTO archived(repo,repo_id)
                     SELECT value->>0,value->>1 FROM json_each(?1)
                     WHERE (SELECT checked FROM feed_catalog)=?2
                       AND NOT EXISTS (SELECT 1 FROM archive_checks c
                         WHERE c.repo_id=value->>1 AND c.requested>?2)",
                    archived,
                    at
                ),
                // A rename and archiving can be in the same refresh.
                sql!(
                    "INSERT OR IGNORE INTO archived(repo,repo_id)
                     SELECT f.repo,f.github_id FROM archived a JOIN feed_repositories f
                       ON f.github_id=a.repo_id WHERE (SELECT checked FROM feed_catalog)=?1", at
                ),
                sql!(
                    "DELETE FROM feed_repositories WHERE (SELECT checked FROM feed_catalog)=?2
                     AND (repo NOT IN (SELECT value->>0 FROM json_each(?1))
                     OR repo IN (SELECT f.repo FROM json_each(?1) j JOIN feed_repositories f
                       ON f.repo=(j.value->>0) WHERE f.github_id<>(j.value->>1)))",
                    list,
                    at
                ),
                // Keep the initial activity rank across catalog refreshes. The
                // first listing after an upgrade also ranks existing pending seeds.
                sql!(
                    "INSERT INTO feed_repositories(repo,github_id,seed_at,seed_rank)
                  SELECT value->>0,value->>1,?2+60000,key FROM json_each(?1)
                  WHERE (SELECT checked FROM feed_catalog)=?2
                    AND value->>1 NOT IN (SELECT repo_id FROM archived)
                  ON CONFLICT(repo) DO UPDATE SET seed_rank=excluded.seed_rank
                  WHERE seed_at IS NOT NULL AND seed_rank IS NULL",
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
                    (SELECT repo FROM feed_repositories WHERE NOT ?2 AND seed_at<=?1 ORDER BY seed_at,seed_rank,repo LIMIT 1)
                  CROSS JOIN (SELECT 'issue' AS kind UNION ALL SELECT 'discussion')",at,urgent),
            sql!("UPDATE feed_repositories SET seed_at=NULL WHERE NOT ?2 AND repo IN
                    (SELECT repo FROM feed_repositories WHERE seed_at<=?1 ORDER BY seed_at,seed_rank,repo LIMIT 1)",at,urgent),
            sql!("UPDATE feeds SET attempted=?1 WHERE (repo,kind) IN (
                    SELECT repo,kind FROM feeds WHERE (SELECT checked FROM feed_catalog)>=?1-1200000
                    AND (attempted < ?1-45000 OR (attempted=checked AND attempted<?1 AND dirty IS NOT NULL))
                    AND (dirty IS NOT NULL OR (NOT ?2 AND
                      (checked IS NULL OR total IS NULL OR failed OR started IS NOT NULL OR checked<=?1-43200000)))
                    ORDER BY attempted,repo,kind LIMIT 4)
                  RETURNING repo,kind,attempted,started,cursor,total,reconciled",at,urgent),
        ]).await?;
        rows[5].iter().map(parse).collect()
    }

    /// Whether something that was due at this time is still waiting. Another run
    /// can hold the list, or there was more than one run takes. A list can look
    /// failed while another run retries it. But what this run tried itself
    /// doesn't count after a failure, so that repeats end. Nothing is read while
    /// the catalog is too old.
    pub async fn has_due_wake(&self, now: Timestamp) -> Result<bool> {
        let rows = self
            .db
            .batch(&[sql!(
                "SELECT 1 FROM feeds WHERE dirty<=?1-10000
                 AND (NOT failed OR (attempted>=?1-45000 AND attempted<?1))
                 AND (SELECT checked FROM feed_catalog)>=?1-1200000 LIMIT 1",
                now.as_millisecond()
            )])
            .await?;
        Ok(!rows[0].is_empty())
    }

    /// Use two otherwise idle slots for one more repository. Both statements
    /// run together so concurrent deliveries cannot seed the same lists twice.
    pub async fn spare_feed(&self, now: Timestamp) -> Result<Vec<Scan>> {
        let at = now.as_millisecond();
        let rows = self.db.batch(&[
            sql!("INSERT OR IGNORE INTO feeds(repo,kind,attempted)
                  SELECT repo,kind,?1 FROM
                    (SELECT repo FROM feed_repositories WHERE seed_at<=?1
                     ORDER BY seed_at,seed_rank,repo LIMIT 1)
                  CROSS JOIN (SELECT 'issue' AS kind UNION ALL SELECT 'discussion')
                  WHERE (SELECT checked FROM feed_catalog)>=?1-1200000
                  AND NOT EXISTS(SELECT 1 FROM feed_wakes)
                  RETURNING repo,kind,attempted,started,cursor,total,reconciled",at),
            sql!("UPDATE feed_repositories SET seed_at=NULL WHERE repo IN
                    (SELECT repo FROM feed_repositories WHERE seed_at<=?1 ORDER BY seed_at,seed_rank,repo LIMIT 1)
                  AND (SELECT checked FROM feed_catalog)>=?1-1200000
                  AND NOT EXISTS(SELECT 1 FROM feed_wakes)",at),
        ]).await?;
        rows[0].iter().map(parse).collect()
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
            .map(|e| {
                (
                    e.number,
                    e.updated.as_millisecond(),
                    e.closed,
                    &e.title,
                    e.comments,
                    &e.metadata,
                )
            })
            .collect();
        let finished = started.is_some() && cursor.is_none();
        // When the whole list fits on this page, we already have its membership.
        // Only paged scans need to stamp each entry to remember previous pages.
        let numbers = (finished && scan.started.is_none()).then(|| {
            entries
                .iter()
                .map(|e| e.number)
                .collect::<std::collections::BTreeSet<_>>()
        });
        let seen = started.filter(|_| numbers.is_none());
        let distinct = numbers.as_ref().map(|ids| ids.len());
        let membership = numbers.as_ref().map(serde_json::to_string).transpose()?;
        self.db.batch(&[
            sql!("INSERT INTO feed_entries(repo,kind,number,updated,closed,title,comments,seen,metadata,metadata_at)
                  SELECT ?1,?2,value->>0,value->>1,value->>2,value->>3,value->>4,?4,value->>5,value->>1 FROM json_each(?3)
                  WHERE EXISTS(SELECT 1 FROM feeds WHERE repo=?1 AND kind=?2 AND attempted=?5)
                  ON CONFLICT(repo,kind,number) DO UPDATE SET updated=excluded.updated,
                  metadata=excluded.metadata,metadata_at=excluded.metadata_at,
                  closed=excluded.closed,title=excluded.title,comments=excluded.comments,seen=coalesce(excluded.seen,seen)
                  WHERE (excluded.seen IS NOT NULL AND seen IS NOT excluded.seen) OR updated<>excluded.updated
                     OR closed<>excluded.closed OR title<>excluded.title OR comments IS NOT excluded.comments
                     OR metadata IS NOT excluded.metadata OR metadata_at IS NOT excluded.metadata_at",
                  scan.repo, scan.kind, serde_json::to_string(&rows)?, seen, scan.attempted),
            sql!("UPDATE feeds SET checked=?3,
                    started=iif(?5 IS NULL,NULL,?4),cursor=?5,total=?6,
                    failed=CASE WHEN ?8 IS NOT NULL THEN ?8<>?6 WHEN ?7 THEN
                      (SELECT count(*) FROM feed_entries WHERE repo=?1 AND kind=?2 AND seen=?4)<>?6
                      ELSE 0 END
                  WHERE repo=?1 AND kind=?2 AND attempted=?3",
                  scan.repo, scan.kind, scan.attempted, started, cursor, total, finished, distinct),
            // A positive dirty time comes from a webhook. Zero is a reader or
            // the other list seeded alongside a wake. Count only a check that
            // can retire the wake, using database time at save, not scan start.
            sql!("UPDATE feed_catalog SET delivered=f.dirty,
                    refreshed=CAST(round(unixepoch('subsec')*1000) AS INTEGER)
                  FROM feeds f WHERE f.repo=?1 AND f.kind=?2 AND f.attempted=?3
                  AND NOT f.failed AND f.dirty>0 AND f.dirty<=?3-10000",
                  scan.repo, scan.kind, scan.attempted),
            sql!("UPDATE feeds SET dirty=NULL WHERE repo=?1 AND kind=?2 AND attempted=?3
                  AND NOT failed AND dirty<=?3-10000",scan.repo, scan.kind, scan.attempted),
            sql!("UPDATE feeds SET total=NULL WHERE repo=?1 AND kind=?2 AND attempted=?3 AND failed",
                  scan.repo, scan.kind, scan.attempted),
            sql!("UPDATE feeds SET reconciled=?3,
                    first_reconciled=iif(reconciled IS NULL,?3,first_reconciled) WHERE repo=?1 AND kind=?2 AND attempted=?3 AND ?4 AND NOT failed",
                  scan.repo, scan.kind, scan.attempted, finished),
            sql!("DELETE FROM feed_entries WHERE repo=?1 AND kind=?2 AND ?4
                  AND EXISTS(SELECT 1 FROM feeds WHERE repo=?1 AND kind=?2 AND attempted=?5 AND reconciled=?5 AND NOT failed)
                  AND CASE WHEN ?6 IS NULL THEN seen IS NOT ?3
                      ELSE number NOT IN (SELECT value FROM json_each(?6)) END",
                  scan.repo, scan.kind, started, finished, scan.attempted, membership),
        ]).await?;
        Ok(())
    }

    /// An old delivery must not overwrite a newer one or follow a reused name.
    pub async fn activity_pull(&self, id: u64, entry: &Entry) -> Result<()> {
        self.db
            .batch(&[sql!(
                "INSERT INTO activity_pulls(repo,number,updated,closed,title,comments,metadata,metadata_at)
             SELECT repo,?3,?4,?5,?6,?7,?8,?4 FROM feed_repositories WHERE repo=?1 AND github_id=?2
             ON CONFLICT(repo,number) DO UPDATE SET updated=excluded.updated,
               closed=CASE WHEN excluded.updated>activity_pulls.updated THEN excluded.closed
                           WHEN closed=excluded.closed AND title=excluded.title THEN closed END,
               title=excluded.title,
               metadata=CASE WHEN excluded.updated>activity_pulls.updated OR metadata_at IS NOT activity_pulls.updated
                             OR metadata=excluded.metadata THEN excluded.metadata END,
               metadata_at=excluded.metadata_at,
               comments=CASE WHEN excluded.updated>activity_pulls.updated OR comments=excluded.comments
                             THEN excluded.comments END
             WHERE excluded.updated>=activity_pulls.updated",
                entry.repo,
                id,
                entry.number,
                entry.updated.as_millisecond(),
                entry.closed,
                entry.title,
                entry.comments,
                entry.metadata.as_ref().map(serde_json::to_string).transpose()?
            )])
            .await?;
        Ok(())
    }

    /// Review and conversation events do not give us a reliable total.
    pub async fn pull_comments_changed(
        &self,
        repo: &str,
        id: u64,
        number: u64,
        updated: Timestamp,
        reviewed: bool,
    ) -> Result<()> {
        self.db
            .batch(&[sql!(
                "INSERT INTO activity_comments(repo,number,updated,reviewed)
                 SELECT repo,?3,?4,?5 FROM feed_repositories WHERE repo=?1 AND github_id=?2
                 ON CONFLICT(repo,number) DO UPDATE SET
                   updated=max(activity_comments.updated,excluded.updated),
                   reviewed=max(activity_comments.reviewed,excluded.reviewed)
                 WHERE excluded.updated>activity_comments.updated OR excluded.reviewed>activity_comments.reviewed",
                repo,
                id,
                number,
                updated.as_millisecond(),
                i64::from(reviewed)
            )])
            .await?;
        Ok(())
    }

    /// Only legacy webhooks lack the revision stamp. A conflicting new webhook
    /// with an unknown value must remain unknown.
    pub async fn missing_pull(&self, now: Timestamp) -> Result<Option<PullRepair>> {
        let rows = self
            .db
            .batch(&[sql!(
                "UPDATE activity_pulls SET repair_after=?1+3600000
             WHERE (repo,number) IN (SELECT repo,number FROM activity_pulls
               WHERE metadata_at IS NULL AND closed IS NOT NULL AND repair_after<=?1
                 AND updated>=?1-604800000 AND (SELECT checked FROM feed_catalog)>=?1-1200000
               ORDER BY repair_after,updated LIMIT 1)
             RETURNING repo,number,updated,(SELECT github_id FROM feed_repositories r
                 WHERE r.repo=activity_pulls.repo) AS id",
                now.as_millisecond()
            )])
            .await?;
        rows[0].first().map(parse).transpose()
    }

    pub async fn repair_pull(
        &self,
        job: &PullRepair,
        updated: Timestamp,
        title: &str,
        closed: bool,
        data: &guichet_core::feed::Metadata,
    ) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE activity_pulls SET metadata=?5, metadata_at=?6, updated=?6,
               title=?7, closed=?8, comments=CASE WHEN updated=?6 THEN comments END
             WHERE repo=?1 AND number=?2 AND updated=?3 AND metadata_at IS NULL AND ?6>=updated
             AND EXISTS(SELECT 1 FROM feed_repositories WHERE repo=?1 AND github_id=?4)",
                job.repo,
                job.number,
                job.updated,
                job.id,
                serde_json::to_string(data)?,
                updated.as_millisecond(),
                title,
                closed
            )])
            .await?;
        Ok(())
    }

    /// Skip sparse windows, preserving the last examined key and all warnings.
    pub async fn feed(&self, request: &FeedRequest, now: Timestamp) -> Result<Feed> {
        let mut page = self
            .window(request, now, request.after.as_deref(), true)
            .await?;
        for _ in 1..4 {
            if !page.entries.is_empty() || page.next.is_none() {
                break;
            }
            let mut next = self
                .window(request, now, page.next.as_deref(), false)
                .await?;
            next.scanning |= page.scanning;
            next.missing_metadata = Some(
                page.missing_metadata.unwrap_or_default()
                    + next.missing_metadata.unwrap_or_default(),
            );
            page = next;
        }
        Ok(page)
    }

    /// Read a bounded window of summaries in the same snapshot as membership
    /// and health. Only a request naming one repository can wake its reader.
    async fn window(
        &self,
        request: &FeedRequest,
        now: Timestamp,
        after: Option<&str>,
        wake: bool,
    ) -> Result<Feed> {
        let repo = request.repo.as_deref();
        let mut before = (9_007_199_254_740_991_i64, "", 9_007_199_254_740_991_i64, "");
        if let Some(after) = after {
            let parts: Vec<_> = after.splitn(4, '.').collect();
            let [time, number, kind, rest @ ..] = parts.as_slice() else {
                bail!("invalid feed cursor")
            };
            let name = match (repo, rest) {
                (Some(name), []) => name,
                (None, [name]) => name,
                _ => bail!("invalid feed cursor"),
            };
            before = (time.parse()?, name, number.parse()?, kind);
        }
        let at = now.as_millisecond();
        let mut statements = vec![];
        if let Some(repo) = repo.filter(|_| wake) {
            statements.push(sql!(
                "INSERT INTO feeds(repo,kind,dirty)
                      SELECT repo,kind,0 FROM feed_repositories CROSS JOIN
                        (SELECT 'issue' AS kind UNION ALL SELECT 'discussion') WHERE repo=?1
                      ON CONFLICT(repo,kind) DO UPDATE SET dirty=0
                      WHERE (checked IS NULL OR checked<=?2-300000) AND dirty IS NULL",
                repo,
                at
            ));
            statements.push(sql!(
                "UPDATE feed_repositories SET seed_at=NULL WHERE repo=?1 AND seed_at IS NOT NULL",
                repo
            ));
        }
        let offset = statements.len();
        statements.push(sql!("SELECT checked,dirty FROM feed_catalog"));
        // Slash sorts immediately before '0', so this range matches exactly owner/.
        let (lo, hi) = match (repo, request.owner.as_deref()) {
            (Some(name), _) => (name.to_owned(), format!("{name}/")),
            (_, Some(owner)) => (format!("{owner}/"), format!("{owner}0")),
            _ => (String::new(), "~".to_owned()),
        };
        statements.push(sql!(
            "SELECT r.repo,r.github_id,
                    CASE WHEN count(f.checked)=2 THEN min(f.checked) END AS checked,
                    CASE WHEN count(f.reconciled)=2 THEN min(f.reconciled) END AS reconciled,
                    (max(f.started IS NOT NULL OR f.dirty IS NOT NULL)
                      OR EXISTS(SELECT 1 FROM feed_wakes WHERE repo=r.repo)) AS scanning,
                    coalesce(max(f.failed),0) AS failed
                  FROM feed_repositories r LEFT JOIN feeds f USING(repo)
                  WHERE r.repo>=?1 AND r.repo<?2 AND (?3 IS NULL OR r.repo=?3)
                  GROUP BY r.repo",
            lo,
            hi,
            repo
        ));
        // Limit examined rows even for sparse matches. Continue after the last
        // examined row, so an empty page can still lead to more results.
        macro_rules! window {
            ($scope:literal $(,$value:expr)?) => {
                sql!(concat!("SELECT repo,kind,number,updated,closed,title,comments,
                    EXISTS(SELECT 1 FROM feed_reads m WHERE m.repo=e.repo AND m.kind=e.kind AND m.number=e.number AND m.updated=e.updated) AS was_read,
                    CASE WHEN metadata_at=updated THEN metadata END AS metadata FROM feed_entries e WHERE ",
                    $scope, " (updated,repo,number,kind)<(?1,?2,?3,?4) AND updated>=?5
                    ORDER BY updated DESC,repo DESC,number DESC,kind DESC LIMIT 501"),
                    before.0,before.1,before.2,before.3,
                    request.since.map_or(-9_007_199_254_740_991_i64, |time|time.as_millisecond())
                    $(,$value)?)
            }
        }
        let kind = request.kind.as_deref();
        if !matches!(kind, Some("pull_request" | "workflow")) {
            statements.push(match (repo, request.owner.as_deref()) {
                (Some(name), _) => window!("repo=?6 AND ", name),
                (_, Some(owner)) => window!("substr(repo,1,instr(repo,'/')-1)=?6 AND ", owner),
                _ => window!(""),
            });
        }
        // Bound each source before merging. A single UNION over all three
        // makes SQLite sort the entire issue history on every page.
        let since = request
            .since
            .map_or(i64::MIN, |time| time.as_millisecond())
            .max(at - 7 * 86_400_000);
        if matches!(kind, Some("all" | "pull_request")) {
            macro_rules! pulls {
                ($scope:literal $(,$owner:expr)?) => {
                    sql!(concat!("SELECT p.repo,'pull_request' AS kind,p.number,p.updated,p.closed,p.title,c.reviewed,
                            EXISTS(SELECT 1 FROM feed_reads m WHERE m.repo=p.repo AND m.kind='pull_request' AND m.number=p.number AND m.updated=p.updated) AS was_read,
                            CASE WHEN p.metadata_at=p.updated THEN p.metadata END AS metadata,
                            CASE WHEN c.updated>=p.updated OR (c.reviewed=1 AND p.comments=0)
                                 THEN NULL ELSE p.comments END AS comments
                         FROM activity_pulls p LEFT JOIN activity_comments c USING(repo,number)
                         WHERE p.closed IS NOT NULL AND ", $scope,
                        "(p.updated,p.repo,p.number,'pull_request')<(?1,?2,?3,?4) AND p.updated>=?5
                         ORDER BY p.updated DESC,p.repo DESC,p.number DESC LIMIT 501"),
                         before.0,before.1,before.2,before.3,since $(,$owner)?)
                }
            }
            statements.push(match &request.owner {
                Some(owner) => pulls!("substr(p.repo,1,instr(p.repo,'/')-1)=?6 AND ", owner),
                None => pulls!(""),
            });
        }
        if matches!(kind, Some("all" | "workflow")) {
            statements.push(sql!(
                "SELECT repo,'workflow' AS kind,run AS number,updated*1000 AS updated,
                   1 AS closed,name AS title,NULL AS comments,
                   EXISTS(SELECT 1 FROM feed_reads m WHERE m.repo=workflow_results.repo AND m.kind='workflow'
                     AND m.number=workflow_results.run AND m.updated=workflow_results.updated*1000) AS was_read FROM main_failures AS workflow_results
                 WHERE failed=1 AND updated BETWEEN ?5 AND ?6 AND quiet_until<=?8
                  AND (updated*1000,repo,run,'workflow')<(?1,?2,?3,?4)
                  AND (?7 IS NULL OR substr(repo,1,instr(repo,'/')-1)=?7)
                 ORDER BY workflow_results.updated DESC,repo DESC,run DESC LIMIT 501",
                before.0,
                before.1,
                before.2,
                before.3,
                since / 1000,
                before.0 / 1000,
                request.owner,now.as_second()
            ));
        }
        let rows = self.db.batch(&statements).await?;
        #[derive(Deserialize)]
        struct Catalog {
            dirty: Option<i64>,
            checked: Option<i64>,
        }
        let catalog: Catalog = one(&rows[offset])?;
        if (request.kind.is_some() && catalog.dirty.is_some())
            || catalog.checked.is_none_or(|time| at - time > 1_200_000)
        {
            bail!("the GitHub App repository list is unavailable or overdue");
        }
        let states = &rows[offset + 1];
        if repo.is_some() && states.is_empty() {
            bail!("the GitHub App hasn't listed this public repository")
        }
        #[derive(Deserialize)]
        struct State {
            repo: String,
            github_id: u64,
            checked: Option<i64>,
            reconciled: Option<i64>,
            scanning: i64,
            failed: i64,
        }
        let mut included = std::collections::HashMap::new();
        let mut stale = 0;
        let mut freshness = Freshness::default();
        let mut checked = None;
        let mut reconciled = None;
        let mut scanning = false;
        let mut incomplete = false;
        let limit = if repo.is_some() { 900_000 } else { 86_400_000 };
        for row in states {
            let state: State = parse(row)?;
            if state.failed != 0 {
                if repo.is_some() {
                    bail!(
                        "the repository check failed or is overdue. Check the Worker and its GitHub App"
                    );
                }
                freshness.failed += 1;
                scanning = true;
                continue;
            }
            let Some(time) = state.checked else {
                freshness.unchecked += 1;
                scanning = true;
                continue;
            };
            let age = at - time;
            if age > limit {
                freshness.expired += 1;
                scanning = true;
                continue;
            }
            // Allow 15 minutes for cron to reach the older list after it
            // becomes eligible for the 12-hour refresh.
            freshness.overdue += usize::from(age > 43_200_000 + 900_000);
            included.insert(state.repo, state.github_id);
            stale += usize::from(age > 900_000);
            checked = Some(time.min(checked.unwrap_or(time)));
            if let Some(scan) = state.reconciled {
                reconciled = Some(scan.min(reconciled.unwrap_or(scan)));
            } else {
                incomplete = true
            }
            scanning |= state.scanning != 0;
        }
        let mut missing_metadata = 0;
        let mut entries = Vec::new();
        let mut next = None;
        let search = request.search.as_ref().map(|q| q.to_lowercase());
        #[derive(Deserialize)]
        struct Item {
            was_read: i64,
            repo: String,
            kind: EntryKind,
            number: u64,
            updated: i64,
            closed: i64,
            title: String,
            comments: Option<u64>,
            reviewed: Option<i64>,
            metadata: Option<String>,
        }
        impl Item {
            fn key(&self) -> (i64, &str, u64, &str) {
                (self.updated, &self.repo, self.number, self.kind.name())
            }
        }
        let mut candidates: Vec<Item> = rows[offset + 2..]
            .iter()
            .flatten()
            .map(parse)
            .collect::<Result<_>>()?;
        if rows.len() > offset + 3 {
            candidates.sort_unstable_by(|a, b| b.key().cmp(&a.key()));
        }
        for (i, item) in candidates.iter().take(500).enumerate() {
            let updated = Timestamp::from_millisecond(item.updated)?;
            if let Some(&id) = included.get(&item.repo)
                && (!request.unread || item.was_read == 0)
                && kind.is_none_or(|k| k == "all" || k == item.kind.name())
                && (!request.open && !request.unanswered || item.closed == 0)
                && request.since.is_none_or(|since| updated >= since)
                && search
                    .as_ref()
                    .is_none_or(|q| item.title.to_lowercase().contains(q))
            {
                let metadata = item
                    .metadata
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()?;
                let matched = request.filters.matches(&item.repo, metadata.as_ref());
                if matched.is_none() && (!request.unanswered || item.comments == Some(0)) {
                    missing_metadata += 1;
                }
                // A written review is enough to rule out an unanswered PR,
                // even when the exact number of comments is unknown.
                if matched != Some(false)
                    && request.unanswered
                    && item.comments.is_none()
                    && item.reviewed != Some(1)
                {
                    scanning = true;
                }
                if matched == Some(true) && (!request.unanswered || item.comments == Some(0)) {
                    entries.push(Entry {
                        receipt: Some(Receipt {
                            repo: item.repo.clone(),
                            id,
                            kind: item.kind,
                            number: item.number,
                            updated: item.updated,
                            read: item.was_read != 0,
                        }),
                        metadata,
                        repo: item.repo.clone(),
                        kind: item.kind,
                        number: item.number,
                        updated,
                        closed: item.closed != 0,
                        title: item.title.clone(),
                        comments: item.comments,
                    });
                }
            }
            if entries.len() == 100 || i == 499 {
                if candidates.len() > i + 1 && !included.is_empty() {
                    let kind = item.kind.name();
                    let suffix = if repo.is_none() {
                        format!(".{}", item.repo)
                    } else {
                        String::new()
                    };
                    next = Some(format!("{}.{}.{kind}{suffix}", item.updated, item.number));
                }
                break;
            }
        }
        Ok(Feed {
            tracks_reads: true,
            missing_metadata: Some(missing_metadata),
            kind: request.kind.clone(),
            checked: checked.map(Timestamp::from_millisecond).transpose()?,
            reconciled: reconciled
                .filter(|_| !incomplete)
                .map(Timestamp::from_millisecond)
                .transpose()?,
            scanning: scanning || incomplete,
            entries,
            next,
            coverage: repo.is_none().then_some(Coverage {
                repositories: states.len(),
                included: included.len(),
                stale,
                freshness: Some(freshness),
            }),
        })
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::{Ring, ready};

    #[test]
    fn upgrade_repairs_only_legacy_lists_and_guards_pull_identity() {
        use crate::{
            MIGRATIONS,
            database::{Database, Memory},
            statements,
        };
        let db = Memory::new(Default::default()).unwrap();
        let now = Timestamp::from_second(1800000000).unwrap();
        let at = now.as_millisecond();
        let mut batch: Vec<_> = MIGRATIONS[..28]
            .iter()
            .flat_map(|m| statements(m))
            .collect();
        batch.extend([
            sql!("CREATE TABLE schema (version INTEGER NOT NULL) STRICT"),
            sql!("INSERT INTO schema VALUES (28)"),
            sql!("UPDATE feed_catalog SET checked=?1",at),
            sql!("INSERT INTO feed_repositories(repo,github_id) VALUES('example/a',7)"),
            sql!("INSERT INTO feeds(repo,kind,checked,total,cursor) VALUES
                    ('example/a','issue',?1,2,'old'),('example/a','discussion',?1,1,NULL)",at),
            sql!("INSERT INTO feed_entries(repo,kind,number,updated,closed,title,metadata,metadata_at) VALUES
                    ('example/a','issue',1,?1,0,'First',NULL,NULL),
                    ('example/a','discussion',2,?1,0,'Second','{}',?1)",at),
            sql!("INSERT INTO activity_pulls(repo,number,updated,closed,title,comments) VALUES('example/a',3,?1,0,'Third',0)",at),
        ]);
        ready(db.batch(&batch)).unwrap();
        let store = ready(Store::open(Box::new(db))).unwrap();
        assert!(ready(store.due_feeds(now, true)).unwrap().is_empty());
        let scans = ready(store.due_feeds(now, false)).unwrap();
        assert_eq!(scans.len(), 1);
        assert!(matches!(scans[0].kind, TopicKind::Issue));
        assert!(scans[0].total.is_none() && scans[0].cursor.is_none());
        let mut job = ready(store.missing_pull(now)).unwrap().unwrap();
        assert!(ready(store.missing_pull(now)).unwrap().is_none());
        assert_eq!(job.id, 7);
        let data = guichet_core::feed::Metadata {
            author: Some("alex".into()),
            ..Default::default()
        };
        let repaired = || {
            !ready(store.db.batch(&[sql!(
                "SELECT 1 FROM activity_pulls WHERE metadata_at=updated"
            )]))
            .unwrap()[0]
                .is_empty()
        };
        job.id = 8;
        ready(store.repair_pull(&job, now, "Third", false, &data)).unwrap();
        assert!(!repaired());
        job.id = 7;
        let later = now + jiff::SignedDuration::from_secs(20);
        ready(store.repair_pull(
            &job,
            now - jiff::SignedDuration::from_secs(1),
            "Old",
            false,
            &data,
        ))
        .unwrap();
        assert!(!repaired());
        ready(store.repair_pull(&job, later, "Revised", true, &data)).unwrap();
        ready(store.repair_pull(&job, later, "Delayed", false, &data)).unwrap();
        assert_eq!(ready(store.db.batch(&[sql!(
            "SELECT 1 FROM activity_pulls WHERE updated=?1 AND title='Revised' AND closed AND comments IS NULL",later.as_millisecond()
        )])).unwrap()[0].len(),1);
        assert!(repaired());
    }

    #[test]
    fn one_page_checks_membership_without_marking_unchanged_entries() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let repo = "example/widget";
        ready(store.catalog(&[(repo.into(), 1)], now)).unwrap();
        let scan = |minute| {
            let at = now + jiff::SignedDuration::from_mins(minute);
            ready(store.due_feeds(at, false))
                .unwrap()
                .into_iter()
                .find(|s| matches!(s.kind, TopicKind::Issue))
                .unwrap()
        };
        let save = |job: &Scan, ids: &[u64], total, cursor| {
            let entries = ids
                .iter()
                .map(|&number| {
                    serde_json::from_value::<Entry>(serde_json::json!({
                        "repo": repo,
                        "kind": "issue",
                        "number": number,
                        "title": "Example",
                        "updated": now,
                        "closed": false,
                        "comments": 0,
                    }))
                    .unwrap()
                })
                .collect::<Vec<_>>();
            ready(store.save_feed(
                job,
                &entries,
                total,
                Some(job.started.unwrap_or(job.attempted)),
                cursor,
            ))
            .unwrap();
        };
        let stored = || {
            let rows = ready(
                store
                    .db
                    .batch(&[sql!("SELECT number,seen FROM feed_entries ORDER BY number")]),
            )
            .unwrap();
            rows[0]
                .iter()
                .map(|row| (row["number"].as_u64().unwrap(), row["seen"].as_i64()))
                .collect::<Vec<_>>()
        };
        let first = scan(1);
        save(&first, &[1], 2, Some("next"));
        let end = scan(2);
        save(&end, &[2], 2, None);
        let marked = vec![(1, Some(first.attempted)), (2, Some(first.attempted))];
        assert_eq!(stored(), marked);

        // Request a refresh. A repeated number cannot stand in for a missing one.
        let request = FeedRequest {
            repo: Some(repo.into()),
            ..Default::default()
        };
        ready(store.feed(&request, now + jiff::SignedDuration::from_mins(8))).unwrap();
        let incomplete = scan(8);
        save(&incomplete, &[1, 1], 2, None);
        assert_eq!(stored(), marked);
        let retry = scan(9);
        save(&retry, &[2, 3], 2, None);
        assert_eq!(stored(), [(2, Some(first.attempted)), (3, None)]);
        // A superseded page cannot delete newer results.
        save(&incomplete, &[], 0, None);
        assert_eq!(stored().len(), 2);
        let later = now + jiff::SignedDuration::from_mins(15);
        ready(store.catalog(&[(repo.into(), 1)], later)).unwrap();
        ready(store.feed(&request, later)).unwrap();
        save(&scan(15), &[], 0, None);
        assert!(stored().is_empty());
    }

    #[test]
    fn aggregate_skips_failed_and_expired_repositories_without_waking_them() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let repos = [
            "example/a",
            "example/b",
            "example/c",
            "example/d",
            "elsewhere/e",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, repo)| (repo.to_string(), i as u64))
        .collect::<Vec<_>>();
        ready(store.catalog(&repos, now)).unwrap();
        ready(store.db.batch(&[
            sql!("INSERT INTO feeds(repo,kind,checked,reconciled,failed)
                  SELECT repo,kind,?1-CASE repo WHEN 'example/a' THEN 960000 WHEN 'example/b' THEN 86400001 ELSE 0 END,
                    ?1,repo='example/c' FROM feed_repositories CROSS JOIN
                    (SELECT 'issue' AS kind UNION ALL SELECT 'discussion') WHERE repo<>'example/d'", now.as_millisecond()),
            sql!("INSERT INTO feed_entries(repo,kind,number,updated,closed,title,comments)
                  SELECT repo,kind,1,?1,0,'Example',0 FROM feeds",now.as_millisecond())
        ])).unwrap();
        let request = FeedRequest {
            owner: Some("example".into()),
            ..Default::default()
        };
        let feed = ready(store.feed(&request, now)).unwrap();
        let coverage = feed.coverage.unwrap();
        assert_eq!(
            (coverage.repositories, coverage.included, coverage.stale),
            (4, 1, 1)
        );
        let health = coverage.freshness.unwrap();
        assert_eq!(
            (
                health.overdue,
                health.failed,
                health.expired,
                health.unchecked
            ),
            (0, 1, 1, 1)
        );
        assert_eq!(feed.entries.len(), 2);
        assert!(feed.entries.iter().all(|e| e.repo == "example/a"));
        assert!(feed.scanning);
        assert_eq!(
            feed.checked.unwrap().as_millisecond(),
            now.as_millisecond() - 960000
        );
        assert!(ready(store.due_feeds(now, true)).unwrap().is_empty());
        let later = Timestamp::from_millisecond(now.as_millisecond() + 1200001).unwrap();
        assert!(ready(store.feed(&request, later)).is_err());
    }

    #[test]
    fn quiet_lists_warn_only_after_the_scheduled_refresh_and_expire_after_a_day() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        ready(store.catalog(&[("example/a".into(), 1)], now)).unwrap();
        ready(store.db.batch(&[sql!(
            "INSERT INTO feeds(repo,kind,checked,reconciled) VALUES
            ('example/a','issue',?1,?1),('example/a','discussion',?1,?1)",
            now.as_millisecond()
        )]))
        .unwrap();
        for (age, included, overdue) in [
            (43_200_000, 1, 0),
            (44_100_000, 1, 0),
            (44_100_001, 1, 1),
            (86_400_000, 1, 1),
            (86_400_001, 0, 0),
        ] {
            ready(store.db.batch(&[sql!(
                "UPDATE feeds SET checked=?1 WHERE kind='discussion'",
                now.as_millisecond() - age
            )]))
            .unwrap();
            let feed = ready(store.feed(&FeedRequest::default(), now)).unwrap();
            let coverage = feed.coverage.unwrap();
            assert_eq!(coverage.included, included);
            assert_eq!(coverage.freshness.unwrap().overdue, overdue);
            assert_eq!(feed.scanning, included == 0);
        }
    }

    #[test]
    fn aggregate_pages_ties_and_advances_even_when_no_titles_match() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        ready(store.catalog(&[("example/a".into(), 1), ("example/b.rs".into(), 2)], now)).unwrap();
        ready(store.db.batch(&[
            sql!(
                "INSERT INTO feeds(repo,kind,checked,reconciled)
                  SELECT repo,kind,?1,?1 FROM feed_repositories CROSS JOIN
                    (SELECT 'issue' AS kind UNION ALL SELECT 'discussion')",
                now.as_millisecond()
            ),
            sql!(
                "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<251)
                  INSERT INTO feed_entries(repo,kind,number,updated,closed,title,comments)
                  SELECT repo,'issue',n,?1,n=2,iif(n<=3,'100%','Example'),n=3
                    FROM feed_repositories CROSS JOIN seq",
                now.as_millisecond()
            ),
        ]))
        .unwrap();
        let mut request = FeedRequest::default();
        let mut seen = std::collections::HashSet::new();
        loop {
            let page = ready(store.feed(&request, now)).unwrap();
            for entry in page.entries {
                assert!(seen.insert((entry.repo, entry.number)));
            }
            request.after = page.next;
            if request.after.is_none() {
                break;
            }
        }
        assert_eq!(seen.len(), 502);
        // Force an issue and a PR to share the page boundary. The PR wins
        // the tie on kind, then the issue follows on page two.
        ready(store.activity_pull(
            2,
            &Entry {
                receipt: None,
                metadata: None,
                repo: "example/b.rs".into(),
                number: 152,
                updated: now,
                comments: Some(0),
                title: "Example".into(),
                kind: EntryKind::PullRequest,
                closed: false,
            },
        ))
        .unwrap();
        let mut all = FeedRequest {
            kind: Some("all".into()),
            ..Default::default()
        };
        let first = ready(store.feed(&all, now)).unwrap();
        assert_eq!(first.entries[99].kind, EntryKind::PullRequest);
        all.after = first.next;
        let second = ready(store.feed(&all, now)).unwrap();
        assert_eq!(second.entries[0].kind, EntryKind::Issue);
        assert_eq!(second.entries[0].number, 152);

        request.search = Some("%".into());
        request.unanswered = true;
        let first = ready(store.feed(&request, now)).unwrap();
        assert_eq!(first.entries.len(), 1);
        request.after = first.next;
        assert!(request.after.is_some());
        let last = ready(store.feed(&request, now)).unwrap();
        assert_eq!(last.entries.len(), 1);
        assert_eq!(last.entries[0].repo, "example/a");
        assert_eq!(last.entries[0].number, 1);
        assert!(last.next.is_none());
        request.after = None;
        request.search = Some("missing".into());
        let empty = ready(store.feed(&request, now)).unwrap();
        assert!(empty.entries.is_empty() && empty.next.is_none());
        request.search = None;
        request.unanswered = false;
        request.filters.author = Some("alex".into());
        ready(store.db.batch(&[sql!(
            "UPDATE feed_entries SET metadata_at=updated,metadata=json_object('author','alex')
             WHERE repo='example/a' AND number=1"
        )]))
        .unwrap();
        let sparse = ready(store.feed(&request, now)).unwrap();
        assert_eq!(sparse.entries.len(), 1);
        assert_eq!(sparse.missing_metadata, Some(501));
        assert!(sparse.next.is_none());
        request.since = Some(Timestamp::from_millisecond(now.as_millisecond() + 1).unwrap());
        assert!(ready(store.feed(&request, now)).unwrap().next.is_none());
    }

    #[test]
    fn a_written_review_outlasts_a_quiet_week_but_not_the_repository() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let old = now - jiff::SignedDuration::from_hours(8 * 24);
        let repo = "example/widget";
        let request = FeedRequest {
            kind: Some("pull_request".into()),
            unanswered: true,
            ..Default::default()
        };
        let publish = |id, at: Timestamp| {
            ready(store.catalog(&[(repo.into(), id)], at)).unwrap();
            ready(store.db.batch(&[sql!(
                "INSERT INTO feeds(repo,kind,checked,reconciled)
                 SELECT repo,kind,?1,?1 FROM feed_repositories CROSS JOIN
                 (SELECT 'issue' AS kind UNION ALL SELECT 'discussion') WHERE true
                 ON CONFLICT(repo,kind) DO UPDATE SET checked=?1,reconciled=?1",
                at.as_millisecond()
            )]))
            .unwrap();
            ready(store.activity_pull(
                id,
                &Entry {
                    receipt: None,
                    metadata: None,
                    repo: repo.into(),
                    number: 1,
                    kind: EntryKind::PullRequest,
                    updated: at,
                    comments: Some(0),
                    title: "Example".into(),
                    closed: false,
                },
            ))
            .unwrap();
        };
        publish(1, old);
        ready(store.pull_comments_changed(repo, 1, 1, old, false)).unwrap();
        assert!(ready(store.feed(&request, old)).unwrap().scanning);
        ready(store.pull_comments_changed(repo, 1, 1, old, true)).unwrap();
        ready(store.forget_events(now)).unwrap();
        assert!(
            ready(store.db.batch(&[sql!("SELECT 1 FROM activity_pulls")])).unwrap()[0].is_empty()
        );
        publish(1, now);
        let reviewed = ready(store.feed(&request, now)).unwrap();
        assert!(reviewed.entries.is_empty());
        assert!(!reviewed.scanning);
        let later = now + jiff::SignedDuration::from_mins(1);
        publish(2, later);
        assert_eq!(ready(store.feed(&request, later)).unwrap().entries.len(), 1);
    }

    #[test]
    fn cron_advances_old_work_while_events_keep_arriving() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let repos: Vec<_> = (1..=3).map(|id| (format!("example/r{id}"), id)).collect();
        ready(store.catalog(&repos, now)).unwrap();
        let ask = |repo: &str| {
            ready(store.feed(
                &FeedRequest {
                    repo: Some(repo.into()),
                    open: false,
                    after: None,
                    ..Default::default()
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
            repo: Some(repo.into()),
            open: false,
            after: None,
            ..Default::default()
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
    fn pending_repositories_from_before_the_upgrade_get_ranked_once() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        ready(store.db.batch(&[sql!(
            "INSERT INTO feed_repositories(repo,github_id,seed_at)
            VALUES ('example/a',1,1),('example/z',2,1)"
        )]))
        .unwrap();
        let mut repos = [("example/z".into(), 2), ("example/a".into(), 1)];
        ready(store.catalog(&repos, now)).unwrap();
        repos.reverse();
        let later = now + jiff::SignedDuration::from_secs(1);
        ready(store.catalog(&repos, later)).unwrap();
        let jobs = ready(store.due_feeds(later, false)).unwrap();
        assert_eq!(jobs.len(), 2);
        assert!(jobs.iter().all(|job| job.repo == "example/z"));
    }

    #[test]
    fn catalog_order_starts_recent_repositories_first_without_starving_older_work() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let minute = jiff::SignedDuration::from_mins(1);
        let busy = ("example/z".to_string(), 1);
        let quiet = ("example/b".to_string(), 2);
        let new = ("example/a".to_string(), 3);
        ready(store.catalog(&[busy.clone(), quiet.clone()], now)).unwrap();
        assert!(ready(store.due_feeds(now, false)).unwrap().is_empty());
        let first = ready(store.due_feeds(now + minute, false)).unwrap();
        assert_eq!(first.len(), 2);
        for job in first {
            assert_eq!(job.repo, busy.0);
            ready(store.save_feed(&job, &[], 1, Some(job.attempted), Some("next"))).unwrap();
        }
        // A newer listing neither promotes new grants over existing seeds nor
        // lets the busy repository's older pages crowd out the quiet one.
        ready(store.catalog(&[new.clone(), quiet.clone(), busy.clone()], now + minute)).unwrap();
        let next = ready(store.due_feeds(now + minute * 2, false)).unwrap();
        assert_eq!(next.len(), 4);
        assert_eq!(next.iter().filter(|job| job.repo == quiet.0).count(), 2);
        assert_eq!(
            next.iter()
                .filter(|job| job.repo == busy.0 && job.cursor.as_deref() == Some("next"))
                .count(),
            2
        );
        let more = ready(store.due_feeds(now + minute * 3, false)).unwrap();
        assert_eq!(more.iter().filter(|job| job.repo == new.0).count(), 2);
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
            pull_request: false,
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
            repo: Some("example/repo999".into()),
            open: false,
            after: None,
            ..Default::default()
        };
        let refresh = later + jiff::SignedDuration::from_mins(1);
        ready(store.catalog(&repos, refresh)).unwrap();
        assert!(ready(store.due_feeds(refresh, true)).unwrap().is_empty());
        let first = FeedRequest {
            repo: Some("example/repo1".into()),
            open: false,
            after: None,
            ..Default::default()
        };
        ready(store.feed(&first, refresh)).unwrap();
        let active = ready(store.due_feeds(refresh, true)).unwrap();
        assert_eq!(active.len(), 2);
        let quiet = ready(store.due_feeds(refresh, false)).unwrap();
        assert_eq!(quiet.len(), 2);
        assert!(quiet.iter().all(|job| job.repo == "example/repo2"));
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
