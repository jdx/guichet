//! guichet's Worker, as seen from here.

use crate::config::Config;
use crate::routes::Route;
use jdx_err::{Result, WrapErr, bail, err};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

/// Reading a long pull request takes the Worker that long.
const LONGEST_REQUEST: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub struct Client {
    agent: ureq::Agent,
    url: String,
    authorization: String,
    proxied: bool,
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
}

impl Client {
    pub fn new(config: &Config) -> Result<Self> {
        let url = &config.url;
        let local = ["http://localhost:", "http://127.0.0.1:"];
        if !url.starts_with("https://") && !local.iter().any(|l| url.starts_with(l)) {
            bail!("the address of the Worker has to start with https://");
        }
        let mut settings = ureq::Agent::config_builder()
            .timeout_global(Some(LONGEST_REQUEST))
            // A redirect leads to a login page or to another server.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false);
        if config.socket.is_some() {
            // One from the environment, such as `HTTPS_PROXY`, would change the requests.
            settings = settings.proxy(None);
        }
        let settings = settings.build();
        let mut url = url.trim_end_matches('/').to_string();
        let agent = match &config.socket {
            Some(socket) => {
                // The proxy takes plain HTTP on its socket and sends it on with HTTPS.
                if let Some(rest) = url.strip_prefix("https://") {
                    url = format!("http://{rest}");
                }
                through(socket, settings)?
            }
            None => settings.into(),
        };
        Ok(Self {
            agent,
            url,
            authorization: format!("Bearer {}", config.token),
            proxied: config.socket.is_some(),
        })
    }

    pub fn get<T: DeserializeOwned>(&self, route: Route) -> Result<T> {
        self.get_within(route, LONGEST_REQUEST)
    }

    /// The same for someone who has only that much time.
    pub fn get_within<T: DeserializeOwned>(&self, route: Route, time: Duration) -> Result<T> {
        let request = self.agent.get(format!("{}/{}", self.url, route.path()));
        let request = request.config();
        let request = request.timeout_global(Some(time.min(LONGEST_REQUEST)));
        let request = request.build();
        let request = request.header("authorization", &self.authorization);
        read(request.call(), self.proxied)
    }

    pub fn post<T: DeserializeOwned>(&self, route: Route, body: &impl Serialize) -> Result<T> {
        self.post_within(route, body, LONGEST_REQUEST)
    }

    /// The same for someone who has only that much time.
    pub fn post_within<T: DeserializeOwned>(
        &self,
        route: Route,
        body: &impl Serialize,
        time: Duration,
    ) -> Result<T> {
        let request = self.agent.post(format!("{}/{}", self.url, route.path()));
        let request = request.config();
        let request = request.timeout_global(Some(time.min(LONGEST_REQUEST)));
        let request = request.build();
        let request = request.header("authorization", &self.authorization);
        read(request.send(serde_json::to_string(body)?), self.proxied)
    }
}

#[cfg(unix)]
fn through(socket: &Path, settings: ureq::config::Config) -> Result<ureq::Agent> {
    use crate::socket::{NoLookup, Socket};
    if let Err(error) = std::fs::metadata(socket) {
        bail!(
            "the proxy's socket {} can't be used: {error}",
            socket.display()
        );
    }
    let socket = Socket(socket.into());
    Ok(ureq::Agent::with_parts(settings, socket, NoLookup))
}

#[cfg(not(unix))]
fn through(_: &Path, _: ureq::config::Config) -> Result<ureq::Agent> {
    bail!("guichet can't use a proxy on this system yet")
}

fn read<T: DeserializeOwned>(
    answer: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    proxied: bool,
) -> Result<T> {
    let (unreachable, broken) = match proxied {
        true => (
            "got no answer through the proxy",
            "the answer through the proxy broke off",
        ),
        false => (
            "could not reach the Worker",
            "the Worker's answer broke off",
        ),
    };
    let mut res = answer.wrap_err(unreachable)?;
    let status = res.status().as_u16();
    let is_text = res.body().mime_type() == Some("text/plain");
    let body = res.body_mut().read_to_string().wrap_err(broken)?;
    if status == 200 {
        return serde_json::from_str(&body).wrap_err("the Worker's answer is unreadable");
    }
    if status == 401 {
        bail!("the Worker refused the token, or is too old for this command");
    }
    let error = match serde_json::from_str::<Refusal>(&body) {
        // The Worker also returns 500 for these setup errors. Retrying a wait
        // cannot supply the missing credentials.
        Ok(refusal)
            if refusal.error.starts_with("this needs a GitHub App:")
                || refusal
                    .error
                    .starts_with("guichet doesn't know your name on GitHub,") =>
        {
            bail!("the Worker answered {status}: {}", refusal.error)
        }
        Ok(refusal) => err!("the Worker answered {status}: {}", refusal.error),
        // The Worker sends JSON, so this is likely the proxy, which says what is wrong.
        Err(_) if proxied && is_text => {
            let reason: String = body.chars().filter(|c| !c.is_control()).take(300).collect();
            err!("the proxy answered {status}: {reason}")
        }
        Err(_) => err!("the Worker answered {status}"),
    };
    Err(match status {
        408 | 429 | 500..=599 => error.code("temporary"),
        _ => error,
    })
}

/// Only retry reads. A refused request or an incompatible answer needs intervention.
pub fn temporary(error: &jdx_err::Report) -> bool {
    use ureq::Error::*;
    error.has_code("temporary")
        || matches!(
            error.downcast_ref::<ureq::Error>(),
            Some(Io(_) | Timeout(_) | HostNotFound | ConnectionFailed | Protocol(_))
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_only_sent_encrypted() {
        let client = |url: &str| {
            Client::new(&Config {
                url: url.into(),
                browser_url: None,
                token: "secret".into(),
                socket: None,
            })
        };
        for url in [
            "http://guichet.example",
            "guichet.example",
            "http://localhost.example",
        ] {
            assert!(client(url).is_err(), "{url}");
        }
        client("https://guichet.example/").unwrap();
    }

    /// Ask through a socket that gives this answer. Returns the request too.
    #[cfg(unix)]
    fn through_a_socket(answer: &'static str) -> (Result<serde_json::Value>, String) {
        use std::io::{Read, Write};
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("relay.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let proxy = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"{\"a\":1}") {
                let mut part = [0; 1000];
                let amount = stream.read(&mut part).unwrap();
                assert!(amount > 0, "the request broke off");
                request.extend(&part[..amount]);
            }
            write!(stream, "{answer}").unwrap();
            String::from_utf8(request).unwrap()
        });
        let client = Client::new(&Config {
            url: "https://guichet.example/".into(),
            browser_url: Some("https://inbox.example".into()),
            token: "not-a-secret".into(),
            socket: Some(socket),
        });
        let answer = client
            .unwrap()
            .post(Route::Start, &serde_json::json!({"a": 1}));
        (answer, proxy.join().unwrap())
    }

    #[cfg(unix)]
    #[test]
    fn a_proxy_gets_the_placeholder_and_the_name_of_the_worker() {
        let (answer, request) =
            through_a_socket("HTTP/1.1 200 OK\r\ncontent-length: 7\r\n\r\n{\"b\":2}");
        assert_eq!(answer.unwrap(), serde_json::json!({"b": 2}));
        let request = request.to_lowercase();
        assert!(request.starts_with("post /start http/1.1\r\n"), "{request}");
        for header in [
            "host: guichet.example",
            "authorization: bearer not-a-secret",
        ] {
            assert!(request.contains(&format!("\r\n{header}\r\n")), "{request}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_proxy_in_the_environment_doesnt_change_what_goes_through_the_socket() {
        // The environment can only be set for another process.
        let test = "client::tests::a_proxy_gets_the_placeholder_and_the_name_of_the_worker";
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env("ALL_PROXY", "http://127.0.0.1:1")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .output()
            .unwrap();
        let output = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "{output}");
        assert!(output.contains("1 passed"), "{output}");
    }

    #[cfg(unix)]
    #[test]
    fn a_stopped_proxy_isnt_blamed_on_the_worker() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("relay.sock");
        // The file stays when nothing listens anymore.
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        let client = Client::new(&Config {
            url: "https://guichet.example/".into(),
            browser_url: Some("https://inbox.example".into()),
            token: "not-a-secret".into(),
            socket: Some(socket),
        });
        let answer = client.unwrap().get::<serde_json::Value>(Route::Status);
        let error = answer.unwrap_err();
        assert!(temporary(&error));
        let error = error.to_string();
        assert!(error.contains("no answer through the proxy"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_proxy_that_is_down_says_so() {
        let (refused, _) =
            through_a_socket("HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n");
        assert!(!temporary(&refused.unwrap_err()));
        let (setup, _) = through_a_socket(
            "HTTP/1.1 500 Internal Server Error\r\nconnection: close\r\n\r\n{\"error\":\"this needs a GitHub App: see setup\"}",
        );
        assert!(!temporary(&setup.unwrap_err()));
        let (answer, _) = through_a_socket(
            "HTTP/1.1 503 Service Unavailable\r\ncontent-type: text/plain\r\ncontent-length: 23\r\n\r\nfnox: the proxy is down",
        );
        let error = answer.unwrap_err();
        assert!(temporary(&error));
        let error = error.to_string();
        assert!(
            error.contains("the proxy answered 503: fnox: the proxy is down"),
            "{error}"
        );
    }
}
