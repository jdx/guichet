//! What GitHub says has changed. An event only tells guichet that its copy is old.

use crate::database::sql;
use crate::{Store, parse};
use guichet_core::{EventCount, Events};
use jdx_err::Result;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

const KEPT: SignedDuration = SignedDuration::from_hours(7 * 24);
const DAY: SignedDuration = SignedDuration::from_hours(24);

/// Public pull requests that something has changed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ring {
    pub repo: String,
    pub numbers: Vec<u64>,
    /// Those with this as their newest commit too. Checks don't always name a pull request.
    pub commit: Option<String>,
}

fn hour(at: Timestamp) -> i64 {
    at.as_second().div_euclid(3600)
}

impl Store {
    /// Count an event, and remember for which copies it came. `None` is one that guichet
    /// didn't understand.
    pub async fn event(&self, name: &str, rings: Option<&[Ring]>, now: Timestamp) -> Result<()> {
        let mut statements = vec![
            sql!(
                "INSERT INTO events (hour, name, arrived, unreadable) VALUES (?1, ?2, 1, ?3)
                 ON CONFLICT (hour, name) DO UPDATE SET arrived = arrived + 1,
                   unreadable = unreadable + excluded.unreadable",
                hour(now),
                name,
                i64::from(rings.is_none()),
            ),
            sql!("DELETE FROM events WHERE hour < ?1", hour(now - KEPT)),
        ];
        for ring in rings.unwrap_or_default() {
            // While one is being read, its newest commit isn't known: it may be the first read,
            // or there was a push since the last one. So any commit may be its own. If it isn't,
            // the pull request is read once more than needed.
            statements.push(sql!(
                "UPDATE copies SET rung_at = max(coalesce(rung_at, 0), ?4)
                 WHERE repo = ?1 AND (number IN (SELECT value FROM json_each(?2))
                   OR ?3 IS NOT NULL AND (head = ?3 OR busy_until > ?5))",
                ring.repo.to_ascii_lowercase(),
                serde_json::to_string(&ring.numbers)?,
                ring.commit.as_deref(),
                now.as_millisecond(),
                now.as_second(),
            ));
        }
        self.db.batch(&statements).await?;
        Ok(())
    }

    /// What arrived in the last 24 hours. `None` if nothing did in the last seven days.
    pub(crate) async fn events(&self, now: Timestamp) -> Result<Option<Events>> {
        #[derive(Deserialize)]
        struct Row {
            name: String,
            arrived: i64,
            unreadable: i64,
        }
        let results = self
            .db
            .batch(&[sql!(
                "SELECT name, sum(iif(hour > ?1, arrived, 0)) AS arrived,
                   sum(iif(hour > ?1, unreadable, 0)) AS unreadable
                 FROM events GROUP BY name ORDER BY arrived DESC, name",
                hour(now - DAY),
            )])
            .await?;
        let mut counts = Vec::new();
        for row in &results[0] {
            let Row {
                name,
                arrived,
                unreadable,
            } = parse(row)?;
            counts.push(EventCount {
                name,
                arrived,
                unreadable,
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
        let later = vec![(check.clone(), 2, 1), (status.clone(), 0, 0)];
        assert_eq!(events(25 * hour), Some(later));
        assert_eq!(
            events(100 * hour),
            Some(vec![(check, 0, 0), (status, 0, 0)])
        );
        ready(store.event("ping", Some(&[]), at(200 * hour))).unwrap();
        assert_eq!(events(200 * hour), Some(vec![("ping".into(), 1, 0)]));
    }

    #[test]
    fn an_event_reaches_the_copies_it_is_about() {
        let store = Store::in_memory().unwrap();
        for number in [7, 8] {
            ready(store.begin_read("Example/Widget", number, at(100), at(160))).unwrap();
        }
        let rung = |number| {
            ready(store.copy("example/widget", number, at(0)))
                .unwrap()
                .rung_at
        };
        let ring = |repo: &str, numbers: &[u64], commit: Option<&str>, second| {
            let ring = Ring {
                repo: repo.into(),
                numbers: numbers.into(),
                commit: commit.map(Into::into),
            };
            ready(store.event("check_run", Some(&[ring]), at(second))).unwrap();
        };
        ring("example/other", &[7], None, 110);
        ring("example/widget", &[9], None, 110);
        assert_eq!((rung(7), rung(8)), (None, None));
        ring("EXAMPLE/widget", &[7], None, 120);
        ring("example/widget", &[7], None, 115);
        assert_eq!((rung(7), rung(8)), (Some(at(120)), None));
        // Both are being read, and their newest commits aren't known yet.
        ring("example/widget", &[], Some("abc"), 130);
        assert_eq!((rung(7), rung(8)), (Some(at(130)), Some(at(130))));
        ring("example/widget", &[], Some("abc"), 170);
        assert_eq!((rung(7), rung(8)), (Some(at(130)), Some(at(130))));
        // After a push, its checks begin while the copy still has the commit from before.
        let copy = serde_json::from_value(serde_json::json!({
            "read_at": at(200), "repo": "example/widget", "number": 7, "title": "", "url": "",
            "state": "OPEN", "draft": false, "mergeable": "MERGEABLE", "merge_state": "CLEAN",
            "review": null, "branch": "topic", "onto": "main", "head": "abc", "head_at": at(0),
            "updated_at": at(0), "checks": [], "threads": [], "reviews": [], "comments": [],
        }));
        ready(store.save_copy("example/widget", 7, &copy.unwrap(), None)).unwrap();
        ring("example/widget", &[], Some("def"), 210);
        assert_eq!(rung(7), Some(at(130)));
        ring("example/widget", &[], Some("abc"), 220);
        assert_eq!(rung(7), Some(at(220)));
        assert!(ready(store.begin_read("example/widget", 7, at(300), at(360))).unwrap());
        ring("example/widget", &[], Some("def"), 301);
        assert_eq!((rung(7), rung(8)), (Some(at(301)), Some(at(130))));
    }
}
