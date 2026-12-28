//! Whether guichet can be sure that it caught everything.

use crate::Store;
use eyre::Result;
use guichet_core::{FULL_EVERY, GAP, Gap, List, Saved, Status, ago};
use jiff::Timestamp;
use rusqlite::OptionalExtension;

pub fn status(store: &Store, now: Timestamp) -> Result<Status> {
    let db = &store.db;
    let time = |s: Option<i64>| s.map(Timestamp::from_second).transpose();
    let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0));

    let list = db
        .query_row(
            "SELECT c.finished_at, c.counted,
               (SELECT count(*) FROM threads t WHERE t.listed_by = c.id AND EXISTS
                 (SELECT 1 FROM arrivals a WHERE a.source = t.source AND a.thread_key = t.key))
             FROM checks c WHERE c.kind = 'full' AND c.result = 'ok' ORDER BY c.id DESC LIMIT 1",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let list = match list {
        Some((at, counted, saved)) => Some(List {
            at: Timestamp::from_second(at)?,
            counted,
            saved,
        }),
        None => None,
    };
    let saved = Saved {
        arrivals: count("SELECT count(*) FROM arrivals")?,
        threads: count("SELECT count(*) FROM threads")?,
        subjects: count("SELECT count(*) FROM subjects")?,
        unrecognized: count("SELECT count(*) FROM threads WHERE subject_id IS NULL")?,
        unlisted: count(
            "SELECT count(*) FROM threads WHERE listed_by <
               (SELECT max(id) FROM checks WHERE kind = 'full' AND result = 'ok')",
        )?,
    };
    let first_check = time(count_or_none(
        db,
        "SELECT min(finished_at) FROM checks WHERE result = 'ok'",
    )?)?;
    let last_check = time(count_or_none(
        db,
        "SELECT max(finished_at) FROM checks WHERE result = 'ok'",
    )?)?;
    let error = db
        .query_row(
            "SELECT error FROM checks WHERE finished_at IS NOT NULL ORDER BY id DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let gaps = gaps(store, now)?;

    let mut doubts = Vec::new();
    match (&list, last_check) {
        (None, _) | (_, None) => doubts.push("The list hasn't been read completely yet.".into()),
        (Some(list), Some(last)) => {
            if now.duration_since(last) > GAP {
                doubts.push(format!("The last successful check was {}.", ago(last, now)));
            }
            if now.duration_since(list.at) > FULL_EVERY * 3 {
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
    Ok(Status {
        sure: doubts.is_empty(),
        doubts,
        list,
        saved,
        gaps,
        first_check,
        last_check,
        error,
    })
}

fn count_or_none(db: &rusqlite::Connection, sql: &str) -> Result<Option<i64>> {
    Ok(db.query_row(sql, [], |r| r.get(0))?)
}

/// Work out the gaps from the times of successful checks. Nothing reports a
/// gap, so nothing can forget to.
fn gaps(store: &Store, now: Timestamp) -> Result<Vec<Gap>> {
    // The front of the list is read when a check starts, so the time between
    // two starts is the time nobody looked.
    let mut stmt = store.db.prepare(
        "SELECT from_at, to_at,
           coalesce(f.overlaps, 0), coalesce(f.removed, 0)
         FROM (SELECT started_at AS to_at,
                 lag(started_at) OVER (ORDER BY id) AS from_at
               FROM checks WHERE result = 'ok')
         LEFT JOIN checks f ON f.id = (SELECT min(id) FROM checks
           WHERE kind = 'full' AND result = 'ok' AND finished_at >= to_at)
         WHERE to_at - from_at > ?1 ORDER BY from_at",
    )?;
    let rows = stmt.query_map([GAP.as_secs()], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get(2)?,
            r.get(3)?,
        ))
    })?;
    let mut gaps = Vec::new();
    for row in rows {
        let (from, to, covered, removed) = row?;
        gaps.push(Gap {
            from: Timestamp::from_second(from)?,
            to: Timestamp::from_second(to)?,
            covered,
            removed,
        });
    }
    debug_assert!(gaps.iter().all(|gap| gap.to <= now));
    Ok(gaps)
}
