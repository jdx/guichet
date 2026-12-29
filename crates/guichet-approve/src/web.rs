//! The web server. It only listens on the machine itself; something in front
//! of it, such as Tailscale Serve, provides HTTPS.
//!
//! Nobody logs in: whoever can reach the page can look at it. Every change
//! needs a passkey.

use crate::desk::{Action, Desk, MAX_TARGETS, Target};
use crate::view::{Cache, Details, approvals, details};
use crate::{Clock, journal, page};
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, RawQuery, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use maud::Html as Markup;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use webauthn_rs::prelude::{PublicKeyCredential, RegisterPublicKeyCredential};

const SCRIPT: &str = include_str!("page.js");
const STYLE: &str = include_str!("page.css");

/// Nothing from elsewhere is loaded, and nobody can put the page in a frame.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; \
    connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub struct App {
    pub desk: Desk,
    pub clock: Clock,
    pub listing: Cache,
}

type Shared = State<Arc<App>>;

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(home))
        .route("/confirm", get(confirm))
        .route("/passkeys/new", get(new_passkey))
        .route("/page.js", get(|| asset("text/javascript", SCRIPT)))
        .route("/page.css", get(|| asset("text/css", STYLE)))
        .route("/api/confirm/start", post(confirm_start))
        .route("/api/confirm/finish", post(confirm_finish))
        .route("/api/passkeys/start", post(passkey_start))
        .route("/api/passkeys/finish", post(passkey_finish))
        .fallback(|| async { (StatusCode::NOT_FOUND, "There is nothing here.\n") })
        .layer(DefaultBodyLimit::max(64 << 10))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// Refuse what doesn't come from this page in a browser, before anything else.
async fn guard(State(app): Shared, request: Request, next: Next) -> Response {
    let mut response = match refusal(&app, request.method(), request.headers()) {
        Some(reason) => (StatusCode::FORBIDDEN, format!("{reason}\n")).into_response(),
        None => next.run(request).await,
    };
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, POLICY),
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CACHE_CONTROL, "no-store"),
        (
            HeaderName::from_static("cross-origin-opener-policy"),
            "same-origin",
        ),
        (
            HeaderName::from_static("cross-origin-resource-policy"),
            "same-origin",
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

fn refusal(app: &App, method: &Method, headers: &HeaderMap) -> Option<&'static str> {
    let all = |name: &str| -> Vec<&[u8]> {
        (headers.get_all(name).iter())
            .map(HeaderValue::as_bytes)
            .collect()
    };
    let origin = app.desk.config.origin();
    let host = origin.split_once("://").map_or("", |(_, host)| host);
    // Another name that was pointed at this machine still sends its own name.
    if all("host") != [host.as_bytes()] {
        return Some("This page has another address.");
    }
    // Tailscale adds this to requests from the internet.
    if !all("tailscale-funnel-request").is_empty() {
        return Some("This page is only for a private network.");
    }
    let site = all("sec-fetch-site");
    let destination = all("sec-fetch-dest");
    if method == Method::GET || method == Method::HEAD {
        // Other sites may link here, but not load anything from here.
        let from_here = site.is_empty() || site == [b"same-origin"] || site == [b"none"];
        if !from_here && destination != [b"document"] {
            return Some("Other sites can only link to this page.");
        }
        None
    } else {
        let from_here =
            all("origin") == [origin.as_bytes()] && (site.is_empty() || site == [b"same-origin"]);
        (!from_here).then_some("This request came from another site.")
    }
}

async fn asset(kind: &'static str, text: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind)], text).into_response()
}

/// Everything below waits for GitHub or the disk.
async fn blocking<R: Send + 'static>(
    app: Arc<App>,
    f: impl FnOnce(&App) -> R + Send + 'static,
) -> Result<R, StatusCode> {
    tokio::task::spawn_blocking(move || f(&app))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

async fn home(State(app): Shared) -> Result<Html<String>, StatusCode> {
    let page = blocking(app, |app| {
        page::list(&app.listing.get(&app.desk, (app.clock)()))
    });
    Ok(html(page.await?))
}

/// Takes `pr`, a link that can be there many times, and `action`. Other pages
/// can link here. Only the links are taken from them.
async fn confirm(
    State(app): Shared,
    RawQuery(query): RawQuery,
) -> Result<Html<String>, StatusCode> {
    let mut action = Action::Approve;
    let mut links: Vec<String> = Vec::new();
    for (name, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match (&*name, &*value) {
            ("pr", link) if !links.iter().any(|l| l == link) => links.push(link.to_string()),
            ("action", "withdraw") => action = Action::Withdraw,
            ("action", "approve") | ("pr", _) => {}
            _ => return Err(StatusCode::BAD_REQUEST),
        }
    }
    if links.len() > MAX_TARGETS {
        let text = format!("At most {MAX_TARGETS} pull requests fit in one confirmation.");
        return Ok(html(page::message("Too many", &text)));
    }
    let page = blocking(app, move |app| {
        let config = &app.desk.config;
        let mut pulls: Vec<_> = Vec::new();
        let mut refused = Vec::new();
        for link in links {
            match config.pull(&link) {
                Some(pull) if pulls.contains(&pull) => {}
                Some(pull) => pulls.push(pull),
                None => refused.push((
                    link,
                    "This isn't a pull request in a configured repository".to_string(),
                )),
            }
        }
        match action {
            Action::Approve => {
                let ask = |repository: &str, number| {
                    let details = details(&app.desk, repository, number)?;
                    match details.pull.problem() {
                        Some(problem) => Err(jdx_err::err!(problem)),
                        None => Ok(details),
                    }
                };
                let mut found = read(&pulls, &mut refused, ask);
                // An approval covers what is below too, so that is shown as well.
                let mut more = Vec::new();
                for upper in &found {
                    for lower in &upper.below {
                        let pull = (upper.target.repository.clone(), lower.number);
                        if !pulls.contains(&pull) && !more.contains(&pull) {
                            more.push(pull);
                        }
                    }
                }
                let (approved, more): (Vec<_>, Vec<_>) = read(&more, &mut refused, ask)
                    .into_iter()
                    .partition(|d| d.state.approved());
                found.extend(more);
                let found = without_gaps(found, &approved, &mut refused);
                if found.len() > MAX_TARGETS {
                    let text = format!(
                        "At most {MAX_TARGETS} pull requests fit in one confirmation, and with \
                         those below, these are {}.",
                        found.len()
                    );
                    return page::message("Too many", &text);
                }
                page::confirm(&lowest_first(found), &refused)
            }
            Action::Withdraw => {
                // Approvals of what was on top cover these changes too. Others of the
                // same pull requests don't.
                let mut above: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
                for (repository, number) in &pulls {
                    match journal::on_top(&config.dir, repository, *number) {
                        Ok(found) => {
                            for (upper, commits) in found {
                                let pull = (repository.clone(), upper);
                                if !pulls.contains(&pull) {
                                    above.entry(pull).or_default().extend(commits);
                                }
                            }
                        }
                        Err(e) => refused.push((
                            format!("What is on top of {repository}#{number}"),
                            format!("{e:#}"),
                        )),
                    }
                }
                pulls.extend(above.keys().cloned());
                let mut found = read(&pulls, &mut refused, |repository, number| {
                    let mut approvals = approvals(&app.desk, repository, number)?;
                    if let Some(commits) = above.get(&(repository.to_string(), number)) {
                        (approvals.targets).retain(|target| commits.contains(&target.commit));
                    }
                    Ok(approvals)
                });
                let mut room = MAX_TARGETS;
                let mut left = 0;
                for approvals in &mut found {
                    left += approvals.targets.len().saturating_sub(room);
                    approvals.targets.truncate(room);
                    room -= approvals.targets.len();
                }
                page::withdraw(&found, left, !above.is_empty(), &refused)
            }
        }
    });
    Ok(html(page.await?))
}

/// Leave out what is on top of something that isn't in `found` or `approved`.
fn without_gaps(
    found: Vec<Details>,
    approved: &[Details],
    refused: &mut Vec<(String, String)>,
) -> Vec<Details> {
    let known: Vec<_> = (found.iter().chain(approved))
        .map(|d| d.target.clone())
        .collect();
    let missing = |upper: &Details| {
        (upper.below.iter())
            .map(|lower| Target::of(&upper.target.repository, lower))
            .find(|lower| !known.contains(lower))
    };
    let mut complete = Vec::new();
    for upper in found {
        match missing(&upper) {
            None => complete.push(upper),
            Some(lower) => refused.push((
                format!("{}#{}", upper.target.repository, upper.target.number),
                format!("it is on top of #{}, which can't be included", lower.number),
            )),
        }
    }
    complete
}

/// Put each one after those that it is on top of. Otherwise, the order stays.
fn lowest_first(mut rest: Vec<Details>) -> Vec<Details> {
    let mut sorted = Vec::new();
    while !rest.is_empty() {
        let is_below = |lower: &Details, upper: &Details| {
            lower.target.repository == upper.target.repository
                && (upper.below.iter()).any(|p| p.number == lower.target.number)
        };
        // Some may have changed in between, so that each seems to be on top.
        let next = (rest.iter())
            .position(|upper| !rest.iter().any(|lower| is_below(lower, upper)))
            .unwrap_or(0);
        sorted.push(rest.remove(next));
    }
    sorted
}

/// Read each pull request, and note why the others can't be included.
fn read<T: Send>(
    pulls: &[(String, u64)],
    refused: &mut Vec<(String, String)>,
    f: impl Fn(&str, u64) -> jdx_err::Result<T> + Sync,
) -> Vec<T> {
    let results = crate::parallel(pulls, |(repository, number)| {
        f(repository, *number).map_err(|e| (format!("{repository}#{number}"), format!("{e:#}")))
    });
    let mut found = Vec::new();
    for result in results {
        match result {
            Ok(one) => found.push(one),
            Err(reason) => refused.push(reason),
        }
    }
    found
}

async fn new_passkey() -> Html<String> {
    html(page::new_passkey())
}

fn html(markup: Markup) -> Html<String> {
    Html(markup.into_string())
}

type Answer = Result<Json<Value>, (StatusCode, Json<Value>)>;

/// Run `f` with the JSON that the page sent.
async fn answer<T: Send + 'static>(
    app: Arc<App>,
    body: Result<Json<T>, JsonRejection>,
    f: impl FnOnce(&App, T) -> jdx_err::Result<Value> + Send + 'static,
) -> Answer {
    let refuse = |status, e: String| (status, Json(json!({ "error": e })));
    let Json(body) = body.map_err(|e| refuse(e.status(), e.body_text()))?;
    match blocking(app, move |app| f(app, body)).await {
        Ok(Ok(value)) => Ok(Json(value)),
        Ok(Err(e)) => Err(refuse(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}"))),
        Err(status) => Err(refuse(status, "the program failed".into())),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmStart {
    action: Action,
    targets: Vec<Target>,
}

async fn confirm_start(
    State(app): Shared,
    body: Result<Json<ConfirmStart>, JsonRejection>,
) -> Answer {
    answer(app, body, |app, body| {
        let (id, options) = app.desk.start(body.action, body.targets)?;
        Ok(json!({ "id": id, "options": options }))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmFinish {
    id: String,
    targets: Vec<Target>,
    credential: PublicKeyCredential,
}

async fn confirm_finish(
    State(app): Shared,
    body: Result<Json<ConfirmFinish>, JsonRejection>,
) -> Answer {
    answer(app, body, |app, body| {
        let outcomes = (app.desk).finish(&body.id, &body.targets, &body.credential)?;
        app.listing.clear();
        Ok(json!({ "outcomes": outcomes }))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasskeyStart {
    code: String,
}

async fn passkey_start(
    State(app): Shared,
    body: Result<Json<PasskeyStart>, JsonRejection>,
) -> Answer {
    answer(app, body, |app, body| {
        let (id, options) = app.desk.start_adding(&body.code)?;
        Ok(json!({ "id": id, "options": options }))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasskeyFinish {
    id: String,
    credential: RegisterPublicKeyCredential,
}

async fn passkey_finish(
    State(app): Shared,
    body: Result<Json<PasskeyFinish>, JsonRejection>,
) -> Answer {
    answer(app, body, |app, body| {
        let name = app.desk.finish_adding(&body.id, &body.credential)?;
        Ok(json!({ "name": name }))
    })
    .await
}
