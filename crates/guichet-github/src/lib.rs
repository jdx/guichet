//! The only code that talks to GitHub, and the only place that has access to it.
//!
//! Requests run through `gh api`, so guichet never sees the token. When access
//! moves behind a credential proxy, [`Gh`] is what changes.
//!
//! guichet must never change anything on GitHub. [`GitHub::get`] is the only
//! operation there is, and [`Gh`] fixes the method to `GET`.

use eyre::{Result, WrapErr, bail};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(60);

pub trait GitHub {
    /// Read `path`. With an `etag`, GitHub may answer 304 and no body.
    ///
    /// An `Err` means no answer arrived. A refusal is a [`Response`].
    fn get(&self, path: &str, etag: Option<&str>) -> Result<Response>;
}

impl<T: GitHub + ?Sized> GitHub for std::rc::Rc<T> {
    fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        (**self).get(path, etag)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Response {
    pub status: u16,
    headers: Vec<(String, String)>,
    pub body: String,
}

impl Response {
    /// An answer that didn't come from GitHub, for tests.
    pub fn new(status: u16, headers: &[(&str, String)], body: String) -> Self {
        let headers = headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        Self {
            status,
            headers,
            body,
        }
    }

    /// Parse what `gh api --include` prints: a status line, headers, an empty
    /// line and the body.
    fn parse(raw: &str) -> Result<Self> {
        let (head, body) = raw
            .split_once("\r\n\r\n")
            .or_else(|| raw.split_once("\n\n"))
            .unwrap_or((raw, ""));
        let mut lines = head.lines();
        let status = lines
            .next()
            .filter(|line| line.starts_with("HTTP/"))
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok());
        let Some(status) = status else {
            bail!("the answer has no HTTP status");
        };
        let headers = lines
            .filter_map(|line| line.split_once(':'))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        Ok(Self {
            status,
            headers,
            body: body.to_string(),
        })
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn number(&self, name: &str) -> Option<i64> {
        self.header(name)?.parse().ok()
    }

    /// The page number of the `rel="last"` link.
    pub fn last_page(&self) -> Option<i64> {
        let last = self
            .header("link")?
            .split(',')
            .find(|link| link.contains("rel=\"last\""))?;
        let url = last.split_once('<')?.1.split_once('>')?.0;
        url.split(['?', '&'])
            .find_map(|part| part.strip_prefix("page="))?
            .parse()
            .ok()
    }
}

/// GitHub through the `gh` command and the login it already has.
pub struct Gh {
    program: String,
}

impl Default for Gh {
    fn default() -> Self {
        Self::new()
    }
}

impl Gh {
    pub fn new() -> Self {
        Self {
            program: "gh".into(),
        }
    }

    fn command(&self, path: &str, etag: Option<&str>) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(["api", "--hostname", "github.com", "--method", "GET"]);
        cmd.args(["--include", "-H", "Accept: application/vnd.github+json"]);
        if let Some(etag) = etag {
            cmd.arg("-H").arg(format!("If-None-Match: {etag}"));
        }
        cmd.arg("--").arg(path);
        // Debug output would print request headers.
        cmd.env_remove("GH_DEBUG").env_remove("DEBUG");
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }
}

impl GitHub for Gh {
    fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        let child = self
            .command(path, etag)
            .spawn()
            .wrap_err_with(|| format!("could not run {}", self.program))?;
        let (out, err) = output_within(child, TIMEOUT)?;
        // gh exits with an error for 304 and for refusals, but still prints them.
        Response::parse(&String::from_utf8_lossy(&out)).wrap_err_with(|| {
            let err = String::from_utf8_lossy(&err);
            format!("gh got no answer: {}", err.trim())
        })
    }
}

/// Collect a child's output, and kill it if it takes longer than `limit`.
fn output_within(mut child: Child, limit: Duration) -> Result<(Vec<u8>, Vec<u8>)> {
    let deadline = Instant::now() + limit;
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let left = |deadline: Instant| deadline.saturating_duration_since(Instant::now());
    let result = out
        .recv_timeout(left(deadline))
        .and_then(|out| Ok((out, err.recv_timeout(left(deadline))?)));
    if result.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    result.map_err(|_| eyre::eyre!("GitHub didn't answer within {} seconds", limit.as_secs()))
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        let _ = tx.send(buf);
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_request_is_a_get_without_fields() {
        let cmd = Gh::new().command("notifications?all=true", Some("W/\"abc\""));
        let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        let method = args.iter().position(|a| *a == "--method").unwrap();
        assert_eq!(args[method + 1], "GET");
        assert_eq!(args.iter().filter(|a| **a == "--method").count(), 1);
        assert!(args.contains(&"If-None-Match: W/\"abc\""));
        assert_eq!(&args[args.len() - 2..], ["--", "notifications?all=true"]);
        for forbidden in ["-X", "-f", "-F", "--field", "--raw-field", "--input"] {
            assert!(!args.contains(&forbidden), "{forbidden}");
        }
    }

    #[test]
    fn parses_a_page() {
        let raw = "HTTP/2.0 200 OK\r\nEtag: W/\"abc\"\r\nLink: <https://api.github.com/notifications?all=true&per_page=1&page=2>; rel=\"next\", <https://api.github.com/notifications?all=true&per_page=1&page=37>; rel=\"last\"\r\nX-Poll-Interval: 60\r\n\r\n[]";
        let res = Response::parse(raw).unwrap();
        assert_eq!(res.status, 200);
        assert_eq!(res.header("etag"), Some("W/\"abc\""));
        assert_eq!(res.number("x-poll-interval"), Some(60));
        assert_eq!(res.last_page(), Some(37));
        assert_eq!(res.body, "[]");
    }

    #[test]
    fn parses_an_answer_without_a_body() {
        let res = Response::parse("HTTP/2.0 304 Not Modified\r\nEtag: \"a\"\r\n\r\n").unwrap();
        assert_eq!((res.status, res.body.as_str()), (304, ""));
        assert_eq!(res.last_page(), None);
    }

    #[test]
    fn no_answer_is_an_error() {
        assert!(Response::parse("").is_err());
        assert!(Response::parse("error connecting to api.github.com").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_hanging_command_is_stopped() {
        let child = Command::new("sleep")
            .arg("30")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let started = Instant::now();
        assert!(output_within(child, Duration::from_millis(100)).is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
