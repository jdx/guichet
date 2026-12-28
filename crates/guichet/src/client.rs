//! guichet's Worker, as seen from here.

use crate::config::Config;
use eyre::{Result, WrapErr, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;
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
            .timeout_global(Some(Duration::from_secs(30)))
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
        let mut res = self
            .agent
            .get(format!("{}/{path}", self.url))
            .header("authorization", &self.authorization)
            .call()
            .wrap_err("could not reach the Worker")?;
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
