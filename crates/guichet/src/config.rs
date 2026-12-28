//! Where guichet's Worker is, and the token for it.

use eyre::{Result, WrapErr, bail};
use serde::Deserialize;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

pub struct Config {
    pub url: String,
    pub token: String,
    token_file: File,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    url: String,
}

impl Config {
    /// Read `config.toml` and `token` from `$GUICHET_CONFIG_DIR`, or from
    /// `guichet` in the user's configuration directory.
    pub fn load() -> Result<Self> {
        Self::load_from(&dir()?)
    }

    fn load_from(dir: &Path) -> Result<Self> {
        let path = dir.join("config.toml");
        let settings = std::fs::read_to_string(&path)
            .wrap_err_with(|| format!("could not read {}", path.display()))?;
        let Settings { url } = toml::from_str(&settings)
            .wrap_err_with(|| format!("{} is not valid", path.display()))?;

        let path = dir.join("token");
        let mut token_file =
            File::open(&path).wrap_err_with(|| format!("could not read {}", path.display()))?;
        require_private(&token_file, &path)?;
        let mut token = String::new();
        token_file.read_to_string(&mut token)?;
        let token = token.trim().to_string();
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
            bail!("{} doesn't hold a token", path.display());
        }
        Ok(Self {
            url,
            token,
            token_file,
        })
    }

    /// Fails if another process on this computer holds the lock. It is released
    /// when the result is dropped.
    pub fn lock(&self) -> Result<File> {
        let file = self.token_file.try_clone()?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => bail!("guichet catch is already running"),
            Err(std::fs::TryLockError::Error(err)) => Err(err.into()),
        }
    }
}

fn dir() -> Result<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    if let Some(dir) = var("GUICHET_CONFIG_DIR") {
        Ok(dir.into())
    } else if let Some(dir) = var("XDG_CONFIG_HOME") {
        Ok(PathBuf::from(dir).join("guichet"))
    } else if let Some(home) = std::env::home_dir() {
        Ok(home.join(".config/guichet"))
    } else {
        bail!("there is no home directory; set GUICHET_CONFIG_DIR");
    }
}

/// The token opens everything guichet has saved.
#[cfg(unix)]
fn require_private(file: &File, path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if file.metadata()?.permissions().mode() & 0o077 != 0 {
        bail!(
            "other users can read {}. Run: chmod 600 {}",
            path.display(),
            path.display()
        );
    }
    Ok(())
}

#[cfg(not(unix))]
fn require_private(_: &File, path: &Path) -> Result<()> {
    bail!(
        "guichet can't yet check that {} is private on this system",
        path.display()
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_token_has_to_be_private_and_only_one_catcher_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::write(dir.join("config.toml"), "url = 'https://guichet.example'").unwrap();
        std::fs::write(dir.join("token"), "secret\n").unwrap();
        let mode = |mode| {
            std::fs::set_permissions(dir.join("token"), PermissionsExt::from_mode(mode)).unwrap()
        };
        mode(0o644);
        let error = Config::load_from(dir).err().unwrap().to_string();
        assert!(error.contains("chmod 600"), "{error}");

        mode(0o600);
        let config = Config::load_from(dir).unwrap();
        assert_eq!(config.url, "https://guichet.example");
        assert_eq!(config.token, "secret");
        let lock = config.lock().unwrap();
        let other = Config::load_from(dir).unwrap();
        assert!(other.lock().is_err());
        drop((lock, config));
        other.lock().unwrap();
    }
}
