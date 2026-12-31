//! Bounded hourly measurements of scheduled checks and queue work.
use crate::{Row, Store, database::sql, one};
use jdx_err::Result;
use jiff::Timestamp;
use serde::Deserialize;

const HOUR: i64 = 3_600_000;

#[derive(Deserialize)]
pub struct Usage {
    read: i64,
    written: i64,
    unavailable: i64,
    budget: Option<Budget>,
}

#[derive(Deserialize)]
struct Budget {
    observed: i64,
    quota: i64,
    remaining: i64,
    resets: i64,
}

impl Store {
    /// One atomic increment per invocation, even when a queue delivery overlaps cron.
    pub async fn record_usage(&self, now: Timestamp, queue: bool, sample: Usage) -> Result<()> {
        let at = now.as_millisecond();
        let hour = at / HOUR;
        let budget = sample.budget;
        self.db.batch(&[
            sql!("DELETE FROM sync_usage WHERE hour<=?1",hour-24),
            sql!("INSERT INTO sync_usage(hour,latest,first,last_batch,last_scheduled,scheduled,batches,
                       rows_read,rows_written,unavailable,observed,remaining,quota,resets)
                  VALUES(?1,?2,?2,iif(?3,?2,NULL),iif(?3,NULL,?2),NOT ?3,?3,?4,?5,?6,?7,?8,?9,?10)
                  ON CONFLICT(hour) DO UPDATE SET
                    latest=max(latest,excluded.latest),first=min(first,excluded.first),
                    last_batch=iif(excluded.last_batch>coalesce(last_batch,0),excluded.last_batch,last_batch),
                    last_scheduled=iif(excluded.last_scheduled>coalesce(last_scheduled,0),excluded.last_scheduled,last_scheduled),
                    scheduled=scheduled+excluded.scheduled,batches=batches+excluded.batches,
                    rows_read=rows_read+excluded.rows_read,rows_written=rows_written+excluded.rows_written,
                    unavailable=unavailable+excluded.unavailable,
                    observed=iif(?7>coalesce(observed,0),?7,observed),
                    remaining=iif(?7>coalesce(observed,0),?8,remaining),
                    quota=iif(?7>coalesce(observed,0),?9,quota),
                    resets=iif(?7>coalesce(observed,0),?10,resets)",
                    hour,at,i64::from(queue),sample.read,sample.written,sample.unavailable,
                    budget.as_ref().map(|b| b.observed),budget.as_ref().map(|b| b.remaining),
                    budget.as_ref().map(|b| b.quota),budget.as_ref().map(|b| b.resets))
        ]).await?;
        Ok(())
    }

    /// A repository only counts once both lists have finished their first scans.
    pub async fn sync_usage(&self, now: Timestamp) -> Result<(Vec<Row>, i64)> {
        let at = now.as_millisecond();
        let mut rows = self
            .db
            .batch(&[
                sql!(
                    "SELECT * FROM sync_usage WHERE hour>?1 ORDER BY hour",
                    at / HOUR - 24
                ),
                sql!(
                    "SELECT count(*) AS recent FROM (
                    SELECT repo FROM feeds GROUP BY repo
                    HAVING count(reconciled)=2 AND max(first_reconciled)>?1)",
                    at - HOUR
                ),
            ])
            .await?;
        #[derive(Deserialize)]
        struct Rate {
            recent: i64,
        }
        let rate: Rate = one(&rows[1])?;
        Ok((rows.remove(0), rate.recent))
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ready;

    #[test]
    fn the_rate_ignores_partial_scans_and_repeat_checks() {
        let store = Store::in_memory().unwrap();
        let at = |ms| Timestamp::from_millisecond(200 * HOUR + ms).unwrap();
        ready(store.catalog(&[("example/widget".into(), 1)], at(0))).unwrap();
        let run = |ms| ready(store.due_feeds(at(ms), false)).unwrap();
        let scans = run(61000);
        let finish = |scan: &crate::feed::Scan| {
            ready(store.save_feed(scan, &[], 0, Some(scan.attempted), None)).unwrap();
        };
        finish(&scans[0]);
        assert_eq!(ready(store.sync_usage(at(62000))).unwrap().1, 0);
        finish(&scans[1]);
        assert_eq!(ready(store.sync_usage(at(62000))).unwrap().1, 1);
        let later = 13 * HOUR;
        ready(store.catalog(&[("example/widget".into(), 1)], at(later))).unwrap();
        let repeat = run(later);
        assert_eq!(repeat.len(), 2);
        repeat.iter().for_each(finish);
        assert_eq!(ready(store.sync_usage(at(later))).unwrap().1, 0);
    }

    #[test]
    fn counts_both_sources_and_keeps_the_latest_budget_until_expiry() {
        let store = Store::in_memory().unwrap();
        let at = |ms| Timestamp::from_millisecond(200 * HOUR + ms).unwrap();
        let sample = |ms: Option<i64>| Usage {
            read: 10,
            written: 2,
            unavailable: 0,
            budget: ms.map(|n| Budget {
                observed: at(n).as_millisecond(),
                quota: 100,
                remaining: n,
                resets: at(HOUR).as_millisecond(),
            }),
        };
        ready(store.record_usage(at(12), true, sample(Some(11)))).unwrap();
        ready(store.record_usage(at(10), false, sample(Some(9)))).unwrap();
        ready(store.record_usage(at(20), false, sample(None))).unwrap();
        let (hours, recent) = ready(store.sync_usage(at(30))).unwrap();
        assert_eq!(recent, 0);
        assert_eq!(hours.len(), 1);
        let hour = &hours[0];
        assert_eq!(hour["remaining"], 11);
        assert_eq!(hour["scheduled"], 2);
        assert_eq!(hour["batches"], 1);
        assert_eq!(hour["rows_read"], 30);
        assert_eq!(hour["rows_written"], 6);
        assert_eq!(hour["last_batch"], at(12).as_millisecond());
        assert_eq!(hour["last_scheduled"], at(20).as_millisecond());
        assert!(ready(store.sync_usage(at(24 * HOUR))).unwrap().0.is_empty());
    }
}
