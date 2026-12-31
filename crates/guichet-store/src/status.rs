//! Whether guichet can be sure that it caught everything.

use crate::database::sql;
use crate::{Store, one, parse};
use guichet_core::{Comparison, GAP, Gap, LONGEST_WITHOUT_LIST, List, Saved, Status, ago};
use jdx_err::Result;
use jiff::Timestamp;
use serde::Deserialize;

#[derive(Deserialize)]
struct ListRow {
    finished_at: i64,
    counted: i64,
    saved: i64,
}

#[derive(Deserialize)]
struct Counts {
    arrivals: i64,
    threads: i64,
    subjects: i64,
    unrecognized: i64,
    unlisted: i64,
    items: i64,
    without_item: i64,
}

#[derive(Deserialize)]
struct Checks {
    first: Option<i64>,
    last: Option<i64>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct GapRow {
    from_at: i64,
    to_at: i64,
    overlaps: i64,
    removed: i64,
}

#[derive(Deserialize)]
struct ComparisonRow {
    at: i64,
    missing: u32,
    late: u32,
    unread: u32,
    names: String,
}

pub async fn status(store: &Store, now: Timestamp) -> Result<Status> {
    let time = |s: Option<i64>| s.map(Timestamp::from_second).transpose();
    let results = store
        .db
        .batch(&[
            sql!(
                "SELECT c.finished_at, c.counted,
               (SELECT count(*) FROM json_each(l.entries) e WHERE EXISTS (SELECT 1 FROM arrivals a
                 WHERE a.source = l.source AND a.thread_key = e.value ->> 0)) AS saved
             FROM lists l JOIN checks c ON c.id = l.check_id"
            ),
            // A thread that arrived after the last full read isn't in its list yet.
            sql!(
                "SELECT (SELECT count(*) FROM arrivals) AS arrivals,
               (SELECT count(*) FROM threads) AS threads,
               (SELECT count(*) FROM subjects) AS subjects,
               (SELECT count(*) FROM threads WHERE subject_id IS NULL) AS unrecognized,
               (SELECT count(*) FROM threads t JOIN lists l ON l.source = t.source
                JOIN checks c ON c.id = l.check_id
                WHERE t.key NOT IN (SELECT e.value ->> 0 FROM lists, json_each(entries) e)
                  AND NOT EXISTS (SELECT 1 FROM arrivals a WHERE a.source = t.source
                    AND a.thread_key = t.key AND a.check_id <> l.check_id
                    AND (a.check_id > l.check_id OR a.saved_at >= c.started_at))) AS unlisted,
               (SELECT count(*) FROM items) AS items,
               (SELECT count(*) FROM threads t
                WHERE NOT EXISTS (SELECT 1 FROM items i WHERE i.subject_id = t.subject_id)
                  AND (t.subject_id IS NOT NULL
                    OR NOT EXISTS (SELECT 1 FROM items i WHERE i.thread_id = t.id))) AS without_item"
            ),
            sql!(
                "SELECT (SELECT min(finished_at) FROM checks WHERE result = 'ok') AS first,
               (SELECT max(finished_at) FROM checks WHERE result = 'ok') AS last,
               (SELECT error FROM checks WHERE finished_at IS NOT NULL
                ORDER BY id DESC LIMIT 1) AS error"
            ),
            // Work out the gaps from the times of successful checks. Nothing reports
            // a gap, so nothing can forget to.
            //
            // The front of the list is read when a check starts, so the time between
            // two starts is the time nobody looked.
            sql!(
                "SELECT from_at, to_at,
               coalesce(f.overlaps, 0) AS overlaps, coalesce(f.removed, 0) AS removed
             FROM (SELECT started_at AS to_at,
                     lag(started_at) OVER (ORDER BY id) AS from_at
                   FROM checks WHERE result = 'ok')
             LEFT JOIN checks f ON f.id = (SELECT min(id) FROM checks
               WHERE kind = 'full' AND result = 'ok' AND finished_at >= to_at
                 AND overlaps IS NOT NULL)
             WHERE to_at - from_at > ?1 ORDER BY from_at",
                GAP.as_secs(),
            ),
            sql!("SELECT at, missing, late, unread, names FROM comparison"),
        ])
        .await?;

    let list = match results[0].first() {
        Some(row) => {
            let row: ListRow = parse(row)?;
            Some(List {
                at: Timestamp::from_second(row.finished_at)?,
                counted: row.counted,
                saved: row.saved,
            })
        }
        None => None,
    };
    let counts: Counts = one(&results[1])?;
    let saved = Saved {
        arrivals: counts.arrivals,
        threads: counts.threads,
        subjects: counts.subjects,
        unrecognized: counts.unrecognized,
        unlisted: counts.unlisted,
        items: counts.items,
    };
    let checks: Checks = one(&results[2])?;
    let first_check = time(checks.first)?;
    let last_check = time(checks.last)?;
    let error = checks.error;
    let mut gaps = Vec::new();
    for row in &results[3] {
        let row: GapRow = parse(row)?;
        gaps.push(Gap {
            from: Timestamp::from_second(row.from_at)?,
            to: Timestamp::from_second(row.to_at)?,
            covered: row.overlaps != 0,
            removed: row.removed,
        });
    }
    let comparison = match results[4].first() {
        Some(row) => {
            let row: ComparisonRow = parse(row)?;
            Some(Comparison {
                at: Timestamp::from_second(row.at)?,
                missing: row.missing,
                late: row.late,
                unread: row.unread,
                names: serde_json::from_str(&row.names)?,
            })
        }
        None => None,
    };

    let mut doubts = Vec::new();
    match (&list, last_check) {
        (None, _) | (_, None) => doubts.push("The list hasn't been read completely yet.".into()),
        (Some(list), Some(last)) => {
            if now.duration_since(last) > GAP {
                doubts.push(format!("The last successful check was {}.", ago(last, now)));
            }
            if now.duration_since(list.at) > LONGEST_WITHOUT_LIST {
                doubts.push(format!(
                    "The last complete read of the list was {}.",
                    ago(list.at, now)
                ));
            }
            if list.saved != list.counted {
                doubts.push(format!(
                    "GitHub lists {} threads, but {} of them are saved.",
                    list.counted, list.saved
                ));
            }
        }
    }
    if counts.without_item > 0 {
        doubts.push(format!(
            "{} saved threads have no work item.",
            counts.without_item
        ));
    }
    for gap in gaps.iter().filter(|gap| !gap.covered) {
        doubts.push(format!(
            "Nothing was checked from {} to {}, and no later read reached back that far.",
            gap.from, gap.to
        ));
    }
    for gap in gaps.iter().filter(|gap| gap.covered && gap.removed > 0) {
        doubts.push(format!(
            "Nothing was checked from {} to {}, and known threads left GitHub's list around \
             then ({}). Others that arrived in that time may have left too.",
            gap.from, gap.to, gap.removed
        ));
    }
    if let Some(Comparison { missing, names, .. }) = &comparison
        && *missing > 0
    {
        let mut what = names.clone();
        let more = (*missing as usize).saturating_sub(names.len());
        if more > 0 && !names.is_empty() {
            what.push(format!("and {more} more"));
        }
        let what = match what.is_empty() {
            true => String::new(),
            false => format!(": {}", what.join("; ")),
        };
        doubts.push(format!(
            "The independent check found something that isn't saved{what}."
        ));
    }
    Ok(Status {
        sure: doubts.is_empty(),
        doubts,
        list,
        saved,
        gaps,
        first_check,
        last_check,
        error,
        comparison,
        events: store.events(now).await?,
        feeds: None,
    })
}

impl Store {
    /// Read just the catalog, scan progress and event counters. No feed entries.
    pub async fn feed_status(
        &self,
        now: Timestamp,
        queue_bound: bool,
    ) -> Result<guichet_core::FeedStatus> {
        #[derive(Deserialize)]
        struct Progress {
            repositories: i64,
            backfilled: i64,
            pending: i64,
            failed: i64,
            catalog_checked: Option<i64>,
            login_failed_since: Option<i64>,
            oldest_scan_started: Option<i64>,
            last_checked: Option<i64>,
            last_reconciled: Option<i64>,
            last_event_hour: Option<i64>,
            delivered: Option<i64>,
            refreshed: Option<i64>,
        }
        // Keep the unit a repository even if both lists have pending wakes and
        // a scan in progress. Unseeded repositories lack rows in feeds.
        let results = self
            .db
            .batch(&[sql!(
                "WITH progress AS (
              SELECT r.repo, count(f.reconciled) AS complete, max(f.failed) AS failed,
                min(f.started) AS oldest, max(f.checked) AS latest,
                min(f.reconciled) AS reconciled,
                max(f.dirty IS NOT NULL OR f.started IS NOT NULL OR f.checked<=?1-43200000) AS due
              FROM feed_repositories r LEFT JOIN feeds f USING(repo) GROUP BY r.repo
            )
            SELECT count(*) AS repositories,
               count(*) FILTER (WHERE complete=2) AS backfilled,
               count(*) FILTER (WHERE complete<2 OR failed OR due OR EXISTS
                 (SELECT 1 FROM feed_wakes w WHERE w.repo=progress.repo)) AS pending,
               count(*) FILTER (WHERE failed) AS failed,
               min(oldest) AS oldest_scan_started, max(latest) AS last_checked,
               max(reconciled) FILTER (WHERE complete=2) AS last_reconciled,
               (SELECT checked FROM feed_catalog) AS catalog_checked,
               (SELECT delivered FROM feed_catalog) AS delivered,
               (SELECT refreshed FROM feed_catalog) AS refreshed,
               (SELECT failed_since FROM app_login) AS login_failed_since,
               (SELECT max(hour)*3600 FROM events WHERE name IN
                 ('issues','issue_comment','discussion','discussion_comment')) AS last_event_hour
            FROM progress",
                now.as_millisecond()
            )])
            .await?;
        let row: Progress = one(&results[0])?;
        let time = |ms: Option<i64>| ms.map(Timestamp::from_millisecond).transpose();
        Ok(guichet_core::FeedStatus {
            repositories: row.repositories,
            backfilled: row.backfilled,
            pending: row.pending,
            failed: row.failed,
            catalog_checked: time(row.catalog_checked)?,
            catalog_overdue: row
                .catalog_checked
                .is_none_or(|ms| now.as_millisecond() - ms > 1_200_000),
            login_failed_since: row
                .login_failed_since
                .map(Timestamp::from_second)
                .transpose()?,
            oldest_scan_started: time(row.oldest_scan_started)?,
            last_checked: time(row.last_checked)?,
            last_reconciled: time(row.last_reconciled)?,
            last_event_hour: row
                .last_event_hour
                .map(Timestamp::from_second)
                .transpose()?,
            webhook_refresh: match (row.delivered, row.refreshed) {
                (Some(delivered), Some(refreshed)) if refreshed >= delivered => {
                    Some(guichet_core::WebhookRefresh {
                        delivered: Timestamp::from_millisecond(delivered)?,
                        refreshed: Timestamp::from_millisecond(refreshed)?,
                        latency_ms: refreshed - delivered,
                    })
                }
                _ => None,
            },
            queue_bound,
        })
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::{Ring, ready};
    use jiff::SignedDuration;

    #[test]
    fn only_a_successful_check_after_the_settling_delay_records_latency() {
        let store = Store::in_memory().unwrap();
        let at = |s: i64| Timestamp::from_second(s + 100).unwrap();
        let repo = "example/widget";
        ready(store.catalog(&[(repo.into(), 1)], at(1))).unwrap();
        let read = || {
            ready(store.feed_status(at(200), false))
                .unwrap()
                .webhook_refresh
        };
        let scan = |s| {
            ready(store.due_feeds(at(s), true))
                .unwrap()
                .into_iter()
                .find(|scan| scan.kind == guichet_core::TopicKind::Issue)
                .unwrap()
        };
        for time in [5, 10] {
            ready(store.event(
                "issues",
                Some(&[Ring {
                    repo: repo.into(),
                    numbers: vec![1],
                    pull_request: false,
                    commit: None,
                }]),
                at(time),
            ))
            .unwrap();
        }
        ready(store.save_feed(&scan(15), &[], 0, Some(115000), None)).unwrap();
        assert!(read().is_none());
        let failed = scan(30);
        ready(store.save_feed(&failed, &[], 1, Some(130000), None)).unwrap();
        assert!(read().is_none());
        let retry = scan(90);
        ready(store.save_feed(&failed, &[], 0, Some(130000), None)).unwrap();
        assert!(read().is_none());
        ready(store.save_feed(&retry, &[], 0, Some(190000), None)).unwrap();
        let sample = read().unwrap();
        assert_eq!(sample.delivered, at(10));
        assert_eq!(
            sample.latency_ms,
            sample.refreshed.as_millisecond() - at(10).as_millisecond()
        );
    }

    #[test]
    fn feed_progress_counts_each_repository_once() {
        let store = Store::in_memory().unwrap();
        let at = Timestamp::from_second(1_800_000_000).unwrap();
        let minute = SignedDuration::from_mins(1);
        let read = |now| ready(store.feed_status(now, false)).unwrap();
        let empty = read(at);
        assert_eq!(empty.repositories, 0);
        assert!(empty.catalog_overdue);
        assert!(!empty.queue_bound);
        let repo = "example/widget";
        ready(store.catalog(&[(repo.into(), 1), ("example/quiet".into(), 2)], at)).unwrap();
        let wake = |name, now| {
            ready(store.event(
                name,
                Some(&[Ring {
                    repo: repo.into(),
                    numbers: vec![7],
                    pull_request: false,
                    commit: None,
                }]),
                now,
            ))
            .unwrap()
        };
        wake("issues", at);
        wake("discussion_comment", at);
        let jobs = ready(store.due_feeds(at + minute, true)).unwrap();
        assert_eq!(jobs.len(), 2);
        let start = jobs[0].attempted;
        ready(store.save_feed(&jobs[0], &[], 0, Some(start), None)).unwrap();
        ready(store.save_feed(&jobs[1], &[], 0, Some(start), Some("more"))).unwrap();
        let partial = read(at + minute);
        assert_eq!(
            (partial.repositories, partial.pending, partial.backfilled),
            (2, 2, 0)
        );
        assert_eq!(partial.oldest_scan_started, Some(at + minute));
        assert_eq!(partial.last_checked, Some(at + minute));
        assert_eq!(partial.last_reconciled, None);
        assert_eq!(partial.last_event_hour, Some(at));
        let resumed = ready(store.due_feeds(at + minute * 2, false)).unwrap();
        for job in &resumed {
            if job.repo == repo {
                ready(store.save_feed(job, &[], 0, Some(start), None)).unwrap();
            } else {
                ready(store.retry_feed(job)).unwrap();
            }
        }
        let done = read(at + minute * 2);
        assert_eq!((done.pending, done.backfilled, done.failed), (1, 1, 1));
        assert_eq!(done.oldest_scan_started, None);
        assert_eq!(done.last_reconciled, Some(at + minute));
        wake("discussion", at + minute * 3);
        wake("issue_comment", at + minute * 3);
        assert_eq!(read(at + minute * 3).pending, 2);
        ready(store.app_login(Some("refused"), at + minute * 3)).unwrap();
        assert!(!read(at + minute * 20).catalog_overdue);
        let overdue = read(at + minute * 21);
        assert!(overdue.catalog_overdue);
        assert_eq!(overdue.login_failed_since, Some(at + minute * 3));
    }
}
