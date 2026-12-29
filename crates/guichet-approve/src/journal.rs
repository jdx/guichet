//! The log of what was approved. It is only ever added to.
//!
//! One JSON object per line in `approvals.jsonl`. Nothing in here is secret,
//! but private repositories are named in it.

use eyre::{Result, WrapErr};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_half_a_line_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let entry = Entry {
            at: Timestamp::UNIX_EPOCH,
            event: Event::Approved,
            passkey: "phone".into(),
            passkey_id: "id".into(),
            confirmation: None,
            repository: Some("example/widget".into()),
            number: Some(7),
            commit: None,
            check_run: None,
            detail: None,
        };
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
