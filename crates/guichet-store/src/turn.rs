//! Whose turn it is to check, and what checks remember.

use crate::database::sql;
use crate::{Store, parse};
use jdx_err::{Result, bail};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

/// The right to run one check.
#[derive(Debug)]
pub struct Turn {
    /// What the last check left behind.
    pub memory: Option<String>,
    /// The check before this one never finished.
    pub cut_off: bool,
    busy_until: i64,
}

impl Store {
    /// Take the next turn, for at most `limit`. `None` if it isn't time yet or
    /// another check is running.
    pub async fn take_turn(&self, now: Timestamp, limit: SignedDuration) -> Result<Option<Turn>> {
        #[derive(Deserialize)]
        struct Before {
            memory: Option<String>,
            busy_until: Option<i64>,
        }
        let busy_until = (now + limit).as_second();
        let results = self
            .db
            .batch(&[
                sql!("SELECT memory, busy_until FROM catcher"),
                sql!(
                    "UPDATE catcher SET busy_until = ?2
                     WHERE coalesce(busy_until, 0) <= ?1 AND next_at <= ?1 RETURNING id",
                    now.as_second(),
                    busy_until,
                ),
            ])
            .await?;
        let [before, taken] = &results[..] else {
            bail!("the database's answer is incomplete");
        };
        let (Some(before), false) = (before.first(), taken.is_empty()) else {
            return Ok(None);
        };
        let before: Before = parse(before)?;
        Ok(Some(Turn {
            memory: before.memory,
            cut_off: before.busy_until.is_some(),
            busy_until,
        }))
    }

    /// What the last check left behind, unless one is running now.
    pub async fn memory_between_turns(&self, now: Timestamp) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct Left {
            memory: Option<String>,
        }
        let results = self
            .db
            .batch(&[sql!(
                "SELECT memory FROM catcher WHERE coalesce(busy_until, 0) <= ?1",
                now.as_second(),
            )])
            .await?;
        let left = results[0].first().map(parse::<Left>).transpose()?;
        Ok(left.and_then(|left| left.memory))
    }

    /// End a turn. If it took too long and someone else has the next one, theirs
    /// isn't touched.
    pub async fn end_turn(&self, turn: &Turn, memory: &str, next: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE catcher SET busy_until = NULL, memory = ?2, next_at = ?3
                 WHERE busy_until = ?1",
                turn.busy_until,
                memory,
                next.as_second(),
            )])
            .await?;
        Ok(())
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ready;

    const LIMIT: SignedDuration = SignedDuration::from_secs(100);

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    #[test]
    fn one_check_runs_at_a_time() {
        let store = Store::in_memory().unwrap();
        let take = |second| ready(store.take_turn(at(second), LIMIT)).unwrap();
        let first = take(0).unwrap();
        assert_eq!((first.memory.as_deref(), first.cut_off), (None, false));
        assert!(take(99).is_none());
        ready(store.end_turn(&first, "one", at(50))).unwrap();
        assert!(take(49).is_none());
        let between = |second| ready(store.memory_between_turns(at(second))).unwrap();
        assert_eq!(between(49).as_deref(), Some("one"));
        let second = take(50).unwrap();
        assert_eq!(
            (second.memory.as_deref(), second.cut_off),
            (Some("one"), false)
        );
        assert_eq!(between(51), None, "one is running");
    }

    #[test]
    fn a_check_that_was_cut_off_is_noticed() {
        let store = Store::in_memory().unwrap();
        let take = |second| ready(store.take_turn(at(second), LIMIT)).unwrap();
        let slow = take(0).unwrap();
        let next = take(100).unwrap();
        assert!(next.cut_off);
        // The slow one is still running after all.
        ready(store.end_turn(&slow, "old", at(0))).unwrap();
        assert!(take(110).is_none());
        ready(store.end_turn(&next, "new", at(0))).unwrap();
        let last = take(120).unwrap();
        assert_eq!((last.memory.as_deref(), last.cut_off), (Some("new"), false));
    }
}
