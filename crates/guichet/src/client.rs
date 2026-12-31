//! guichet's Worker, as seen from here.

use crate::config::Config;
use jdx_err::{Result, WrapErr, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug)]
pub struct Client {
    agent: ureq::Agent,
    url: String,
    authorization: String,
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
        let agent = ureq::Agent::config_builder()
            // Reading a long pull request takes the Worker that long.
            .timeout_global(Some(Duration::from_secs(60)))
            // A redirect leads to a login page or to another server.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .build()
            .into();
        Ok(Self {
            agent,
            url: url.trim_end_matches('/').into(),
            authorization: format!("Bearer {}", config.token),
        })
    }

    pub fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let request = self.agent.get(format!("{}/{path}", self.url));
        let request = request.header("authorization", &self.authorization);
        read(request.call())
    }

    pub fn post<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize) -> Result<T> {
        let request = self.agent.post(format!("{}/{path}", self.url));
        let request = request.header("authorization", &self.authorization);
        read(request.send(serde_json::to_string(body)?))
    }
}

fn read<T: DeserializeOwned>(
    answer: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<T> {
    let mut res = answer.wrap_err("could not reach the Worker")?;
    let status = res.status().as_u16();
    let body = res
        .body_mut()
        .read_to_string()
        .wrap_err("the Worker's answer broke off")?;
    match status {
        200 => serde_json::from_str(&body).wrap_err("the Worker's answer is unreadable"),
        401 => bail!("the Worker refused the token"),
        _ => match serde_json::from_str::<Refusal>(&body) {
            Ok(refusal) => bail!("the Worker answered {status}: {}", refusal.error),
            Err(_) => bail!("the Worker answered {status}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_only_sent_encrypted() {
        let client = |url: &str| {
            Client::new(&Config {
                url: url.into(),
                token: "secret".into(),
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
}
