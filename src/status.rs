//! Whether guichet can be sure that it caught everything.

use crate::catch::{FULL_EVERY, GAP};
use crate::store::Store;
use eyre::Result;
use jiff::{SignedDuration, Timestamp};
use rusqlite::OptionalExtension;
use serde::Serialize;

#[derive(Debug, Serialize, PartialEq)]
pub struct Status {
    pub sure: bool,
    /// Why guichet isn't sure, in words. Empty when it is.
    pub doubts: Vec<String>,
    pub list: Option<List>,
    pub saved: Saved,
    pub gaps: Vec<Gap>,
    pub first_check: Option<Timestamp>,
    pub last_check: Option<Timestamp>,
    /// The latest check, if it failed.
    pub error: Option<String>,
}

/// GitHub's list at the last complete full read.
#[derive(Debug, Serialize, PartialEq)]
pub struct List {
    pub at: Timestamp,
    /// Threads in the list according to GitHub.
    pub counted: i64,
    /// Threads in the list that are in the database.
    pub saved: i64,
    pub reached: Option<Timestamp>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Saved {
    pub arrivals: i64,
    pub threads: i64,
    pub subjects: i64,
    /// Threads whose type or number guichet doesn't recognize.
    pub unrecognized: i64,
    /// Threads GitHub no longer lists.
    pub unlisted: i64,
}

/// A time without a successful check.
#[derive(Debug, Serialize, PartialEq)]
pub struct Gap {
    pub from: Timestamp,
    pub to: Timestamp,
    /// A later full read reached back to before the gap.
    pub covered: bool,
}

pub fn status(store: &Store, now: Timestamp) -> Result<Status> {
    let db = &store.db;
    let time = |s: Option<i64>| s.map(Timestamp::from_second).transpose();
    let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0));

    let list = db
        .query_row(
            "SELECT c.finished_at, c.counted, c.reached,
               (SELECT count(*) FROM threads t WHERE t.listed_by = c.id AND EXISTS
                 (SELECT 1 FROM arrivals a WHERE a.source = t.source AND a.thread_key = t.key))
             FROM checks c WHERE c.kind = 'full' AND c.result = 'ok' ORDER BY c.id DESC LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get(3)?,
                ))
            },
        )
        .optional()?;
    let list = match list {
        Some((at, counted, reached, saved)) => Some(List {
            at: Timestamp::from_second(at)?,
            counted,
            saved,
            reached: time(reached)?,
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
    // A check that began before the gap ended says nothing about the time
    // after it began, so a gap runs from the start of one good check to the
    // end of the next.
    let mut stmt = store.db.prepare(
        "SELECT from_at, to_at,
           EXISTS (SELECT 1 FROM checks f WHERE f.kind = 'full' AND f.result = 'ok'
             AND f.finished_at >= to_at AND f.reached <= from_at)
         FROM (SELECT started_at AS to_at,
                 lag(started_at) OVER (ORDER BY id) AS from_at
               FROM checks WHERE result = 'ok')
         WHERE to_at - from_at > ?1 ORDER BY from_at",
    )?;
    let rows = stmt.query_map([GAP.as_secs()], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get(2)?))
    })?;
    let mut gaps = Vec::new();
    for row in rows {
        let (from, to, covered) = row?;
        gaps.push(Gap {
            from: Timestamp::from_second(from)?,
            to: Timestamp::from_second(to)?,
            covered,
        });
    }
    debug_assert!(gaps.iter().all(|gap| gap.to <= now));
    Ok(gaps)
}

pub fn ago(then: Timestamp, now: Timestamp) -> String {
    let secs = now.duration_since(then).max(SignedDuration::ZERO).as_secs();
    let (n, unit) = match secs {
        0..60 => (secs, "second"),
        60..3600 => (secs / 60, "minute"),
        3600..86400 => (secs / 3600, "hour"),
        _ => (secs / 86400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

impl Status {
    pub fn print(&self, now: Timestamp) {
        match &self.list {
            Some(list) => {
                println!(
                    "GitHub lists    {} threads ({})",
                    list.counted,
                    ago(list.at, now)
                );
                println!("Saved           {} of them", list.saved);
                println!("Missing         {}", list.counted - list.saved);
            }
            None => println!("GitHub lists    unknown"),
        }
        println!();
        if let Some(first) = self.first_check {
            println!("Since {first}");
        }
        println!("  Arrivals      {}", self.saved.arrivals);
        println!("  Threads       {}", self.saved.threads);
        println!("  Unrecognized  {}", self.saved.unrecognized);
        println!(
            "  Not listed    {} (done, unsubscribed, deleted or too old)",
            self.saved.unlisted
        );
        println!("  Gaps          {}", self.gaps.len());
        for gap in &self.gaps {
            let note = if gap.covered {
                "covered; several updates to one thread may be saved as one"
            } else {
                "NOT covered"
            };
            println!("    {} to {}: {note}", gap.from, gap.to);
        }
        println!();
        if let Some(error) = &self.error {
            println!("The latest check failed: {error}\n");
        }
        if self.sure {
            println!("Sure: yes");
        } else {
            println!("Sure: NO");
            for doubt in &self.doubts {
                println!("  {doubt}");
            }
        }
    }
}
