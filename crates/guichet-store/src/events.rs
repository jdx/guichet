//! What GitHub says has changed. An event only tells guichet that its copy is old.

use crate::database::sql;
use crate::{Store, parse};
use guichet_core::{EventCount, Events};
use jdx_err::Result;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

const KEPT: SignedDuration = SignedDuration::from_hours(7 * 24);
/// No copy answers for as long as this.
const RUNG: SignedDuration = SignedDuration::from_hours(1);
const DAY: SignedDuration = SignedDuration::from_hours(24);

/// Public issues, pull requests and discussions that something has changed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ring {
    pub repo: String,
    pub numbers: Vec<u64>,
    pub pull_request: bool,
    /// Those with this as their newest commit too. Checks don't always name a pull request.
    pub commit: Option<String>,
}

impl Ring {
    /// Used for both the durable wake and the optional queue notification.
    pub fn feed_kind(&self, name: &str) -> Option<&'static str> {
        match name {
            "issues" | "issue_comment" if !self.pull_request => Some("issue"),
            "discussion" | "discussion_comment" => Some("discussion"),
            _ => None,
        }
    }
}

pub(crate) fn hour(at: Timestamp) -> i64 {
    at.as_second().div_euclid(3600)
}

impl Store {
    /// An attempt advances from requested to in progress to completed.
    /// A retry can supersede a completion, never the reverse.
    pub async fn run_signal(
        &self,
        repo: &str,
        run: u64,
        head: &str,
        attempt: u64,
        phase: u8,
        now: Timestamp,
    ) -> Result<()> {
        self.db
            .batch(&[
                sql!(
                    // A handler can start earlier and commit later. Advance beyond
                    // the marker already visible for this head, even across runs.
                    "INSERT INTO run_signals VALUES(?1,?2,?3,?4,?5,
                     max(?6, CAST(round(unixepoch('subsec')*1000) AS INTEGER),
                         coalesce((SELECT rung_at+1 FROM rings WHERE repo=?1 AND what=?3),?6)))
             ON CONFLICT(repo,run) DO UPDATE SET attempt=excluded.attempt,phase=excluded.phase,
                seen=max(seen+1,excluded.seen)
             WHERE head=excluded.head AND (excluded.attempt,excluded.phase)>(attempt,phase)",
                    repo.to_ascii_lowercase(),
                    run,
                    head,
                    attempt,
                    phase,
                    now.as_millisecond()
                ),
                // Invalidate the shared copy in the same transaction. A delayed
                // delivery for an older attempt must not postpone a fresh read.
                sql!(
                    "INSERT INTO rings(repo,what,rung_at)
                  SELECT repo,head,seen FROM run_signals
                  WHERE repo=?1 AND run=?2 AND head=?3 AND attempt=?4 AND phase=?5
                  ON CONFLICT(repo,what) DO UPDATE SET rung_at=excluded.rung_at
                  WHERE excluded.rung_at>rung_at",
                    repo.to_ascii_lowercase(),
                    run,
                    head,
                    attempt,
                    phase
                ),
            ])
            .await?;
        Ok(())
    }

    pub async fn signals(&self, now: Timestamp) -> Result<serde_json::Value> {
        let mut rows = self.db.batch(&[
            sql!("SELECT repo,what,rung_at FROM rings WHERE rung_at>=?1 ORDER BY rung_at DESC LIMIT 2001",
                 (now-RUNG).as_millisecond()),
            sql!("SELECT repo,run,head,attempt,phase,seen FROM run_signals
                  WHERE seen>=?1 ORDER BY seen DESC LIMIT 2001",
                 (now-RUNG).as_millisecond()),
        ]).await?;
        let truncated = rows.iter().any(|r| r.len() > 2000);
        for page in &mut rows {
            page.truncate(2000)
        }
        Ok(serde_json::json!({"rings":rows[0],"runs":rows[1],"truncated":truncated}))
    }
    /// Count an event, and remember what it is about. `None` is one that guichet
    /// didn't understand.
    pub async fn event(&self, name: &str, rings: Option<&[Ring]>, now: Timestamp) -> Result<()> {
        let mut statements = vec![sql!(
            "INSERT INTO events (hour, name, arrived, unreadable, last_delivery) VALUES (?1, ?2, 1, ?3, ?4)
                 ON CONFLICT (hour, name) DO UPDATE SET arrived = arrived + 1,
                   unreadable = unreadable + excluded.unreadable,
                   last_delivery = max(coalesce(last_delivery, ?4), ?4)",
            hour(now),
            name,
            i64::from(rings.is_none()),
            now.as_millisecond(),
        )];
        if matches!(
            name,
            "installation" | "installation_repositories" | "repository"
        ) {
            statements.push(sql!(
                "UPDATE feed_catalog SET dirty=?1",
                now.as_millisecond()
            ));
        }
        for ring in rings.unwrap_or_default() {
            if let Some(kind) = ring.feed_kind(name) {
                statements.push(sql!(
                    "INSERT INTO feed_wakes(repo,kind,dirty) VALUES(?2,?3,?1)
                     ON CONFLICT(repo,kind) DO UPDATE SET dirty=max(dirty,excluded.dirty)",
                    now.as_millisecond(),
                    ring.repo.to_ascii_lowercase(),
                    kind,
                ));
            }
            let numbers = ring.numbers.iter().map(|number| format!("#{number}"));
            let what = numbers.chain(ring.commit.clone()).collect::<Vec<_>>();
            statements.push(sql!(
                "INSERT INTO rings (repo, what, rung_at)
                 SELECT ?1, e.value, ?3 FROM json_each(?2) e WHERE true
                 ON CONFLICT (repo, what) DO UPDATE SET rung_at = excluded.rung_at
                 WHERE excluded.rung_at > rung_at",
                ring.repo.to_ascii_lowercase(),
                serde_json::to_string(&what)?,
                now.as_millisecond(),
            ));
        }
        self.db.batch(&statements).await?;
        Ok(())
    }

    /// Delete what is too old to matter.
    pub async fn forget_events(&self, now: Timestamp) -> Result<()> {
        self.db
            .batch(&[
                sql!("DELETE FROM job_samples WHERE rowid IN (SELECT rowid FROM job_samples WHERE finished < ?1 ORDER BY finished LIMIT 500)",(now-KEPT).as_second()),
                // Only the repositories that the app can see are checked.
                sql!(
                    "DELETE FROM queued_jobs WHERE seen<?1
                     AND repository NOT IN (SELECT github_id FROM feed_repositories)",
                    (now - SignedDuration::from_hours(1)).as_millisecond()
                ),
                sql!(
                    "DELETE FROM queue_checks WHERE (added<?1
                         AND NOT EXISTS(SELECT 1 FROM feed_repositories WHERE github_id=repository))
                       OR (active<?2 AND held='[]'
                         AND NOT EXISTS(SELECT 1 FROM queued_jobs q WHERE q.repository=queue_checks.repository))",
                    (now - DAY).as_second(),
                    (now - KEPT).as_second()
                ),
                // GitHub gives up on an approval after 30 days, and the charts show 7 more.
                sql!(
                    "DELETE FROM held_jobs WHERE held<?1",
                    (now - DAY * 40).as_second()
                ),
                sql!("DELETE FROM run_signals WHERE (repo,run) IN (SELECT repo,run FROM run_signals WHERE seen<?1 LIMIT 500)",(now-KEPT).as_millisecond()),
                sql!("DELETE FROM events WHERE hour < ?1", hour(now - KEPT)),
                sql!(
                    "DELETE FROM activity_comments WHERE reviewed=0 AND updated < ?1",
                    (now - KEPT).as_millisecond()
                ),
                sql!(
                    "DELETE FROM activity_pulls WHERE updated < ?1",
                    (now - KEPT).as_millisecond()
                ),
                sql!(
                    "DELETE FROM rings WHERE rung_at < ?1",
                    (now - RUNG).as_millisecond(),
                ),
                sql!(
                    "DELETE FROM closed_pulls WHERE expires_at <= ?1",
                    now.as_second(),
                ),
            ])
            .await?;
        Ok(())
    }

    /// What arrived in the last 24 hours. `None` if nothing did in the last seven days.
    pub(crate) async fn events(&self, now: Timestamp) -> Result<Option<Events>> {
        #[derive(Deserialize)]
        struct Row {
            name: String,
            arrived: i64,
            unreadable: i64,
            last_delivery: Option<i64>,
        }
        let results = self
            .db
            .batch(&[sql!(
                "SELECT name, sum(iif(hour > ?1, arrived, 0)) AS arrived,
                   sum(iif(hour > ?1, unreadable, 0)) AS unreadable, max(last_delivery) AS last_delivery
                 FROM events WHERE hour >= ?2 GROUP BY name ORDER BY arrived DESC, name",
                hour(now - DAY),
                hour(now - KEPT),
            )])
            .await?;
        let mut counts = Vec::new();
        for row in &results[0] {
            let Row {
                name,
                arrived,
                unreadable,
                last_delivery,
            } = parse(row)?;
            counts.push(EventCount {
                name,
                arrived,
                unreadable,
                last_delivery: last_delivery.map(Timestamp::from_millisecond).transpose()?,
            });
        }
        Ok((!counts.is_empty()).then_some(Events { counts }))
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ready;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    #[test]
    fn events_are_counted_for_a_day() {
        let store = Store::in_memory().unwrap();
        let events = |second| {
            let events = ready(store.events(at(second))).unwrap()?;
            let counts = events.counts.into_iter();
            Some(
                counts
                    .map(|c| (c.name, c.arrived, c.unreadable))
                    .collect::<Vec<_>>(),
            )
        };
        let hour = 60 * 60;
        assert_eq!(events(0), None);
        for (name, rings, second) in [
            ("status", Some(&[][..]), 0),
            ("check_run", Some(&[]), 2 * hour),
            ("check_run", None, 2 * hour + 5),
        ] {
            ready(store.event(name, rings, at(second))).unwrap();
        }
        let (check, status) = ("check_run".to_string(), "status".to_string());
        let all = vec![(check.clone(), 2, 1), (status.clone(), 1, 0)];
        assert_eq!(events(3 * hour), Some(all));
        let latest = ready(store.events(at(25 * hour))).unwrap().unwrap();
        assert_eq!(latest.counts[0].last_delivery, Some(at(2 * hour + 5)));
        assert_eq!(latest.counts[1].last_delivery, Some(at(0)));
        ready(store.event("check_run", Some(&[]), at(2 * hour + 2))).unwrap();
        let latest = ready(store.events(at(25 * hour))).unwrap().unwrap();
        assert_eq!(latest.counts[0].last_delivery, Some(at(2 * hour + 5)));
        let later = vec![(check.clone(), 3, 1), (status.clone(), 0, 0)];
        assert_eq!(events(25 * hour), Some(later));
        assert_eq!(
            events(100 * hour),
            Some(vec![(check, 0, 0), (status, 0, 0)])
        );
        assert_eq!(events(171 * hour), None);
        ready(store.event("ping", Some(&[]), at(200 * hour))).unwrap();
        assert_eq!(events(200 * hour), Some(vec![("ping".into(), 1, 0)]));
    }

    #[test]
    fn an_event_reaches_the_copies_it_is_about() {
        let store = Store::in_memory().unwrap();
        let save = |number: u64, second, head: &str| {
            let copy: guichet_core::PullCopy = serde_json::from_value(serde_json::json!({
                "read_at": at(second), "repo": "example/widget", "number": number, "title": "",
                "url": "", "state": "OPEN", "draft": false, "mergeable": "MERGEABLE",
                "merge_state": "CLEAN", "review": null, "branch": "topic", "onto": "main",
                "head": head, "head_at": at(0), "updated_at": at(0), "checks": [], "threads": [],
                "reviews": [], "comments": [],
            }))
            .unwrap();
            ready(store.save_copy("Example/Widget", number, &copy, None)).unwrap();
        };
        let rung = |number| {
            let known =
                ready(store.copy::<guichet_core::PullCopy>("example/widget", number, at(0)))
                    .unwrap();
            known.rung.pull.map(Timestamp::as_second)
        };
        let ring = |repo: &str, numbers: &[u64], commit: Option<&str>, second| {
            let ring = Ring {
                repo: repo.into(),
                numbers: numbers.into(),
                pull_request: false,
                commit: commit.map(Into::into),
            };
            ready(store.event("check_run", Some(&[ring]), at(second))).unwrap();
        };
        save(7, 100, "abc");
        save(8, 100, "def");
        ring("example/other", &[7], Some("abc"), 110);
        ring("example/widget", &[9], Some("012"), 110);
        assert_eq!((rung(7), rung(8)), (None, None));
        ring("EXAMPLE/widget", &[7], None, 120);
        ring("example/widget", &[7], None, 115);
        assert_eq!((rung(7), rung(8)), (Some(120), None));
        let of_repo = || {
            ready(store.copy::<guichet_core::PullCopy>("example/widget", 8, at(0)))
                .unwrap()
                .rung
                .repo
        };
        assert_eq!(of_repo(), Some(at(120)));
        ring("example/widget", &[], Some("def"), 130);
        assert_eq!((rung(7), rung(8)), (Some(120), Some(130)));

        // Its first read, or the first one after a push, ends after the event.
        save(9, 105, "012");
        assert_eq!(rung(9), Some(110));
        ring("example/widget", &[], Some("345"), 201);
        assert_eq!(rung(7), Some(120));
        save(7, 200, "345");
        assert_eq!(rung(7), Some(201));

        // They don't stay forever.
        ready(store.forget_events(at(201 + 60 * 60))).unwrap();
        assert_eq!((rung(7), rung(8)), (Some(201), None));
        ready(store.forget_events(at(202 + 60 * 60))).unwrap();
        assert_eq!(rung(7), None);
    }
}
