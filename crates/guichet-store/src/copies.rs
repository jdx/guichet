//! Pull requests as guichet last read them, for everyone who asks.

use crate::database::sql;
use crate::{Store, parse};
use guichet_core::PullCopy;
use jdx_err::Result;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

/// Nobody has asked for it since, so it is deleted.
const FORGOTTEN: SignedDuration = SignedDuration::from_hours(48);
/// D1 takes at most 2 MB for a row.
const LONGEST: usize = 1_900_000;

/// What is known about a pull request that someone asks for.
#[derive(Debug, Default)]
pub struct Known {
    pub copy: Option<PullCopy>,
    /// The last read failed, and it is too early for another one.
    pub error: Option<String>,
}

/// GitHub doesn't tell capital letters apart here.
fn key(repo: &str) -> String {
    repo.to_ascii_lowercase()
}

impl Store {
    pub async fn copy(&self, repo: &str, number: u64, now: Timestamp) -> Result<Known> {
        #[derive(Deserialize)]
        struct Copy {
            copy: Option<String>,
            error: Option<String>,
            busy_until: i64,
        }
        let results = self
            .db
            .batch(&[sql!(
                "SELECT copy, error, busy_until FROM copies WHERE repo = ?1 AND number = ?2",
                key(repo),
                number as i64,
            )])
            .await?;
        let Some(row) = results[0].first() else {
            return Ok(Known::default());
        };
        let row: Copy = parse(row)?;
        Ok(Known {
            // One from another version of guichet may be unreadable. Then it is read again.
            copy: row.copy.and_then(|copy| serde_json::from_str(&copy).ok()),
            error: row.error.filter(|_| row.busy_until > now.as_second()),
        })
    }

    /// Whether the caller may read the pull request now. Nobody else does until `until`, or
    /// until the read ends.
    pub async fn begin_read(
        &self,
        repo: &str,
        number: u64,
        now: Timestamp,
        until: Timestamp,
    ) -> Result<bool> {
        let results = self
            .db
            .batch(&[sql!(
                "INSERT INTO copies (repo, number, busy_until) VALUES (?1, ?2, ?4)
                 ON CONFLICT (repo, number) DO UPDATE SET busy_until = excluded.busy_until,
                   error = NULL
                 WHERE busy_until <= ?3 RETURNING number",
                key(repo),
                number as i64,
                now.as_second(),
                until.as_second(),
            )])
            .await?;
        Ok(!results[0].is_empty())
    }

    /// Save what was read, unless a newer copy is there. One that is too long isn't kept, so
    /// everyone who asks for it reads it again.
    pub async fn save_copy(&self, repo: &str, number: u64, copy: &PullCopy) -> Result<()> {
        let text = serde_json::to_string(copy)?;
        let read_at = copy.read_at.as_second();
        self.db
            .batch(&[
                sql!(
                    "INSERT INTO copies (repo, number, read_at, copy) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (repo, number) DO UPDATE SET read_at = excluded.read_at,
                       copy = excluded.copy, busy_until = 0, error = NULL
                     WHERE coalesce(read_at, 0) <= excluded.read_at",
                    key(repo),
                    number as i64,
                    read_at,
                    (text.len() <= LONGEST).then_some(text),
                ),
                sql!(
                    "DELETE FROM copies WHERE max(coalesce(read_at, 0), busy_until) < ?1",
                    (copy.read_at - FORGOTTEN).as_second(),
                ),
            ])
            .await?;
        Ok(())
    }

    /// A read failed. The copy from before is gone then, so it can't pass for an answer. Nobody
    /// tries again before `until`.
    pub async fn read_failed(
        &self,
        repo: &str,
        number: u64,
        error: &str,
        until: Timestamp,
    ) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE copies SET error = ?3, busy_until = ?4, copy = NULL, read_at = NULL
                 WHERE repo = ?1 AND number = ?2",
                key(repo),
                number as i64,
                error,
                until.as_second(),
            )])
            .await?;
        Ok(())
    }

    /// GitHub doesn't show it to everyone, so nothing of it stays.
    pub async fn forget_copy(&self, repo: &str, number: u64) -> Result<()> {
        self.db
            .batch(&[sql!(
                "DELETE FROM copies WHERE repo = ?1 AND number = ?2",
                key(repo),
                number as i64,
            )])
            .await?;
        Ok(())
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ready;
    use serde_json::json;

    const REPO: &str = "example/widget";

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    fn copy(second: i64, title: &str) -> PullCopy {
        serde_json::from_value(json!({
            "read_at": at(second), "repo": REPO, "number": 7, "title": title, "url": "",
            "state": "OPEN", "draft": false, "mergeable": "MERGEABLE", "merge_state": "CLEAN",
            "review": null, "branch": "topic", "onto": "main", "head": "abc", "head_at": at(0),
            "updated_at": at(0), "checks": [], "threads": [], "reviews": [], "comments": [],
        }))
        .unwrap()
    }

    fn known(store: &Store, second: i64) -> (Option<String>, Option<String>) {
        let known = ready(store.copy("Example/Widget", 7, at(second))).unwrap();
        (known.copy.map(|copy| copy.title), known.error)
    }

    #[test]
    fn one_read_runs_at_a_time() {
        let store = Store::in_memory().unwrap();
        let begin =
            |repo, second| ready(store.begin_read(repo, 7, at(second), at(second + 60))).unwrap();
        assert_eq!(known(&store, 0), (None, None));
        assert!(begin(REPO, 100));
        assert!(!begin("EXAMPLE/widget", 159));
        assert!(begin("example/other", 100));
        // It never ended.
        assert!(begin(REPO, 160));
        ready(store.save_copy(REPO, 7, &copy(160, "one"))).unwrap();
        assert_eq!(known(&store, 161), (Some("one".into()), None));
        assert!(begin(REPO, 162));
        ready(store.read_failed(REPO, 7, "no", at(172))).unwrap();
        assert_eq!(known(&store, 171), (None, Some("no".into())));
        assert!(!begin(REPO, 171));
        assert_eq!(known(&store, 172), (None, None));
        assert!(begin(REPO, 172));
        assert_eq!(known(&store, 173).1, None, "a new read is running");
    }

    #[test]
    fn an_older_copy_doesnt_replace_a_newer_one() {
        let store = Store::in_memory().unwrap();
        let save = |second, title: &str| {
            ready(store.save_copy(REPO, 7, &copy(second, title))).unwrap();
            known(&store, second).0
        };
        assert_eq!(save(200, "new").as_deref(), Some("new"));
        assert_eq!(save(100, "old").as_deref(), Some("new"));
        // It is too long for the database. The copy from before is gone then.
        assert_eq!(save(300, &"x".repeat(LONGEST)), None);
    }

    #[test]
    fn copies_dont_stay_forever() {
        let store = Store::in_memory().unwrap();
        let day = 24 * 60 * 60;
        ready(store.save_copy(REPO, 7, &copy(day, "one"))).unwrap();
        ready(store.save_copy(REPO, 8, &copy(3 * day, "two"))).unwrap();
        assert!(known(&store, 0).0.is_some());
        ready(store.save_copy(REPO, 8, &copy(3 * day + 1, "two"))).unwrap();
        assert!(known(&store, 0).0.is_none());
        ready(store.forget_copy("Example/widget", 8)).unwrap();
        assert!(ready(store.copy(REPO, 8, at(0))).unwrap().copy.is_none());
    }
}
