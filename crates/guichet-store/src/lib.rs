//! The permanent record: what arrived, and when guichet looked.

mod status;

use eyre::{Result, WrapErr, bail};
use guichet_core::{Kind, Outcome, Totals};
use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub use status::status;

/// The `source` of GitHub notifications in `arrivals` and `threads`.
const GITHUB: &str = "github";

/// Times are seconds since 1970, in UTC.
const SCHEMA: &str = "
CREATE TABLE subjects (
  id      INTEGER PRIMARY KEY,
  repo_id INTEGER NOT NULL,
  repo    TEXT NOT NULL,
  private INTEGER NOT NULL,
  type    TEXT NOT NULL,
  ref     TEXT NOT NULL,
  UNIQUE (repo_id, type, ref)
) STRICT;

CREATE TABLE threads (
  id             INTEGER PRIMARY KEY,
  source         TEXT NOT NULL,
  key            TEXT NOT NULL,
  subject_id     INTEGER REFERENCES subjects (id),
  first_saved_at INTEGER NOT NULL,
  listed_by      INTEGER REFERENCES checks (id),
  listed_as      INTEGER,
  listed_time    INTEGER,
  UNIQUE (source, key)
) STRICT;

CREATE TABLE arrivals (
  id         INTEGER PRIMARY KEY,
  source     TEXT NOT NULL,
  thread_key TEXT NOT NULL,
  updated_at INTEGER NOT NULL,
  reason     TEXT NOT NULL,
  latest_url TEXT NOT NULL,
  saved_at   INTEGER NOT NULL,
  check_id   INTEGER REFERENCES checks (id),
  payload    TEXT NOT NULL,
  outcome    TEXT,
  UNIQUE (source, thread_key, updated_at, reason, latest_url)
) STRICT;

CREATE TABLE checks (
  id           INTEGER PRIMARY KEY,
  kind         TEXT NOT NULL,
  started_at   INTEGER NOT NULL,
  finished_at  INTEGER,
  result       TEXT NOT NULL DEFAULT 'running',
  new_arrivals INTEGER NOT NULL DEFAULT 0,
  read         INTEGER,
  counted      INTEGER,
  overlaps     INTEGER,
  removed      INTEGER,
  error        TEXT
) STRICT;
CREATE INDEX checks_by_result ON checks (result, finished_at);

CREATE TABLE pages (
  page    INTEGER PRIMARY KEY,
  etag    TEXT NOT NULL,
  entries TEXT NOT NULL
) STRICT;
";
const SCHEMA_VERSION: i64 = 1;

/// Indexes can be added without a new version.
const INDEXES: &str = "
CREATE INDEX IF NOT EXISTS arrivals_by_check ON arrivals (check_id);
";

/// One entry of GitHub's list.
#[derive(Debug, Deserialize)]
struct Entry<'a> {
    id: String,
    updated_at: Timestamp,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    subject: Option<Subject>,
    #[serde(default)]
    repository: Option<Repository>,
    #[serde(skip)]
    raw: &'a str,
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
}

/// What a page held. This is enough to use the page again after a 304.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    /// The thread and the time of each entry.
    pub entries: Vec<(String, i64)>,
    pub new_arrivals: i64,
}

pub struct Store {
    db: Connection,
}

impl Store {
    /// Open the database in `dir`, and create both if needed. Nobody else can
    /// read them.
    pub fn open(dir: &Path) -> Result<Self> {
        make_private_dir(dir)?;
        refuse_git_repository(dir)?;
        let path = dir.join("guichet.db");
        make_private_file(&path)?;
        let db = Connection::open(&path)
            .wrap_err_with(|| format!("could not open {}", path.display()))?;
        Self::prepare(db)
    }

    /// A database that is gone when it is closed, for tests.
    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(mut db: Connection) -> Result<Self> {
        db.busy_timeout(std::time::Duration::from_secs(10))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        match version {
            0 => {
                tx.execute_batch(SCHEMA)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            SCHEMA_VERSION => {}
            newer => bail!("the database has version {newer}, which this guichet can't read"),
        }
        tx.execute_batch(INDEXES)?;
        tx.commit()?;
        Ok(Self { db })
    }

    pub fn begin_check(&self, kind: Kind, now: Timestamp) -> Result<i64> {
        self.db.execute(
            "INSERT INTO checks (kind, started_at) VALUES (?1, ?2)",
            params![kind.name(), now.as_second()],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn finish_check(
        &self,
        check: i64,
        now: Timestamp,
        outcome: &Outcome,
        totals: Option<Totals>,
    ) -> Result<()> {
        let (result, error) = match outcome {
            Outcome::Ok => ("ok", None),
            Outcome::Uneven => ("uneven", None),
            Outcome::Failed(error) => ("failed", Some(error)),
        };
        self.db.execute(
            "UPDATE checks SET finished_at = ?2, result = ?3, error = ?4, read = ?5, counted = ?6,
               new_arrivals = (SELECT count(*) FROM arrivals WHERE check_id = ?1)
             WHERE id = ?1",
            params![
                check,
                now.as_second(),
                result,
                error,
                totals.map(|t| t.read),
                totals.map(|t| t.counted),
            ],
        )?;
        Ok(())
    }

    /// Save a page of the list, all of it or nothing.
    pub fn save_page(
        &mut self,
        check: i64,
        number: i64,
        etag: Option<&str>,
        body: &str,
        now: Timestamp,
    ) -> Result<Page> {
        let rows: Vec<&RawValue> =
            serde_json::from_str(body).wrap_err("GitHub's answer isn't a list")?;
        let tx = self.db.transaction()?;
        let mut page = Page::default();
        for row in rows {
            // An entry without an id or a time can't be saved, and skipping it
            // would hide a loss, so the whole check fails.
            let mut entry: Entry =
                serde_json::from_str(row.get()).wrap_err("GitHub sent an unreadable entry")?;
            entry.raw = row.get();
            page.new_arrivals += save_entry(&tx, check, &entry, now)?;
            page.entries.push((entry.id, entry.updated_at.as_second()));
        }
        match etag {
            Some(etag) => tx.execute(
                "INSERT OR REPLACE INTO pages (page, etag, entries) VALUES (?1, ?2, ?3)",
                params![number, etag, serde_json::to_string(&page.entries)?],
            )?,
            None => tx.execute("DELETE FROM pages WHERE page = ?1", [number])?,
        };
        tx.commit()?;
        Ok(page)
    }

    /// The `ETag` and contents of a page when it was last read.
    pub fn known_page(&self, number: i64) -> Result<Option<(String, Page)>> {
        let row: Option<(String, String)> = self
            .db
            .query_row(
                "SELECT etag, entries FROM pages WHERE page = ?1",
                [number],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        row.map(|(etag, entries)| {
            let entries = serde_json::from_str(&entries)?;
            let page = Page {
                entries,
                new_arrivals: 0,
            };
            Ok((etag, page))
        })
        .transpose()
    }

    /// Record which threads a complete full read found, in GitHub's order, and
    /// compare them with the one before: whether the list still reaches back
    /// that far, and how many threads were removed since.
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
    pub fn mark_listed(&mut self, check: i64, entries: &[(String, i64)]) -> Result<()> {
        let tx = self.db.transaction()?;
        let now: HashMap<&str, i64> = entries.iter().map(|(k, at)| (k.as_str(), *at)).collect();
        // Threads that arrived or changed since then were at the front, ahead of
        // everything the last full read found.
        let before: Vec<(String, i64, i64)> = tx
            .prepare(
                "SELECT key, iif(moved, -1, listed_as), coalesce(listed_time, -1)
                 FROM (SELECT t.*, last.id AS last_id, EXISTS (SELECT 1 FROM arrivals a
                         WHERE a.source = t.source AND a.thread_key = t.key
                           AND a.check_id > last.id) AS moved
                       FROM threads t, (SELECT max(listed_by) AS id FROM threads) last
                       WHERE t.source = ?1)
                 WHERE listed_by = last_id OR moved",
            )?
            .query_map([GITHUB], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        // A thread with a new time may have moved, so it says nothing about
        // where the list ends.
        let end = before
            .iter()
            .filter(|(key, _, time)| now.get(key.as_str()) == Some(time))
            .map(|(_, position, _)| *position)
            .max();
        let removed = before
            .iter()
            .filter(|(key, position, _)| {
                !now.contains_key(key.as_str()) && end.is_none_or(|end| *position < end)
            })
            .count();
        let known: HashSet<(&str, i64)> =
            before.iter().map(|(k, _, at)| (k.as_str(), *at)).collect();
        let tail = &entries[entries.len().saturating_sub(50)..];
        let unchanged = tail
            .iter()
            .filter(|(key, at)| known.contains(&(key.as_str(), *at)))
            .count();
        let overlaps = unchanged > 0 && unchanged * 2 >= tail.len();
        {
            let mut stmt = tx.prepare(
                "UPDATE threads SET listed_by = ?1, listed_as = ?2, listed_time = ?3
                 WHERE source = ?4 AND key = ?5",
            )?;
            for (position, (key, at)) in entries.iter().enumerate() {
                stmt.execute(params![check, position as i64, at, GITHUB, key])?;
            }
        }
        tx.execute(
            "UPDATE checks SET removed = ?2, overlaps = ?3 WHERE id = ?1",
            params![check, removed as i64, overlaps],
        )?;
        tx.commit()?;
        Ok(())
    }
}

fn save_entry(tx: &Transaction, check: i64, entry: &Entry, now: Timestamp) -> Result<i64> {
    let subject = match subject_of(entry) {
        Some((repo, kind, reference)) => {
            // A repository keeps its id when it is renamed.
            let id: i64 = tx.query_row(
                "INSERT INTO subjects (repo_id, repo, private, type, ref) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (repo_id, type, ref)
                 DO UPDATE SET repo = excluded.repo, private = excluded.private
                 RETURNING id",
                params![repo.id, repo.full_name, repo.private, kind, reference],
                |r| r.get(0),
            )?;
            Some(id)
        }
        None => None,
    };
    tx.execute(
        "INSERT INTO threads (source, key, subject_id, first_saved_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (source, key)
         DO UPDATE SET subject_id = coalesce(excluded.subject_id, subject_id)",
        params![GITHUB, entry.id, subject, now.as_second()],
    )?;
    let latest = entry
        .subject
        .as_ref()
        .and_then(|s| s.latest_comment_url.as_deref());
    let new = tx.execute(
        "INSERT INTO arrivals
           (source, thread_key, updated_at, reason, latest_url, saved_at, check_id, payload)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT DO NOTHING",
        params![
            GITHUB,
            entry.id,
            entry.updated_at.as_second(),
            entry.reason.as_deref().unwrap_or_default(),
            latest.unwrap_or_default(),
            now.as_second(),
            check,
            entry.raw,
        ],
    )?;
    Ok(new as i64)
}

/// The repository, type and number an entry is about. `None` if GitHub doesn't
/// say, or if guichet doesn't know the type.
fn subject_of<'a>(entry: &'a Entry) -> Option<(&'a Repository, &'a str, &'a str)> {
    let subject = entry.subject.as_ref()?;
    let kind = subject.kind.as_deref()?;
    if !matches!(
        kind,
        "Issue" | "PullRequest" | "Discussion" | "Release" | "Commit"
    ) {
        return None;
    }
    let reference = subject.url.as_deref()?.rsplit('/').next()?;
    (!reference.is_empty()).then_some((entry.repository.as_ref()?, kind, reference))
}

/// Where the database is: `$GUICHET_STATE_DIR`, or `guichet` in the user's
/// state directory.
pub fn state_dir() -> Result<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    let dir = if let Some(dir) = var("GUICHET_STATE_DIR") {
        PathBuf::from(dir)
    } else if let Some(dir) = var("XDG_STATE_HOME") {
        PathBuf::from(dir).join("guichet")
    } else if let Some(home) = std::env::home_dir() {
        home.join(".local/state/guichet")
    } else {
        bail!("there is no home directory; set GUICHET_STATE_DIR");
    };
    std::path::absolute(&dir).wrap_err("GUICHET_STATE_DIR isn't usable")
}

/// Notifications can come from private repositories, and a file in a Git
/// repository is one careless commit away from being published.
fn refuse_git_repository(dir: &Path) -> Result<()> {
    let real = dir.canonicalize()?;
    for parent in real.ancestors() {
        if parent.join(".git").exists() {
            bail!(
                "{} is inside the Git repository {}. Notifications can be private, so set \
                 GUICHET_STATE_DIR to a directory outside any repository",
                dir.display(),
                parent.display()
            );
        }
    }
    Ok(())
}

#[cfg(unix)]
fn make_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    if !dir.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .wrap_err_with(|| format!("could not create {}", dir.display()))?;
    }
    let mode = std::fs::metadata(dir)?.permissions().mode();
    if mode & 0o077 != 0 {
        bail!(
            "other users can open {}. Run: chmod 700 {}",
            dir.display(),
            dir.display()
        );
    }
    Ok(())
}

#[cfg(unix)]
fn make_private_file(path: &Path) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .wrap_err_with(|| format!("could not create {}", path.display()))?;
    Ok(())
}

#[cfg(not(unix))]
fn make_private_dir(dir: &Path) -> Result<()> {
    bail!(
        "guichet can't yet keep {} private on this system",
        dir.display()
    )
}

#[cfg(not(unix))]
fn make_private_file(_: &Path) -> Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn only_the_user_can_read_the_database() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("a/guichet");
        let store = Store::open(&dir).unwrap();
        drop(store);
        let mode = |p: &std::path::Path| p.metadata().unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join("guichet.db")), 0o600);
        Store::open(&dir).unwrap();

        std::fs::set_permissions(&dir, PermissionsExt::from_mode(0o755)).unwrap();
        let error = Store::open(&dir).err().unwrap().to_string();
        assert!(error.contains("chmod 700"), "{error}");
    }

    #[test]
    fn a_git_repository_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join(".git")).unwrap();
        let error = Store::open(&tmp.path().join("state")).err().unwrap();
        assert!(error.to_string().contains("inside the Git repository"));
    }

    #[test]
    fn a_newer_database_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("state");
        let store = Store::open(&dir).unwrap();
        store.db.pragma_update(None, "user_version", 99).unwrap();
        drop(store);
        assert!(Store::open(&dir).is_err());
    }
}
