//! Where guichet's Worker is, and the token for it or the proxy that has the token.

use jdx_err::{Result, WrapErr, bail};
use serde::Deserialize;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Config {
    pub url: String,
    /// Only for links opened in a browser.
    pub browser_url: Option<String>,
    /// With a proxy, this is only its placeholder.
    pub token: String,
    /// The Unix socket of a proxy.
    pub socket: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    url: String,
    browser_url: Option<String>,
    proxy: Option<Proxy>,
}

/// A credential proxy, which puts the token in place of the placeholder.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proxy {
    socket: PathBuf,
    placeholder: String,
}

impl Config {
    pub fn ship_url(&self, pull: &guichet_core::Link) -> String {
        let base = self
            .browser_url
            .as_deref()
            .unwrap_or(&self.url)
            .trim_end_matches('/');
        format!("{base}/ship/{}/{}", pull.repo, pull.number)
    }

    /// Read `config.toml` and `token` from `$GUICHET_CONFIG_DIR`, or from
    /// `guichet` in the user's configuration directory. With a proxy, `token` isn't read.
    pub fn load() -> Result<Self> {
        Self::load_from(&dir()?)
    }

    fn load_from(dir: &Path) -> Result<Self> {
        let path = dir.join("config.toml");
        let settings = std::fs::read_to_string(&path)
            .wrap_err_with(|| format!("could not read {}", path.display()))?;
        let Settings {
            url,
            browser_url,
            proxy,
        } = toml::from_str(&settings)
            .wrap_err_with(|| format!("{} is not valid", path.display()))?;
        if let Some(Proxy {
            socket,
            placeholder,
        }) = proxy
        {
            if !socket.is_absolute() {
                bail!("in {}, socket has to start with /", path.display());
            }
            if !is_token(&placeholder) {
                bail!("in {}, placeholder isn't valid", path.display());
            }
            return Ok(Self {
                url,
                browser_url,
                token: placeholder,
                socket: Some(socket),
            });
        }

        let path = dir.join("token");
        let mut token_file =
            File::open(&path).wrap_err_with(|| format!("could not read {}", path.display()))?;
        require_private(&token_file, &path)?;
        let mut token = String::new();
        token_file.read_to_string(&mut token)?;
        let token = token.trim().to_string();
        if !is_token(&token) {
            bail!("{} doesn't hold a token", path.display());
        }
        Ok(Self {
            url,
            browser_url,
            token,
            socket: None,
        })
    }
}

/// Whether it can be sent in a header.
fn is_token(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_graphic())
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FeedView {
    pub rules: Vec<crate::triage::Rule>,
    pub unread: bool,
    pub repository: Option<String>,
    pub author: Option<String>,
    pub assignee: Option<String>,
    pub label: Option<String>,
    pub bot: Option<String>,
    pub kind: Option<String>,
    pub owner: Option<String>,
    pub search: Option<String>,
    pub since: Option<String>,
    pub open: bool,
    pub unanswered: bool,
}

impl FeedView {
    pub fn load(name: &str) -> Result<Self> {
        let mut view = Self::default();
        match name {
            "unanswered" => {
                view.kind = Some("issue".into());
                view.unanswered = true;
            }
            "discussions" => {
                view.kind = Some("discussion".into());
                view.since = Some("168h".into());
            }
            "failures" => view.kind = Some("workflow".into()),
            _ => {
                let path = dir()?.join("views.toml");
                let text = std::fs::read_to_string(&path).wrap_err_with(|| {
                    format!("cannot read {} for view {name:?}", path.display())
                })?;
                return Self::parse(&text, name);
            }
        }
        Ok(view)
    }

    fn parse(text: &str, name: &str) -> Result<Self> {
        let mut views: std::collections::BTreeMap<String, Self> =
            toml::from_str(text).wrap_err("cannot parse views.toml")?;
        let Some(view) = views.remove(name) else {
            bail!("no view named {name:?} in views.toml");
        };
        Ok(view)
    }
}

#[test]
fn feed_views() {
    assert!(FeedView::load("unanswered").unwrap().unanswered);
    let recent = FeedView::load("discussions").unwrap();
    assert_eq!(recent.since.as_deref(), Some("168h"));
    assert_eq!(
        FeedView::load("failures").unwrap().kind.as_deref(),
        Some("workflow")
    );
    let text = "[bugs]\nowner = 'example'\nopen = true";
    let bugs = FeedView::parse(text, "bugs").unwrap();
    assert!(bugs.open);
    assert_eq!(bugs.owner.as_deref(), Some("example"));
    assert!(FeedView::parse(text, "missing").is_err());
    assert!(FeedView::parse("[bugs]\nafter = 'old'", "bugs").is_err());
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

/// The token opens what guichet has saved.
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
    fn the_token_has_to_be_private() {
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
        let pull = guichet_core::Link::parse("https://github.com/example/project/pull/42").unwrap();
        assert_eq!(
            config.ship_url(&pull),
            "https://guichet.example/ship/example/project/42"
        );
        assert_eq!(config.token, "secret");
        assert_eq!(config.socket, None);
    }

    #[test]
    fn a_proxy_needs_no_token() {
        let tmp = tempfile::tempdir().unwrap();
        let load = |socket: &str, placeholder: &str| {
            let settings = format!(
                "url = 'https://guichet.example'\nbrowser_url = 'https://inbox.example/'\n[proxy]\nsocket = '{socket}'\nplaceholder = '{placeholder}'"
            );
            std::fs::write(tmp.path().join("config.toml"), settings).unwrap();
            Config::load_from(tmp.path())
        };
        let config = load("/run/relay.sock", "not-a-secret").unwrap();
        let pull = guichet_core::Link::parse("https://github.com/example/project/pull/42").unwrap();
        assert_eq!(config.url, "https://guichet.example");
        assert_eq!(
            config.ship_url(&pull),
            "https://inbox.example/ship/example/project/42"
        );
        assert_eq!(config.token, "not-a-secret");
        assert_eq!(config.socket.unwrap(), Path::new("/run/relay.sock"));
        assert!(load("relay.sock", "not-a-secret").is_err());
        assert!(load("/run/relay.sock", "").is_err());
    }
}
