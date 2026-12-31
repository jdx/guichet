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
    })
}
