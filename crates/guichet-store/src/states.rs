//! What guichet knows about issues, pull requests and discussions beyond their
//! notifications, and who is waiting for the user.

use crate::database::sql;
use crate::{Store, one, parse};
use eyre::Result;
use guichet_core::Item;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

/// Something to look at on GitHub.
#[derive(Debug, Clone, Deserialize)]
pub struct Due {
    subject_id: i64,
    due_at: i64,
    closed: i64,
    waiting: i64,
    word_at: Option<i64>,
    settled_at: Option<i64>,
    /// Who had the last word, as of the last look.
    pub word_by: Option<String>,
    pub repo: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub number: u64,
    /// GitHub's `ETag` at the last look.
    pub etag: Option<String>,
}

impl Due {
    /// Someone was waiting for the user at the last look.
    pub fn was_waiting(&self) -> bool {
        self.waiting != 0
    }

    pub fn was_closed(&self) -> bool {
        self.closed != 0
    }

    /// When the last word was, as of the last look.
    pub fn word_at(&self) -> Option<Timestamp> {
        Timestamp::from_second(self.word_at?).ok()
    }

    pub fn settled_at(&self) -> Option<Timestamp> {
        Timestamp::from_second(self.settled_at?).ok()
    }
}

/// What a look at GitHub found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    /// The same as last time.
    Unchanged,
    /// GitHub doesn't show it to guichet, it is gone, or it has too much from machines.
    Hidden,
    Seen(State),
    Failed(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub etag: Option<String>,
    pub closed: bool,
    /// The user has written something there. `None` if guichet can't tell.
    pub answered: Option<bool>,
    /// Who had the last word, and when. Machines don't count.
    pub word: Option<(String, Timestamp)>,
    /// Closing it answered what was written until then. Only for discussions, because
    /// GitHub doesn't say when they were closed.
    pub settled_at: Option<Timestamp>,
    /// It was someone else's, and nobody has answered.
    pub waiting: bool,
}

/// For the page: what waits for the user, and how sure that is.
#[derive(Debug, Serialize)]
pub struct Waiting {
    pub items: Vec<WaitingItem>,
    /// Items that guichet should have looked at by now.
    pub behind: i64,
    /// Items that it can't look at.
    pub unknown: i64,
}

#[derive(Debug, Serialize)]
pub struct WaitingItem {
    pub name: String,
    pub url: String,
    /// Written by anyone, so only for the user's eyes.
    pub title: Option<String>,
    pub by: String,
    pub since: Timestamp,
    pub closed: bool,
    pub answered: Option<bool>,
}

/// GitHub is asked once a minute, so an item can be due for that long.
const BEHIND: SignedDuration = SignedDuration::from_mins(3);

impl Store {
    /// What to look at now, at most `most`: in turns the newest and what has waited
    /// longest, so that neither keeps the other out.
    pub async fn due(&self, now: Timestamp, most: usize) -> Result<Vec<Due>> {
        macro_rules! due {
            ($order:literal) => {
                sql!(
                    concat!(
                        "SELECT st.subject_id, st.due_at, st.closed, st.waiting, st.word_at, st.word_by,
                           st.settled_at,                           st.etag,                           s.repo, s.type, CAST(s.ref AS INTEGER) AS number
                         FROM states st JOIN subjects s ON s.id = st.subject_id
                         WHERE st.due_at <= ?1 ORDER BY st.due_at ",
                        $order,
                        " LIMIT ?2"
                    ),
                    now.as_second(),
                    most as i64,
                )
            };
        }
        let results = self.db.batch(&[due!("DESC"), due!("ASC")]).await?;
        let mut due: Vec<Due> = Vec::new();
        for (new, old) in results[0].iter().zip(&results[1]) {
            for row in [new, old] {
                let row: Due = parse(row)?;
                if due.iter().all(|d| d.subject_id != row.subject_id) {
                    due.push(row);
                }
            }
        }
        due.truncate(most);
        Ok(due)
    }

    /// Save what a look found, and when to look again. This does nothing if there was a
    /// notification or another look meanwhile, because then this one may be outdated.
    pub async fn looked(&self, at: &Due, look: &Look, again: Option<Timestamp>) -> Result<()> {
        let id = at.subject_id;
        let again = again.map(Timestamp::as_second);
        let save = match look {
            Look::Unchanged => sql!(
                "UPDATE states SET due_at = ?3, error = NULL WHERE subject_id = ?1 AND due_at = ?2",
                id,
                at.due_at,
                again,
            ),
            Look::Failed(error) => sql!(
                "UPDATE states SET due_at = ?3, error = ?4 WHERE subject_id = ?1 AND due_at = ?2",
                id,
                at.due_at,
                again,
                error,
            ),
            Look::Hidden => sql!(
                "UPDATE states SET due_at = ?3, etag = NULL, error = NULL, hidden = 1, waiting = 0
                 WHERE subject_id = ?1 AND due_at = ?2",
                id,
                at.due_at,
                again,
            ),
            Look::Seen(state) => sql!(
                "UPDATE states SET due_at = ?3, etag = ?4, error = NULL, hidden = 0, closed = ?5,
                   answered = ?6, word_by = ?7, word_at = ?8, waiting = ?9,
                   settled_at = ?10
                 WHERE subject_id = ?1 AND due_at = ?2",
                id,
                at.due_at,
                again,
                state.etag,
                i64::from(state.closed),
                state.answered.map(i64::from),
                state.word.as_ref().map(|(who, _)| who.clone()),
                state.word.as_ref().map(|(_, at)| at.as_second()),
                i64::from(state.waiting),
                state.settled_at.map(Timestamp::as_second),
            ),
        };
        self.db.batch(&[save]).await?;
        Ok(())
    }

    /// Where someone else had the last word and nobody works on it, newest first.
    pub async fn waiting(&self, now: Timestamp) -> Result<Waiting> {
        #[derive(Deserialize)]
        struct ItemRow {
            id: i64,
            repo: String,
            #[serde(rename = "type")]
            kind: String,
            number: u64,
            title: Option<String>,
            word_by: String,
            word_at: i64,
            closed: i64,
            answered: Option<i64>,
        }
        #[derive(Deserialize)]
        struct Counts {
            behind: i64,
            unknown: i64,
        }
        let results = self
            .db
            .batch(&[
                sql!(
                    "SELECT i.id, s.repo, s.type, CAST(s.ref AS INTEGER) AS number,
                       st.word_by, max(st.word_at) AS word_at, st.closed, st.answered,
                       (SELECT a.payload ->> '$.subject.title'
                        FROM threads t JOIN arrivals a ON a.source = t.source AND a.thread_key = t.key
                        WHERE t.subject_id = s.id ORDER BY a.id DESC LIMIT 1) AS title
                     FROM states st JOIN subjects s ON s.id = st.subject_id
                       JOIN items i ON i.subject_id = s.id
                     WHERE st.waiting
                       AND NOT EXISTS (SELECT 1 FROM claims c
                         WHERE c.item_id = coalesce(i.moved_to, i.id) AND c.ended_at IS NULL)
                     -- The old and the new place of a moved issue are one. The other
                     -- columns are from the row with the latest word.
                     GROUP BY coalesce(i.moved_to, i.id)
                     ORDER BY word_at DESC"
                ),
                sql!(
                    "SELECT (SELECT count(*) FROM states WHERE due_at <= ?1) AS behind,
                       (SELECT count(*) FROM states WHERE hidden OR error IS NOT NULL) AS unknown",
                    (now - BEHIND).as_second(),
                ),
            ])
            .await?;
        let item = |row| -> Result<WaitingItem> {
            let row: ItemRow = parse(row)?;
            let item = Item {
                id: row.id,
                repo: row.repo,
                kind: row.kind,
                number: row.number,
            };
            Ok(WaitingItem {
                name: item.to_string(),
                url: item.url(),
                title: row.title,
                by: row.word_by,
                since: Timestamp::from_second(row.word_at)?,
                closed: row.closed != 0,
                answered: row.answered.map(|answered| answered != 0),
            })
        };
        let counts: Counts = one(&results[1])?;
        Ok(Waiting {
            items: results[0].iter().map(item).collect::<Result<_>>()?,
            behind: counts.behind,
            unknown: counts.unknown,
        })
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ready;
    use guichet_core::{Kind, Worker};

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    /// A notification about an issue arrives.
    fn notify(store: &Store, number: u32, second: i64) {
        notify_at(store, number, second, second);
    }

    fn notify_at(store: &Store, number: u32, updated: i64, second: i64) {
        let check = ready(store.begin_check(Kind::Quick, at(second))).unwrap();
        let body = format!(
            r#"[{{"id":"{number}","updated_at":"{}","reason":"mention",
              "subject":{{"title":"Example {number}","type":"Issue",
                "url":"https://api.github.com/repos/example/widget/issues/{number}"}},
              "repository":{{"id":5,"full_name":"example/widget"}}}}]"#,
            at(updated),
        );
        ready(store.save_page(check, &body, at(second))).unwrap();
    }

    fn waits(since: i64) -> Look {
        Look::Seen(State {
            word: Some(("someone".into(), at(since))),
            waiting: true,
            ..State::default()
        })
    }

    #[test]
    fn a_notification_makes_something_due_and_the_newest_comes_first() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        notify(&store, 2, 200);
        let due = |now, most| ready(store.due(at(now), most)).unwrap();
        let numbers = |now, most| due(now, most).iter().map(|d| d.number).collect::<Vec<_>>();
        assert_eq!(numbers(200, 9), [2, 1]);
        assert_eq!(numbers(200, 1), [2]);
        assert_eq!(numbers(199, 9), [1]);

        let look = |look: Look, again: Option<i64>| {
            let due = due(300, 1).remove(0);
            ready(store.looked(&due, &look, again.map(at))).unwrap();
        };
        look(waits(150), Some(900));
        assert_eq!(numbers(899, 9), [1]);
        assert_eq!(numbers(900, 9), [2, 1]);
        look(Look::Seen(State::default()), None);
        assert!(numbers(899, 9).is_empty());
        // The same notification again is nothing new.
        notify(&store, 1, 100);
        assert!(numbers(899, 9).is_empty());
        notify(&store, 1, 400);
        assert_eq!(numbers(899, 9), [1]);
    }

    #[test]
    fn a_notification_during_a_look_isnt_lost() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let due = ready(store.due(at(110), 1)).unwrap().remove(0);
        notify(&store, 1, 111);
        ready(store.looked(&due, &Look::Seen(State::default()), None)).unwrap();
        assert_eq!(ready(store.due(at(111), 1)).unwrap().len(), 1);
    }

    #[test]
    fn a_slow_look_doesnt_replace_a_newer_one() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let due = ready(store.due(at(110), 1)).unwrap().remove(0);
        ready(store.looked(&due, &Look::Seen(State::default()), None)).unwrap();
        ready(store.looked(&due, &waits(90), Some(at(900)))).unwrap();
        assert!(ready(store.waiting(at(0))).unwrap().items.is_empty());
        assert!(ready(store.due(at(999), 1)).unwrap().is_empty());
    }

    #[test]
    fn what_is_new_and_what_has_waited_longest_take_turns() {
        let store = Store::in_memory().unwrap();
        for number in 1..=5 {
            notify(&store, number, 100 + i64::from(number));
        }
        let due = |most| {
            let due = ready(store.due(at(200), most)).unwrap();
            due.iter().map(|d| d.number).collect::<Vec<_>>()
        };
        assert_eq!(due(9), [5, 1, 4, 2, 3]);
        assert_eq!(due(3), [5, 1, 4]);
    }

    #[test]
    fn a_notification_in_the_same_second_isnt_lost() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 90);
        let due = ready(store.due(at(90), 1)).unwrap().remove(0);
        ready(store.looked(&due, &waits(80), Some(at(100)))).unwrap();
        let due = ready(store.due(at(100), 1)).unwrap().remove(0);
        for arrivals in 1..=3 {
            notify_at(&store, 1, 100 + arrivals, 100);
            ready(store.looked(&due, &Look::Seen(State::default()), None)).unwrap();
            assert_eq!(ready(store.due(at(100), 1)).unwrap().len(), 1, "{arrivals}");
        }
    }

    #[test]
    fn a_moved_issue_is_listed_once() {
        let store = Store::in_memory().unwrap();
        for number in [1, 2] {
            notify(&store, number, 100);
            let due = ready(store.due(at(100), 9)).unwrap();
            let due = due.iter().find(|d| d.number == u64::from(number)).unwrap();
            ready(store.looked(due, &waits(50 + i64::from(number)), Some(at(900)))).unwrap();
        }
        let link = |text| guichet_core::Link::parse(text).unwrap();
        let new = ready(store.find(&link("example/widget#2")))
            .unwrap()
            .unwrap();
        ready(store.moved(&link("example/widget#1"), new.id, at(100))).unwrap();
        let items = ready(store.waiting(at(0))).unwrap().items;
        let names: Vec<_> = items.iter().map(|i| (&i.name[..], i.since)).collect();
        assert_eq!(names, [("example/widget#2", at(52))]);
    }

    #[test]
    fn what_someone_works_on_waits_for_nobody() {
        let store = Store::in_memory().unwrap();
        for number in 1..=3 {
            notify(&store, number, 100);
            let due = ready(store.due(at(100), 9)).unwrap();
            let due = due.iter().find(|d| d.number == u64::from(number)).unwrap();
            ready(store.looked(due, &waits(i64::from(number)), Some(at(900)))).unwrap();
        }
        let waiting = |now| ready(store.waiting(at(now))).unwrap();
        let names = || {
            waiting(0)
                .items
                .into_iter()
                .map(|i| i.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(),
            ["example/widget#3", "example/widget#2", "example/widget#1"]
        );
        assert_eq!(waiting(0).items[0].title.as_deref(), Some("Example 3"));

        let link = guichet_core::Link::parse("example/widget#2").unwrap();
        let item = ready(store.find(&link)).unwrap().unwrap();
        let who = Worker {
            agent: "claude".into(),
            session: "one".into(),
        };
        ready(store.start(item.id, &who, false, at(200))).unwrap();
        assert_eq!(names(), ["example/widget#3", "example/widget#1"]);
        ready(store.stop(item.id, Some(&who), at(300))).unwrap();
        assert_eq!(names().len(), 3);

        // The page says what it doesn't know.
        let unsure = |now| (waiting(now).behind, waiting(now).unknown);
        assert_eq!((unsure(900), unsure(900 + 180)), ((0, 0), (3, 0)));
        for (look, unknown) in [
            (Look::Failed("GitHub answered 500".into()), 1),
            (Look::Unchanged, 0),
            (Look::Hidden, 1),
        ] {
            let due = ready(store.due(at(900), 1)).unwrap().remove(0);
            ready(store.looked(&due, &look, Some(at(900)))).unwrap();
            assert_eq!(unsure(900), (0, unknown), "{look:?}");
        }
        assert_eq!(names().len(), 2);
    }
}
