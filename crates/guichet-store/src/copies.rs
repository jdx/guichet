//! Issues, pull requests and discussions as guichet last read them, for everyone who asks. They
//! share their numbers, so each has one row, whatever it is.

use crate::database::sql;
use crate::{Store, parse};
use guichet_core::{PullCopy, Rung, TopicCopy};
use jdx_err::Result;
use jiff::{SignedDuration, Timestamp};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Nobody has asked for it since, so it is deleted.
const FORGOTTEN: SignedDuration = SignedDuration::from_hours(48);
/// Without a copy, only the time of the last read is there. Every read from before has ended.
const OVER: SignedDuration = SignedDuration::from_mins(5);
/// D1 takes at most 2 MB for a row.
const LONGEST: usize = 1_900_000;

/// What everyone who asks for it can share.
pub trait Shared: Serialize + DeserializeOwned {
    /// When guichet began to read it.
    fn read_at(&self) -> Timestamp;

    /// Not if it is from an older guichet and lacks something.
    fn is_whole(&self) -> bool {
        true
    }
}

impl Shared for PullCopy {
    fn read_at(&self) -> Timestamp {
        self.read_at
    }

    /// Without the repository's number, it lacks the checks' apps too. Another one lacks the times
    /// at which checks ended.
    fn is_whole(&self) -> bool {
        self.repo_id != 0
            && (self.checks.iter()).all(|check| !check.ended || check.ended_at.is_some())
    }
}

impl Shared for guichet_core::action::Run {
    fn read_at(&self) -> Timestamp {
        self.read_at
    }
}

impl Shared for TopicCopy {
    fn read_at(&self) -> Timestamp {
        self.read_at
    }
}

/// What is known about something that someone asks for.
#[derive(Debug)]
pub struct Known<T> {
    pub copy: Option<T>,
    /// The last read failed, and it is too early for another one.
    pub error: Option<String>,
    pub rung: Rung,
}

/// GitHub doesn't tell capital letters apart here.
fn key(repo: &str) -> String {
    repo.to_ascii_lowercase()
}

impl Store {
    pub async fn copy<T: Shared>(
        &self,
        repo: &str,
        number: u64,
        now: Timestamp,
    ) -> Result<Known<T>> {
        #[derive(Deserialize)]
        struct Copy {
            copy: Option<String>,
            error: Option<String>,
            busy_until: i64,
            pull: Option<i64>,
            repo: Option<i64>,
        }
        let results = self
            .db
            .batch(&[sql!(
                // It may have moved since the link was made. An event has the name of today.
                "SELECT copy, error, busy_until, (SELECT max(rung_at) FROM rings r
                   WHERE r.repo = copies.repo AND what IN ('#' || number, copy ->> '$.head')
                     OR r.repo = lower(copy ->> '$.repo') AND what = '#' || (copy ->> '$.number')) AS pull,
                   (SELECT max(rung_at) FROM rings r WHERE r.repo = copies.repo) AS repo
                 FROM copies WHERE repo = ?1 AND number = ?2",
                key(repo),
                number as i64,
            )])
            .await?;
        let Some(row) = results[0].first() else {
            return Ok(Known {
                copy: None,
                error: None,
                rung: Rung::default(),
            });
        };
        let row: Copy = parse(row)?;
        let time = |at: Option<i64>| at.map(Timestamp::from_millisecond).transpose();
        Ok(Known {
            // One from another version of guichet may be unreadable, and so is one of another
            // kind. Then it is read again.
            copy: (row.copy)
                .and_then(|copy| serde_json::from_str(&copy).ok())
                .filter(T::is_whole),
            error: row.error.filter(|_| row.busy_until > now.as_second()),
            rung: Rung {
                pull: time(row.pull)?,
                repo: time(row.repo)?,
            },
        })
    }

    /// Whether the caller may read it now. Nobody else does until `until`, or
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

    /// End a read that found nothing to save, and leave a copy of another kind as it is.
    pub async fn end_read(&self, repo: &str, number: u64, turn: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE copies SET busy_until = 0
                 WHERE repo = ?1 AND number = ?2 AND busy_until = ?3 AND error IS NULL",
                key(repo),
                number as i64,
                turn.as_second(),
            )])
            .await?;
        Ok(())
    }

    /// Save what was read, unless a newer copy is there. One that is too long isn't kept, so
    /// everyone who asks for it reads it again.
    ///
    /// `turn` is the `until` of [`Store::begin_read`], and ends with this. Without one, someone
    /// else may be reading, and goes on.
    pub async fn save_copy(
        &self,
        repo: &str,
        number: u64,
        copy: &impl Shared,
        turn: Option<Timestamp>,
    ) -> Result<()> {
        let text = serde_json::to_string(copy)?;
        let read_at = copy.read_at();
        self.db
            .batch(&[
                // With an error, nobody is reading. It only says when to try again.
                sql!(
                    "INSERT INTO copies (repo, number, read_at, copy) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (repo, number) DO UPDATE SET read_at = excluded.read_at,
                       copy = excluded.copy, error = NULL,
                       busy_until = CASE WHEN error IS NULL THEN busy_until ELSE 0 END
                     WHERE coalesce(read_at, 0) < excluded.read_at
                       OR read_at = excluded.read_at AND copy IS NOT NULL",
                    key(repo),
                    number as i64,
                    read_at.as_millisecond(),
                    (text.len() <= LONGEST).then_some(text),
                ),
                sql!(
                    "UPDATE copies SET busy_until = 0
                     WHERE repo = ?1 AND number = ?2 AND busy_until = ?3 AND error IS NULL",
                    key(repo),
                    number as i64,
                    turn.map_or(0, Timestamp::as_second),
                ),
                sql!(
                    "DELETE FROM copies WHERE max(coalesce(read_at, 0) / 1000, busy_until) <
                       CASE WHEN copy IS NULL THEN ?2 ELSE ?1 END",
                    (read_at - FORGOTTEN).as_second(),
                    (read_at - OVER).as_second(),
                ),
            ])
            .await?;
        Ok(())
    }

    /// The read that `began` then has failed. An older copy is gone then, so it can't pass for
    /// an answer, and none can be saved anymore. One that began at the same time counts as
    /// older. A copy that someone else has read since stays.
    ///
    /// With a `turn`, that ends too, and nobody tries again before `until`, except if there is
    /// such a copy.
    pub async fn read_failed(
        &self,
        repo: &str,
        number: u64,
        error: &str,
        began: Timestamp,
        turn: Option<(Timestamp, Timestamp)>,
    ) -> Result<()> {
        let began = began.as_millisecond();
        let mut statements = vec![sql!(
            "INSERT INTO copies (repo, number, read_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (repo, number) DO UPDATE SET copy = NULL, read_at = excluded.read_at
             WHERE coalesce(read_at, 0) <= excluded.read_at",
            key(repo),
            number as i64,
            began,
        )];
        if let Some((turn, until)) = turn {
            statements.push(sql!(
                "UPDATE copies SET
                   error = CASE WHEN read_at > ?3 AND copy IS NOT NULL THEN NULL ELSE ?4 END,
                   busy_until = CASE WHEN read_at > ?3 AND copy IS NOT NULL THEN 0 ELSE ?5 END
                 WHERE repo = ?1 AND number = ?2 AND busy_until = ?6 AND error IS NULL",
                key(repo),
                number as i64,
                began,
                error,
                until.as_second(),
                turn.as_second(),
            ));
        }
        self.db.batch(&statements).await?;
        Ok(())
    }

    /// GitHub didn't show it to everyone at that time. Nothing of the copy stays, and none from
    /// before can be saved anymore. For that, the time stays for some minutes.
    pub async fn forget_copy(&self, repo: &str, number: u64, at: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                "INSERT INTO copies (repo, number, read_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT (repo, number) DO UPDATE SET copy = NULL, error = NULL,
                   busy_until = 0, read_at = max(coalesce(read_at, 0), excluded.read_at)",
                key(repo),
                number as i64,
                at.as_millisecond(),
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
            "read_at": at(second), "repo": REPO, "repo_id": 1, "number": 7, "title": title, "url": "",
            "state": "OPEN", "draft": false, "mergeable": "MERGEABLE", "merge_state": "CLEAN",
            "review": null, "branch": "topic", "onto": "main", "head": "abc", "head_at": at(0),
            "updated_at": at(0), "checks": [], "threads": [], "reviews": [], "comments": [],
        }))
        .unwrap()
    }

    fn known(store: &Store, second: i64) -> (Option<String>, Option<String>) {
        let known = ready(store.copy::<PullCopy>("Example/Widget", 7, at(second))).unwrap();
        (known.copy.map(|copy| copy.title), known.error)
    }

    #[test]
    fn a_copy_that_lacks_something_is_read_again() {
        let store = Store::in_memory().unwrap();
        let mut old = copy(100, "old");
        old.repo_id = 0;
        ready(store.save_copy(REPO, 7, &old, None)).unwrap();
        assert_eq!(known(&store, 100), (None, None));
        assert!(ready(store.begin_read(REPO, 7, at(101), at(160))).unwrap());
        ready(store.save_copy(REPO, 7, &copy(101, "new"), Some(at(160)))).unwrap();
        assert_eq!(known(&store, 102).0.as_deref(), Some("new"));
        // The same for a check that has ended at an unknown time.
        for (ended, title) in [(true, None), (false, Some("check"))] {
            let mut old = copy(103 + i64::from(!ended), "check");
            let check = json!({ "name": "test", "state": "", "ended": ended, "required": true, "url": null });
            old.checks = vec![serde_json::from_value(check).unwrap()];
            ready(store.save_copy(REPO, 7, &old, None)).unwrap();
            assert_eq!(known(&store, 105).0.as_deref(), title);
        }
    }

    #[test]
    fn a_read_that_finds_another_kind_leaves_the_copy() {
        let store = Store::in_memory().unwrap();
        ready(store.save_copy(REPO, 7, &copy(100, "one"), None)).unwrap();
        let topic = ready(store.copy::<TopicCopy>(REPO, 7, at(101))).unwrap();
        assert!(topic.copy.is_none() && topic.error.is_none());
        assert!(ready(store.begin_read(REPO, 7, at(101), at(161))).unwrap());
        ready(store.end_read(REPO, 7, at(150))).unwrap();
        let begin = || ready(store.begin_read(REPO, 7, at(102), at(162))).unwrap();
        assert!(!begin(), "that was the turn of someone else");
        ready(store.end_read(REPO, 7, at(161))).unwrap();
        assert_eq!(known(&store, 102).0.as_deref(), Some("one"));
        assert!(begin());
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
        ready(store.save_copy(REPO, 7, &copy(160, "one"), Some(at(220)))).unwrap();
        assert_eq!(known(&store, 161), (Some("one".into()), None));
        assert!(begin(REPO, 162));
        ready(store.read_failed(REPO, 7, "no", at(162), Some((at(222), at(172))))).unwrap();
        assert_eq!(known(&store, 171), (None, Some("no".into())));
        assert!(!begin(REPO, 171));
        assert_eq!(known(&store, 172), (None, None));
        assert!(begin(REPO, 172));
        assert_eq!(known(&store, 173).1, None, "a new read is running");
    }

    #[test]
    fn a_look_and_a_read_dont_disturb_each_other() {
        let store = Store::in_memory().unwrap();
        let begin = |second| ready(store.begin_read(REPO, 7, at(second), at(second + 60))).unwrap();
        let save = |second, title: &str, turn: Option<i64>| {
            ready(store.save_copy(REPO, 7, &copy(second, title), turn.map(at))).unwrap();
        };
        let fail = |began, turn, until| {
            let turn = Some((at(turn), at(until)));
            ready(store.read_failed(REPO, 7, "no", at(began), turn)).unwrap();
        };
        // A look saves its copy while someone reads. That read goes on, and then fails.
        assert!(begin(100));
        save(105, "look", None);
        assert!(!begin(110), "the read still runs");
        fail(100, 160, 125);
        assert_eq!(known(&store, 115), (Some("look".into()), None));
        // The same if it ends well, but is older than what the look saved.
        assert!(begin(200));
        save(205, "newer", None);
        save(200, "read", Some(260));
        assert_eq!(known(&store, 210).0.as_deref(), Some("newer"));
        assert!(begin(210));
        // That one took too long, and someone else reads now.
        assert!(begin(270));
        fail(210, 270, 290);
        assert_eq!(known(&store, 280), (None, None), "it was older");
        assert!(!begin(280));
        // After a failure, a look can read it.
        fail(270, 330, 295);
        assert_eq!(known(&store, 290), (None, Some("no".into())));
        save(291, "again", None);
        assert_eq!(known(&store, 292), (Some("again".into()), None));
        assert!(begin(292));

        // A look that began before a failed read ends after it.
        fail(292, 352, 310);
        for second in [280, 292] {
            save(second, "late", None);
            assert_eq!(known(&store, 305), (None, Some("no".into())));
        }
        // A look fails. That deletes only what is older, and nobody has to wait.
        save(320, "one", None);
        let look = |second| ready(store.read_failed(REPO, 7, "no", at(second), None)).unwrap();
        look(319);
        assert_eq!(known(&store, 321).0.as_deref(), Some("one"));
        look(320);
        assert_eq!(known(&store, 322), (None, None));
        assert!(begin(322));
        // Both fail, and the look began later. The pause is still needed.
        look(325);
        fail(322, 382, 340);
        assert_eq!(known(&store, 330), (None, Some("no".into())));
        assert!(!begin(330));

        // The look that fails is the first to know the pull request.
        let store = Store::in_memory().unwrap();
        ready(store.read_failed(REPO, 7, "no", at(105), None)).unwrap();
        for (second, title) in [(100, None), (106, Some("one"))] {
            ready(store.save_copy(REPO, 7, &copy(second, "one"), None)).unwrap();
            assert_eq!(known(&store, 110).0.as_deref(), title);
        }
    }

    #[test]
    fn an_older_copy_doesnt_replace_a_newer_one() {
        let store = Store::in_memory().unwrap();
        let save = |second, title: &str| {
            ready(store.save_copy(REPO, 7, &copy(second, title), None)).unwrap();
            known(&store, second).0
        };
        assert_eq!(save(200, "new").as_deref(), Some("new"));
        assert_eq!(save(100, "old").as_deref(), Some("new"));
        // The same within a second.
        let mut late = copy(200, "late");
        for (millisecond, title) in [(900, "late"), (800, "late")] {
            late.read_at = Timestamp::from_millisecond(200_000 + millisecond).unwrap();
            ready(store.save_copy(REPO, 7, &late, None)).unwrap();
            assert_eq!(known(&store, 201).0.as_deref(), Some(title));
            late.title = "earlier".into();
        }
        // It is too long for the database. The copy from before is gone then.
        assert_eq!(save(300, &"x".repeat(LONGEST)), None);
    }

    #[test]
    fn copies_dont_stay_forever() {
        let store = Store::in_memory().unwrap();
        let day = 24 * 60 * 60;
        ready(store.save_copy(REPO, 7, &copy(day, "one"), None)).unwrap();
        ready(store.save_copy(REPO, 8, &copy(3 * day, "two"), None)).unwrap();
        assert!(known(&store, 0).0.is_some());
        ready(store.save_copy(REPO, 8, &copy(3 * day + 1, "two"), None)).unwrap();
        assert!(known(&store, 0).0.is_none());
    }

    #[test]
    fn a_forgotten_copy_doesnt_come_back() {
        let store = Store::in_memory().unwrap();
        let save = |number, second| {
            ready(store.save_copy(REPO, number, &copy(second, "one"), None)).unwrap();
            known(&store, second).0
        };
        let rows = || {
            let count = sql!("SELECT count(*) AS n FROM copies WHERE number = 7");
            ready(store.db.batch(&[count])).unwrap()[0][0]["n"].clone()
        };
        // With a copy from before, and without one.
        for start in [1000, 5000] {
            if start == 1000 {
                assert!(save(7, start).is_some());
            }
            ready(store.forget_copy("Example/widget", 7, at(start + 10))).unwrap();
            assert_eq!(save(7, start + 5), None, "that read began before");
            // Nothing is left of it some minutes later.
            save(8, start + 300);
            assert_eq!(rows(), 1);
            save(8, start + 311);
            assert_eq!(rows(), 0);
        }
        ready(store.forget_copy(REPO, 7, at(9000))).unwrap();
        assert!(save(7, 9001).is_some(), "it is public again");
    }
}
