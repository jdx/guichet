//! The border to JavaScript. Everything crosses it as JSON.
#![allow(unsafe_code)] // in what `wasm_bindgen` generates

use crate::budget::Lookups;
use crate::deploys::{Asked, Site};
use crate::pulls::Settings;
use crate::{approval, catch, copy, deploys, event, look, pulls, queues, topic, work};
use guichet_core::{DoneRequest, IgnoreRequest, Outcome, ParkRequest, Parked, PullAnswer, RunLink};
use guichet_github::{GitHub, Response};
use guichet_store::{Answer, Database, Statement, Store, status};
use jdx_err::{Result, WrapErr, bail, err};
use jiff::{SignedDuration, Timestamp};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// `worker/src/host.js`
    #[derive(Clone)]
    pub type Host;

    #[wasm_bindgen(method, catch)]
    async fn batch(this: &Host, statements: String) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch)]
    async fn get(
        this: &Host,
        path: String,
        etag: Option<String>,
        as_app: bool,
    ) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch, js_name = noAccess)]
    async fn no_access(this: &Host, repo_id: f64, kind: String) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch, js_name = getPrivate)]
    async fn get_private(
        this: &Host,
        repo_id: f64,
        path: String,
        etag: Option<String>,
    ) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch, js_name = privateIssues)]
    async fn private_issues(this: &Host, owner: String, turn: u32) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch)]
    async fn repositories(this: &Host) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch)]
    async fn query(this: &Host, body: String) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, catch)]
    async fn pause(this: &Host, milliseconds: u32) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, js_name = deploymentSite)]
    fn deployment_site(this: &Host) -> Option<String>;

    #[wasm_bindgen(method, js_name = previewPage)]
    fn preview_page(this: &Host, repo: &str) -> Option<String>;

    #[wasm_bindgen(method, catch, js_name = waitingDeployments)]
    async fn waiting_deployments(this: &Host) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(method, js_name = hasApp)]
    fn has_app(this: &Host) -> bool;

    #[wasm_bindgen(method)]
    fn usage(this: &Host) -> String;

    #[wasm_bindgen(js_namespace = console, js_name = warn)]
    fn warn(message: &str);

    #[wasm_bindgen(method, js_name = hasFeedQueue)]
    fn has_feed_queue(this: &Host) -> bool;

    #[wasm_bindgen(method, catch, js_name = logIn)]
    async fn log_in(this: &Host) -> Result<JsValue, JsValue>;
}

/// Who asks GitHub.
#[derive(Clone)]
struct Login {
    host: Host,
    as_app: bool,
}

impl Login {
    fn user(host: &Host) -> Self {
        let host = host.clone();
        Self {
            host,
            as_app: false,
        }
    }

    /// The app, if there is one.
    fn app(host: &Host) -> Option<Self> {
        let host = host.clone();
        host.has_app().then_some(Self { host, as_app: true })
    }
}

/// For what is never read with the user's login instead.
fn needed_app(host: &Host) -> Result<Login> {
    let Some(app) = Login::app(host) else {
        bail!("this needs a GitHub App: https://guichet.jdx.dev/start#a-limit-of-its-own");
    };
    Ok(app)
}

fn reason(err: &JsValue) -> String {
    let message = err.dyn_ref::<js_sys::Error>().map(|e| e.message().into());
    message.unwrap_or_else(|| format!("{err:?}"))
}

fn answer<T: DeserializeOwned>(result: Result<JsValue, JsValue>) -> Result<T> {
    let text = result.map_err(|err| err!("{}", reason(&err)))?;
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

impl GitHub for Login {
    async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        let etag = etag.map(Into::into);
        answer(self.host.get(path.into(), etag, self.as_app).await)
            .wrap_err("no answer from GitHub")
    }

    async fn private_issues(&self, owner: &str, turn: u32) -> Result<String> {
        if self.as_app
            && let Ok(value) = self.host.private_issues(owner.into(), turn).await
            && let Some(text) = value.as_string()
        {
            return Ok(text);
        }
        bail!("private inventory unavailable")
    }

    async fn repositories(&self) -> Result<guichet_github::Repositories> {
        if !self.as_app {
            bail!("only the app can list repositories")
        }
        answer(self.host.repositories().await)
    }

    async fn query(&self, body: &str) -> Result<Response> {
        if !self.as_app {
            bail!("only guichet's GitHub App may ask this");
        }
        answer(self.host.query(body.into()).await).wrap_err("no answer from GitHub")
    }

    async fn no_access(&self, repo_id: i64, kind: &str) -> Result<Option<String>> {
        if !self.as_app {
            return Ok(Some(
                "private repositories need guichet's GitHub App".into(),
            ));
        }
        let why = self.host.no_access(repo_id as f64, kind.into()).await;
        Ok(why.map_err(|err| err!("{}", reason(&err)))?.as_string())
    }

    async fn get_private(&self, repo_id: i64, path: &str, etag: Option<&str>) -> Result<Response> {
        if !self.as_app {
            bail!("only guichet's GitHub App may ask this");
        }
        let etag = etag.map(Into::into);
        let res = self.host.get_private(repo_id as f64, path.into(), etag);
        answer(res.await).wrap_err("no answer from GitHub")
    }

    async fn pause(&self, time: Duration) -> Result<()> {
        let paused = self.host.pause(time.as_millis() as u32).await;
        paused.map_err(|err| err!("{}", reason(&err)))?;
        Ok(())
    }
}

/// `worker/src/deployments.js`
impl Site for Host {
    fn address(&self) -> Option<String> {
        self.deployment_site()
    }

    async fn waiting(&self) -> Result<String> {
        let answer = self.waiting_deployments().await;
        let text = answer.map_err(|err| err!("{}", reason(&err)))?;
        Ok(text.as_string().unwrap_or_default())
    }

    fn previews(&self, repo: &str) -> Option<String> {
        self.preview_page(repo)
    }
}

fn clock() -> Timestamp {
    Timestamp::from_millisecond(js_sys::Date::now() as i64).expect("a time in this era")
}

async fn store(host: &Host) -> Result<Store> {
    Store::open(Box::new(host.clone())).await
}

fn thrown(err: jdx_err::Report) -> JsError {
    JsError::new(&format!("{err:#}"))
}

/// The Worker's settings. All of them are optional.
#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
struct Env {
    machines: Option<String>,
    reviewers: Option<String>,
    approval_check: Option<String>,
}

fn approval_check(env: &Env) -> &str {
    let name = env.approval_check.as_deref();
    name.unwrap_or(pulls::APPROVAL_CHECK)
}

fn settings_in(env: &Env) -> Settings<'_> {
    Settings {
        machines: env.machines.as_deref().unwrap_or_default(),
        reviewers: env.reviewers.as_deref().unwrap_or(pulls::REVIEWERS),
        approval_check: approval_check(env),
    }
}

/// Run the check that is due, and then look at what the notifications are about, and at
/// the user's pull requests. Returns whether nothing went wrong.
#[wasm_bindgen]
pub async fn check(host: Host, settings: String) -> Result<bool, JsError> {
    let run = async {
        let env: Env = serde_json::from_str(&settings)?;
        let settings = settings_in(&env);
        let store = store(&host).await?;
        let app = Login::app(&host);
        // `None` if another check is running, or GitHub asked for a pause.
        let report = catch::run(Login::user(&host), &store, clock).await?;
        store.forget_events(clock()).await?;
        let failed = |report: &catch::Report| matches!(report.outcome, Outcome::Failed(_));
        let caught = report.as_ref().is_some_and(|report| !failed(report));
        let went_well = report.is_none_or(|report| !failed(&report) && report.warning.is_none());
        // Catching comes first, so whatever goes wrong in here can't get in its way.
        if !caught && !(app.is_some() && catch::is_limit_used_up(&store, clock()).await?) {
            return Ok(went_well);
        }
        // If the app can't log in, nothing is looked at, and the page says why. The user's own
        // limit isn't used instead.
        let refused = match &app {
            Some(app) => app.host.log_in().await.err().map(|err| reason(&err)),
            None => None,
        };
        store.app_login(refused.as_deref(), clock()).await?;
        if refused.is_some() {
            return Ok(false);
        }
        let github = Lookups::new(Login::user(&host), app, clock());
        // It takes few requests, and someone may be waiting for the link.
        let deployed = deploys::run(&github, &store, &Asked::new(host), clock).await;
        let workflows = event::workflows::refresh(&github, &store, clock).await;
        let looked = look::run(&github, &store, settings.machines, clock).await;
        // One thing that can't be read must not hold up everything else.
        let pulled = pulls::run(&github, &store, &settings, clock).await;
        // Nobody misses anything while this is late, so it gets what the others leave.
        let queued = queues::refresh(&github, &store, clock).await;
        pulled?;
        looked?;
        deployed?;
        workflows?;
        queued?;
        Ok(went_well)
    };
    run.await.map_err(thrown)
}

/// What the status page shows, as JSON. A pull request that needs work is stuck after
/// `stuck_hours`.
#[wasm_bindgen]
pub async fn report(host: Host, stuck_hours: u32) -> Result<String, JsError> {
    let run = async {
        let stuck_after = SignedDuration::from_hours(stuck_hours.into());
        json(&store(&host).await?.page(stuck_after, clock()).await?)
    };
    run.await.map_err(thrown)
}

/// Recheck inbox readiness for Ship without loading unrelated inbox data.
#[wasm_bindgen]
pub async fn ship_pulls(host: Host) -> Result<String, JsError> {
    let run = async {
        json(
            &store(&host)
                .await?
                .pulls(SignedDuration::from_hours(4), clock())
                .await?,
        )
    };
    run.await.map_err(thrown)
}

/// What the user tapped on the page.
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
enum Tap {
    /// `until` is the time of the last word that the page showed, in seconds.
    NothingToDo {
        item: i64,
        until: i64,
    },
    Undo {
        item: i64,
    },
    /// `link` is the one of a failed attempt on the page.
    FailureDone {
        link: String,
    },
    UndoFailure {
        link: String,
    },
    Ignore {
        item: i64,
    },
    Unignore {
        item: i64,
    },
    IgnoreRepository {
        repo: i64,
    },
    UnignoreRepository {
        repo: i64,
    },
    /// `pull` is a name such as `example/widget#7`.
    Park {
        pull: String,
    },
    Unpark {
        pull: String,
    },
}

/// Legacy request from older `guichet hide` CLI binaries.
#[derive(Deserialize)]
struct LegacyHideRequest {
    hide: String,
    undo: bool,
}

/// Legacy response shape for older `guichet hide` CLI binaries.
#[derive(Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
enum LegacyHidden {
    Hidden { name: String },
    NotHidden { name: String },
    Unknown,
}

/// What `/ignore` takes. `guichet park` (and legacy `guichet hide`) uses that address too, so that
/// a proxy that only lets known addresses through needs no change.
#[derive(Deserialize)]
#[serde(untagged)]
enum Quiet {
    Park(ParkRequest),
    LegacyHide(LegacyHideRequest),
    Ignore(IgnoreRequest),
}

/// Do what the user tapped on the page. This only changes guichet's own database.
#[wasm_bindgen]
pub async fn tapped(host: Host, tap: String) -> Result<(), JsError> {
    let run = async {
        let store = store(&host).await?;
        match request(&tap)? {
            Tap::NothingToDo { item, until } => {
                let until = Timestamp::from_second(until)?;
                store.nothing_to_do(item, until, clock()).await?;
            }
            Tap::Undo { item } => {
                store.undo(item, clock()).await?;
            }
            Tap::FailureDone { link } => failure_done(&store, link, false).await?,
            Tap::UndoFailure { link } => failure_done(&store, link, true).await?,
            Tap::Ignore { item } => store.ignore(item, clock()).await?,
            Tap::Unignore { item } => store.unignore(item, clock()).await?,
            Tap::IgnoreRepository { repo } => store.ignore_repository(repo, true).await?,
            Tap::UnignoreRepository { repo } => store.ignore_repository(repo, false).await?,
            Tap::Park { pull } => park(&host, &store, pull, false).await?,
            Tap::Unpark { pull } => park(&host, &store, pull, true).await?,
        }
        Ok(())
    };
    run.await.map_err(thrown)
}

/// The page sees from the lists whether that changed anything.
async fn failure_done(store: &Store, link: String, undo: bool) -> Result<()> {
    let Some(run) = RunLink::parse(&link) else {
        bail!("this isn't a link to a workflow run on GitHub");
    };
    let ask = DoneRequest {
        link,
        seen: None,
        undo,
    };
    work::failure_done(store, &run, &ask, clock()).await?;
    Ok(())
}

/// The repository may have a new name since the page was loaded, or the pull request may be a draft
/// now. Then this asks GitHub.
async fn park(host: &Host, store: &Store, pull: String, undo: bool) -> Result<()> {
    let github = Login::app(host).unwrap_or_else(|| Login::user(host));
    let ask = ParkRequest { park: pull, undo };
    if work::park(&github, store, &ask, clock()).await? == Parked::Unknown {
        bail!("guichet doesn't know this as an open pull request of yours");
    }
    Ok(())
}

#[derive(Deserialize)]
struct SavedRequest {
    after: i64,
}

/// Answer a request that `worker/src/index.js` let through. `path` is one of its
/// `API`.
#[wasm_bindgen]
pub async fn api(
    host: Host,
    path: String,
    body: String,
    settings: String,
) -> Result<String, JsError> {
    let run = async {
        let store = store(&host).await?;
        let env: Env = serde_json::from_str(&settings)?;
        let github = Login::app(&host).unwrap_or_else(|| Login::user(&host));
        match path.as_str() {
            "/approvals" => json(
                &store
                    .approvals(request(&body)?, clock().as_second())
                    .await?,
            ),
            "/builds" => json(&store.builds(clock()).await?),
            "/record-build" => {
                #[derive(Deserialize)]
                struct Delivery {
                    provider: String,
                    build: guichet_store::builds::Build,
                }
                let delivery: Delivery = request(&body)?;
                json(
                    &store
                        .record_build(&delivery.provider, &delivery.build, clock())
                        .await?,
                )
            }
            "/provider-work" => {
                #[derive(Deserialize)]
                struct Delivery {
                    provider: String,
                    delay: u32,
                    dispatch: Option<guichet_store::provider::Dispatch>,
                    report: guichet_store::provider::Incident,
                }
                let delivery: Delivery = request(&body)?;
                json(
                    &store
                        .route_incident(
                            &delivery.provider,
                            delivery.delay,
                            delivery.dispatch,
                            &delivery.report,
                            clock(),
                        )
                        .await?,
                )
            }
            "/agent-inbox" => {
                let mut rows = store.agent_inbox(clock()).await?;
                let truncated = rows.len() > 100;
                rows.truncate(100);
                json(&serde_json::json!({"rows":rows,"truncated":truncated}))
            }
            "/incident" => {
                let investigation: guichet_store::provider::Investigation = request(&body)?;
                if investigation.action == "recovery" {
                    let Some((due, validation)) =
                        store.recovery_candidate(&investigation, clock()).await?
                    else {
                        return json(&false);
                    };
                    if event::workflows::link_active(&needed_app(&host)?, &due, clock()).await
                        != Some(true)
                    {
                        return json(&false);
                    }
                    return json(
                        &store
                            .investigate_after_lookup(&investigation, clock(), Some(validation))
                            .await?,
                    );
                }
                json(&store.investigate(&investigation, clock()).await?)
            }
            "/provider-history" => json(&store.incident_history(request(&body)?).await?),
            "/ship-status" => {
                #[derive(Deserialize)]
                #[serde(untagged)]
                enum ShipStatus {
                    Link(String),
                    Asked {
                        pull: String,
                        #[serde(default)]
                        latest: bool,
                    },
                }
                let app = needed_app(&host)?;
                let (link, latest) = match request(&body)? {
                    ShipStatus::Link(link) => (link, false),
                    ShipStatus::Asked { pull, latest } => (pull, latest),
                };
                let asked = guichet_core::ReadRequest {
                    link,
                    fresh: true,
                    latest,
                    ..Default::default()
                };
                let started = clock();
                let before = match guichet_core::Link::parse(&asked.link) {
                    Some(link) if !link.discussion => {
                        store.pull_snapshot(&link.repo, link.number).await?
                    }
                    _ => None,
                };
                let found = copy::answer(&app, &store, &asked, &settings_in(&env), clock).await?;
                if matches!(found, guichet_core::ReadAnswer::Busy) {
                    return json(&serde_json::json!({ "busy": true }));
                }
                let guichet_core::ReadAnswer::Read { pull, .. } = found else {
                    bail!("checks and reviews aren't available yet");
                };
                if pull.state == "MERGED" {
                    store
                        .pulls_merged(&pull.repo, &[pull.number], false, clock())
                        .await?;
                } else if !pull.is_open() || pull.draft {
                    if pull.read_at >= started {
                        store
                            .pull_closed_confirmed(
                                &pull.repo,
                                pull.number,
                                pull.updated_at,
                                before,
                                clock(),
                            )
                            .await?;
                    } else {
                        store
                            .pull_closed(None, &pull.repo, pull.number, pull.updated_at, clock())
                            .await?;
                    }
                }
                let counts = pull.check_counts();
                json(&serde_json::json!({
                    "state": pull.state,
                    "draft": pull.draft,
                    "head": pull.head,
                    "read": pull.read_at,
                    "total": counts.total,
                    "failed": counts.failed,
                    "running": counts.running,
                    "open": pull.threads.iter().filter(|thread| !thread.resolved).count(),
                }))
            }
            "/ship" => json(
                &crate::diff::detail(
                    &needed_app(&host)?,
                    &store,
                    &request::<String>(&body)?,
                    clock,
                )
                .await?,
            ),
            "/report-revision" => {
                json(&crate::diff::revision(&needed_app(&host)?, &request::<String>(&body)?).await?)
            }
            "/report" => json(
                &crate::diff::submit(&needed_app(&host)?, &store, request(&body)?, clock()).await?,
            ),
            "/diff" => json(&crate::diff::answer(&needed_app(&host)?, request(&body)?).await?),
            "/feed-read" => {
                let page: Vec<guichet_core::feed::Receipt> = request(&body)?;
                json(&store.mark_feed_read(&page).await?)
            }
            "/feed" => {
                needed_app(&host)?;
                json(&crate::feed::answer(&store, request(&body)?, clock()).await?)
            }
            "/sync" => {
                let now = clock();
                let progress = store.feed_status(now, host.has_feed_queue()).await?;
                let (hours, recent) = store.sync_usage(now).await?;
                json(&serde_json::json!({
                    "configured":host.has_app(), "progress":progress, "hours":hours, "recent":recent
                }))
            }
            "/status" => {
                let now = clock();
                let mut report = status(&store, now).await?;
                if host.has_app() {
                    report.feeds = Some(store.feed_status(now, host.has_feed_queue()).await?);
                }
                json(&report)
            }
            "/signals" => json(&store.signals(clock()).await?),
            "/owners" => json(&store.owners(clock()).await?),
            "/activity" => json(&store.activity(&request(&body)?, clock()).await?),
            "/queues" => {
                let found = store.queues(clock()).await?;
                let mut found = serde_json::to_value(found)?;
                found["configured"] = host.has_app().into();
                json(&found)
            }
            "/jobs" => json(&store.jobs(clock()).await?),
            "/list" => json(&store.in_progress().await?),
            "/activity-pr" => json(
                &copy::answer(
                    &needed_app(&host)?,
                    &store,
                    &request(&body)?,
                    &settings_in(&env),
                    clock,
                )
                .await?,
            ),
            "/run" => {
                let app = needed_app(&host)?;
                json(
                    &crate::action::answer(
                        &app,
                        &store,
                        &Asked::new(host),
                        &request(&body)?,
                        clock,
                    )
                    .await?,
                )
            }
            "/pr" => {
                let app = needed_app(&host)?;
                let settings = settings_in(&env);
                let answer = copy::answer(&app, &store, &request(&body)?, &settings, clock).await?;
                let site = Asked::new(host);
                let approval =
                    approval::of(&answer, &app, &store, &site, &settings, clock()).await?;
                json(&PullAnswer { answer, approval })
            }
            "/read" => {
                let app = needed_app(&host)?;
                json(&topic::answer(&app, &store, &request(&body)?, clock).await?)
            }
            "/saved" => json(&store.saved(request::<SavedRequest>(&body)?.after).await?),
            "/compared" => json(&match request(&body)? {
                Some(found) => store.compared(found, clock()).await?,
                None => store.forget_comparison().await?,
            }),
            "/start" => json(&work::start(&github, &store, &request(&body)?, clock()).await?),
            "/stop" => json(&work::stop(&github, &store, &request(&body)?, clock()).await?),
            "/done" => json(&work::done(&github, &store, &request(&body)?, clock()).await?),
            "/ignore" => match request(&body)? {
                Quiet::Park(ask) => json(&work::park(&github, &store, &ask, clock()).await?),
                Quiet::LegacyHide(ask) => {
                    let ask = ParkRequest {
                        park: ask.hide,
                        undo: ask.undo,
                    };
                    let answer = match work::park(&github, &store, &ask, clock()).await? {
                        Parked::Parked { name } => LegacyHidden::Hidden { name },
                        Parked::NotParked { name } => LegacyHidden::NotHidden { name },
                        Parked::Unknown => LegacyHidden::Unknown,
                    };
                    json(&answer)
                }
                Quiet::Ignore(ask) => json(&work::ignore(&github, &store, &ask, clock()).await?),
            },
            _ => bail!("there is no {path}"),
        }
    };
    run.await.map_err(thrown)
}

/// Take an event from GitHub. `worker/src/index.js` has checked its signature.
#[wasm_bindgen]
pub async fn happened(host: Host, name: String, body: String) -> Result<bool, JsError> {
    let run = async { event::take(&store(&host).await?, &name, &body, clock()).await };
    run.await.map_err(thrown)
}

/// Ship confirmed that these pull requests merged on GitHub.
#[wasm_bindgen]
pub async fn merged(host: Host, repo: String, numbers: String) -> Result<(), JsError> {
    let run = async {
        let numbers: Vec<u64> = request(&numbers)?;
        store(&host)
            .await?
            .pulls_merged(&repo, &numbers, true, clock())
            .await
    };
    run.await.map_err(thrown)
}

fn json(answer: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(answer)?)
}

fn request<T: DeserializeOwned>(body: &str) -> Result<T> {
    serde_json::from_str(body).wrap_err("the request is unreadable")
}

// A missed sample must never retry a successful queue batch or hide a collection error.
async fn observe(host: &Host, store: &Store, queue: bool) {
    let save = async {
        store
            .record_usage(clock(), queue, request(&host.usage())?)
            .await
    };
    if save.await.is_err() {
        warn("Could not record background sync usage");
    }
}

async fn scheduled(host: &Host, store: &Store, standalone: bool) -> Result<()> {
    if standalone {
        store.forget_events(clock()).await?;
        let refused = if host.has_app() {
            host.log_in().await.err().map(|err| reason(&err))
        } else {
            Some("this needs a GitHub App".to_owned())
        };
        store.app_login(refused.as_deref(), clock()).await?;
        if refused.is_some() {
            bail!("the app could not log in. See the status page")
        }
    }
    let sync = crate::feed::sync(&needed_app(host)?, store, clock()).await;
    crate::inventory::refresh(&needed_app(host)?, store, clock()).await?;
    if standalone {
        let github = Lookups::new(Login::user(host), Some(needed_app(host)?), clock());
        event::workflows::refresh(&github, store, clock).await?;
        queues::refresh(&github, store, clock).await?;
    }
    sync
}

/// Repository collection runs independently of notification checks.
#[wasm_bindgen]
pub async fn collect(host: Host, standalone: bool) -> Result<(), JsError> {
    let run = async {
        let store = store(&host).await?;
        let result = scheduled(&host, &store, standalone).await;
        observe(&host, &store, false).await;
        result
    };
    run.await.map_err(thrown)
}

/// Queue deliveries wake the same D1 work as cron, without walking inactive repositories.
/// Returns whether the delivery has to be repeated.
#[wasm_bindgen]
pub async fn refresh(host: Host) -> Result<bool, JsError> {
    let run = async {
        let store = store(&host).await?;
        let result =
            async { crate::feed::drain(&needed_app(&host)?, &store, clock(), true).await }.await;
        observe(&host, &store, true).await;
        result
    };
    run.await.map_err(thrown)
}
