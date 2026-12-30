//! Files that only this program's account may read.

use jdx_err::{Result, WrapErr, bail};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// Refuse a file or directory that other users can open.
pub fn require_private(path: &Path) -> Result<()> {
    let metadata =
        std::fs::metadata(path).wrap_err_with(|| format!("could not read {}", path.display()))?;
    if metadata.permissions().mode() & 0o077 != 0 {
        bail!(
            "other users can open {}. Run: chmod go= {}",
            path.display(),
            path.display()
        );
    }
    Ok(())
}

/// Replace a file at once, so that a crash leaves the old or the new one.
pub fn replace(path: &Path, content: &[u8]) -> Result<()> {
    let new = path.with_extension("new");
    let write = || -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&new)?;
        file.write_all(content)?;
        file.sync_all()?;
        std::fs::rename(&new, path)?;
        sync_dir(path)
    };
    write().wrap_err_with(|| format!("could not write {}", path.display()))
}

/// Remove a file, so that a crash doesn't bring it back. It may be gone already.
pub fn remove(path: &Path) -> Result<()> {
    let found = |result: std::io::Result<()>| match result {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    };
    // Also if it is gone, because an earlier try may have ended in between.
    let remove = || found(std::fs::remove_file(path)).and_then(|()| found(sync_dir(path)));
    remove().wrap_err_with(|| format!("could not remove {}", path.display()))
}

/// Make sure that a new or removed name of a file stays like that after a crash.
pub fn sync_dir(path: &Path) -> std::io::Result<()> {
    match path.parent() {
        Some(dir) => File::open(dir)?.sync_all(),
        None => Ok(()),
    }
}

/// Hold a lock while changing files that a command and the server share.
pub fn lock(dir: &Path) -> Result<File> {
    let path = dir.join("lock");
    let open = || -> std::io::Result<File> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)?;
        file.lock()?;
        Ok(file)
    };
    open().wrap_err_with(|| format!("could not lock {}", path.display()))
}
