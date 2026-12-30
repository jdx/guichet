//! How the program talks to GitHub, as a GitHub App.
//!
//! There is one operation that changes anything: [`GitHub::mark`] adds a check
//! run to a commit. [`GitHub::query`] uses `POST` too, but its token can only read.
//! Every token is limited to one repository and to what it is for, and only `mark` asks
//! for one that can write. What the answers mean is in [`guichet_approval::github`].

use crate::Clock;
use crate::config::Config;
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
pub use guichet_approval::github::*;
use guichet_core::RunCheck;
use jdx_err::{Result, WrapErr, bail, ensure, err};
use jiff::{SignedDuration, Timestamp};
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use rustls_pki_types::PrivateKeyDer;
use rustls_pki_types::pem::PemObject;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a request may take.
const TIMEOUT: Duration = Duration::from_secs(20);

/// What the app may be allowed to do. More is reported as a problem.
pub const PERMISSIONS: &[(&str, &str)] = &[
    ("checks", "write"),
    ("metadata", "read"),
    ("pull_requests", "read"),
    ("statuses", "read"),
];
/// What it also needs for "merge when it's done".
pub const ISSUES: (&str, &str) = ("issues", "read");

#[derive(Clone)]
pub struct GitHub(Arc<Connection>);

pub struct Connection {
    agent: ureq::Agent,
    api: String,
    app_id: u64,
    check_name: String,
    key: RsaKeyPair,
    clock: Clock,
    /// By repository, and whether they can read issues.
    read_tokens: Mutex<HashMap<(String, bool), Token>>,
}

/// Has no `Debug`, so that it can't end up in a message.
#[derive(Clone, Deserialize)]
struct Token {
    token: String,
    expires_at: Timestamp,
}

thread_local! {
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Do something whose requests all have to end by then. What is left of them fails.
pub fn until<T>(deadline: Instant, work: impl FnOnce() -> T) -> T {
    /// Also if `work` panics.
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            DEADLINE.set(None);
        }
    }
    DEADLINE.set(Some(deadline));
    let _reset = Reset;
    work()
}

#[derive(Debug, Deserialize)]
pub struct App {
    pub id: u64,
    pub name: String,
    pub permissions: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
pub struct Installation {
    id: u64,
    pub permissions: BTreeMap<String, String>,
}

impl std::ops::Deref for GitHub {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.0
    }
}

impl GitHub {
    pub fn new(config: &Config, key_pem: &[u8], clock: Clock) -> Result<Self> {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            // A redirect would mean that a repository was renamed. It has to be
            // changed in the configuration, not followed.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .https_only(config.api.starts_with("https://"))
            .timeout_global(Some(TIMEOUT))
            .user_agent("guichet-approve")
            .build()
            .into();
        Ok(Self(Arc::new(Connection {
            agent,
            api: config.api.clone(),
            app_id: config.app_id,
            check_name: config.check_name.clone(),
            key: read_key(key_pem)?,
            clock,
            read_tokens: Mutex::default(),
        })))
    }

    pub fn open_pulls(&self, repository: &str) -> Result<(Vec<Pull>, bool)> {
        wait(Api(self).open_pulls(repository))
    }

    pub fn pull(&self, repository: &str, number: u64) -> Result<Pull> {
        wait(Api(self).pull(repository, number))
    }

    pub fn files(
        &self,
        repository: &str,
        pull: &Pull,
        below: &[Pull],
    ) -> Result<(Vec<ChangedFile>, bool)> {
        wait(Api(self).files(repository, pull, below, true))
    }

    #[cfg(test)]
    pub fn checks(&self, repository: &str, commit: &str) -> Result<Checks> {
        wait(Api(self).checks(repository, commit))
    }

    pub fn replaced(&self, repository: &str, commit: &str, checks: &[RunCheck<'_>]) -> Vec<bool> {
        wait(Api(self).replaced(repository, commit, checks))
    }

    pub fn threads_block(&self, repository: &str, branch: &str) -> Result<bool> {
        wait(Api(self).threads_block(repository, branch))
    }

    /// Add the check run to a commit. Returns its id.
    pub fn mark(
        &self,
        repository: &str,
        commit: &str,
        conclusion: Conclusion,
        why: Why,
        confirmation: &str,
    ) -> Result<u64, MarkError> {
        wait(Api(self).mark(repository, commit, conclusion, why, confirmation))
    }
}

impl Connection {
    pub fn app(&self) -> Result<App> {
        self.send("GET", "/app", &self.app_login()?, None)?.parse()
    }

    pub fn installation(&self, repository: &str) -> Result<Installation> {
        let path = format!("/repos/{repository}/installation");
        self.send("GET", &path, &self.app_login()?, None)?.parse()
    }

    /// Ask with GraphQL. Fields named in `optional` can be missing in the answer, if
    /// the app may not read them. Anything else that is missing is an error.
    pub fn query<T: DeserializeOwned>(
        &self,
        repository: &str,
        query: &str,
        variables: &Value,
        optional: &[&str],
    ) -> Result<T> {
        #[derive(Deserialize)]
        struct Reply {
            data: Option<Value>,
            #[serde(default)]
            errors: Vec<Problem>,
        }
        #[derive(Deserialize)]
        struct Problem {
            message: String,
            #[serde(default)]
            path: Vec<Value>,
        }
        // Without the permission, the list of issues could be empty and look complete.
        let token = self.read_token(repository, true)?;
        let body = json!({ "query": query, "variables": variables });
        let reply: Reply = self
            .send("POST", "/graphql", &token, Some(&body))?
            .parse()?;
        let is_optional = |problem: &Problem| {
            (problem.path.iter().filter_map(Value::as_str)).any(|part| optional.contains(&part))
        };
        if let Some(problem) = reply.errors.iter().find(|problem| !is_optional(problem)) {
            bail!("GitHub answered: {}", problem.message);
        }
        let data = reply.data.ok_or_else(|| err!("GitHub's answer is empty"))?;
        serde_json::from_value(data).wrap_err("GitHub's answer has an unexpected form")
    }

    fn read_token(&self, repository: &str, issues: bool) -> Result<String> {
        let key = (repository.to_string(), issues);
        let cached = |tokens: &HashMap<(String, bool), Token>| {
            let soon = (self.clock)() + SignedDuration::from_mins(5);
            tokens
                .get(&key)
                .filter(|t| t.expires_at > soon)
                .map(|t| t.token.clone())
        };
        // Held while asking, so that parallel reads share one token.
        let mut tokens = self.read_tokens.lock().unwrap();
        if let Some(token) = cached(&tokens) {
            return Ok(token);
        }
        let mut permissions = vec![
            ("checks", "read"),
            ("pull_requests", "read"),
            ("statuses", "read"),
        ];
        if issues {
            permissions.push(ISSUES);
        }
        let token = self.token(repository, &permissions);
        let token = if issues {
            token.wrap_err(
                "the app needs the permission to read issues for \"merge when it's done\"",
            )?
        } else {
            token?
        };
        tokens.insert(key, token.clone());
        Ok(token.token)
    }

    fn token(&self, repository: &str, permissions: &[(&str, &str)]) -> Result<Token> {
        let id = self.installation(repository)?.id;
        let name = repository
            .split_once('/')
            .map_or(repository, |(_, name)| name);
        let body = json!({
            "repositories": [name],
            "permissions": permissions.iter().copied().collect::<BTreeMap<_, _>>(),
        });
        let path = format!("/app/installations/{id}/access_tokens");
        self.send("POST", &path, &self.app_login()?, Some(&body))?
            .parse()
            .wrap_err("could not get a token")
    }

    /// A short-lived proof that this is the app, made with its private key.
    fn app_login(&self) -> Result<String> {
        #[derive(Serialize)]
        struct Claims {
            iat: i64,
            exp: i64,
            iss: String,
        }
        let now = (self.clock)().as_second();
        // GitHub takes at most ten minutes. Its clock may be behind this one.
        let claims = Claims {
            iat: now - 60,
            exp: now + 9 * 60,
            iss: self.app_id.to_string(),
        };
        let text = format!(
            "{}.{}",
            BASE64_URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#),
            BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims)?)
        );
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                text.as_bytes(),
                &mut signature,
            )
            .map_err(|_| err!("could not sign with the app's key"))?;
        Ok(format!(
            "{text}.{}",
            BASE64_URL_SAFE_NO_PAD.encode(signature)
        ))
    }

    /// Send a request. An `Err` means that no whole answer arrived.
    fn send(&self, method: &str, path: &str, login: &str, body: Option<&Value>) -> Result<Answer> {
        let left = DEADLINE.get().map_or(TIMEOUT, |deadline| {
            deadline.saturating_duration_since(Instant::now())
        });
        ensure!(!left.is_zero(), "there is no time left to ask GitHub");
        let limit = Some(left.min(TIMEOUT));
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.api))
            .header("accept", "application/vnd.github+json")
            .header("authorization", format!("Bearer {login}"))
            .header("x-github-api-version", "2022-11-28");
        let answer = match body {
            Some(body) => {
                let request = request
                    .header("content-type", "application/json")
                    .body(serde_json::to_vec(body)?)?;
                let request = self.agent.configure_request(request);
                self.agent.run(request.timeout_global(limit).build())
            }
            None => {
                let request = self.agent.configure_request(request.body(())?);
                self.agent.run(request.timeout_global(limit).build())
            }
        };
        let mut answer =
            (answer.wrap_err("GitHub can't be reached")).map_err(|e| e.code(UNAVAILABLE))?;
        let body = answer
            .body_mut()
            .with_config()
            .limit(64 << 20)
            .read_to_vec()
            .wrap_err("GitHub's answer broke off")
            .map_err(|e| e.code(UNAVAILABLE))?;
        let date = answer.headers().get("date").map(|date| date.as_bytes());
        Ok(Answer::new(answer.status().as_u16(), date, body))
    }
}

impl Host for GitHub {
    async fn read(&self, repository: &str, path: &str) -> Result<Answer> {
        let (connection, repository, path) =
            (self.0.clone(), repository.to_string(), path.to_string());
        let answer = on_a_thread(move || {
            let token = connection.read_token(&repository, false)?;
            connection.send("GET", &path, &token, None)
        });
        answer
            .await
            .unwrap_or_else(|| Err(err!("the program failed")))
    }

    async fn send_mark(&self, repository: &str, body: &Value) -> Result<Answer, MarkError> {
        let (connection, repository, body) = (self.0.clone(), repository.to_string(), body.clone());
        let answer = on_a_thread(move || {
            let token = (connection.token(&repository, &[("checks", "write")]))
                .map_err(MarkError::Refused)?;
            let path = format!("/repos/{repository}/check-runs");
            (connection.send("POST", &path, &token.token, Some(&body)))
                .map_err(MarkError::Unconfirmed)
        });
        (answer.await).unwrap_or_else(|| Err(MarkError::Unconfirmed(err!("the program failed"))))
    }

    fn own_check(&self) -> (&str, u64) {
        (&self.check_name, self.app_id)
    }
}

/// Run something that blocks, without blocking whoever waits for it. `None` if it failed.
async fn on_a_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (sender, receiver) = tokio::sync::oneshot::channel();
    // Without a thread, the sender is gone, and so is the answer.
    let deadline = DEADLINE.get();
    let _ = std::thread::Builder::new().spawn(move || {
        DEADLINE.set(deadline);
        sender.send(f())
    });
    receiver.await.ok()
}

/// Block until something that asks GitHub is ready.
pub fn wait<T>(work: impl Future<Output = T>) -> T {
    futures_executor::block_on(work)
}

pub fn read_key(pem: &[u8]) -> Result<RsaKeyPair> {
    let key = PrivateKeyDer::from_pem_slice(pem)
        .map_err(|_| err!("the app's key isn't a private key in PEM form"))?;
    let key = match &key {
        PrivateKeyDer::Pkcs1(key) => RsaKeyPair::from_der(key.secret_pkcs1_der()),
        PrivateKeyDer::Pkcs8(key) => RsaKeyPair::from_pkcs8(key.secret_pkcs8_der()),
        _ => bail!("the app's key isn't an RSA key"),
    };
    // Its error only says what is wrong with the key, never what is in it.
    key.map_err(|e| err!("the app's key can't be used: {e}"))
}
