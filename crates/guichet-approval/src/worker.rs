//! What the hosted Worker runs. Its JavaScript is the [`Outside`]: it holds the app's key,
//! talks to GitHub and saves. Everything that decides is here.

use super::*;
use crate::desk::{Action, Confirmed, Keeper, MAX_TARGETS, Shown, Target, check};
use crate::github::{Answer, Api, Host, MarkError, UNAVAILABLE};
use crate::journal::Entry;
use crate::link::Wanted;
use crate::page::{Setup, Site};
use crate::view::{Own, asked, withdrawable};
use jdx_err::Report;
use jiff::Timestamp;
use serde::Serialize;
use serde_json::{Value, json};
use wasm_bindgen::prelude::*;

/// Challenge state stays inside one Durable Object, never in the browser. Dropping the
/// object also invalidates the outstanding confirmation.
#[wasm_bindgen]
pub struct Challenge {
    webauthn: Webauthn,
    state: PasskeyAuthentication,
    options: String,
}

#[wasm_bindgen]
impl Challenge {
    #[wasm_bindgen(constructor)]
    pub fn new(origin: &str, enrolled: &str) -> Result<Challenge, JsError> {
        let webauthn =
            relying_party(&Url::parse(origin)?).map_err(|_| JsError::new("bad origin"))?;
        let passkey: Passkey = serde_json::from_str(enrolled)?;
        let (options, state) = webauthn.start_passkey_authentication(&[passkey])?;
        Ok(Self {
            webauthn,
            state,
            options: serde_json::to_string(&options)?,
        })
    }
    pub fn options(&self) -> String {
        self.options.clone()
    }
    pub fn lifetime(&self) -> u32 {
        CHALLENGE_SECONDS as u32
    }
    pub fn finish(self, response: &str) -> Result<u32, JsError> {
        let credential = serde_json::from_str(response)?;
        let result = verify(&self.webauthn, &credential, &self.state).map_err(told)?;
        Ok(result.counter())
    }
}

#[wasm_bindgen]
extern "C" {
    /// The Worker's own code.
    pub type Outside;

    /// Read a path with a token that can only read.
    #[wasm_bindgen(method, catch)]
    async fn read(this: &Outside, repository: &str, path: &str) -> Result<Reply, JsValue>;

    /// Send a check run. The error has `unsent` only if it certainly wasn't sent.
    #[wasm_bindgen(method, catch)]
    async fn mark(this: &Outside, repository: &str, body: &str) -> Result<Reply, JsValue>;

    /// Save an entry of the log, and wait until it is on the disk.
    #[wasm_bindgen(method, catch)]
    async fn log(this: &Outside, entry: &str) -> Result<JsValue, JsValue>;

    /// Every entry of the log, each as text.
    #[wasm_bindgen(method, catch)]
    fn entries(this: &Outside) -> Result<Vec<String>, JsValue>;

    pub type Reply;
    #[wasm_bindgen(method, getter)]
    fn status(this: &Reply) -> u16;
    #[wasm_bindgen(method, getter)]
    fn date(this: &Reply) -> Option<String>;
    #[wasm_bindgen(method, getter)]
    fn body(this: &Reply) -> Vec<u8>;

    type Problem;
    #[wasm_bindgen(method, getter)]
    fn message(this: &Problem) -> Option<String>;
    #[wasm_bindgen(method, getter)]
    fn unsent(this: &Problem) -> Option<bool>;
    #[wasm_bindgen(method, getter)]
    fn unavailable(this: &Problem) -> Option<bool>;
    /// Which step of the setup is left: "app" or "installed".
    #[wasm_bindgen(method, getter)]
    fn setup(this: &Problem) -> Option<String>;
}

impl From<Reply> for Answer {
    fn from(reply: Reply) -> Self {
        let date = reply.date();
        Answer::new(
            reply.status(),
            date.as_deref().map(str::as_bytes),
            reply.body(),
        )
    }
}

/// The codes of errors that a step of the setup is left.
const NO_LOGIN: &str = "guichet_approve::no_login";
const NOT_INSTALLED: &str = "guichet_approve::not_installed";

fn problem(error: JsValue) -> (Report, bool) {
    if !error.is_object() {
        return (err!("the program failed"), false);
    }
    let problem: Problem = error.unchecked_into();
    let report = err!("{}", problem.message().unwrap_or_default());
    let report = match problem.setup().as_deref() {
        _ if problem.unavailable() == Some(true) => report.code(UNAVAILABLE),
        Some("app") => report.code(NO_LOGIN),
        Some("installed") => report.code(NOT_INSTALLED),
        _ => report,
    };
    (report, problem.unsent() == Some(true))
}

fn told(error: Report) -> JsError {
    JsError::new(&format!("{error:#}"))
}

#[wasm_bindgen]
pub struct Program {
    outside: Outside,
    site: Site,
    app: u64,
    passkey: String,
}

impl Host for Program {
    async fn read(&self, repository: &str, path: &str) -> Result<Answer> {
        (self.outside.read(repository, path).await)
            .map(Answer::from)
            .map_err(|e| problem(e).0)
    }

    async fn query(&self, _: &str, _: &Value) -> Result<Answer> {
        // Only "merge it when it's done" needs it, and this program can't do that yet.
        Err(err!("this program doesn't ask with GraphQL"))
    }

    async fn send_mark(&self, repository: &str, body: &Value) -> Result<Answer, MarkError> {
        (self.outside.mark(repository, &body.to_string()).await)
            .map(Answer::from)
            .map_err(|e| match problem(e) {
                (report, true) => MarkError::Refused(report),
                (report, false) => MarkError::Unconfirmed(report),
            })
    }

    fn own_check(&self) -> (&str, u64) {
        ("owner-approval", self.app)
    }
}

impl Keeper for Program {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }

    async fn log(&self, entry: &Entry) -> Result<()> {
        let entry = serde_json::to_string(entry)?;
        (self.outside.log(&entry).await)
            .map(drop)
            .map_err(|e| problem(e).0)
    }

    fn entries(&self) -> Result<Vec<Entry>> {
        let entries = self.outside.entries().map_err(|e| problem(e).0)?;
        // An approval that can't be read could be one to take back, so none is left out.
        (entries.iter())
            .map(|entry| serde_json::from_str(entry).wrap_err("the log has an invalid entry"))
            .collect()
    }

    fn drop_go_ahead(&self, _: &Target, _: Option<&str>, _: &[Target]) -> Result<bool> {
        // This program has none.
        Ok(false)
    }
}

/// What a page showed, which is all that can be confirmed from it.
#[derive(Serialize, Deserialize)]
struct Remembered {
    action: Action,
    /// Only for an approval. Taking one back can't let anything in.
    shown: Vec<Shown>,
    targets: Vec<Target>,
}

#[wasm_bindgen]
impl Program {
    /// `repositories` is a list of their names as JSON, and `passkey` the id of the only
    /// credential.
    #[wasm_bindgen(constructor)]
    pub fn new(
        outside: Outside,
        repositories: &str,
        app: &str,
        guichet: Option<String>,
        passkey: String,
    ) -> Result<Program, JsError> {
        Ok(Self {
            outside,
            site: Site {
                repositories: serde_json::from_str(repositories)?,
                ..site(guichet)?
            },
            app: app.parse()?,
            passkey,
        })
    }

    /// Start the page for a link. Returns `whole`, if nothing has to be read for it, or
    /// what comes `before` and `after` its content, and nothing for a link that isn't one.
    pub fn begin(&self, query: &str) -> Option<String> {
        let wanted = Wanted::from_query(query)?;
        let page = if wanted.links.is_empty() {
            json!({ "whole": page::nothing(&self.site) })
        } else if wanted.links.len() > MAX_TARGETS {
            json!({ "whole": page::too_many(&self.site) })
        } else {
            let (before, after) = page::around(&wanted.reading(), &self.site);
            json!({ "before": before, "after": after })
        };
        Some(page.to_string())
    }

    /// Read what a link is about. Returns the `content` of the page, and what to
    /// `remember` under `id` before it is sent.
    pub async fn content(&self, query: String, id: String) -> Result<String, JsError> {
        let wanted = Wanted::from_query(&query).ok_or(JsError::new("bad link"))?;
        let (pulls, refused) = wanted.pulls(&self.site.repositories);
        let (main, shown, targets) = if wanted.withdraw {
            let found = withdrawable(Api(self), self.entries(), &pulls, refused, |_, _| false);
            let found = found.await;
            let targets = (found.approvals.iter()).flat_map(|a| a.targets.clone());
            let main = page::withdraw(&found.approvals, found.left, &found.refused, &self.site);
            (main, Vec::new(), targets.collect())
        } else {
            let own = |_: &str, _: &github::Pull| Ok(Own::default());
            let asked = asked(Api(self), &pulls, refused, own).await;
            let shown: Vec<_> = (asked.choices.iter())
                .map(|choice| Shown::from(&choice.details))
                .collect();
            let targets = shown.iter().map(|shown| shown.target.clone()).collect();
            let main = page::confirm(&asked, wanted.links.len() == 1, &self.site);
            (main, shown, targets)
        };
        page_of(main, &id, wanted.action(), shown, targets)
    }

    /// Start the list. Returns what comes `before` and `after` its content.
    pub fn begin_list(&self) -> String {
        let (before, after) = page::around("what is open", &self.site);
        json!({ "before": before, "after": after }).to_string()
    }

    /// Find out what is open, which is quick.
    pub async fn open(&self) -> Opened {
        Opened(list::opened(Api(self), &self.site.repositories).await)
    }

    /// Read everything about what is open. Returns the same as [`Program::content`].
    pub async fn list(&self, opened: Opened, id: String) -> Result<String, JsError> {
        let why = |code| opened.0.failed(code).map(|error| format!("{error:#}"));
        let setup = Setup {
            app: why(NO_LOGIN),
            installed: why(NOT_INSTALLED),
            ..Default::default()
        };
        let mut shown = Vec::new();
        let content = if setup.app.is_some() || setup.installed.is_some() {
            page::setup(&setup)
        } else {
            let listing = list::list(Api(self), &opened.0, self.entries()).await;
            shown.extend((listing.choices.iter()).map(|choice| Shown::from(&choice.details)));
            maud::html! {
                (page::list(&listing, &self.site))
                (page::by_link())
            }
        };
        let targets = shown.iter().map(|shown| shown.target.clone()).collect();
        page_of(content, &id, Action::Approve, shown, targets)
    }

    pub fn failed(&self) -> String {
        page::failed(&self.site).into_string()
    }

    /// Refuse what can't be confirmed from the page that is `remembered`. Returns the
    /// targets in the one form that [`Program::carry_out`] takes.
    pub fn check(&self, action: &str, targets: &str, remembered: &str) -> Result<String, JsError> {
        let action: Action = serde_json::from_value(action.into())?;
        let targets: Vec<Target> = serde_json::from_str(targets)?;
        let page: Remembered = serde_json::from_str(remembered)?;
        check(action, &targets, |name| {
            link::repository(&self.site.repositories, name) == Some(name)
        })
        .map_err(told)?;
        if action != page.action || !targets.iter().all(|t| page.targets.contains(t)) {
            return Err(JsError::new(
                "this isn't what the page showed. Load it again",
            ));
        }
        Ok(serde_json::to_string(&targets)?)
    }

    /// Carry out what a passkey confirmed. Returns what happened to each target.
    pub async fn carry_out(
        &self,
        targets: String,
        remembered: String,
        id: String,
    ) -> Result<String, JsError> {
        let targets: Vec<Target> = serde_json::from_str(&targets)?;
        let page: Remembered = serde_json::from_str(&remembered)?;
        let confirmed = Confirmed {
            api: Api(self),
            keeper: self,
            action: page.action,
            targets: &targets,
            shown: Some(&page.shown),
            id: &id,
            passkey: "passkey",
            passkey_id: &self.passkey,
        };
        Ok(serde_json::to_string(&confirmed.settle_all().await)?)
    }
}

/// The content of a page, and what to `remember` of it.
fn page_of(
    content: page::Markup,
    id: &str,
    action: Action,
    shown: Vec<Shown>,
    targets: Vec<Target>,
) -> Result<String, JsError> {
    let content = content.into_string() + &page::remembered(id).into_string();
    let remember = Remembered {
        action,
        shown,
        targets,
    };
    Ok(json!({ "content": content, "remember": serde_json::to_string(&remember)? }).to_string())
}

/// What is open, between the two parts of the list.
#[wasm_bindgen]
pub struct Opened(list::Opened);

#[wasm_bindgen]
impl Opened {
    /// What to show until the list is there.
    pub fn content(&self) -> String {
        page::opened(&self.0).into_string()
    }
}

fn site(guichet: Option<String>) -> Result<Site, JsError> {
    Ok(Site {
        reach: "Only you can sign in",
        guichet: guichet.map(|url| Url::parse(&url)).transpose()?,
        repositories: Vec::new(),
    })
}

/// A page that says what is left to set up. `problems` is a [`Setup`] as JSON.
#[wasm_bindgen]
pub fn setup(problems: &str) -> Result<String, JsError> {
    let problems = serde_json::from_str(problems)?;
    Ok(page::setup_page(&problems, &site(None)?))
}

/// What the pages load.
#[wasm_bindgen]
pub fn asset(name: &str) -> Option<String> {
    let text = match name {
        "/page.js" => page::SCRIPT,
        "/choice.js" => page::CHOICE,
        "/page.css" => page::STYLE,
        _ => return None,
    };
    Some(text.into())
}
