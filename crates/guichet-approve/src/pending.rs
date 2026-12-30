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
}

fn path(dir: &Path, repository: &str, number: u64) -> PathBuf {
    // The names of repositories have no `+`.
    let name = format!("{}+{number}.json", repository.replace('/', "+"));
    dir.join(DIR).join(name)
}

pub fn get(dir: &Path, repository: &str, number: u64) -> Result<Option<Pending>> {
    let path = path(dir, repository, number);
    let read = || match std::fs::read(&path) {
        Ok(text) => Ok(Some(serde_json::from_slice(&text)?)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    };
    let read: Result<_> = read();
    read.wrap_err_with(|| format!("could not read {}", path.display()))
}

/// Replaces an earlier one for the same pull request.
pub fn save(dir: &Path, pending: &Pending) -> Result<()> {
    let path = path(dir, &pending.repository, pending.number);
    let make = || match std::fs::create_dir(dir.join(DIR)) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    };
    make().wrap_err_with(|| format!("could not make {}", dir.join(DIR).display()))?;
    files::replace(&path, &serde_json::to_vec(pending)?)
}

pub fn remove(dir: &Path, repository: &str, number: u64) -> Result<()> {
    let path = path(dir, repository, number);
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            Err(e).wrap_err_with(|| format!("could not remove {}", path.display()))
        }
        _ => Ok(()),
    }
}
