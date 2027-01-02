//! The permanent record: what arrived, and when guichet looked.

mod app;
pub mod approvals;
pub mod builds;
mod changes;
mod copies;
mod database;
mod deploys;
mod events;
pub mod feed;
mod inventory;
mod items;
mod jobs;
pub mod provider;
mod pulls;
mod queue_charts;
pub mod queues;
mod states;
mod status;
pub mod sync;
mod turn;
mod workflows;

use database::sql;
use guichet_core::{Comparison, InProgress, Kind, Outcome, Report, Totals};
use jdx_err::{OptionExt, Result, WrapErr, bail, err};
use jiff::{SignedDuration, Timestamp};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use serde_json::value::RawValue;
use std::collections::{HashMap, HashSet};

pub use changes::SavedReport;
pub use copies::{Known, Shared};
pub use database::{Answer, Database, Row, Statement};
#[cfg(feature = "sqlite")]
pub use database::{Memory, ready};
pub use deploys::{Deploys, DueDeploys};
pub use events::Ring;
pub use pulls::{DuePull, Found, Pull, Pulls};
pub use states::{Due, Look, Reports, State, Unseen, Waiting, WaitingItem};
pub use status::status;
pub use turn::Turn;
pub use workflows::{Completion, DueWorkflow, EndedRun, Failure, NewerRun};

/// The clocks of two computers may differ by this much.
const CLOCKS: SignedDuration = SignedDuration::from_mins(5);

/// The `source` of GitHub notifications.
const GITHUB: &str = "github";

/// How many missing things have their names saved.
const MOST_NAMES: usize = 20;

/// Each brings the database to the next version. They have run on real
/// databases, so add to the end and never change one.
const MIGRATIONS: [&str; 50] = [
    include_str!("schema.sql"),
    include_str!("reports.sql"),
    include_str!("catcher.sql"),
    include_str!("items.sql"),
    include_str!("comparison.sql"),
    include_str!("states.sql"),
    include_str!("pulls.sql"),
    include_str!("missing.sql"),
    include_str!("done.sql"),
    include_str!("unrecognized.sql"),
    include_str!("finished.sql"),
    include_str!("ignored.sql"),
    include_str!("app.sql"),
    include_str!("copies.sql"),
    include_str!("events.sql"),
    include_str!("preview.sql"),
    include_str!("feed.sql"),
    include_str!("deploys.sql"),
    include_str!("unified.sql"),
    include_str!("event_times.sql"),
    include_str!("workflows.sql"),
    include_str!("hidden.sql"),
    include_str!("changes.sql"),
    include_str!("seed_rank.sql"),
    include_str!("activity.sql"),
    include_str!("sync.sql"),
    include_str!("feed_metadata.sql"),
    include_str!("feed_reads.sql"),
    include_str!("repair_metadata.sql"),
    include_str!("archived.sql"),
    include_str!("ignored_repositories.sql"),
    include_str!("workflow_events.sql"),
    include_str!("release_site.sql"),
    include_str!("jobs.sql"),
    include_str!("ownership.sql"),
    include_str!("signals.sql"),
    include_str!("inventory.sql"),
    include_str!("provider.sql"),
    include_str!("dispatch.sql"),
    include_str!("private_inventory.sql"),
    include_str!("creation_times.sql"),
    include_str!("builds.sql"),
    include_str!("closed_pulls.sql"),
    include_str!("approvals.sql"),
    include_str!("approval_keys.sql"),
    include_str!("recovery.sql"),
    include_str!("failure_done.sql"),
    include_str!("newer_run.sql"),
    include_str!("queues.sql"),
    include_str!("queue_charts.sql"),
];

// Created lazily, so the first Worker with this check can deploy without
// advancing the schema. Every subsequent migration must opt in separately.
const COMPATIBILITY: &str = "CREATE TABLE IF NOT EXISTS schema_compatibility (
    version INTEGER PRIMARY KEY, oldest INTEGER NOT NULL
) STRICT";

fn compatibility(migration: &str, version: i64) -> Statement {
    let oldest = migration
        .lines()
        .next()
        .and_then(|s| s.strip_prefix("-- Compatible with schema "))
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|v| (25..version).contains(v))
        .unwrap_or(version);
    sql!(
        "INSERT INTO schema_compatibility(version,oldest) VALUES (?1,?2)",
        version,
        oldest
    )
}

/// The statements of a migration, without what is only comments.
fn statements(migration: &'static str) -> Vec<Statement> {
    let is_code = |line: &str| !line.trim().is_empty() && !line.starts_with("--");
    let parts = migration.split_inclusive(';');
    parts
        .filter(|part| part.lines().any(is_code))
        .map(|part| sql!(part))
        .collect()
}

/// One entry of GitHub's list.
#[derive(Debug, Deserialize)]
struct Entry {
    id: String,
    updated_at: Timestamp,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    subject: Option<Subject>,
    #[serde(default)]
    repository: Option<Repository>,
}

#[derive(Debug, Deserialize)]
struct Subject {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    latest_comment_url: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Repository {
    id: i64,
    full_name: String,
    #[serde(default)]
    private: bool,
    archived: Option<bool>,
}

/// An entry the way the statements below read it.
#[derive(Debug, Serialize)]
struct Fields<'a> {
    key: &'a str,
    updated_at: i64,
    reason: &'a str,
    latest_url: &'a str,
    about: Option<About<'a>>,
}

/// What an entry is about.
#[derive(Debug, Serialize)]
struct About<'a> {
    repo_id: i64,
    repo: &'a str,
    private: bool,
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(rename = "ref")]
    reference: &'a str,
}

/// A thread and its `updated_at`.
pub type Listed = (String, i64);

/// What a page held.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub entries: Vec<Listed>,
    pub new_arrivals: i64,
}

/// Some of what was saved, for the independent check.
#[derive(Debug, Serialize)]
pub struct Saved {
    /// When the first check started.
    pub since: Option<i64>,
    pub updates: Vec<Row>,
}

pub struct Store {
    db: Box<dyn Database>,
}

impl Store {
    /// A database that is gone when it is closed, for tests.
    #[cfg(feature = "sqlite")]
    pub fn in_memory() -> Result<Self> {
        Self::in_memory_with_outages(Default::default())
    }

    /// Like [`Store::in_memory`], but it fails while `down` is set.
    #[cfg(feature = "sqlite")]
    pub fn in_memory_with_outages(down: std::rc::Rc<std::cell::Cell<bool>>) -> Result<Self> {
        ready(Self::open(Box::new(Memory::new(down)?)))
    }

    /// Use a database, and create the tables that it doesn't have yet.
    pub async fn open(db: Box<dyn Database>) -> Result<Self> {
        let store = Self { db };
        loop {
            let found = store.version().await?;
            if found == MIGRATIONS.len() as i64 {
                break;
            }
            let Some(migration) = MIGRATIONS.get(found as usize) else {
                if found > MIGRATIONS.len() as i64
                    && store.compatible(MIGRATIONS.len() as i64).await?
                {
                    break;
                }
                bail!("the database has version {found}, which this guichet can't read");
            };
            let mut statements = statements(migration);
            if found >= 25 {
                statements.push(sql!(COMPATIBILITY));
                statements.push(compatibility(migration, found + 1));
            }
            statements.push(sql!("INSERT INTO schema VALUES (?1)", found + 1));
            let done = store.db.batch(&statements).await;
            // It also fails if another guichet was faster.
            if store.version().await? == found {
                done?;
            }
        }
        Ok(store)
    }

    // Re-read the high-water mark in this transaction in case another
    // migration committed after version(). Gaps or a single incompatible
    // migration make the entire upgrade unsafe for this Worker.
    async fn compatible(&self, supported: i64) -> Result<bool> {
        let rows = self
            .db
            .batch(&[
                sql!(COMPATIBILITY),
                sql!(
                    "SELECT 1 FROM (SELECT max(version) AS latest FROM schema)
                WHERE latest>?1 AND latest-?1=(
                    SELECT count(*) FROM schema_compatibility
                    WHERE version>?1 AND version<=latest AND oldest BETWEEN 25 AND ?1)",
                    supported
                ),
            ])
            .await?;
        Ok(!rows[1].is_empty())
    }

    async fn version(&self) -> Result<i64> {
        #[derive(Deserialize)]
        struct Version {
            version: Option<i64>,
        }
        let results = self
            .db
            .batch(&[
                sql!("CREATE TABLE IF NOT EXISTS schema (version INTEGER NOT NULL) STRICT"),
                sql!("SELECT max(version) AS version FROM schema"),
            ])
            .await?;
        Ok(one::<Version>(&results[1])?.version.unwrap_or(0))
    }

    pub async fn begin_check(&self, kind: Kind, now: Timestamp) -> Result<i64> {
        #[derive(Deserialize)]
        struct Id {
            id: i64,
        }
        let results = self
            .db
            .batch(&[sql!(
                "INSERT INTO checks (kind, started_at) VALUES (?1, ?2) RETURNING id",
                kind.name(),
                now.as_second(),
            )])
            .await?;
        Ok(one::<Id>(&results[0])?.id)
    }

    /// Record how a check ended. `list` is what a complete full read found, in
    /// GitHub's order. It is saved together with the result: the comparison
    /// with the list before can't be repeated once that list is replaced. The list
    /// of a newer check stays.
    ///
    /// A list says something about a gap only if the one before it is older. If a
    /// newer check was faster, that check's comparison is the one that counts.
    ///
    /// Returns how many threads in `list` aren't saved. That is always 0, unless
    /// something else changed the database.
    pub async fn finish_check(
        &self,
        check: i64,
        now: Timestamp,
        outcome: &Outcome,
        totals: Option<Totals>,
        list: Option<&[Listed]>,
    ) -> Result<i64> {
        #[derive(Deserialize)]
        struct Missing {
            missing: i64,
        }
        let (result, error) = match outcome {
            Outcome::Ok => ("ok", None),
            Outcome::Uneven => ("uneven", None),
            Outcome::Failed(error) => ("failed", Some(error)),
        };
        let change = match list {
            Some(list) => Some(self.compare(list).await?),
            None => None,
        };
        let mut statements = vec![sql!(
            "UPDATE checks SET finished_at = ?2, result = ?3, error = ?4, read = ?5, counted = ?6,
               overlaps = iif(EXISTS (SELECT 1 FROM lists WHERE check_id > ?1), NULL, ?7),
               removed = iif(EXISTS (SELECT 1 FROM lists WHERE check_id > ?1), NULL, ?8),
               new_arrivals = (SELECT count(*) FROM arrivals WHERE check_id = ?1)
             WHERE id = ?1",
            check,
            now.as_second(),
            result,
            error,
            totals.map(|t| t.read),
            totals.map(|t| t.counted),
            change.as_ref().map(|c| i64::from(c.overlaps)),
            change.as_ref().map(|c| c.removed),
        )];
        if let Some(list) = list {
            let entries = serde_json::to_string(list)?;
            statements.push(sql!(
                "INSERT INTO lists (source, check_id, entries) VALUES (?1, ?2, ?3)
                 ON CONFLICT (source)
                 DO UPDATE SET check_id = excluded.check_id, entries = excluded.entries
                 WHERE excluded.check_id >= lists.check_id",
                GITHUB,
                check,
                entries,
            ));
            statements.push(sql!(
                "SELECT count(*) AS missing FROM lists l, json_each(l.entries) e
                 WHERE l.source = ?1 AND NOT EXISTS (SELECT 1 FROM arrivals a
                   WHERE a.source = l.source AND a.thread_key = e.value ->> 0)",
                GITHUB,
            ));
            // While a new version is deployed, one from before there were work items
            // can still save a thread.
            statements.push(sql!(
                "INSERT INTO items (subject_id, thread_id, created_at)
                 SELECT DISTINCT subject_id, iif(subject_id IS NULL, id, NULL), ?1 FROM threads t
                 WHERE NOT EXISTS (SELECT 1 FROM items WHERE subject_id = t.subject_id)
                   AND (t.subject_id IS NOT NULL
                     OR NOT EXISTS (SELECT 1 FROM items WHERE thread_id = t.id))
                 ON CONFLICT DO NOTHING",
                now.as_second(),
            ));
            statements.push(sql!(
                "DELETE FROM items WHERE thread_id IS NOT NULL AND EXISTS
                   (SELECT 1 FROM threads t WHERE t.id = thread_id AND t.subject_id IS NOT NULL)"
            ));
            // The same for one from before there were states.
            statements.push(sql!(
                "INSERT INTO states (subject_id, due_at)
                 SELECT DISTINCT s.id, ?1 FROM threads t JOIN subjects s ON s.id = t.subject_id
                 WHERE s.type IN ('Issue', 'PullRequest', 'Discussion')
                   AND NOT EXISTS (SELECT 1 FROM states WHERE subject_id = s.id)
                 ON CONFLICT DO NOTHING",
                now.as_second(),
            ));
        }
        let results = self.db.batch(&statements).await?;
        match results.get(2) {
            Some(rows) => Ok(one::<Missing>(rows)?.missing),
            None => Ok(0),
        }
    }

    /// What the status page shows: the last report, what changed since, what waits for
    /// the user, how far along their pull requests are, which deployments wait for them, and
    /// what is being worked on.
    /// `stuck_after` is for [`Store::pulls`].
    pub async fn page(&self, stuck_after: SignedDuration, now: Timestamp) -> Result<Row> {
        let mut results = self
            .db
            .batch(&[sql!(
                "SELECT
                   EXISTS(SELECT 1 FROM provider_history) AS has_incidents,
                   (SELECT report FROM reports) AS report,
                   (SELECT check_id FROM reports) = (SELECT max(check_id) FROM lists) AS current,
                   (SELECT max(finished_at) FROM checks WHERE result = 'ok') AS last_check,
                   (SELECT error FROM checks WHERE finished_at IS NOT NULL
                    ORDER BY id DESC LIMIT 1) AS error,
                   (SELECT error FROM app_login) AS app_error,
                   (SELECT failed_since FROM app_login) AS app_failed_since"
            )])
            .await?;
        let row = results.pop().and_then(|mut rows| rows.pop());
        let mut row = row.wrap_err("the database's answer is incomplete")?;
        row.insert("inventory".into(), self.inventory().await?);
        let work = self.progress_with_activity().await?;
        let work = work.iter().map(|(InProgress { item, claim }, activity, waiting)| {
            json!({ "name": item.to_string(), "url": item.url(), "by": claim.by, "since": claim.since, "activity":activity, "waiting":waiting })
        });
        row.insert("work".into(), work.collect());
        if row["has_incidents"] == 1 {
            row.insert("incidents".into(), json!(self.incidents(now).await?));
        }
        let waiting = serde_json::to_value(self.waiting(now).await?)?;
        row.insert("waiting".into(), waiting);
        let pulls = serde_json::to_value(self.pulls(stuck_after, now).await?)?;
        row.insert("pulls".into(), pulls);
        let deploys = serde_json::to_value(self.deploys(now).await?)?;
        row.insert("deploys".into(), deploys);
        row.insert("failures".into(), json!(self.workflow_status(now).await?));
        Ok(row)
    }

    /// Forget what the independent check found, because it doesn't run anymore. Nobody would
    /// ever replace its last result, so that would stay a doubt, or be overdue, for good.
    pub async fn forget_comparison(&self) -> Result<()> {
        self.db.batch(&[sql!("DELETE FROM comparison")]).await?;
        Ok(())
    }

    /// Save what the independent check found. It looks at all its records each time,
    /// so this replaces what it found before.
    pub async fn compared(&self, found: Comparison, now: Timestamp) -> Result<()> {
        // It would look fresh for too long, and hide that the check has stopped.
        if found.at.duration_since(now) > CLOCKS {
            bail!(
                "the newest record is from {}, which is in the future",
                found.at
            );
        }
        // It is shown in full, so a mistake there can't make the page endless.
        let short = |name: &String| name.chars().take(200).collect::<String>();
        let names: Vec<_> = found.names.iter().take(MOST_NAMES).map(short).collect();
        self.db
            .batch(&[sql!(
                "INSERT INTO comparison (id, at, missing, late, unread, names)
             VALUES (1, ?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (id) DO UPDATE SET at = excluded.at, missing = excluded.missing,
               late = excluded.late, unread = excluded.unread, names = excluded.names",
                found.at.min(now).as_second(),
                found.missing,
                found.late,
                found.unread,
                serde_json::to_string(&names)?,
            )])
            .await?;
        Ok(())
    }

    /// What was saved and when, for the independent check, which compares it with
    /// GitHub. `after` is the last `id` it has. Only numbers and the kind of thing,
    /// so whoever may ask for this can't read notifications.
    pub async fn saved(&self, after: i64) -> Result<Saved> {
        let statements = [
            sql!("SELECT started_at FROM checks ORDER BY id LIMIT 1"),
            sql!(
                "SELECT a.id, a.thread_key, a.updated_at, a.saved_at, s.repo_id, s.type, s.ref
             FROM arrivals a
               LEFT JOIN threads t ON t.source = a.source AND t.key = a.thread_key
               LEFT JOIN subjects s ON s.id = t.subject_id
             WHERE a.id > ?1 ORDER BY a.id LIMIT 10000",
                after,
            ),
        ];
        let results = self.db.batch(&statements).await?;
        let [first, updates] =
            <[_; 2]>::try_from(results).map_err(|_| err!("the database's answer is incomplete"))?;
        let since = first.first().and_then(|row| row["started_at"].as_i64());
        Ok(Saved { since, updates })
    }

    /// Save the status for the page. `check` is the full read it comes from. If
    /// another check has saved a newer list, its report stays.
    pub async fn save_report(&self, check: i64, now: Timestamp) -> Result<()> {
        let report = serde_json::to_string(&Report::new(status(self, now).await?))?;
        self.db
            .batch(&[sql!(
                "INSERT INTO reports (id, check_id, report)
                 SELECT 1, check_id, ?2 FROM lists WHERE check_id = ?1
             ON CONFLICT (id) DO UPDATE SET check_id = excluded.check_id, report = excluded.report",
                check,
                report,
            )])
            .await?;
        Ok(())
    }

    #[cfg(feature = "sqlite")]
    pub async fn save_page(&self, check: i64, body: &str, now: Timestamp) -> Result<Page> {
        self.save_requested_page(check, body, now, now).await
    }

    /// Save a page of the list, all of it or nothing. Only use the archive flags
    /// if no newer request has already answered for that repository.
    pub async fn save_requested_page(
        &self,
        check: i64,
        body: &str,
        requested: Timestamp,
        now: Timestamp,
    ) -> Result<Page> {
        let requested = requested.as_millisecond();
        let payloads: Vec<&RawValue> =
            serde_json::from_str(body).wrap_err("GitHub's answer isn't a list")?;
        // An entry without an id or a time can't be saved, and skipping it
        // would hide a loss, so the whole check fails.
        let entries: Vec<Entry> = payloads
            .iter()
            .map(|raw| serde_json::from_str(raw.get()).wrap_err("GitHub sent an unreadable entry"))
            .collect::<Result<_>>()?;
        // Notifications can also cover repositories outside the app's installations.
        let archives: Vec<_> = entries
            .iter()
            .filter_map(|entry| {
                let repo = entry.repository.as_ref()?;
                Some((repo.id, &repo.full_name, repo.archived?))
            })
            .collect();
        let archives = serde_json::to_string(&archives)?;
        let fields = serde_json::to_string(&entries.iter().map(fields).collect::<Vec<_>>())?;
        // As strings, so that they are saved exactly as GitHub sent them.
        let payloads: Vec<&str> = payloads.iter().map(|raw| raw.get()).collect();
        let payloads = serde_json::to_string(&payloads)?;
        let results = self
            .db
            .batch(&[
                // A repository keeps its id when it is renamed.
                sql!(
                    "INSERT INTO subjects (repo_id, repo, private, type, ref)
                 SELECT e.value ->> '$.about.repo_id', e.value ->> '$.about.repo',
                   e.value ->> '$.about.private', e.value ->> '$.about.type',
                   e.value ->> '$.about.ref'
                 FROM json_each(?1) e WHERE e.value ->> '$.about' IS NOT NULL
                 ON CONFLICT (repo_id, type, ref)
                 DO UPDATE SET repo = excluded.repo, private = excluded.private
                 WHERE (repo, private) IS NOT (excluded.repo, excluded.private)",
                    fields,
                ),
                sql!(
                    "INSERT INTO threads (source, key, subject_id, first_saved_at)
                 SELECT ?2, e.value ->> '$.key', s.id, ?3
                 FROM json_each(?1) e LEFT JOIN subjects s
                   ON s.repo_id = e.value ->> '$.about.repo_id'
                   AND s.type = e.value ->> '$.about.type'
                   AND s.ref = e.value ->> '$.about.ref'
                 WHERE true
                 ON CONFLICT (source, key) DO UPDATE SET subject_id = excluded.subject_id
                 WHERE excluded.subject_id IS NOT NULL
                   AND subject_id IS NOT excluded.subject_id",
                    fields,
                    GITHUB,
                    now.as_second(),
                ),
                sql!(
                    "INSERT INTO arrivals
                   (source, thread_key, updated_at, reason, latest_url, saved_at, check_id, payload)
                 SELECT ?3, e.value ->> '$.key', e.value ->> '$.updated_at',
                   e.value ->> '$.reason', e.value ->> '$.latest_url', ?4, ?5, p.value
                 FROM json_each(?1) e JOIN json_each(?2) p ON p.key = e.key
                 WHERE true
                 ON CONFLICT DO NOTHING
                 RETURNING id",
                    fields,
                    payloads,
                    GITHUB,
                    now.as_second(),
                    check,
                ),
                // Nothing is saved without a work item. Threads about the same thing
                // share one.
                // `CROSS JOIN` makes SQLite look up each entry of the page. With `JOIN`
                // it reads every saved thread instead.
                sql!(
                    "INSERT INTO items (subject_id, thread_id, created_at)
                     SELECT DISTINCT t.subject_id, iif(t.subject_id IS NULL, t.id, NULL), ?3
                     FROM json_each(?1) e CROSS JOIN threads t
                       ON t.source = ?2 AND t.key = e.value ->> '$.key'
                     WHERE true
                     ON CONFLICT DO NOTHING",
                    fields,
                    GITHUB,
                    now.as_second(),
                ),
                // A thread's own item is only for as long as guichet doesn't know what
                // the thread is about. Nobody can have claimed it, because it has no
                // link.
                sql!(
                    "DELETE FROM items WHERE thread_id IN (SELECT t.id
                     FROM json_each(?1) e CROSS JOIN threads t
                       ON t.source = ?2 AND t.key = e.value ->> '$.key'
                     WHERE t.subject_id IS NOT NULL)",
                    fields,
                    GITHUB,
                ),
                // Something happened there, so look at it.
                sql!(
                    "INSERT INTO states (subject_id, due_at, notified)
                     SELECT DISTINCT s.id, ?2, 1
                     FROM arrivals a JOIN threads t ON t.source = a.source AND t.key = a.thread_key
                       JOIN subjects s ON s.id = t.subject_id
                     WHERE a.check_id = ?1 AND a.saved_at = ?2
                       AND s.type IN ('Issue', 'PullRequest', 'Discussion')
                     -- An event may have come already. See `soon` in states.rs.
                     ON CONFLICT (subject_id) DO UPDATE SET notified = notified | 1, due_at =
                       -- Always a new time, so that a look that is under way sees that
                       -- something changed.
                       iif(due_at BETWEEN excluded.due_at - 60 AND excluded.due_at,
                         due_at - 1, excluded.due_at)",
                    check,
                    now.as_second(),
                ),
                sql!(
                    "INSERT INTO archive_checks(repo_id,requested)
                     SELECT DISTINCT value->>0,?2 FROM json_each(?1)
                     WHERE value->>0 NOT IN (SELECT j.value FROM feed_catalog f, json_each(f.listed_ids) j
                                             WHERE f.checked>=?2)
                     ON CONFLICT(repo_id) DO UPDATE SET requested=excluded.requested
                     WHERE requested<excluded.requested",
                    archives, requested
                ),
                sql!(
                    "DELETE FROM archived WHERE repo_id IN
                       (SELECT c.repo_id FROM json_each(?1) j JOIN archive_checks c ON c.repo_id=j.value->>0
                        WHERE c.requested=?2 AND j.value->>2=0)",
                    archives, requested
                ),
                sql!(
                    "INSERT OR IGNORE INTO archived(repo_id,repo)
                     SELECT c.repo_id,j.value->>1 FROM json_each(?1) j JOIN archive_checks c ON c.repo_id=j.value->>0
                     WHERE c.requested=?2 AND j.value->>2=1",
                    archives, requested
                ),
                // Save the former name too if the notification is the first
                // place we see both a rename and an archive.
                sql!(
                    "INSERT OR IGNORE INTO archived(repo_id,repo)
                     SELECT f.github_id,f.repo FROM json_each(?1) j
                       JOIN feed_repositories f ON f.github_id=j.value->>0
                     WHERE j.value->>2=1 AND f.github_id IN (SELECT repo_id FROM archived)",
                    archives
                ),
                sql!(
                    "DELETE FROM feed_repositories WHERE github_id IN
                       (SELECT value->>0 FROM json_each(?1) WHERE value->>2=1)
                       AND github_id IN (SELECT repo_id FROM archived)",
                    archives
                ),
                sql!(
                    "UPDATE ignored_repositories AS r SET repo = e.value ->> '$.about.repo'
                     FROM json_each(?1) e WHERE r.repo_id = e.value ->> '$.about.repo_id'
                       AND r.repo <> e.value ->> '$.about.repo'",
                    fields
                ),
            ])
            .await?;
        Ok(Page {
            new_arrivals: results[2].len() as i64,
            entries: entries
                .into_iter()
                .map(|e| (e.id, e.updated_at.as_second()))
                .collect(),
        })
    }

    /// Compare a complete list with the one before.
    ///
    /// The list is ordered by a time that GitHub doesn't show, and `updated_at`
    /// can be before or after it. So the only proof that the list reaches back
    /// is that it still ends with entries that were there last time and haven't
    /// changed. One such entry could be a coincidence, so this asks for half of
    /// the last page.
    ///
    /// Old threads drop off the end of the list by themselves. A thread that is
    /// gone although one behind it is still there was removed: marked done,
    /// unsubscribed or deleted.
    async fn compare(&self, list: &[Listed]) -> Result<Change> {
        #[derive(Deserialize)]
        struct Before {
            entries: String,
        }
        #[derive(Deserialize)]
        struct Moved {
            thread_key: String,
            updated_at: i64,
            late: i64,
        }
        let results = self
            .db
            .batch(&[
                sql!("SELECT entries FROM lists WHERE source = ?1", GITHUB),
                // CROSS JOIN makes SQLite look for the few checks that saved something
                // since then first, and not go through every arrival.
                sql!(
                    "SELECT DISTINCT a.thread_key, a.updated_at, o.id < l.check_id AS late
                     FROM lists l JOIN checks c ON c.id = l.check_id
                     CROSS JOIN checks o ON o.id > l.check_id OR o.result = 'running'
                       OR (o.result IN ('ok', 'uneven', 'failed') AND o.finished_at >= c.started_at)
                     CROSS JOIN arrivals a ON a.check_id = o.id AND a.source = l.source
                     WHERE l.source = ?1
                       AND (o.id > l.check_id OR (o.id < l.check_id AND a.saved_at >= c.started_at))",
                    GITHUB,
                ),
            ])
            .await?;
        let before: Vec<Listed> = match results[0].first() {
            Some(row) => serde_json::from_str(&parse::<Before>(row)?.entries)?,
            None => Vec::new(),
        };
        // What was saved since that list was read, also by a check that began before
        // it. New and changed threads are at the front, so they were ahead of the end.
        let moved: Vec<Moved> = results[1].iter().map(parse).collect::<Result<_>>()?;
        let listed: HashMap<&str, i64> = before.iter().map(|(k, at)| (k.as_str(), *at)).collect();
        let moved: HashSet<&str> = moved
            .iter()
            // The list may already have what a check that began before it saved.
            .filter(|m| m.late == 0 || listed.get(m.thread_key.as_str()) < Some(&m.updated_at))
            .map(|m| m.thread_key.as_str())
            .collect();

        let now: HashMap<&str, i64> = list.iter().map(|(k, at)| (k.as_str(), *at)).collect();
        // A thread with a new time may have moved, so it says nothing about
        // where the list ends.
        let end = before.iter().rposition(|(key, at)| {
            !moved.contains(key.as_str()) && now.get(key.as_str()) == Some(at)
        });
        let gone = |key: &str| !now.contains_key(key);
        let removed = moved.iter().filter(|key| gone(key)).count()
            + before[..end.unwrap_or(before.len())]
                .iter()
                .filter(|(key, _)| !moved.contains(key.as_str()) && gone(key))
                .count();

        let known: HashSet<&Listed> = before.iter().collect();
        let tail = &list[list.len().saturating_sub(50)..];
        let unchanged = tail.iter().filter(|entry| known.contains(entry)).count();
        Ok(Change {
            overlaps: unchanged > 0 && unchanged * 2 >= tail.len(),
            removed: removed as i64,
        })
    }
}

/// How a list differs from the one before.
struct Change {
    /// It still reaches back to where that one was.
    overlaps: bool,
    /// Threads removed since, other than old ones that dropped off the end.
    removed: i64,
}

fn parse<T: DeserializeOwned>(row: &Row) -> Result<T> {
    serde_json::from_value(row.clone().into()).wrap_err("the database's answer is unreadable")
}

fn one<T: DeserializeOwned>(rows: &[Row]) -> Result<T> {
    parse(rows.first().wrap_err("the database's answer is empty")?)
}

fn fields(entry: &Entry) -> Fields<'_> {
    let latest = entry
        .subject
        .as_ref()
        .and_then(|s| s.latest_comment_url.as_deref());
    Fields {
        key: &entry.id,
        updated_at: entry.updated_at.as_second(),
        reason: entry.reason.as_deref().unwrap_or_default(),
        latest_url: latest.unwrap_or_default(),
        about: about(entry),
    }
}

/// The repository, type and number an entry is about. `None` if GitHub doesn't
/// say, or if guichet doesn't know the type.
fn about(entry: &Entry) -> Option<About<'_>> {
    let subject = entry.subject.as_ref()?;
    let kind = subject.kind.as_deref()?;
    if !matches!(
        kind,
        "Issue" | "PullRequest" | "Discussion" | "Release" | "Commit"
    ) {
        return None;
    }
    let reference = subject.url.as_deref()?.rsplit('/').next()?;
    let repository = entry.repository.as_ref()?;
    (!reference.is_empty()).then_some(About {
        repo_id: repository.id,
        repo: &repository.full_name,
        private: repository.private,
        kind,
        reference,
    })
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_newer_database_is_refused() {
        let store = Store::in_memory().unwrap();
        ready(store.db.batch(&[sql!("UPDATE schema SET version = 99")])).unwrap();
        let error = ready(Store::open(store.db)).err().unwrap().to_string();
        assert!(error.contains("version 99"), "{error}");
    }

    #[test]
    fn rolling_deploy_requires_an_explicit_unbroken_compatibility_chain() {
        let store = Store::in_memory().unwrap();
        let current = MIGRATIONS.len() as i64;
        let next = current + 1;
        let later = next + 1;
        ready(store.db.batch(&[
            sql!(COMPATIBILITY),
            sql!("INSERT INTO schema VALUES (?1)", next),
            compatibility(
                "-- Compatible with schema 25\nCREATE TABLE example(x);",
                next,
            ),
        ]))
        .unwrap();
        let store = ready(Store::open(store.db)).unwrap();
        ready(
            store
                .db
                .batch(&[sql!("INSERT INTO schema VALUES (?1)", later)]),
        )
        .unwrap();
        assert!(!ready(store.compatible(current)).unwrap());
        ready(
            store
                .db
                .batch(&[compatibility("DROP TABLE example;", later)]),
        )
        .unwrap();
        assert!(!ready(store.compatible(current)).unwrap());
        ready(store.db.batch(&[sql!(
            "UPDATE schema_compatibility SET oldest=?1 WHERE version=?2",
            current,
            later
        )]))
        .unwrap();
        assert!(ready(store.compatible(current)).unwrap());
        ready(store.db.batch(&[sql!(
            "UPDATE schema_compatibility SET oldest=?1 WHERE version=?1",
            next
        )]))
        .unwrap();
        assert!(!ready(store.compatible(current)).unwrap());
    }

    #[test]
    fn an_older_database_gets_the_new_tables_and_keeps_its_data() {
        let db = Memory::new(Default::default()).unwrap();
        let mut statements = statements(MIGRATIONS[0]);
        statements.push(sql!(
            "CREATE TABLE schema (version INTEGER NOT NULL) STRICT"
        ));
        statements.push(sql!("INSERT INTO schema VALUES (1)"));
        statements.push(sql!(
            "INSERT INTO checks (kind, started_at) VALUES ('full', 1)"
        ));
        statements.push(sql!(
            "INSERT INTO subjects VALUES (1, 5, 'example/widget', 0, 'Issue', '7')"
        ));
        // Two threads about the same issue, and one that guichet doesn't know.
        statements.push(sql!(
            "INSERT INTO threads (source, key, subject_id, first_saved_at)
             VALUES ('github', 'a', 1, 20), ('github', 'b', 1, 10), ('github', 'c', NULL, 30)"
        ));
        ready(db.batch(&statements)).unwrap();
        let store = ready(Store::open(Box::new(db))).unwrap();
        let rows = ready(
            store
                .db
                .batch(&[sql!("SELECT kind, started_at FROM checks")]),
        )
        .unwrap();
        assert_eq!(rows[0].len(), 1);
        assert_eq!(rows[0][0]["kind"], "full");
        assert_eq!(rows[0][0]["started_at"], 1);
        assert!(
            ready(store.page(SignedDuration::ZERO, Timestamp::UNIX_EPOCH)).unwrap()["report"]
                .is_null()
        );
        let sql = sql!("SELECT subject_id, thread_id, created_at FROM items ORDER BY id");
        assert_eq!(
            json!(ready(store.db.batch(&[sql])).unwrap()[0]),
            json!([
                {"subject_id": 1, "thread_id": null, "created_at": 10},
                {"subject_id": null, "thread_id": 3, "created_at": 30},
            ])
        );
    }

    #[test]
    fn what_was_claimed_before_claims_could_end_is_looked_at_once() {
        let db = Memory::new(Default::default()).unwrap();
        let mut statements: Vec<_> = MIGRATIONS[..10]
            .iter()
            .flat_map(|m| statements(m))
            .collect();
        for sql in [
            "CREATE TABLE schema (version INTEGER NOT NULL) STRICT",
            "INSERT INTO schema VALUES (10)",
            "INSERT INTO subjects VALUES (1, 5, 'example/widget', 0, 'Issue', '7'),
               (2, 5, 'example/widget', 0, 'Issue', '8'), (3, 5, 'example/widget', 0, 'Issue', '9'),
               (4, 5, 'example/widget', 0, 'Issue', '10')",
            "INSERT INTO items (id, subject_id, created_at) VALUES (11, 1, 0), (12, 2, 0), (13, 3, 0), (14, 4, 0)",
            "INSERT INTO states (subject_id, etag, closed) VALUES (1, 'a', 1), (2, 'b', 1), (3, 'c', 1)",
            "INSERT INTO claims (item_id, agent, session, started_at, ended_at)
             VALUES (11, 'claude', 'one', 5, NULL), (12, 'claude', 'two', 5, 6),
               (14, 'claude', 'one', 5, NULL)",
        ] {
            statements.push(sql!(sql));
        }
        ready(db.batch(&statements)).unwrap();
        let store = ready(Store::open(Box::new(db))).unwrap();
        let sql = sql!("SELECT subject_id, etag FROM states WHERE due_at IS NOT NULL");
        let rows = ready(store.db.batch(&[sql])).unwrap();
        assert_eq!(
            json!(rows[0]),
            json!([{"subject_id": 1, "etag": null}, {"subject_id": 4, "etag": null}])
        );
    }

    #[test]
    fn a_thread_without_an_item_is_a_doubt_until_the_next_full_read() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::UNIX_EPOCH;
        let sql =
            sql!("INSERT INTO threads (source, key, first_saved_at) VALUES ('github', 'a', 1)");
        ready(store.db.batch(&[sql])).unwrap();
        let doubted = || {
            let status = ready(status(&store, now)).unwrap();
            let doubt = "1 saved threads have no work item.".to_string();
            (status.doubts.contains(&doubt), status.saved.items)
        };
        assert_eq!(doubted(), (true, 0));
        let read = || {
            let check = ready(store.begin_check(Kind::Full, now)).unwrap();
            let totals = Totals {
                counted: 0,
                read: 0,
                steady: true,
            };
            ready(store.finish_check(check, now, &Outcome::Ok, Some(totals), Some(&[]))).unwrap();
        };
        read();
        assert_eq!(doubted(), (false, 1));

        // An older version finds out what the thread is about.
        let subject = "INSERT INTO subjects VALUES (1, 5, 'example/widget', 0, 'Issue', '7')";
        let sql = [sql!(subject), sql!("UPDATE threads SET subject_id = 1")];
        ready(store.db.batch(&sql)).unwrap();
        assert_eq!(doubted(), (true, 1));
        assert!(ready(store.due(now, 9)).unwrap().is_empty());
        read();
        assert_eq!(doubted(), (false, 1));
        assert_eq!(ready(store.due(now, 9)).unwrap().len(), 1);
    }

    #[test]
    fn a_thread_that_becomes_clear_gets_the_item_of_its_subject() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::UNIX_EPOCH;
        let check = ready(store.begin_check(Kind::Quick, now)).unwrap();
        let unclear = r#"[{"id":"a","updated_at":"2027-01-04T09:00:12Z"}]"#;
        let clear = r#"[{"id":"a","updated_at":"2027-01-04T09:00:13Z",
            "repository":{"id":5,"full_name":"example/widget","private":false},
            "subject":{"type":"Issue","title":"Example",
              "url":"https://api.github.com/repos/example/widget/issues/7"}}]"#;
        let link = guichet_core::Link::parse("example/widget#7").unwrap();
        for (body, found) in [(unclear, false), (clear, true)] {
            ready(store.save_page(check, body, now)).unwrap();
            let status = ready(status(&store, now)).unwrap();
            assert_eq!(status.saved.items, 1);
            assert_eq!(ready(store.find(&link)).unwrap().is_some(), found);
        }
    }

    /// Keeps how SQLite runs each statement about the items of threads.
    struct Explained {
        db: Memory,
        plans: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    }

    impl Database for Explained {
        fn batch<'a>(&'a self, statements: &'a [Statement]) -> Answer<'a> {
            for Statement { sql, params } in statements {
                if sql.contains("items") && sql.contains("JOIN threads") {
                    let explain = Statement {
                        sql: format!("EXPLAIN QUERY PLAN {sql}").leak(),
                        params: params.clone(),
                    };
                    let plan = ready(self.db.batch(&[explain])).unwrap();
                    self.plans.borrow_mut().push(format!("{plan:?}"));
                }
            }
            self.db.batch(statements)
        }
    }

    #[test]
    fn a_page_is_saved_without_reading_every_thread() {
        let plans = std::rc::Rc::default();
        let db = Explained {
            db: Memory::new(Default::default()).unwrap(),
            plans: std::rc::Rc::clone(&plans),
        };
        let store = ready(Store::open(Box::new(db))).unwrap();
        plans.borrow_mut().clear();
        let now = Timestamp::UNIX_EPOCH;
        let check = ready(store.begin_check(Kind::Quick, now)).unwrap();
        let body = r#"[{"id":"a","updated_at":"2027-01-04T09:00:12Z"}]"#;
        ready(store.save_page(check, body, now)).unwrap();
        let plans = plans.borrow();
        assert_eq!(plans.len(), 2);
        for plan in plans.iter() {
            assert!(plan.contains("(source=? AND key=?)"), "{plan}");
        }
    }

    #[test]
    fn what_a_late_check_saved_can_be_removed_too() {
        let store = Store::in_memory().unwrap();
        let at = |second| Timestamp::from_second(second).unwrap();
        let begin = |second| ready(store.begin_check(Kind::Full, at(second))).unwrap();
        let save = |check, id: &str, second| {
            let body = format!(r#"[{{"id":"{id}","updated_at":"2027-01-04T09:00:12Z"}}]"#);
            ready(store.save_page(check, &body, at(second)))
                .unwrap()
                .entries
        };
        let finish = |check, list: &[Listed], second| {
            let totals = Totals {
                counted: list.len() as i64,
                read: list.len() as i64,
                steady: true,
            };
            ready(store.finish_check(check, at(second), &Outcome::Ok, Some(totals), Some(list)))
                .unwrap()
        };
        let slow = begin(0);
        // Its computer may have been asleep for a long time.
        for _ in 0..150 {
            begin(5);
        }
        let fast = begin(10);
        let list = save(fast, "a", 12);
        finish(fast, &list, 15);
        let late = save(slow, "b", 20);
        finish(slow, &late, 25);
        // It isn't in the list yet, which isn't the same as gone.
        assert_eq!(ready(status(&store, at(30))).unwrap().saved.unlisted, 0);

        let next = begin(60);
        finish(next, &list, 65);
        let rows = ready(
            store
                .db
                .batch(&[sql!("SELECT removed FROM checks ORDER BY id DESC")]),
        )
        .unwrap();
        assert_eq!(rows[0][0]["removed"], 1);
        assert_eq!(ready(status(&store, at(70))).unwrap().saved.unlisted, 1);
    }

    #[test]
    fn what_a_late_check_saved_may_be_in_the_list_already() {
        let store = Store::in_memory().unwrap();
        let at = |second| Timestamp::from_second(second).unwrap();
        let begin = |second| ready(store.begin_check(Kind::Full, at(second))).unwrap();
        let body = r#"[{"id":"c","updated_at":"1970-01-01T00:00:01Z"}]"#;
        let list = |keys: &[&str]| -> Vec<Listed> {
            let time = |key: &str| i64::from(b'd' - key.as_bytes()[0]);
            keys.iter().map(|k| (k.to_string(), time(k))).collect()
        };
        let finish = |check, list: &[Listed], second| {
            let totals = Totals {
                counted: list.len() as i64,
                read: list.len() as i64,
                steady: true,
            };
            ready(store.finish_check(check, at(second), &Outcome::Ok, Some(totals), Some(list)))
                .unwrap()
        };
        let (slow, fast) = (begin(0), begin(10));
        let saved = ready(store.save_page(slow, body, at(12))).unwrap().entries;
        assert_eq!(saved, list(&["c"]));
        finish(fast, &list(&["a", "b", "c"]), 15);

        // "c" is still where the list ended, so "b" was removed.
        let next = begin(60);
        finish(next, &list(&["a", "c"]), 65);
        let rows = ready(
            store
                .db
                .batch(&[sql!("SELECT removed FROM checks ORDER BY id")]),
        )
        .unwrap();
        assert_eq!(rows[0][2]["removed"], 1);
    }

    #[test]
    fn a_late_list_says_nothing_about_a_gap() {
        let store = Store::in_memory().unwrap();
        let at = |second| Timestamp::from_second(second).unwrap();
        let begin = |second| ready(store.begin_check(Kind::Full, at(second))).unwrap();
        let finish = |check, keys: &[&str], second| {
            let list: Vec<Listed> = keys.iter().map(|k| (k.to_string(), 1)).collect();
            let totals = Totals {
                counted: list.len() as i64,
                read: list.len() as i64,
                steady: true,
            };
            ready(store.finish_check(check, at(second), &Outcome::Ok, Some(totals), Some(&list)))
                .unwrap()
        };
        let gap = |number: usize| {
            let status = ready(status(&store, at(100_000))).unwrap();
            let gap = &status.gaps[number];
            (gap.covered, gap.removed)
        };
        finish(begin(0), &["b", "a"], 5);

        // "new" arrives after the slow one read the list.
        let (slow, fast) = (begin(10_000), begin(10_010));
        finish(fast, &["new", "b", "a"], 10_020);
        finish(slow, &["b", "a"], 10_030);
        assert_eq!(gap(0), (true, 0));

        // If something was removed, the fast one noticed.
        let (slow, fast) = (begin(20_000), begin(20_010));
        finish(fast, &["new", "a"], 20_020);
        finish(slow, &["new", "a"], 20_030);
        assert_eq!(gap(1), (true, 1));
    }

    #[test]
    fn a_late_report_doesnt_replace_a_newer_one() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::UNIX_EPOCH;
        let totals = Totals {
            counted: 0,
            read: 0,
            steady: true,
        };
        let read = || {
            let check = ready(store.begin_check(Kind::Full, now)).unwrap();
            ready(store.finish_check(check, now, &Outcome::Ok, Some(totals), Some(&[]))).unwrap();
            check
        };
        let current = || {
            ready(store.page(SignedDuration::ZERO, Timestamp::UNIX_EPOCH)).unwrap()["current"]
                .clone()
        };
        let (first, second) = (read(), read());
        ready(store.save_report(first, now)).unwrap();
        assert!(current().is_null());
        for check in [second, second, first] {
            ready(store.save_report(check, now)).unwrap();
            assert_eq!(current(), 1);
        }
        // The page can tell that the list is newer than the report.
        read();
        assert_eq!(current(), 0);
    }

    #[test]
    fn what_the_independent_check_misses_is_a_doubt() {
        let store = Store::in_memory().unwrap();
        let at = |second| Timestamp::from_second(second).unwrap();
        let found = |second, missing| Comparison {
            at: at(second),
            missing,
            late: 2,
            unread: 0,
            names: vec![],
        };
        let doubt = || {
            let doubts = ready(status(&store, at(100))).unwrap().doubts;
            doubts
                .into_iter()
                .find(|doubt| doubt.contains("independent check"))
        };
        let status = || {
            let status = ready(status(&store, at(100))).unwrap();
            (status.comparison, doubt().is_some())
        };
        assert_eq!(status(), (None, false));
        for (sent, saved, doubt) in [
            (found(50, 0), found(50, 0), false),
            (found(60, 3), found(60, 3), true),
            // The record that showed it was removed.
            (found(55, 0), found(55, 0), false),
            // Its clock is a little ahead.
            (found(400, 0), found(100, 0), false),
        ] {
            ready(store.compared(sent, at(100))).unwrap();
            assert_eq!(status(), (Some(saved), doubt));
        }
        ready(store.compared(found(401, 1), at(100))).unwrap_err();
        assert_eq!(status(), (Some(found(100, 0)), false));
        assert!(!found(0, 0).is_overdue(at(12 * 3600)));

        let named = |missing, names: &[&str]| {
            let names = names.iter().map(|name| name.to_string()).collect();
            let sent = Comparison {
                names,
                ..found(70, missing)
            };
            ready(store.compared(sent, at(100))).unwrap();
            doubt().unwrap()
        };
        let start = "The independent check found something that isn't saved";
        assert_eq!(named(1, &[]), format!("{start}."));
        let (a, b) = ("example/widget#7", "example/gadget#8");
        assert_eq!(named(1, &[a]), format!("{start}: {a}."));
        assert_eq!(named(5, &[a, b]), format!("{start}: {a}; {b}; and 3 more."));
        let long = "x".repeat(999);
        let doubt = named(30, &[long.as_str(); 30]);
        assert_eq!(doubt.matches(&"x".repeat(200)).count(), 20);
        assert!(doubt.ends_with("x; and 10 more."));
        assert!(doubt.len() < 20 * 203 + 100);
        assert!(found(0, 0).is_overdue(at(12 * 3600 + 1)));

        ready(store.forget_comparison()).unwrap();
        assert_eq!(status(), (None, false));
        ready(store.compared(found(80, 1), at(100))).unwrap();
        assert_eq!(status(), (Some(found(80, 1)), true));
    }

    #[test]
    fn a_late_list_doesnt_replace_a_newer_one() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::UNIX_EPOCH;
        let totals = Totals {
            counted: 1,
            read: 1,
            steady: true,
        };
        let begin = || ready(store.begin_check(Kind::Full, now)).unwrap();
        let (slow, fast) = (begin(), begin());
        for (check, thread) in [(fast, "new"), (slow, "old")] {
            let list = [(thread.to_string(), 1)];
            ready(store.finish_check(check, now, &Outcome::Ok, Some(totals), Some(&list))).unwrap();
            ready(store.save_report(check, now)).unwrap();
        }
        let sql = sql!("SELECT l.entries, r.check_id FROM lists l JOIN reports r");
        let rows = ready(store.db.batch(&[sql])).unwrap();
        assert_eq!(rows[0][0]["entries"], r#"[["new",1]]"#);
        assert_eq!(rows[0][0]["check_id"], fast);
    }

    #[test]
    fn two_can_create_the_tables_at_once() {
        use std::{cell::Cell, rc::Rc};
        /// Someone else creates the tables right after the first answer.
        struct Race(Rc<Memory>, Cell<bool>);
        impl Database for Race {
            fn batch<'a>(&'a self, statements: &'a [Statement]) -> Answer<'a> {
                let results = ready(self.0.batch(statements));
                if !self.1.replace(true) {
                    ready(Store::open(Box::new(Race(self.0.clone(), Cell::new(true))))).unwrap();
                }
                Box::pin(std::future::ready(results))
            }
        }
        let db = Rc::new(Memory::new(Default::default()).unwrap());
        ready(Store::open(Box::new(Race(db, Cell::new(false))))).unwrap();
    }

    #[test]
    fn an_entry_is_saved_exactly_as_it_was_sent() {
        let store = Store::in_memory().unwrap();
        let entry = r#"{"id":"1", "updated_at":"2027-01-04T09:00:12Z","big":12345678901234567890,
          "text":"\u00e9 é \"quoted\" \\ 🦀","z":1.0,"a":null}"#;
        let check = ready(store.begin_check(Kind::Full, Timestamp::UNIX_EPOCH)).unwrap();
        let page =
            ready(store.save_page(check, &format!("[{entry}]"), Timestamp::UNIX_EPOCH)).unwrap();
        assert_eq!(page.new_arrivals, 1);
        let rows = ready(store.db.batch(&[sql!("SELECT payload FROM arrivals")])).unwrap();
        assert_eq!(rows[0][0]["payload"], entry);
    }

    #[test]
    fn a_renamed_repository_keeps_its_subjects() {
        let store = Store::in_memory().unwrap();
        let check = ready(store.begin_check(Kind::Full, Timestamp::UNIX_EPOCH)).unwrap();
        for (repo, private) in [("example/old", true), ("example/new", false)] {
            let body = format!(
                r#"[{{"id":"1","updated_at":"2027-01-04T09:00:12Z","subject":
                {{"type":"Issue","url":"https://api.github.com/repos/{repo}/issues/7"}},
                "repository":{{"id":5,"full_name":"{repo}","private":{private}}}}}]"#
            );
            ready(store.save_page(check, &body, Timestamp::UNIX_EPOCH)).unwrap();
        }
        let rows = ready(store.db.batch(&[sql!(
            "SELECT s.repo, s.private, s.ref FROM subjects s JOIN threads t ON t.subject_id = s.id"
        )]))
        .unwrap();
        assert_eq!(
            serde_json::to_value(&rows[0]).unwrap(),
            serde_json::json!([{"repo": "example/new", "private": 0, "ref": "7"}])
        );
    }

    #[test]
    fn the_independent_check_gets_no_text() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::UNIX_EPOCH;
        assert_eq!(ready(store.saved(0)).unwrap().since, None);
        // It counts from the first check, even if that one never finished.
        ready(store.begin_check(Kind::Full, Timestamp::from_second(-60).unwrap())).unwrap();
        let check = ready(store.begin_check(Kind::Full, now)).unwrap();
        assert_eq!(ready(store.saved(0)).unwrap().since, Some(-60));
        let body = r#"[{"id":"a","updated_at":"1970-01-01T00:00:12Z","reason":"mention",
            "repository":{"id":5,"full_name":"example/widget","private":true},
            "subject":{"type":"Issue","title":"Secret",
              "url":"https://api.github.com/repos/example/widget/issues/7"}},
            {"id":"b","updated_at":"1970-01-01T00:00:13Z"}]"#;
        ready(store.save_page(check, body, now)).unwrap();
        let saved = |after| serde_json::json!(ready(store.saved(after)).unwrap().updates);
        let [first, second] = [
            serde_json::json!({"id": 1, "thread_key": "a", "updated_at": 12, "saved_at": 0,
                "repo_id": 5, "type": "Issue", "ref": "7"}),
            serde_json::json!({"id": 2, "thread_key": "b", "updated_at": 13, "saved_at": 0,
                "repo_id": null, "type": null, "ref": null}),
        ];
        assert_eq!(saved(0), serde_json::json!([first, second]));
        assert_eq!(saved(1), serde_json::json!([second]));
        assert_eq!(saved(2), serde_json::json!([]));
    }

    #[test]
    fn a_listed_thread_that_is_not_saved_is_counted() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::UNIX_EPOCH;
        let check = ready(store.begin_check(Kind::Full, now)).unwrap();
        let body = r#"[{"id":"1","updated_at":"2027-01-04T09:00:12Z"}]"#;
        let mut list = ready(store.save_page(check, body, now)).unwrap().entries;
        let mut finish = |id: &str| {
            list.push((id.into(), 0));
            ready(store.finish_check(check, now, &Outcome::Ok, None, Some(&list))).unwrap()
        };
        assert_eq!((finish("1"), finish("2")), (0, 1));
    }
}
