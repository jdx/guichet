//! The border to JavaScript. Everything crosses it as JSON.
#![allow(unsafe_code)] // in what `wasm_bindgen` generates

use crate::{catch, work};
use eyre::{Result, WrapErr, bail, eyre};
use guichet_core::Outcome;
use guichet_github::{GitHub, Response};
use guichet_store::{Answer, Database, Statement, Store, status};
use jiff::Timestamp;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// `worker/src/host.js`
    #[derive(Clone)]
    pub type Host;

    #[wasm_bindgen(method, catch)]
    async fn batch(this: &Host, statements: String) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch)]
    async fn get(this: &Host, path: String, etag: Option<String>) -> Result<JsValue, JsValue>;
}

fn answer<T: DeserializeOwned>(result: Result<JsValue, JsValue>) -> Result<T> {
    let text = result.map_err(|err| {
        let message = err.dyn_ref::<js_sys::Error>().map(|e| e.message().into());
        eyre!("{}", message.unwrap_or_else(|| format!("{err:?}")))
    })?;
    serde_json::from_str(&text.as_string().unwrap_or_default()).wrap_err("the answer is unreadable")
}

impl Database for Host {
    fn batch<'a>(&'a self, statements: &'a [Statement]) -> Answer<'a> {
        Box::pin(async move {
            let results: Vec<_> = answer(self.batch(serde_json::to_string(statements)?).await)
                .wrap_err("the database failed")?;
            if results.len() != statements.len() {
                bail!("the database's answer is incomplete");
            }
            Ok(results)
        })
    }
}

impl GitHub for Host {
    async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        answer(self.get(path.into(), etag.map(Into::into)).await).wrap_err("no answer from GitHub")
    }
}

fn clock() -> Timestamp {
    Timestamp::from_millisecond(js_sys::Date::now() as i64).expect("a time in this era")
}

async fn store(host: &Host) -> Result<Store> {
    Store::open(Box::new(host.clone())).await
}

fn thrown(err: eyre::Report) -> JsError {
    JsError::new(&format!("{err:#}"))
}

/// Run the check that is due. Returns whether nothing went wrong.
#[wasm_bindgen]
pub async fn check(host: Host) -> Result<bool, JsError> {
    let run = async { catch::run(host.clone(), &store(&host).await?, clock).await };
    let report = run.await.map_err(thrown)?;
    Ok(report.is_none_or(|r| !matches!(r.outcome, Outcome::Failed(_)) && r.warning.is_none()))
}

/// What the status page shows, as JSON.
#[wasm_bindgen]
pub async fn report(host: Host) -> Result<String, JsError> {
    let run = async { Ok(serde_json::to_string(&store(&host).await?.page().await?)?) };
    run.await.map_err(thrown)
}

#[derive(Deserialize)]
struct SavedRequest {
    after: i64,
}

/// Answer a request that `worker/src/index.js` let through. `path` is one of its
/// `API`.
#[wasm_bindgen]
pub async fn api(host: Host, path: String, body: String) -> Result<String, JsError> {
    let run = async {
        let store = store(&host).await?;
        match path.as_str() {
            "/status" => json(&status(&store, clock()).await?),
            "/list" => json(&store.in_progress().await?),
            "/saved" => json(&store.saved(request::<SavedRequest>(&body)?.after).await?),
            "/compared" => json(&store.compared(request(&body)?, clock()).await?),
            "/start" => json(&work::start(&host, &store, &request(&body)?, clock()).await?),
            "/stop" => json(&work::stop(&host, &store, &request(&body)?, clock()).await?),
            _ => bail!("there is no {path}"),
        }
    };
    run.await.map_err(thrown)
}

fn json(answer: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(answer)?)
}

fn request<T: DeserializeOwned>(body: &str) -> Result<T> {
    serde_json::from_str(body).wrap_err("the request is unreadable")
}
