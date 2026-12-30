//! What the hosted Worker runs. Its JavaScript is the [`Outside`]: it holds the app's key,
//! talks to GitHub and saves. Everything that decides is here.

use super::*;
use crate::desk::{Action, Confirmed, Keeper, MAX_TARGETS, Outcome, Shown, Target, check};
use crate::done::{GoAhead, Rules};
use crate::github::{Answer, Api, Host, MarkError, UNAVAILABLE};
use crate::journal::Entry;
use crate::later::{Later, can_wait, go_ahead};
use crate::link::Wanted;
use crate::page::{Setup, Site};
use crate::pending::{self, Known, Memory, Pending, Progress};
use crate::settings::WhenDone;
use crate::view::{Own, asked, asks, withdrawable};
use futures_util::future::{Either, select};
use jdx_err::Report;
use jiff::Timestamp;
use serde::Serialize;
use serde_json::{Value, json};
use std::pin::pin;
use std::time::Duration;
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

    /// Send a query to GraphQL, with a token that can only read, but issues too.
    #[wasm_bindgen(method, catch)]
    async fn query(this: &Outside, repository: &str, body: &str) -> Result<Reply, JsValue>;

    /// Send a check run. The error has `unsent` only if it certainly wasn't sent.
    #[wasm_bindgen(method, catch)]
    async fn mark(this: &Outside, repository: &str, body: &str) -> Result<Reply, JsValue>;

    /// Save an entry of the log, and wait until it is on the disk.
    #[wasm_bindgen(method, catch)]
    async fn log(this: &Outside, entry: &str) -> Result<JsValue, JsValue>;

    /// Every entry of the log, each as text.
    #[wasm_bindgen(method, catch)]
    fn entries(this: &Outside) -> Result<Vec<String>, JsValue>;

    /// Those about one pull request.
    #[wasm_bindgen(method, catch, js_name = entriesOf)]
    fn entries_of(this: &Outside, repository: &str, number: f64) -> Result<Vec<String>, JsValue>;

    /// Milliseconds since 1970.
    #[wasm_bindgen(method)]
    fn now(this: &Outside) -> f64;

    /// Wait until nobody else marks or withdraws anything.
    #[wasm_bindgen(method, catch, js_name = takeTurn)]
    async fn take_turn(this: &Outside) -> Result<Release, JsValue>;

    #[wasm_bindgen(method, catch)]
    async fn pause(this: &Outside, milliseconds: f64) -> Result<JsValue, JsValue>;

    /// Milliseconds between two looks after a mark, and how long GitHub gets to merge.
    #[wasm_bindgen(method, getter)]
    fn pace(this: &Outside) -> f64;
    #[wasm_bindgen(method, getter, js_name = toMerge)]
    fn to_merge(this: &Outside) -> f64;

    /// The go-aheads, each as text. `table` is "pending" or "known".
    #[wasm_bindgen(method, catch)]
    fn all(this: &Outside, table: &str) -> Result<Vec<String>, JsValue>;
    /// The pull request of each go-ahead, as `[repository, number]` in JSON. This works even
    /// if a go-ahead itself can't be read.
    #[wasm_bindgen(method, catch)]
    fn keys(this: &Outside, table: &str) -> Result<Vec<String>, JsValue>;
    #[wasm_bindgen(method, catch)]
    fn get(
        this: &Outside,
        table: &str,
        repository: &str,
        number: f64,
    ) -> Result<Option<String>, JsValue>;
    #[wasm_bindgen(method, catch)]
    fn save(
        this: &Outside,
        table: &str,
        repository: &str,
        number: f64,
        text: &str,
    ) -> Result<(), JsValue>;
    #[wasm_bindgen(method, catch)]
    fn remove(this: &Outside, repository: &str, number: f64) -> Result<(), JsValue>;

    type Release;
    #[wasm_bindgen(method)]
    fn release(this: &Release);

    #[wasm_bindgen(js_namespace = Date, js_name = now)]
    fn clock() -> f64;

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
    /// Empty if there is none. Then every go-ahead is over.
    passkey: String,
    /// Where "merge it when it's done" is on.
    when_done: Option<WhenDone>,
    progress: Progress,
}

impl Host for Program {
    async fn read(&self, repository: &str, path: &str) -> Result<Answer> {
        (self.outside.read(repository, path).await)
            .map(Answer::from)
            .map_err(|e| problem(e).0)
    }

    async fn query(&self, repository: &str, body: &Value) -> Result<Answer> {
        (self.outside.query(repository, &body.to_string()).await)
            .map(Answer::from)
            .map_err(|e| problem(e).0)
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
        Timestamp::from_millisecond(self.outside.now() as i64).expect("the clock works")
    }

    async fn log(&self, entry: &Entry) -> Result<()> {
        let entry = serde_json::to_string(entry)?;
        (self.outside.log(&entry).await)
            .map(drop)
            .map_err(|e| problem(e).0)
    }

    fn entries(&self) -> Result<Vec<Entry>> {
        read_entries(self.outside.entries())
    }

    fn drop_go_ahead(&self, target: &Target, keeps: Option<&str>, all: &[Target]) -> Result<bool> {
        pending::drop_go_ahead(self, target, keeps, all)
    }
}

fn read_entries(entries: Result<Vec<String>, JsValue>) -> Result<Vec<Entry>> {
    let entries = entries.map_err(|e| problem(e).0)?;
    // An approval that can't be read could be one to take back, so none is left out.
    (entries.iter())
        .map(|entry| serde_json::from_str(entry).wrap_err("the log has an invalid entry"))
        .collect()
}

/// Lets the next one mark or withdraw something.
pub struct Turn(Option<Release>);

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(release) = &self.0 {
            release.release();
        }
    }
}

const PENDING: &str = "pending";
const KNOWN: &str = "known";
/// A row can have 2 MB.
const MAX_ROW: usize = 1_500_000;
/// Go-aheads that are looked at. Each takes about 180 requests an hour of the 5000 that
/// GitHub allows.
const MAX_GOING: usize = 15;
/// After this long, a round leaves the rest to the next one. A Worker can run for 15 minutes.
const MAX_ROUND: Duration = Duration::from_secs(8 * 60);

impl Memory for Program {
    type Turn<'a> = Turn;

    async fn turn(&self) -> Turn {
        Turn(self.outside.take_turn().await.ok())
    }

    fn rules(&self, repository: &str) -> Option<Rules> {
        self.when_done.as_ref()?.rules(repository)
    }

    fn has_passkey(&self, id: &str) -> Result<bool> {
        Ok(!id.is_empty() && self.passkey == id)
    }

    fn get(&self, repository: &str, number: u64) -> Result<Option<Pending>> {
        let text = (self.outside.get(PENDING, repository, number as f64)).map_err(|e| problem(e).0);
        text?.map(|text| read_pending(&text)).transpose()
    }

    fn save(&self, pending: &Pending) -> Result<()> {
        let text = serde_json::to_string(pending)?;
        (self.outside)
            .save(PENDING, &pending.repository, pending.number as f64, &text)
            .map_err(|e| problem(e).0)
    }

    fn remove(&self, repository: &str, number: u64) -> Result<()> {
        (self.outside.remove(repository, number as f64)).map_err(|e| problem(e).0)
    }

    fn entries_of(&self, repository: &str, number: u64) -> Result<Vec<Entry>> {
        read_entries(self.outside.entries_of(repository, number as f64))
    }

    fn progress(&self) -> &Progress {
        &self.progress
    }

    fn known(&self, pending: &Pending) -> Known {
        // What couldn't be saved is only here.
        (self.progress.of(pending))
            .or_else(|| {
                let saved = (self.outside).get(KNOWN, &pending.repository, pending.number as f64);
                serde_json::from_str(&saved.ok()??).ok()
            })
            .filter(|known| known.confirmation == pending.confirmation)
            .unwrap_or_default()
    }

    fn remember(&self, pending: &Pending, known: Known) {
        self.progress.set(pending, known.clone());
        let mut text = serde_json::to_string(&known).unwrap_or_default();
        if text.len() > MAX_ROW {
            let before = known.before.map(|before| before.without_files());
            text = serde_json::to_string(&Known { before, ..known }).unwrap_or_default();
        }
        // Without it, the next look only reads more, or the log has it.
        let _ = (self.outside).save(KNOWN, &pending.repository, pending.number as f64, &text);
    }

    async fn pause(&self) {
        let _ = self.outside.pause(self.outside.pace()).await;
    }

    fn to_merge(&self) -> Duration {
        Duration::from_millis(self.outside.to_merge() as u64)
    }

    fn elapsed(&self) -> Duration {
        Duration::from_millis(clock() as u64)
    }

    async fn within<T>(&self, limit: Duration, work: impl Future<Output = T>) -> Option<T> {
        let over = pin!(self.outside.pause(limit.as_millis() as f64));
        match select(pin!(work), over).await {
            Either::Left((done, _)) => Some(done),
            Either::Right(_) => None,
        }
    }
}

fn read_pending(text: &str) -> Result<Pending> {
    serde_json::from_str(text).wrap_err("its go-ahead can't be read")
}

impl Program {
    fn all_pending(&self) -> Result<Vec<Result<Pending>>> {
        let all = self.outside.all(PENDING).map_err(|e| problem(e).0)?;
        Ok(all.iter().map(|text| read_pending(text)).collect())
    }

    /// The pull requests that have a go-ahead, also those whose go-ahead can't be read.
    fn with_go_ahead(&self) -> Result<Vec<(String, u64)>> {
        let keys = self.outside.keys(PENDING).map_err(|e| problem(e).0)?;
        keys.iter()
            .map(|key| serde_json::from_str(key).wrap_err("a go-ahead has no pull request"))
            .collect()
    }

    /// Remove the go-aheads that needed the owner and whose pull request isn't open
    /// anymore. Nothing looks at them.
    async fn tidy(&self, opened: &list::Opened) {
        let closed =
            |one: &Pending| !needs_a_look(one) && opened.is_closed(&one.repository, one.number);
        let found: Vec<_> = (self.all_pending().into_iter().flatten().flatten())
            .filter(closed)
            .collect();
        if found.is_empty() {
            return;
        }
        let _turn = self.turn().await;
        for one in found {
            // It can have been replaced meanwhile.
            if self
                .get(&one.repository, one.number)
                .ok()
                .flatten()
                .as_ref()
                == Some(&one)
            {
                let _ = self.remove(&one.repository, one.number);
            }
        }
    }
}

/// Whether there is anything left to look at.
fn needs_a_look(pending: &Pending) -> bool {
    pending.marked.is_some() || pending.asks.is_empty()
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
    /// credential. `when_done` are the settings for "merge it when it's done".
    #[wasm_bindgen(constructor)]
    pub fn new(
        outside: Outside,
        repositories: &str,
        app: &str,
        guichet: Option<String>,
        passkey: String,
        when_done: Option<String>,
    ) -> Result<Program, JsError> {
        let site = Site {
            repositories: serde_json::from_str(repositories)?,
            ..site(guichet)?
        };
        Ok(Self {
            outside,
            app: app.parse()?,
            passkey,
            // If it can't be read, it is off. The setup says so before anything else.
            when_done: when_done.and_then(|text| when_done_of(&text, &site.repositories).ok()),
            site,
            progress: Progress::default(),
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
            let found = withdrawable(
                Api(self),
                self.entries(),
                &pulls,
                refused,
                |name, number| {
                    // If that can't be read, it may have one.
                    !matches!(self.get(name, number), Ok(None))
                },
            );
            let found = found.await;
            let targets = (found.approvals.iter()).flat_map(|a| a.targets.clone());
            let main = page::withdraw(&found.approvals, found.left, &found.refused, &self.site);
            (main, Vec::new(), targets.collect())
        } else {
            let own = |repository: &str, pull: &github::Pull| {
                Ok(Own {
                    can_wait: can_wait(self, repository, pull),
                    asks: go_ahead(self, repository, pull.number)?.and_then(asks),
                })
            };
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
            self.tidy(&opened.0).await;
            let listing = list::list(Api(self), self, &opened.0, self.with_go_ahead()).await;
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
        // The page of an approval has the button for a go-ahead too.
        let asked = match action {
            Action::WhenDone => Action::Approve,
            action => action,
        };
        if asked != page.action || !targets.iter().all(|t| page.targets.contains(t)) {
            return Err(JsError::new(
                "this isn't what the page showed. Load it again",
            ));
        }
        Ok(serde_json::to_string(&targets)?)
    }

    /// What a go-ahead for the target that was checked would be, as `go`, and what it
    /// `covers`. The owner sees that before the passkey is asked for.
    pub async fn when_done(&self, targets: String, remembered: String) -> Result<String, JsError> {
        let targets: Vec<Target> = serde_json::from_str(&targets)?;
        let page: Remembered = serde_json::from_str(&remembered)?;
        let [target] = &targets[..] else {
            return Err(JsError::new("a go-ahead is for one pull request at a time"));
        };
        self.has_room(target).map_err(told)?;
        let shown = page.shown.iter().find(|shown| shown.target == *target);
        let shown = shown.ok_or(JsError::new("it wasn't on the page"))?;
        let decided = pending::decided(self, target).map_err(told)?;
        let go = pending::go_ahead(Api(self), self, target, Some(shown)).await;
        let (go, covers) = go.map_err(told)?;
        let go = serde_json::to_string(&Asked { go, decided })?;
        if go.len() > MAX_ROW {
            return Err(JsError::new("it is too large to be merged later"));
        }
        Ok(json!({ "go": go, "covers": covers }).to_string())
    }

    /// Give the go-ahead that a passkey confirmed. `go` is from [`Program::when_done`], and
    /// was never in the browser. The caller has the turn. Returns the same as
    /// [`Program::carry_out`].
    pub async fn give(&self, targets: String, go: String, id: String) -> Result<String, JsError> {
        let targets: Vec<Target> = serde_json::from_str(&targets)?;
        let Asked { go, decided } = serde_json::from_str(&go)?;
        let [target] = &targets[..] else {
            return Err(JsError::new("a go-ahead is for one pull request at a time"));
        };
        let allowed = || -> Result<()> {
            self.has_room(target)?;
            jdx_err::ensure!(
                pending::decided(self, target)? == decided,
                "something else was decided about it meanwhile. Load the page again"
            );
            Ok(())
        };
        let outcome = match allowed() {
            Ok(()) => pending::give(self, target, go, &id, "passkey", &self.passkey).await,
            Err(e) => Outcome {
                target: target.clone(),
                done: false,
                unclear: false,
                marked: false,
                message: format!("{e:#}"),
            },
        };
        Ok(serde_json::to_string(&[outcome])?)
    }

    /// Refuse one more go-ahead than can be looked at.
    fn has_room(&self, target: &Target) -> Result<()> {
        let others = (self.all_pending()?.iter().flatten())
            .filter(|one| (&one.repository, one.number) != (&target.repository, target.number))
            .filter(|one| needs_a_look(one))
            .count();
        jdx_err::ensure!(
            others < MAX_GOING,
            "{MAX_GOING} pull requests wait to be merged already, and more can't be looked at"
        );
        Ok(())
    }

    /// Look at every go-ahead once. A problem with one doesn't stop the others. Only one
    /// round may run at a time.
    pub async fn round(&self, recovery_only: bool) -> Result<(), JsError> {
        let all = self.all_pending().map_err(told)?;
        self.progress.keep_only(&all);
        let mut all: Vec<_> = all.into_iter().flatten().filter(needs_a_look).collect();
        // Discovery failed. Only attend to marks that may need withdrawal.
        if recovery_only {
            all.retain(|one| one.marked.is_some());
        }
        // A mark that may be left comes first, and then what nobody has looked at for the
        // longest time.
        all.sort_by_key(|one| (one.marked.is_none(), self.known(one).looked_at));
        let began = self.elapsed();
        let later = Later {
            api: Api(self),
            memory: self,
        };
        for pending in all {
            if self.elapsed().saturating_sub(began) >= MAX_ROUND {
                break;
            }
            if let Err(e) = later.attend(&pending).await {
                // If that can't be kept either, the next round tries again.
                let _ = later.failed(&pending, &format!("{e:#}")).await;
            }
        }
        Ok(())
    }

    /// Whether anything has to be looked at.
    pub fn needs_a_look(&self) -> Result<bool, JsError> {
        let all = self.all_pending().map_err(told)?;
        Ok(all.iter().flatten().any(needs_a_look))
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

/// A go-ahead that waits for the passkey.
#[derive(Serialize, Deserialize)]
struct Asked {
    go: GoAhead,
    /// How much was decided about the pull request before it.
    decided: usize,
}

fn when_done_of(text: &str, repositories: &[String]) -> Result<WhenDone> {
    // The error itself could quote the setting.
    let when_done: WhenDone =
        serde_json::from_str(text).map_err(|_| err!("it has to be JSON as in the guide"))?;
    when_done.check(repositories)?;
    Ok(when_done)
}

/// What is wrong with the settings for "merge it when it's done".
#[wasm_bindgen]
pub fn when_done_problem(text: &str, repositories: &str) -> Option<String> {
    let Ok(repositories) = serde_json::from_str::<Vec<String>>(repositories) else {
        return Some("REPOSITORIES can't be read".into());
    };
    (when_done_of(text, &repositories).err()).map(|error| format!("{error:#}"))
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
