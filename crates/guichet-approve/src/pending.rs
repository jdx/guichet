//! The go-aheads for "merge it when it's done" that aren't over yet.
//!
//! One file for each pull request, so that a damaged one doesn't hide the others. What
//! happened stays in the log.

use crate::files;
use guichet_approval::done::GoAhead;
use jdx_err::{Result, WrapErr};
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const DIR: &str = "when-done";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub repository: String,
    pub number: u64,
    pub go: GoAhead,
    /// The name of the passkey, and its credential id.
    pub passkey: String,
    pub passkey_id: String,
    pub confirmation: String,
    /// Why the owner has to look again. If there is anything in here, it is over, even
    /// if the reason is gone.
    #[serde(default)]
    pub asks: Vec<String>,
    /// The commit that has a mark because of this, or may have one. If GitHub doesn't
    /// merge it soon, the mark has to be taken back.
    #[serde(default)]
    pub marked: Option<String>,
    /// GitHub took the mark back, but it isn't known whether it had merged before that.
    #[serde(default)]
    pub taken_back: bool,
    /// It was withdrawn or replaced, and only the mark is left to take back.
    #[serde(default)]
    pub over: bool,
}

fn path(dir: &Path, repository: &str, number: u64) -> PathBuf {
    // The names of repositories have no `+`.
    let name = format!("{}+{number}.json", repository.replace('/', "+"));
    dir.join(DIR).join(name)
}

/// All of them, and why some can't be read.
pub fn all(dir: &Path) -> Result<Vec<Result<Pending>>> {
    let dir = dir.join(DIR);
    let list = match std::fs::read_dir(&dir) {
        Ok(list) => list,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).wrap_err_with(|| format!("could not read {}", dir.display())),
    };
    let mut all = Vec::new();
    for entry in list {
        let path = entry?.path();
        if path.extension().is_some_and(|end| end == "json") {
            all.push(read(&path).transpose());
        }
    }
    // One can be gone by now.
    Ok(all.into_iter().flatten().collect())
}

pub fn get(dir: &Path, repository: &str, number: u64) -> Result<Option<Pending>> {
    let path = path(dir, repository, number);
    read(&path)
}

/// Replaces an earlier one for the same pull request.
pub fn save(dir: &Path, pending: &Pending) -> Result<()> {
    let path = path(dir, &pending.repository, pending.number);
    let make = || match std::fs::create_dir(dir.join(DIR)) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    };
    // A crash may not take the directory either, because a mark can depend on it. An
    // earlier try may have ended before that, so it is done each time.
    (make().and_then(|()| files::sync_dir(&dir.join(DIR))))
        .wrap_err_with(|| format!("could not make {}", dir.join(DIR).display()))?;
    files::replace(&path, &serde_json::to_vec(pending)?)
}

pub fn remove(dir: &Path, repository: &str, number: u64) -> Result<()> {
    files::remove(&path(dir, repository, number))
}

fn read(path: &Path) -> Result<Option<Pending>> {
    let read = || match std::fs::read(path) {
        Ok(text) => Ok(Some(serde_json::from_slice(&text)?)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    };
    let read: Result<_> = read();
    read.wrap_err_with(|| format!("could not read {}", path.display()))
}
