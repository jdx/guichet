//! The log of what was approved. It is only ever added to.
//!
//! One JSON object per line in `approvals.jsonl`. Nothing in here is secret,
//! but private repositories are named in it.

use jdx_err::{Result, WrapErr};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub const FILE: &str = "approvals.jsonl";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Event {
    /// Written before anything is sent to GitHub.
    Approving,
    Approved,
    Withdrawing,
    Withdrawn,
    /// Nothing was changed on GitHub.
    Refused,
    /// GitHub may or may not have taken it.
    Unconfirmed,
    /// The owner said "merge it when it's done". That marks nothing by itself.
    GoAhead,
    /// A go-ahead doesn't cover the pull request anymore. The detail says why.
    Asked,
    /// A go-ahead is over, because the pull request was closed or merged without it.
    Ended,
    /// GitHub merged it because of a go-ahead. The detail is what came too late to stop it.
    Merged,
    PasskeyAdded,
    PasskeyRemoved,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub at: Timestamp,
    pub event: Event,
    /// The name of the passkey, and its credential id.
    pub passkey: String,
    pub passkey_id: String,
    /// The same for everything that one confirmation covered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The pull requests that this one is on top of. Its commit contains theirs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_run: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Add an entry and wait until it is on the disk.
///
/// The caller holds the lock of [`crate::files::lock`].
pub fn append(dir: &Path, entry: &Entry) -> Result<()> {
    let path = dir.join(FILE);
    let write = || -> Result<()> {
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&path)?;
        let mut line = Vec::new();
        if file.metadata()?.len() > 0 {
            // A crash can leave half a line. Keep it apart from this one.
            let mut last = [0];
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
            if last != *b"\n" {
                line.push(b'\n');
            }
        }
        serde_json::to_writer(&mut line, entry)?;
        line.push(b'\n');
        file.write_all(&line)?;
        file.sync_all()?;
        Ok(())
    };
    write().wrap_err_with(|| format!("could not write {}", path.display()))
}

/// Every line, and `Err` with the text of those that can't be read.
pub fn read(dir: &Path) -> Result<Vec<Result<Entry, String>>> {
    let path = dir.join(FILE);
    let text = match std::fs::read(&path) {
        Ok(text) => String::from_utf8_lossy(&text).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(e).wrap_err_with(|| format!("could not read {}", path.display()));
        }
    };
    Ok(text
        .lines()
        .map(|line| serde_json::from_str(line).map_err(|_| line.to_string()))
        .collect())
}

/// Why the go-ahead that was given with `confirmation` is over, even if its file couldn't
/// be changed: the owner approved or withdrew anything of this pull request after it, or
/// has to look at it. One that isn't in the log doesn't count either.
pub fn over(
    dir: &Path,
    repository: &str,
    number: u64,
    confirmation: &str,
) -> Result<Option<String>> {
    let mut given = false;
    let mut reasons: Vec<String> = Vec::new();
    for entry in read(dir)?.into_iter().flatten() {
        if entry.repository.as_deref() != Some(repository) || entry.number != Some(number) {
            continue;
        }
        let own = entry.confirmation.as_deref() == Some(confirmation);
        let reason = match entry.event {
            Event::GoAhead if own => {
                given = true;
                // What came before it doesn't matter.
                reasons.clear();
                continue;
            }
            Event::Asked if own => entry.detail.unwrap_or("you had to look at it".into()),
            Event::Approved | Event::Unconfirmed | Event::Withdrawing if !own => {
                "you approved or withdrew it after the go-ahead".into()
            }
            _ => continue,
        };
        if !reasons.contains(&reason) {
            reasons.push(reason);
        }
    }
    if !given {
        return Ok(Some("the log doesn't have it".into()));
    }
    Ok((!reasons.is_empty()).then(|| reasons.join(", ")))
}

/// The commits of each pull request that have an approval, or may have one.
///
/// An approval stays on its commit when a newer one arrives, and counts again if
/// the commit comes back.
///
/// The entries of one commit are in the order in which GitHub got the marks,
/// because only one confirmation is carried out at a time.
pub fn approved(dir: &Path) -> Result<HashMap<(String, u64), BTreeSet<String>>> {
    #[derive(Default)]
    struct State {
        marked: bool,
        /// Confirmations that started to approve, without a result so far.
        open: BTreeSet<Option<String>>,
        /// Those that started to withdraw. An unclear answer to that doesn't approve.
        closing: BTreeSet<Option<String>>,
    }
    let mut commits: BTreeMap<(String, u64, String), State> = BTreeMap::new();
    for entry in read(dir)?.into_iter().flatten() {
        let (Some(repository), Some(number), Some(commit)) =
            (entry.repository, entry.number, entry.commit)
        else {
            continue;
        };
        let state = commits.entry((repository, number, commit)).or_default();
        match entry.event {
            Event::Approving => {
                state.open.insert(entry.confirmation);
            }
            Event::Withdrawing => {
                state.closing.insert(entry.confirmation);
            }
            Event::Unconfirmed if state.closing.contains(&entry.confirmation) => {}
            Event::Approved | Event::Unconfirmed => {
                state.marked = true;
                state.open.remove(&entry.confirmation);
            }
            // Says nothing about what other confirmations did.
            Event::Refused => {
                state.open.remove(&entry.confirmation);
            }
            Event::Withdrawn => *state = State::default(),
            Event::GoAhead | Event::Asked | Event::Ended | Event::Merged => {}
            Event::PasskeyAdded | Event::PasskeyRemoved => {}
        }
    }
    let mut approved: HashMap<_, BTreeSet<_>> = HashMap::new();
    for ((repository, number, commit), state) in commits {
        if state.marked || !state.open.is_empty() {
            approved
                .entry((repository, number))
                .or_default()
                .insert(commit);
        }
    }
    Ok(approved)
}

/// The commits that were approved while they were on top of `number`, by pull
/// request, and still have an approval. It counts for the changes of `number` too.
pub fn on_top(
    dir: &Path,
    repository: &str,
    number: u64,
) -> Result<BTreeMap<u64, BTreeSet<String>>> {
    let approved = approved(dir)?;
    let mut found: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for entry in read(dir)?.into_iter().flatten() {
        let (Some(upper), Some(commit)) = (entry.number, entry.commit) else {
            continue;
        };
        if entry.repository.as_deref() == Some(repository)
            && entry.on.contains(&number)
            && (approved.get(&(repository.to_string(), upper))).is_some_and(|c| c.contains(&commit))
        {
            found.entry(upper).or_default().insert(commit);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_which_commits_are_approved() {
        use Event::*;
        // The number says which confirmation an entry belongs to.
        for (events, expected) in [
            (vec![], false),
            (vec![(1, Approving), (1, Approved)], true),
            (vec![(1, Approving), (1, Refused)], false),
            (vec![(1, Approving), (1, Unconfirmed)], true),
            // The program was stopped before it got an answer.
            (vec![(1, Approving)], true),
            (vec![(1, GoAhead)], false),
            (vec![(1, Approving), (2, Withdrawing), (2, Refused)], true),
            (vec![(1, Approving), (2, Approving), (2, Refused)], true),
            (
                vec![(1, Approving), (2, Withdrawing), (2, Withdrawn)],
                false,
            ),
            (vec![(1, Approved), (2, Withdrawing), (2, Withdrawn)], false),
            (vec![(1, Approved), (2, Withdrawing)], true),
            (vec![(1, Approved), (2, Withdrawing), (2, Refused)], true),
            (
                vec![(1, Approved), (2, Withdrawing), (2, Unconfirmed)],
                true,
            ),
            (vec![(1, Withdrawing), (1, Unconfirmed)], false),
            (vec![(1, Approved), (2, Approving), (2, Refused)], true),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            for (confirmation, event) in &events {
                let entry = Entry {
                    commit: Some("abc".into()),
                    confirmation: Some(confirmation.to_string()),
                    ..entry(*event)
                };
                append(tmp.path(), &entry).unwrap();
            }
            let approved = approved(tmp.path()).unwrap();
            let found = approved.contains_key(&("example/widget".to_string(), 7));
            assert_eq!(found, expected, "{events:?}");
        }
    }

    fn entry(event: Event) -> Entry {
        Entry {
            at: Timestamp::UNIX_EPOCH,
            event,
            passkey: "phone".into(),
            passkey_id: "id".into(),
            confirmation: None,
            repository: Some("example/widget".into()),
            number: Some(7),
            commit: None,
            on: Vec::new(),
            check_run: None,
            detail: None,
        }
    }

    #[test]
    fn keeps_half_a_line_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let entry = entry(Event::Approved);
        append(tmp.path(), &entry).unwrap();
        let path = tmp.path().join(FILE);
        let mut text = std::fs::read(&path).unwrap();
        text.extend(b"{\"at\":");
        std::fs::write(&path, &text).unwrap();
        append(tmp.path(), &entry).unwrap();
        let lines = read(tmp.path()).unwrap();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].as_ref().unwrap().event, Event::Approved);
        assert_eq!(lines[1].as_ref().unwrap_err(), "{\"at\":");
        assert_eq!(lines[2].as_ref().unwrap().number, Some(7));
    }
}
