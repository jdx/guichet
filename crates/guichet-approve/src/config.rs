//! What the program needs to know, from `config.toml` in its directory.

use crate::files::require_private;
use guichet_approval::done::Rules;
use guichet_approval::page::Site;
use jdx_err::{Result, WrapErr, bail, ensure};
use jiff::SignedDuration;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use url::{Host, Url};

/// Not in a home directory, because accounts for services have none on macOS.
const DIR: &str = "/var/guichet-approve";
pub const KEY_FILE: &str = "app-key.pem";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The directory that everything below was read from.
    #[serde(skip)]
    pub dir: PathBuf,
    /// The address of the page. Passkeys belong to its host name.
    pub url: Url,
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    pub app_id: u64,
    /// The only repositories it reads or marks, as `owner/name`.
    pub repositories: Vec<String>,
    #[serde(default = "default_check_name")]
    pub check_name: String,
    /// The address of guichet's own page, to go back to. It is only a link.
    pub guichet: Option<Url>,
    /// Where a go-ahead can be given for "merge it when it's done".
    pub when_done: Option<WhenDone>,
    /// Only tests use another one.
    #[serde(skip, default = "default_api")]
    pub api: String,
}

/// The rules of [`guichet_approval::done`].
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhenDone {
    /// The login of the owner, which their agents use too.
    pub owner: String,
    #[serde(default = "default_lasts")]
    lasts_hours: u16,
    #[serde(default = "default_patience")]
    patience_hours: u16,
    repositories: BTreeMap<String, Done>,
}

/// `ci` and `reviewers` can be empty, but not left out: nothing would be waited for.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Done {
    ci: Vec<String>,
    reviewers: Vec<String>,
    #[serde(default)]
    quiet_bots: Vec<String>,
    #[serde(default)]
    careful: Vec<String>,
}

fn default_lasts() -> u16 {
    72
}

fn default_patience() -> u16 {
    2
}

fn default_listen() -> SocketAddr {
    ([127, 0, 0, 1], 8765).into()
}

fn default_check_name() -> String {
    "owner-approval".into()
}

fn default_api() -> String {
    "https://api.github.com".into()
}

impl Config {
    /// Read it from `$GUICHET_APPROVE_DIR`, or from [`DIR`].
    pub fn load() -> Result<Self> {
        let dir = std::env::var_os("GUICHET_APPROVE_DIR").filter(|dir| !dir.is_empty());
        Self::load_from(Path::new(&dir.unwrap_or(DIR.into())))
    }

    pub fn load_from(dir: &Path) -> Result<Self> {
        let path = dir.join("config.toml");
        let text = std::fs::read_to_string(&path)
            .wrap_err_with(|| format!("could not read {}", path.display()))?;
        require_private(dir)?;
        let mut config: Self =
            toml::from_str(&text).wrap_err_with(|| format!("{} is not valid", path.display()))?;
        config.dir = dir.to_path_buf();
        config
            .validate()
            .wrap_err_with(|| format!("{} is not valid", path.display()))?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        let Some(Host::Domain(host)) = self.url.host() else {
            bail!("url needs a host name, because passkeys belong to one");
        };
        ensure!(
            self.url.scheme() == "https" || (self.url.scheme() == "http" && host == "localhost"),
            "url has to start with https://"
        );
        ensure!(
            self.url.path() == "/"
                && self.url.query().is_none()
                && self.url.fragment().is_none()
                && self.url.username().is_empty()
                && self.url.password().is_none(),
            "url can only have a host name and a port"
        );
        ensure!(
            self.guichet
                .as_ref()
                .is_none_or(|url| url.scheme() == "https"),
            "guichet has to start with https://"
        );
        ensure!(
            self.listen.ip().is_loopback(),
            "listen has to be a loopback address. Put something that serves HTTPS in front of it"
        );
        ensure!(!self.repositories.is_empty(), "repositories is empty");
        for repository in &self.repositories {
            ensure!(
                is_repository(repository),
                "{repository:?} isn't a repository like owner/name"
            );
        }
        ensure!(
            !self.check_name.trim().is_empty(),
            "check_name can't be empty"
        );
        if let Some(when_done) = &self.when_done {
            ensure!(!when_done.owner.is_empty(), "when_done.owner is empty");
            ensure!(
                (1..=24 * 30).contains(&when_done.lasts_hours)
                    && (1..=when_done.lasts_hours).contains(&when_done.patience_hours),
                "lasts_hours can be up to 720, and patience_hours can't be longer than that"
            );
            for (name, done) in &when_done.repositories {
                ensure!(
                    self.repositories.contains(name),
                    "when_done has {name:?}, which isn't in repositories"
                );
                for check in &done.ci {
                    ensure!(
                        check
                            .split_once(':')
                            .is_some_and(|(app, name)| !app.is_empty() && !name.is_empty()),
                        "{check:?} isn't a check like github-actions:final"
                    );
                }
            }
        }
        Ok(())
    }

    /// The origin that browsers send, such as `https://approve.example`.
    pub fn origin(&self) -> String {
        self.url.origin().ascii_serialization()
    }

    /// What the pages say about this program.
    pub fn site(&self) -> Site {
        Site {
            guichet: self.guichet.clone(),
            repositories: self.repositories.clone(),
        }
    }

    /// The name of a repository as it is configured, if it is.
    pub fn repository(&self, name: &str) -> Option<&str> {
        self.repositories
            .iter()
            .find(|r| r.eq_ignore_ascii_case(name))
            .map(String::as_str)
    }

    /// The rules for "merge it when it's done", if it is on for this repository.
    pub fn rules(&self, repository: &str) -> Option<Rules> {
        let when_done = self.when_done.as_ref()?;
        let done = when_done.repositories.get(repository)?.clone();
        Some(Rules {
            owner: when_done.owner.clone(),
            ci: done.ci,
            reviewers: done.reviewers,
            quiet_bots: done.quiet_bots,
            careful: done.careful,
            lasts: SignedDuration::from_hours(when_done.lasts_hours.into()),
            patience: SignedDuration::from_hours(when_done.patience_hours.into()),
        })
    }

    /// The pull request that a link is about. Links come from outside, so only
    /// the one spelling that GitHub uses is taken, and only configured
    /// repositories.
    pub fn pull(&self, link: &str) -> Option<(String, u64)> {
        let path = link.strip_prefix("https://github.com/")?;
        let (repository, number) = path.split_once("/pull/")?;
        if number.starts_with('0') || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some((
            self.repository(repository)?.to_string(),
            number.parse().ok()?,
        ))
    }
}

fn is_repository(name: &str) -> bool {
    let valid = |part: &str| {
        !part.is_empty()
            && !part.bytes().all(|b| b == b'.')
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    name.split_once('/')
        .is_some_and(|(owner, name)| valid(owner) && valid(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(change: impl Fn(&str) -> String) -> Result<Config> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        std::fs::set_permissions(tmp.path(), PermissionsExt::from_mode(0o700)).unwrap();
        let text =
            "url = 'https://approve.example'\napp_id = 1\nrepositories = ['example/widget']\n";
        std::fs::write(tmp.path().join("config.toml"), change(text)).unwrap();
        Config::load_from(tmp.path())
    }

    #[test]
    fn has_safe_defaults() {
        let config = config(str::to_string).unwrap();
        assert_eq!(config.listen.to_string(), "127.0.0.1:8765");
        assert_eq!(config.check_name, "owner-approval");
        assert_eq!(config.guichet, None);
        assert!(config.rules("example/widget").is_none());
        assert_eq!(config.api, "https://api.github.com");
        assert_eq!(config.origin(), "https://approve.example");
    }

    #[test]
    fn refuses_unsafe_settings() {
        for (from, to) in [
            ("https://approve.example", "http://approve.example"),
            ("https://approve.example", "https://192.0.2.1"),
            ("https://approve.example", "https://approve.example/path"),
            ("app_id = 1", "app_id = 1\nlisten = '0.0.0.0:8765'"),
            ("app_id = 1", "app_id = 1\napi = 'https://api.example'"),
            ("app_id = 1", "app_id = 1\ncheck_name = ''"),
            (
                "app_id = 1",
                "app_id = 1\nguichet = 'http://guichet.example'",
            ),
            ("app_id = 1", "app_id = 1\nguichet = 'javascript:alert(1)'"),
            ("['example/widget']", "[]"),
            ("example/widget", "example/../widget"),
            ("example/widget", "example"),
        ] {
            assert!(config(|text| text.replace(from, to)).is_err(), "{to}");
        }
        assert!(
            config(|text| text.replace("https://approve.example", "http://localhost:1")).is_ok()
        );
    }

    #[test]
    fn says_what_a_go_ahead_waits_for() {
        let with = |rest: &str| {
            let rest = rest.to_string();
            config(move |text| format!("{text}[when_done]\nowner = 'owner'\n{rest}"))
        };
        let done = "[when_done.repositories.'example/widget']\nreviewers = ['coderabbitai']\n";
        let config = with(&format!("{done}ci = ['github-actions:final']")).unwrap();
        let rules = config.rules("example/widget").unwrap();
        assert_eq!(rules.owner, "owner");
        assert_eq!(rules.ci, ["github-actions:final"]);
        assert_eq!(rules.reviewers, ["coderabbitai"]);
        assert_eq!(rules.lasts, SignedDuration::from_hours(72));
        assert_eq!(rules.patience, SignedDuration::from_hours(2));
        assert!(config.rules("example/other").is_none());

        let other = done.replace("widget", "other");
        for wrong in [
            done.to_string(),
            format!("{done}ci = ['final']"),
            format!("{done}ci = [':final']"),
            format!("{done}ci = []\nreviewer = []"),
            format!("{other}ci = []"),
            format!("lasts_hours = 0\n{done}ci = []"),
            format!("lasts_hours = 1\n{done}ci = []"),
            format!("lasts_hours = 1000\n{done}ci = []"),
            format!("patience_hours = 0\n{done}ci = []"),
        ] {
            assert!(with(&wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn takes_only_plain_links_to_configured_repositories() {
        let config = config(str::to_string).unwrap();
        for link in [
            "https://github.com/example/widget/pull/7",
            "https://github.com/Example/Widget/pull/7",
        ] {
            assert_eq!(config.pull(link), Some(("example/widget".into(), 7)));
        }
        for link in [
            "https://github.com/example/other/pull/7",
            "https://github.com/example/widget/issues/7",
            "https://github.com/example/widget/pull/07",
            "https://github.com/example/widget/pull/",
            "https://github.com/example/widget/pull/7/files",
            "https://github.com/example/widget/pull/7?x=1",
            "https://github.com/example/widget/pull/99999999999999999999",
            "https://github.com/example/widget/../other/pull/7",
            "https://github.com.example/example/widget/pull/7",
            "http://github.com/example/widget/pull/7",
            "javascript:alert(1)",
            "",
        ] {
            assert_eq!(config.pull(link), None, "{link}");
        }
    }
}
