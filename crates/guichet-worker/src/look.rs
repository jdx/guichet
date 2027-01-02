//! Looking at what notifications are about, to see who had the last word.
//!
//! A notification only says that something happened. Whether someone is waiting for
//! the user is on GitHub, and the user's own answers never send one.

use crate::budget::{Lookups, MOST_REQUESTS};
use crate::over;
use crate::work::{follow, follow_to, is_inaccessible};
use guichet_core::{Link, beginning};
use guichet_github::{GitHub, Response};
use guichet_store::{Due, Look, State, Store};
use jdx_err::{Result, WrapErr, bail};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// Nothing tells guichet that the user has answered, so it looks again.
const AGAIN: SignedDuration = SignedDuration::from_mins(10);
/// For some seconds after a review, GitHub can still answer as if nothing changed.
const SETTLED: SignedDuration = SignedDuration::from_mins(2);
const AFTER_FAILURE: SignedDuration = SignedDuration::from_mins(30);
/// The user may have given the app more access. GitHub only says so if it sends events.
const WITHOUT_ACCESS: SignedDuration = SignedDuration::from_hours(6);
const PER_PAGE: i64 = 100;
/// So many pages with nothing but machines are read for one item.
const MOST_PAGES: i64 = 10;

/// Never pass raw host answers to storage. Only identifiers, timestamps and
/// coverage survive this projection, even if the host adds extra fields.
pub(crate) async fn private_inventory(
    github: &impl GitHub,
    owner: &str,
    turn: u32,
) -> Option<String> {
    #[derive(Deserialize, serde::Serialize)]
    struct Inventory {
        #[serde(skip_deserializing)]
        owner: String,
        all: bool,
        checked: u64,
        failed: u64,
        rows: Vec<(String, Timestamp)>,
    }
    let answer = github.private_issues(owner, turn).await.ok()?;
    let mut scan: Inventory = serde_json::from_str(&answer).ok()?;
    scan.owner = owner.to_owned();
    let mut seen = std::collections::HashSet::new();
    for (name, _) in &scan.rows {
        if name.split_once('/')?.0 != owner || Link::parse(name).is_none() || !seen.insert(name) {
            return None;
        }
    }
    serde_json::to_string(&scan)
        .ok()
        .filter(|s| s.len() <= 150_000)
}

/// Look at what is due. An `Err` is about the run, or about the last item. That one
/// is tried again later, so it can't hold up the others.
///
/// `machines` are the names of machines that GitHub takes for people, with commas.
pub async fn run(
    github: &Lookups<impl GitHub>,
    store: &Store,
    machines: &str,
    clock: impl Fn() -> Timestamp,
) -> Result<()> {
    if github.has_app() {
        store.look_at_unexplained(clock()).await?;
    }
    let due = store
        .due_conversations(clock(), MOST_REQUESTS as usize, github.has_app())
        .await?;
    if due.is_empty() {
        return Ok(());
    }
    let me = github.me(store, clock()).await?;
    let people = People::new(&me, machines);
    for at in &due {
        let now = clock();
        if github.is_half_spent(now) {
            break;
        }
        match look(github, at, &people, now).await {
            Ok(look) => {
                // Someone may have claimed it during the look, and their claim can't end
                // before it began.
                let now = clock();
                let again = match at.was_notified() {
                    // It may have come too early to see what the event was about, also if that
                    // was the user's answer to someone who seems to wait.
                    _ if at.has_changed() => Some(now + SETTLED),
                    _ if at.waits(&look) => Some(now + AGAIN),
                    true => Some(now + SETTLED),
                    false => match look {
                        Look::Hidden {
                            can_change: true, ..
                        } => Some(now + WITHOUT_ACCESS),
                        _ => None,
                    },
                };
                store.looked(at, &look, again, now).await?;
            }
            // Most likely, GitHub fails or refuses. So this doesn't ask for the next one
            // right away.
            Err(err) => {
                let failed = Look::Failed(format!("{err:#}"));
                store
                    .looked(at, &failed, Some(now + AFTER_FAILURE), now)
                    .await?;
                return Err(err);
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct User {
    pub login: String,
    #[serde(rename = "type")]
    pub kind: String,
}

/// An issue, pull request or discussion.
#[derive(Deserialize)]
struct Thing {
    /// `None` if the account was deleted.
    user: Option<User>,
    state: String,
    comments: i64,
    created_at: Timestamp,
    #[serde(default)]
    body: Option<String>,
    /// GitHub doesn't have this for discussions.
    #[serde(default)]
    closed_at: Option<Timestamp>,
    /// Where it is now.
    #[serde(default)]
    html_url: Option<String>,
}

/// A comment or a review.
#[derive(Deserialize)]
pub(crate) struct Post {
    pub user: Option<User>,
    /// A review that isn't submitted yet has no time.
    #[serde(alias = "submitted_at")]
    pub created_at: Option<Timestamp>,
    /// A review can be without one, if all it says is on the code.
    #[serde(default)]
    pub body: Option<String>,
}

/// What a person wrote.
pub(crate) struct Word {
    pub who: String,
    pub at: Timestamp,
    pub text: Option<String>,
}

pub(crate) struct People<'a> {
    me: &'a str,
    machines: Vec<&'a str>,
}

impl<'a> People<'a> {
    /// `machines` are separated by commas.
    pub fn new(me: &'a str, machines: &'a str) -> Self {
        let machines = machines.split(',').map(str::trim).collect();
        Self { me, machines }
    }

    pub fn is_me(&self, word: &Word) -> bool {
        self.is_my_name(&word.who)
    }

    pub fn is_my_name(&self, who: &str) -> bool {
        who.eq_ignore_ascii_case(self.me)
    }

    pub fn is_mine(&self, post: &Post) -> bool {
        let user = post.user.as_ref();
        user.is_some_and(|user| self.is_my_name(&user.login))
    }

    pub fn is_machine(&self, who: &str) -> bool {
        self.machines.iter().any(|m| who.eq_ignore_ascii_case(m))
    }

    /// `None` if a machine wrote it.
    pub fn word(&self, post: Post) -> Option<Word> {
        let who = match post.user {
            Some(user) if user.kind == "User" => user.login,
            Some(_) => return None,
            None => "ghost".into(),
        };
        if self.is_machine(&who) {
            return None;
        }
        Some(Word {
            who,
            at: post.created_at?,
            text: post.body,
        })
    }
}

/// What to send next time, to hear whether anything has changed.
///
/// GitHub ties an `ETag` to the token, and an app gets a new one every hour. `Last-Modified`
/// isn't tied to it, but only knows seconds. So it has to be some time ago, or a change in
/// the same second would go unnoticed. Discussions have none.
fn mark(res: &Response, changes_token: bool, now: Timestamp) -> Option<String> {
    let modified = res.header("last-modified").filter(|modified| {
        let at = jiff::fmt::rfc2822::parse(modified);
        changes_token && at.is_ok_and(|at| now.duration_since(at.timestamp()) >= SETTLED)
    });
    modified.or(res.header("etag")).map(Into::into)
}

/// Comes before the mark of a private look. That one saved no text, so if the repository becomes
/// public, "nothing has changed" would be the wrong answer.
const PRIVATE: &str = "private ";

/// GitHub for one private repository.
struct Private<'a, G> {
    github: &'a G,
    repo_id: i64,
    /// How its paths begin, such as `repos/example/widget/`.
    own: String,
}

impl<G: GitHub> GitHub for Private<'_, G> {
    async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        let res = self.github.get_private(self.repo_id, path, etag).await?;
        // What is written there can link another repository, which this login can't read.
        if !path.starts_with(&self.own) && (res.status == 404 || is_inaccessible(&res)) {
            return self.github.get(path, etag).await;
        }
        Ok(res)
    }
}

fn only_machines() -> Look {
    Look::Hidden {
        why: "it has too many comments from machines".into(),
        can_change: false,
    }
}

fn gone() -> Look {
    Look::Hidden {
        why: "it is gone, or was moved to where guichet can't see it".into(),
        can_change: false,
    }
}

async fn look(
    github: &Lookups<impl GitHub>,
    at: &Due,
    people: &People<'_>,
    now: Timestamp,
) -> Result<Look> {
    let kind = match at.kind.as_str() {
        "Discussion" => "discussions",
        _ => "issues",
    };
    // If the last word was from someone who counts as a machine now, it has to be read
    // again, even if nothing changed.
    let outdated = at
        .word_by
        .as_deref()
        .is_some_and(|who| people.is_machine(who));
    let may_be_over = over::may_be(at, now);
    let etag = at.etag.as_deref().filter(|_| !outdated && !may_be_over);
    // A notification can have said something else since the last look. Then it is read again in
    // full, because "nothing has changed" doesn't correct that.
    let was_private = etag.and_then(|etag| etag.strip_prefix(PRIVATE));
    let (mut public, mut private) = match (was_private, at.was_private()) {
        (None, false) => (etag, None),
        (Some(etag), true) => (None, Some(etag)),
        _ => (None, None),
    };
    let mut path = format!("repos/{}/{kind}/{}", at.repo, at.number);
    let mut repo_id = at.repo_id;
    for _ in 0..3 {
        // This login can only read what is public. So whatever it can read isn't private now.
        let (res, place) = follow_to(github, &path, public).await?;
        let is_private = match res.status {
            404 => is_private(github, &place).await?,
            403 if is_inaccessible(&res) => is_private(github, &place).await?,
            _ => false,
        };
        if !is_private {
            let state = State {
                etag: mark(&res, github.has_app(), now),
                ..State::default()
            };
            return understand(github, res, &place, at, people, state, now).await;
        }
        // An issue can have been moved since its notification. GitHub redirects to the new
        // repository's ID.
        repo_id = repo_of(&place).unwrap_or(repo_id);
        if let Some(why) = github.no_access(repo_id, &at.kind).await? {
            let can_change = true;
            return Ok(Look::Hidden { why, can_change });
        }
        let own = place.rsplitn(3, '/').nth(2).unwrap_or(&place);
        let own = format!("{own}/");
        let login = Private {
            github,
            repo_id,
            own,
        };
        let (res, place) = follow_to(&login, &place, private).await?;
        // Only who can read the old repository is redirected from there. This login is for that one
        // alone, and the new one can be public, so start again there.
        if repo_of(&place).is_some_and(|new| new != repo_id) {
            (path, public, private) = (place, None, None);
            continue;
        }
        let state = State {
            etag: mark(&res, true, now).map(|mark| format!("{PRIVATE}{mark}")),
            private: true,
            ..State::default()
        };
        return understand(&login, res, &place, at, people, state, now).await;
    }
    bail!("GitHub redirected too often");
}

/// The repository in a path that GitHub redirected to, such as `repositories/5/issues/7`.
fn repo_of(place: &str) -> Option<i64> {
    let (id, _) = place.strip_prefix("repositories/")?.split_once('/')?;
    id.parse().ok()
}

/// Whether the repository of `place` is private now, or gone. What a notification said about it
/// can be outdated.
async fn is_private(github: &impl GitHub, place: &str) -> Result<bool> {
    #[derive(Deserialize)]
    struct Repository {
        private: bool,
    }
    // `repos/OWNER/NAME/issues/7`, or `repositories/5/issues/7` after a redirect.
    let Some(repo) = place.rsplitn(3, '/').nth(2) else {
        bail!("GitHub redirected to something else");
    };
    let repo = follow(github, repo, None).await?;
    match repo.status {
        404 | 410 | 451 => Ok(true),
        _ => Ok(read::<Repository>(&repo)?.private),
    }
}

/// `res` is GitHub's answer for `path`, and `github` can read the rest of it. `state` has what
/// is known about the answer so far.
async fn understand(
    github: &impl GitHub,
    res: Response,
    path: &str,
    at: &Due,
    people: &People<'_>,
    mut state: State,
    now: Timestamp,
) -> Result<Look> {
    let thing: Thing = match res.status {
        304 => return Ok(Look::Unchanged),
        404 | 410 | 451 => return Ok(gone()),
        _ => read(&res)?,
    };
    state.closed = thing.state != "open";
    state.mine = thing
        .user
        .as_ref()
        .is_some_and(|user| people.is_my_name(&user.login));
    state.closed_at = thing.closed_at.filter(|_| state.closed);
    let opening = thing.created_at;
    state.created_at = (!state.private).then_some(opening);
    // GitHub doesn't say when a discussion was closed, only that it was after this.
    state.open_at = if state.closed {
        at.open_at()
    } else {
        Some(now)
    };
    let post = Post {
        user: thing.user,
        created_at: Some(opening),
        body: thing.body,
    };
    let mut words = Vec::from_iter(people.word(post));
    let last = (thing.comments + PER_PAGE - 1) / PER_PAGE;
    let Some(comments) = newest(github, people, &format!("{path}/comments"), last).await? else {
        return Ok(only_machines());
    };
    let place = thing.html_url.as_deref().and_then(Link::parse);
    let repo = place.map_or_else(|| at.repo.clone(), |place| place.repo);
    let (all, comments) = (comments.all, comments.words);
    state.over = over::is_over(github, at, &repo, people, &comments, all, now).await;
    words.extend(comments);
    let mut all = all;
    if at.kind == "PullRequest" {
        // GitHub lists each comment on the code as a review too, also replies.
        // Where it is now, like the comments.
        let path = reviews_of(path);
        let Some(reviews) = newest(github, people, &path, 1).await? else {
            return Ok(only_machines());
        };
        words.extend(reviews.words);
        all &= reviews.all;
    }

    state.answered = if words.iter().any(|word| people.is_me(word)) {
        Some(true)
    } else {
        all.then_some(false)
    };
    if let Some(word) = words.into_iter().max_by_key(|word| word.at) {
        state.waiting = !people.is_me(&word)
            && match state.closed_at {
                Some(closed) => word.at > closed,
                // If this can't tell, it is better to show too much.
                None => !state.closed || word.at > state.open_at.unwrap_or(opening),
            };
        // Nobody reads the others, and a private one stays on GitHub.
        let text = word.text.filter(|_| state.waiting && !state.private);
        state.text = text.as_deref().and_then(beginning);
        state.word = Some((word.who, word.at));
    }
    Ok(Look::Seen(state))
}

struct Newest {
    words: Vec<Word>,
    /// There is nothing older from people.
    all: bool,
}

/// What people wrote on the last page that has anything from them. The oldest entries
/// are on the first page. `None` if there are too many pages with only machines.
async fn newest(
    github: &impl GitHub,
    people: &People<'_>,
    path: &str,
    last: i64,
) -> Result<Option<Newest>> {
    let mut number = last;
    let mut knows_last = false;
    let mut pages = 0;
    while number > 0 {
        if pages == MOST_PAGES {
            return Ok(None);
        }
        let page = format!("{path}?per_page={PER_PAGE}&page={number}");
        let res = follow(github, &page, None).await?;
        // There can be more pages than expected.
        let more = res.last_page().filter(|last| *last > number && !knows_last);
        knows_last = true;
        if let Some(last) = more {
            number = last;
            continue;
        }
        pages += 1;
        let posts: Vec<Post> = read(&res)?;
        let words: Vec<Word> = posts.into_iter().filter_map(|p| people.word(p)).collect();
        if !words.is_empty() {
            let all = number == 1;
            return Ok(Some(Newest { words, all }));
        }
        number -= 1;
    }
    Ok(Some(Newest {
        words: Vec::new(),
        all: true,
    }))
}

pub(crate) fn read<T: DeserializeOwned>(res: &Response) -> Result<T> {
    if res.status != 200 {
        bail!("GitHub answered {}", res.status);
    }
    serde_json::from_str(&res.body).wrap_err("GitHub's answer is unreadable")
}

/// Where GitHub has the reviews of a pull request that was read as an issue.
/// Only the last part says what it is: a repository can be called `issues` too.
fn reviews_of(path: &str) -> String {
    match path.rsplit_once("/issues/") {
        Some((repo, number)) => format!("{repo}/pulls/{number}/reviews"),
        None => format!("{path}/reviews"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use guichet_core::{Facts, Kind, Start, Subject, Worker};
    use guichet_store::{Found, ready};
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    /// Answers with these bodies, and with 404 to everything else. The `ETag` is the
    /// body itself.
    #[derive(Default)]
    struct Fake {
        pages: RefCell<HashMap<String, String>>,
        requests: RefCell<Vec<String>>,
        left: Cell<i64>,
        /// The app can read these pages in private repositories.
        secret: RefCell<HashMap<String, String>>,
        /// Why it can't.
        refuses: Cell<Option<&'static str>>,
        etags: RefCell<Vec<Option<String>>>,
    }

    impl GitHub for Fake {
        async fn no_access(&self, repo_id: i64, _: &str) -> Result<Option<String>> {
            assert!([5, 6].contains(&repo_id));
            Ok(self.refuses.get().map(Into::into))
        }

        async fn get_private(&self, id: i64, path: &str, etag: Option<&str>) -> Result<Response> {
            assert!([5, 6].contains(&id) && self.refuses.get().is_none());
            // A token for one repository can't read another.
            let is_other = (id == 6) != path.starts_with("repositories/6/");
            self.requests.borrow_mut().push(format!("private {path}"));
            self.etags.borrow_mut().push(etag.map(Into::into));
            let body = self.secret.borrow().get(path).cloned();
            let (status, body) = match body.filter(|_| !is_other) {
                Some(to) if to.starts_with("https:") => {
                    return Ok(Response::new(301, &[("location", to)], "{}".into()));
                }
                Some(body) if etag == Some(&body) => (304, body),
                Some(body) if body.starts_with(r#"{"message""#) => (403, body),
                Some(body) => (200, body),
                None => (404, "{}".into()),
            };
            Ok(Response::new(status, &[("etag", body.clone())], body))
        }

        async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
            self.requests.borrow_mut().push(path.into());
            let body = self.pages.borrow().get(path).cloned();
            let (status, body) = match body {
                Some(body) if body == "broken" => (500, body),
                Some(body) if body.starts_with(r#"{"message""#) => (403, body),
                Some(to) if to.starts_with("https:") => {
                    return Ok(Response::new(301, &[("location", to)], "{}".into()));
                }
                Some(body) if etag == Some(&body) => (304, body),
                Some(body) => (200, body),
                None => (404, "{}".into()),
            };
            let used_up = status == 403 && body.contains("used up");
            let left = if used_up { 0 } else { self.left.get() };
            let mut headers = vec![
                ("etag", body.clone()),
                ("x-ratelimit-limit", "5000".into()),
                ("x-ratelimit-remaining", left.to_string()),
            ];
            if status == 403 && body.contains("wait") {
                headers.push(("retry-after", "60".into()));
            }
            Ok(Response::new(status, &headers, body))
        }
    }

    fn time(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    fn user(login: &str) -> String {
        let kind = if login.ends_with("[bot]") {
            "Bot"
        } else {
            "User"
        };
        format!(r#"{{"login":"{login}","type":"{kind}"}}"#)
    }

    struct World {
        machines: Cell<&'static str>,
        fake: Fake,
        store: Store,
    }

    impl World {
        fn new() -> Self {
            let fake = Fake::default();
            fake.left.set(5000);
            fake.pages.borrow_mut().insert("user".into(), user("me"));
            Self {
                machines: Cell::new("robot, other-robot"),
                fake,
                store: Store::in_memory().unwrap(),
            }
        }

        fn answer(&self, path: &str, body: String) {
            let path = format!("repos/example/widget/{path}");
            self.fake.pages.borrow_mut().insert(path, body);
        }

        /// Someone opened it at 100. These are the comments since then.
        fn thing(&self, path: &str, by: &str, closed: Option<i64>, comments: &[(&str, i64)]) {
            let updated = comments.iter().map(|c| c.1).chain(closed).max();
            let thing = serde_json::json!({
                "user": serde_json::from_str::<serde_json::Value>(&user(by)).unwrap(),
                "state": if closed.is_some() { "closed" } else { "open" },
                "comments": comments.len(),
                "created_at": time(100),
                "body": "Opened",
                "updated_at": time(updated.unwrap_or(100)),
                "closed_at": closed.filter(|_| !path.starts_with("discussions")).map(time),
            });
            self.answer(path, thing.to_string());
            for (i, page) in comments.chunks(100).enumerate() {
                let path = format!("{path}/comments?per_page=100&page={}", i + 1);
                self.answer(&path, posts(page, "created_at"));
            }
        }

        fn notify(&self, kind: &str, number: u32, second: i64) {
            let check = ready(self.store.begin_check(Kind::Quick, time(second))).unwrap();
            let path = match kind {
                "PullRequest" => "pulls",
                "Discussion" => "discussions",
                _ => "issues",
            };
            let body = format!(
                r#"[{{"id":"{number}","updated_at":"{}","reason":"mention","subject":{{
                  "title":"x","type":"{kind}",
                  "url":"https://api.github.com/repos/example/widget/{path}/{number}"}},
                  "repository":{{"id":5,"full_name":"example/widget"}}}}]"#,
                time(second),
            );
            ready(self.store.save_page(check, &body, time(second))).unwrap();
        }

        /// GitHub sends an event about number 7.
        fn event(&self, name: &str, action: &str, by: &str, second: i64) {
            self.event_about(7, name, action, by, second);
        }

        fn event_about(&self, number: u32, name: &str, action: &str, by: &str, second: i64) {
            let user: serde_json::Value = serde_json::from_str(&user(by)).unwrap();
            let mut body = serde_json::json!({
                "action": action, "sender": user,
                "repository": { "id": 5, "full_name": "example/widget", "private": false },
            });
            let (about, post) = match name {
                "issues" => ("issue", None),
                "issue_comment" => ("issue", Some("comment")),
                "discussion" => ("discussion", None),
                "discussion_comment" => ("discussion", Some("comment")),
                "pull_request_review" => ("pull_request", Some("review")),
                "pull_request_review_comment" => ("pull_request", Some("comment")),
                _ => ("pull_request", None),
            };
            body[about] = serde_json::json!({ "number": number });
            if let Some(post) = post {
                body[post] = serde_json::json!({ "user": user });
            }
            let body = body.to_string();
            ready(crate::event::take(&self.store, name, &body, time(second))).unwrap();
        }

        /// Someone waits in issue 7, which was looked at last at 1000.
        fn with_someone_waiting() -> Self {
            let world = Self::new();
            world.thing("issues/7", "someone", None, &[]);
            world.notify("Issue", 7, 1000);
            world.run(1000).unwrap();
            assert_eq!(world.waiting().len(), 1);
            world
        }

        /// Run once, and say what was asked for.
        fn run(&self, second: i64) -> Result<Vec<String>> {
            self.run_as(None, second)
        }

        /// The same with an app.
        fn run_app(&self, second: i64) -> Result<Vec<String>> {
            self.run_as(Some(&self.fake), second)
        }

        /// The repository is private from now on, or public.
        fn turn(&self, private: bool) {
            let repo = "repos/example/widget";
            let mut pages = self.fake.pages.borrow_mut();
            let mut secret = self.fake.secret.borrow_mut();
            let (from, to) = match private {
                true => (&mut *pages, &mut *secret),
                false => (&mut *secret, &mut *pages),
            };
            let found = from.extract_if(|path, _| path.starts_with("repos/"));
            to.extend(found);
            pages.insert(repo.into(), format!(r#"{{"private":{private}}}"#));
        }

        fn run_as(&self, app: Option<&Fake>, second: i64) -> Result<Vec<String>> {
            self.fake.requests.borrow_mut().clear();
            let github = Lookups::new(&self.fake, app, time(second));
            ready(run(&github, &self.store, self.machines.get(), || {
                time(second)
            }))?;
            Ok(self.fake.requests.borrow().clone())
        }

        /// How many it couldn't look at.
        fn unknown(&self) -> usize {
            let waiting = ready(self.store.waiting(time(0))).unwrap();
            waiting.failed as usize + waiting.unseen.len()
        }

        /// The text of the only item that waits.
        fn text(&self) -> Option<String> {
            let mut items = ready(self.store.waiting(time(0))).unwrap().items;
            assert_eq!(items.len(), 1);
            items.remove(0).text
        }

        fn waiting(&self) -> Vec<(String, i64, Option<bool>)> {
            let waiting = ready(self.store.waiting(time(0))).unwrap();
            let items = waiting.items.into_iter();
            items
                .map(|i| (i.by, i.since.as_second(), i.answered))
                .collect()
        }
    }

    fn posts(list: &[(&str, i64)], name: &str) -> String {
        let posts = list.iter().map(|(by, at)| {
            let user = user(by);
            format!(
                r#"{{"user":{user},"{name}":"{}","body":"Said at {at}"}}"#,
                time(*at)
            )
        });
        format!("[{}]", posts.collect::<Vec<_>>().join(","))
    }

    #[test]
    fn reviews_are_found_in_a_repository_called_issues() {
        for (path, reviews) in [
            (
                "repos/example/widget/issues/7",
                "repos/example/widget/pulls/7/reviews",
            ),
            (
                "repos/issues/issues/issues/7",
                "repos/issues/issues/pulls/7/reviews",
            ),
        ] {
            assert_eq!(super::reviews_of(path), reviews);
        }
    }

    #[test]
    fn a_new_token_can_still_tell_that_nothing_changed() {
        let headers = |modified: Option<&str>| {
            let mut headers = vec![("etag", "\"one\"".to_string())];
            headers.extend(modified.map(|at| ("last-modified", at.into())));
            Response::new(200, &headers, String::new())
        };
        let (tag, date) = ("\"one\"", "Thu, 01 Jan 1970 00:10:00 GMT");
        let mark = |modified, app, second| mark(&headers(modified), app, time(second)).unwrap();
        assert_eq!(mark(Some(date), true, 720), date);
        // Something else can still happen in that second.
        assert_eq!(mark(Some(date), true, 719), tag);
        assert_eq!(mark(Some(date), false, 720), tag);
        assert_eq!(mark(Some("soon"), true, 720), tag);
        assert_eq!(mark(None, true, 720), tag);
    }

    #[test]
    fn only_another_person_ends_hiding() {
        let world = World::new();
        let (issue, stuck) = ("issues/7", SignedDuration::from_hours(4));
        let found = [Found {
            repo: "example/widget".into(),
            number: 7,
            title: "Example 7".into(),
            created_at: None,
            updated_at: time(100),
        }];
        let saved = world
            .store
            .searched(&found, false, time(1000), time(90_000));
        ready(saved).unwrap();
        let due = ready(world.store.due_pulls(time(1000), 1)).unwrap();
        let facts: Facts = serde_json::from_value(serde_json::json!({
            "repo_id": 5, "head": "abc", "head_at": time(100), "looked_at": time(1000),
            "updated_at": time(100), "onto": null, "finished": true, "approved": false,
            "reviewers": {}, "checks": [{ "kind": "conflict" }],
            "talk": { "read_at": time(1000), "blockers": [], "reviewers": {}, "threads": 0 },
        }))
        .unwrap();
        let looked = world.store.looked_at_pull(&due[0], &facts, time(90_000));
        ready(looked).unwrap();
        ready(world.store.park_pull("example/widget", 7, time(2000))).unwrap();
        let lists = |second| {
            let pulls = ready(world.store.pulls(stuck, time(second))).unwrap();
            (pulls.stuck.len(), pulls.parked.len())
        };
        let mut comments = vec![("someone", 1500)];
        let mut write = |by, second| {
            comments.push((by, second));
            world.thing(issue, "me", None, &comments);
            world.answer("pulls/7/reviews?per_page=100&page=1", "[]".into());
            world.notify("PullRequest", 7, second);
            world.run(second).unwrap();
            world.run(second + 120).unwrap();
        };
        // What was written before that is no news, even if guichet only sees it now.
        write("me", 1600);
        assert_eq!(lists(20_000), (0, 1));
        for by in ["ci[bot]", "robot", "me"] {
            write(by, 20_000);
            assert_eq!((lists(20_200), world.waiting().len()), ((0, 1), 0), "{by}");
        }
        // The user has read this before guichet sees it, and parks it again.
        ready(world.store.park_pull("example/widget", 7, time(20_600))).unwrap();
        write("someone", 20_500);
        assert_eq!((lists(20_700), world.waiting().len()), ((0, 1), 1));
        // A look that another one has overtaken says nothing about now.
        world.notify("PullRequest", 7, 20_800);
        let slow = ready(world.store.due(time(20_800), 1)).unwrap().remove(0);
        world.run(20_800).unwrap();
        let old = Look::Seen(State {
            word: Some(("someone".into(), time(20_650))),
            waiting: true,
            ..State::default()
        });
        ready(world.store.looked(&slow, &old, None, time(20_801))).unwrap();
        assert_eq!(lists(20_801), (0, 1));
        write("someone", 21_000);
        assert_eq!(world.waiting(), [("someone".into(), 21_000, Some(true))]);
        assert_eq!(lists(21_200), (1, 0));
        // An answer doesn't park it again.
        write("me", 22_000);
        assert_eq!((lists(22_200), world.waiting().len()), ((1, 0), 0));
    }

    #[test]
    fn closing_something_ends_the_claim_on_it() {
        for (kind, path) in [("Issue", "issues/7"), ("Discussion", "discussions/7")] {
            let world = World::new();
            let claim = |second| {
                let link = Link::parse("example/widget#7").unwrap();
                let item = ready(world.store.find(&link)).unwrap().unwrap();
                let who = Worker {
                    agent: "claude".into(),
                    session: "one".into(),
                };
                let start = world.store.start(item.id, &who, false, time(second));
                assert_eq!(ready(start).unwrap(), Start::Started, "{kind}");
            };
            let claims = || ready(world.store.in_progress()).unwrap().len();
            let run = |second| !world.run(second).unwrap().is_empty();

            world.thing(path, "someone", None, &[]);
            world.notify(kind, 7, 1000);
            run(1000);
            run(1120);
            claim(1200);
            assert!(world.waiting().is_empty());
            // Nothing tells guichet that the user has closed it, so it looks by itself.
            world.thing(path, "someone", Some(2000), &[]);
            assert!(run(4000), "{kind}");
            assert_eq!((claims(), world.waiting().len()), (0, 0), "{kind}");
            assert!(
                !run(9000),
                "{kind}: nobody works on it, so nothing is left to see"
            );

            // Someone asks for more.
            world.thing(path, "someone", Some(2000), &[("someone", 9500)]);
            world.notify(kind, 7, 9500);
            run(9500);
            assert_eq!(world.waiting().len(), 1, "{kind}");
            // Whoever works on that keeps it, also when something else is written.
            claim(9600);
            assert!(world.waiting().is_empty(), "{kind}");
            let more = [("someone", 9500), ("other", 9700)];
            world.thing(path, "someone", Some(2000), &more);
            assert!(run(12000), "{kind}");
            assert_eq!(claims(), 1, "{kind}");
        }
    }

    #[test]
    fn a_claim_without_a_notification_ends_too() {
        // Also where the issue was moved to a place that guichet didn't know.
        for moved in [false, true] {
            let world = World::new();
            let store = &world.store;
            let item = |number| {
                let subject = Subject {
                    repo_id: 5,
                    repo: "example/widget".into(),
                    private: false,
                    kind: "Issue".into(),
                    number,
                };
                ready(store.item(&subject, time(1000))).unwrap().id
            };
            let mut claimed = item(7);
            if moved {
                claimed = item(8);
                let old = Link::parse("example/widget#7").unwrap();
                ready(store.moved(&old, claimed, time(1000))).unwrap();
            }
            let who = Worker {
                agent: "claude".into(),
                session: "one".into(),
            };
            ready(store.start(claimed, &who, false, time(1200))).unwrap();
            let path = if moved { "issues/8" } else { "issues/7" };
            world.thing(path, "someone", Some(2000), &[]);
            world.run(3000).unwrap();
            assert!(ready(store.in_progress()).unwrap().is_empty(), "{moved}");
        }
    }

    #[test]
    fn a_claim_ends_on_what_github_didnt_show_before() {
        let world = World::new();
        world.notify("Issue", 7, 1000);
        world.run(1000).unwrap();
        world.run(1120).unwrap();
        assert!(world.run(5000).unwrap().is_empty());
        let link = Link::parse("example/widget#7").unwrap();
        let item = ready(world.store.find(&link)).unwrap().unwrap();
        let who = Worker {
            agent: "claude".into(),
            session: "one".into(),
        };
        ready(world.store.start(item.id, &who, false, time(5000))).unwrap();
        world.thing("issues/7", "someone", Some(6000), &[]);
        world.run(6800).unwrap();
        assert!(ready(world.store.in_progress()).unwrap().is_empty());
    }

    #[test]
    fn a_claim_ends_if_a_look_saw_the_closing_before_the_claim_was_saved() {
        let world = World::new();
        world.thing("issues/7", "me", Some(1100), &[]);
        world.notify("Issue", 7, 1101);
        world.run(1101).unwrap();
        world.run(1221).unwrap();
        let link = Link::parse("example/widget#7").unwrap();
        let item = ready(world.store.find(&link)).unwrap().unwrap();
        let who = Worker {
            agent: "claude".into(),
            session: "one".into(),
        };
        // This request began before the closing.
        ready(world.store.start(item.id, &who, false, time(1099))).unwrap();
        world.run(1222).unwrap();
        assert!(ready(world.store.in_progress()).unwrap().is_empty());
    }

    const HOUR: i64 = 3600;
    const DAY: i64 = 24 * HOUR;
    const PULL: &str = "https://github.com/example/widget/pull/8";

    /// A discussion that session `one` has claimed at 1200.
    struct Claimed {
        world: World,
        item: i64,
        comments: RefCell<Vec<(&'static str, i64, String)>>,
    }

    impl Claimed {
        fn new() -> Self {
            let world = World::new();
            world.thing("discussions/7", "someone", None, &[]);
            world.notify("Discussion", 7, 1000);
            world.run(1000).unwrap();
            let link = Link::parse("example/widget#7").unwrap();
            let item = ready(world.store.find(&link)).unwrap().unwrap().id;
            let claimed = Self {
                world,
                item,
                comments: RefCell::default(),
            };
            assert_eq!(claimed.start("one", 1200), Start::Started);
            claimed
        }

        fn start(&self, session: &str, second: i64) -> Start {
            let who = Worker {
                agent: "claude".into(),
                session: session.into(),
            };
            ready(self.world.store.start(self.item, &who, false, time(second))).unwrap()
        }

        fn write(&self, by: &'static str, second: i64, text: &str) {
            let mut comments = self.comments.borrow_mut();
            comments.push((by, second, text.into()));
            let list: Vec<_> = comments.iter().map(|c| (c.0, c.1)).collect();
            self.world.thing("discussions/7", "someone", None, &list);
            let posts = comments.iter().map(|(by, at, text)| {
                serde_json::json!({
                    "user": serde_json::from_str::<serde_json::Value>(&user(by)).unwrap(),
                    "created_at": time(*at),
                    "body": text,
                })
            });
            let page = serde_json::Value::from_iter(posts).to_string();
            let path = "discussions/7/comments?per_page=100&page=1";
            self.world.answer(path, page);
        }

        fn pull(&self, number: u32, closed: Option<i64>) {
            let pull = serde_json::json!({ "pull_request": {}, "closed_at": closed.map(time) });
            let path = format!("issues/{number}");
            self.world.answer(&path, pull.to_string());
        }

        /// Whether it is still claimed after the looks until then.
        fn is_held(&self, second: i64) -> bool {
            self.world.run(second).unwrap();
            !ready(self.world.store.in_progress()).unwrap().is_empty()
        }

        fn ended(&self) -> Vec<Option<i64>> {
            ready(self.world.store.claims_of(self.item)).unwrap()
        }
    }

    #[test]
    fn a_claim_ends_a_day_after_its_work_is_finished() {
        let it = Claimed::new();
        it.write("me", 2000, &format!("{PULL} adds this."));
        it.write("ci[bot]", 9000, "Implemented");
        it.pull(8, Some(HOUR));
        assert!(it.is_held(HOUR + DAY - 1));
        let end = HOUR + DAY - 1 + 30 * 60;
        assert!(!it.is_held(end));
        assert_eq!(it.ended(), [Some(end)]);
        // Someone who writes later waits, as always.
        assert!(it.world.waiting().is_empty());
        it.write("someone", 3 * DAY, "One more thing");
        it.world.notify("Discussion", 7, 3 * DAY);
        it.world.run(3 * DAY).unwrap();
        assert_eq!(it.world.waiting().len(), 1);
    }

    #[test]
    fn an_answer_without_a_pull_request_ends_a_claim_too() {
        let it = Claimed::new();
        it.write("me", 2000, "This works already, see #9 and #404.");
        it.world.thing("issues/9", "someone", None, &[]);
        assert!(it.is_held(2000 + DAY - 1));
        assert!(!it.is_held(2 * DAY));
    }

    #[test]
    fn a_claim_stays_while_its_work_can_go_on() {
        type Set = fn(&Claimed);
        let cases: [(&str, Set); 13] = [
            ("nobody wrote", |_| {}),
            ("only others wrote", |it| it.write("someone", 2000, "+1")),
            ("the answer is older than the claim", |it| {
                it.write("me", 1100, "On it")
            }),
            ("the pull request is open", |it| {
                it.write("me", 2000, PULL);
                it.pull(8, None);
            }),
            ("one of two is open", |it| {
                it.write("me", 2000, PULL);
                it.write("me", 2100, "And #9.");
                it.pull(8, Some(3000));
                it.pull(9, None);
            }),
            ("the pull request was merged only now", |it| {
                it.write("me", 2000, PULL);
                it.pull(8, Some(9 * DAY));
            }),
            ("GitHub doesn't show the pull request", |it| {
                it.write("me", 2000, PULL)
            }),
            ("a pull request in another repository can't be seen", |it| {
                it.write("me", 2000, "example/other#8")
            }),
            ("GitHub doesn't answer about the pull request", |it| {
                it.write("me", 2000, "GH-8");
                it.world.answer("issues/8", "broken".into());
            }),
            (
                "GitHub's answer about the pull request is unreadable",
                |it| {
                    it.write("me", 2000, "GH-8");
                    it.world.answer("issues/8", "[".into());
                },
            ),
            ("someone wrote only now", |it| {
                it.write("me", 2000, "Done");
                it.write("someone", 9 * DAY, "Thanks");
            }),
            ("it has a lot of links", |it| {
                let links: Vec<_> = (20..31).map(|n| format!("#{n}")).collect();
                it.write("me", 2000, &links.join(" "));
            }),
            (
                "someone wrote before the claim and after the answer",
                |it| {
                    it.write("me", 1100, PULL);
                    it.write("someone", 1150, "It also needs this");
                    it.pull(8, Some(3000));
                },
            ),
        ];
        for (name, set) in cases {
            let it = Claimed::new();
            set(&it);
            assert!(it.is_held(2 * DAY), "{name}");
            assert!(it.is_held(9 * DAY + HOUR), "{name}");
        }
    }

    #[test]
    fn links_in_a_moved_thread_are_about_its_new_repository() {
        for (closed, held) in [(None, true), (Some(3000), false)] {
            let it = Claimed::new();
            it.write("me", 2000, "#8 adds this.");
            it.pull(8, Some(3000));
            let mut pages = it.world.fake.pages.borrow_mut();
            let thing = pages.get_mut("repos/example/widget/discussions/7").unwrap();
            let url = r#"{"html_url":"https://github.com/example/new/discussions/2","#;
            *thing = thing.replacen('{', url, 1);
            let pull = serde_json::json!({ "pull_request": {}, "closed_at": closed.map(time) });
            pages.insert("repos/example/new/issues/8".into(), pull.to_string());
            drop(pages);
            assert_eq!(it.is_held(2 * DAY), held, "{closed:?}");
        }
    }

    #[test]
    fn a_waiting_issue_keeps_its_opening_time_across_new_comments() {
        let world = World::new();
        world.thing("issues/7", "me", None, &[("someone", 500)]);
        world.notify("Issue", 7, 1000);
        world.run(1000).unwrap();
        let item = ready(world.store.waiting(time(1000)))
            .unwrap()
            .items
            .remove(0);
        assert_eq!(item.since, time(500));
        assert_eq!(item.created_at, Some(time(100).as_second()));
    }

    #[test]
    fn older_comments_that_werent_read_keep_a_claim() {
        let it = Claimed::new();
        for i in 0..101 {
            it.write("me", 2000 + i, "Done");
        }
        // The first page has the other hundred.
        it.world
            .thing("discussions/7", "someone", None, &[("me", 2000); 101]);
        assert!(it.is_held(9 * DAY));
    }

    #[test]
    fn a_claim_to_finish_a_linked_pull_request_ends_with_it() {
        let it = Claimed::new();
        it.write("me", 1100, PULL);
        it.pull(8, Some(3000));
        assert!(it.is_held(3000 + DAY - 1));
        assert!(!it.is_held(2 * DAY));
        // It was merged before the claim, so that is about something else.
        let it = Claimed::new();
        it.write("me", 1100, PULL);
        it.pull(8, Some(1150));
        assert!(it.is_held(9 * DAY));
    }

    #[test]
    fn starting_again_keeps_a_claim_whose_work_was_finished() {
        let it = Claimed::new();
        it.write("me", 2000, "Done");
        it.write("someone", 3000, "It also needs this");
        assert_eq!(it.start("one", DAY), Start::AlreadyYours);
        assert!(it.is_held(9 * DAY));
        assert_eq!(it.ended(), [Some(DAY), None]);
        it.write("me", 9 * DAY, "Done too");
        assert!(it.is_held(10 * DAY - 1));
        assert!(!it.is_held(11 * DAY));
    }

    #[test]
    fn a_claim_on_a_pull_request_stays_until_it_is_closed() {
        let world = World::new();
        world.thing("issues/7", "me", None, &[("me", 2000)]);
        world.answer("pulls/7/reviews?per_page=100&page=1", "[]".into());
        world.notify("PullRequest", 7, 1000);
        let link = Link::parse("example/widget#7").unwrap();
        let item = ready(world.store.find(&link)).unwrap().unwrap();
        let who = Worker {
            agent: "claude".into(),
            session: "one".into(),
        };
        ready(world.store.start(item.id, &who, false, time(1200))).unwrap();
        world.run(9 * DAY).unwrap();
        assert_eq!(ready(world.store.in_progress()).unwrap().len(), 1);
    }

    #[test]
    fn an_open_item_stays_claimed_and_is_looked_at_again() {
        let world = World::new();
        world.thing("issues/7", "me", None, &[]);
        world.notify("Issue", 7, 1000);
        world.run(1000).unwrap();
        world.run(1120).unwrap();
        let link = Link::parse("example/widget#7").unwrap();
        let item = ready(world.store.find(&link)).unwrap().unwrap();
        let who = Worker {
            agent: "codex".into(),
            session: String::new(),
        };
        ready(world.store.start(item.id, &who, false, time(1200))).unwrap();
        for (second, looks) in [
            (1200, true),
            (2900, false),
            (3000, true),
            (4700, false),
            (4800, true),
        ] {
            assert_eq!(!world.run(second).unwrap().is_empty(), looks, "{second}");
            assert_eq!(ready(world.store.in_progress()).unwrap().len(), 1);
        }
        ready(world.store.stop(item.id, None, time(4900))).unwrap();
        assert!(!world.run(4910).unwrap().is_empty());
        assert!(!world.run(5030).unwrap().is_empty());
        assert!(world.run(9000).unwrap().is_empty());
    }

    #[test]
    fn it_knows_whose_a_pull_request_is() {
        for (by, mine) in [("Me", true), ("someone", false)] {
            let world = World::new();
            world.thing("issues/7", by, None, &[("someone", 200)]);
            world.answer("pulls/7/reviews?per_page=100&page=1", "[]".into());
            world.notify("PullRequest", 7, 1000);
            world.run(1000).unwrap();
            let waiting = ready(world.store.waiting(time(1000))).unwrap();
            assert_eq!(waiting.items[0].mine, Some(mine), "{by}");
        }
    }

    type Comments = &'static [(&'static str, i64)];

    #[test]
    fn whoever_had_the_last_word_waits() {
        let long: Vec<(&str, i64)> = std::iter::once(("someone", 150))
            .chain((0..120).map(|i| ("ci[bot]", 200 + i)))
            .collect();
        let issue = |by, closed, comments: &[(&str, i64)]| {
            let world = World::new();
            world.thing("issues/7", by, closed, comments);
            world.notify("Issue", 7, 1000);
            world.run(1000).unwrap();
            world.waiting().pop()
        };
        let waits = |who: &str, since, answered| Some((who.to_string(), since, Some(answered)));
        let cases: [(&str, Option<i64>, Comments, _); 12] = [
            ("someone", None, &[], waits("someone", 100, false)),
            ("me", None, &[], None),
            ("ci[bot]", None, &[], None),
            ("Other-Robot", None, &[], None),
            (
                "someone",
                None,
                &[("ci[bot]", 200)],
                waits("someone", 100, false),
            ),
            ("someone", None, &[("Me", 200)], None),
            ("me", None, &[("someone", 200)], waits("someone", 200, true)),
            // Closing it was the answer.
            ("someone", Some(300), &[("someone", 299)], None),
            ("someone", Some(300), &[("ci[bot]", 900)], None),
            (
                "me",
                Some(300),
                &[("someone", 303)],
                waits("someone", 303, true),
            ),
            (
                "someone",
                Some(300),
                &[("other", 900)],
                waits("other", 900, false),
            ),
            ("someone", Some(300), &[("other", 900), ("me", 901)], None),
        ];
        for (by, closed, comments, expected) in cases {
            assert_eq!(
                issue(by, closed, comments),
                expected,
                "{by} {closed:?} {comments:?}"
            );
        }
        // The last page has only machines.
        assert_eq!(issue("me", None, &long), waits("someone", 150, true));
        // The first page isn't read, so the user may have answered there.
        let long = [("someone", 200); 120];
        let unknown = Some(("someone".to_string(), 200, None));
        assert_eq!(issue("someone", None, &long), unknown);
        // It gives up at some point, and the page counts it.
        let machines: Vec<_> = (0..1100).map(|i| ("ci[bot]", 200 + i)).collect();
        let world = World::new();
        world.thing("issues/7", "someone", None, &machines);
        world.notify("Issue", 7, 1000);
        assert_eq!(world.run(1000).unwrap().len(), 12);
        assert_eq!(world.run(1120).unwrap().len(), 12);
        assert_eq!(world.waiting(), []);
        assert_eq!(world.unknown(), 1);
        assert_eq!(world.run(99_999).unwrap().len(), 0);
    }

    #[test]
    fn a_closed_discussion_waits_only_if_someone_wrote_more_than_the_opening_post() {
        for (comments, waits) in [
            (&[][..], 0),
            (&[("me", 200)][..], 0),
            (&[("someone", 200)][..], 1),
        ] {
            let world = World::new();
            world.thing("discussions/8", "someone", Some(300), comments);
            world.notify("Discussion", 8, 1000);
            world.run(1000).unwrap();
            assert_eq!(world.waiting().len(), waits, "{comments:?}");
        }
    }

    #[test]
    fn closing_a_discussion_answers_what_was_written_before() {
        let world = World::new();
        let see = |second, closed, comments: &[(&str, i64)]| {
            world.thing("discussions/8", "someone", closed, comments);
            world.notify("Discussion", 8, second);
            world.run(second).unwrap();
            world.waiting().len()
        };
        let comment = ("someone", 200);
        assert_eq!(see(1000, None, &[comment]), 1);
        assert_eq!(see(2000, Some(1500), &[comment]), 0);
        // A machine writes, and then a person.
        assert_eq!(see(3000, Some(1500), &[comment, ("ci[bot]", 2500)]), 0);
        let late = [comment, ("someone", 3500)];
        assert_eq!(see(4000, Some(1500), &late), 1);
        assert_eq!(
            see(5000, Some(1500), &[late[0], late[1], ("ci[bot]", 4500)]),
            1
        );
        assert_eq!(see(6000, Some(1500), &[late[0], late[1], ("me", 5500)]), 0);
    }

    #[test]
    fn a_new_machine_name_doesnt_bring_back_what_was_closed() {
        let world = World::new();
        world.machines.set("");
        let see = |second, closed, comments: &[(&str, i64)]| {
            world.thing("discussions/8", "someone", closed, comments);
            world.notify("Discussion", 8, second);
            world.run(second).unwrap();
            world.waiting().len()
        };
        let comments = [("someone", 200), ("robot", 300), ("robot", 1600)];
        assert_eq!(see(1000, None, &comments[..2]), 1);
        assert_eq!(see(2000, Some(1500), &comments[..2]), 0);
        assert_eq!(see(3000, Some(1500), &comments), 1);
        world.machines.set("robot");
        world.run(3600).unwrap();
        assert_eq!(world.waiting(), []);
        assert_eq!(see(4000, Some(1500), &comments), 0);
        // The other way around: what was written before the closing stays off.
        world.machines.set("");
        assert_eq!(see(5000, Some(1500), &comments[..2]), 0);
    }

    #[test]
    fn a_review_is_a_word_too() {
        let world = World::new();
        world.thing("issues/7", "me", None, &[("me", 200)]);
        let reviews = [("bot[bot]", 210), ("someone", 220)];
        world.answer(
            "pulls/7/reviews?per_page=100&page=1",
            posts(&reviews, "submitted_at"),
        );
        world.notify("PullRequest", 7, 1000);
        world.run(1000).unwrap();
        assert_eq!(world.waiting(), [("someone".to_string(), 220, Some(true))]);
        assert_eq!(world.text().as_deref(), Some("Said at 220"));
    }

    #[test]
    fn the_last_word_is_saved_while_someone_waits() {
        let world = World::new();
        let see = |second, comments: &[(&str, i64)]| {
            world.thing("issues/7", "someone", None, comments);
            world.notify("Issue", 7, second);
            world.run(second).unwrap();
        };
        see(1000, &[]);
        assert_eq!(world.text().as_deref(), Some("Opened"));
        see(2000, &[("other", 1500), ("ci[bot]", 1600)]);
        assert_eq!(world.text().as_deref(), Some("Said at 1500"));
        // Nothing changed, so it stays.
        world.run(2600).unwrap();
        assert_eq!(world.text().as_deref(), Some("Said at 1500"));
        // GitHub says null for an empty one.
        let last = [("other", 2700)];
        world.thing("issues/7", "someone", None, &last);
        let empty = posts(&last, "created_at").replace(r#""Said at 2700""#, "null");
        world.answer("issues/7/comments?per_page=100&page=1", empty);
        world.notify("Issue", 7, 2700);
        world.run(2700).unwrap();
        assert_eq!((world.waiting().len(), world.text()), (1, None));
    }

    #[test]
    fn who_waits_is_looked_at_again_until_the_user_answers() {
        let world = World::new();
        world.thing("issues/7", "someone", None, &[]);
        world.notify("Issue", 7, 1000);
        assert_eq!(world.run(1000).unwrap().len(), 2);
        assert_eq!(world.run(1599).unwrap().len(), 0);
        // Nothing changed.
        assert_eq!(world.run(1600).unwrap().len(), 2);
        assert_eq!(world.waiting().len(), 1);

        world.thing("issues/7", "someone", None, &[("me", 1700)]);
        assert_eq!(world.run(2200).unwrap().len(), 3);
        assert_eq!(world.waiting(), []);
        assert_eq!(world.run(9999).unwrap().len(), 0);

        // A notification that changes nothing doesn't start it again.
        world.notify("Issue", 7, 10_000);
        assert_eq!(world.run(10_000).unwrap().len(), 2);
        assert_eq!(world.run(10_120).unwrap().len(), 2);
        assert_eq!(world.run(99_999).unwrap().len(), 0);
    }

    #[test]
    fn a_late_answer_from_github_is_seen() {
        let world = World::new();
        world.thing("issues/7", "me", None, &[]);
        world.notify("PullRequest", 7, 1000);
        world.answer("pulls/7/reviews?per_page=100&page=1", "[]".into());
        world.run(1000).unwrap();
        world.run(1120).unwrap();
        // GitHub notifies about a review, but doesn't show it yet.
        world.notify("PullRequest", 7, 2000);
        world.run(2000).unwrap();
        assert_eq!(world.waiting(), []);
        world.thing("issues/7", "me", None, &[("someone", 1999)]);
        world.run(2119).unwrap();
        assert_eq!(world.waiting(), []);
        world.run(2120).unwrap();
        assert_eq!(world.waiting(), [("someone".to_string(), 1999, Some(true))]);
        assert_eq!(world.run(2121).unwrap().len(), 0);
    }

    #[test]
    fn who_is_named_a_machine_leaves_the_list() {
        let world = World::new();
        world.machines.set("");
        world.thing("issues/7", "someone", None, &[("me", 200), ("robot", 300)]);
        world.notify("Issue", 7, 1000);
        world.run(1000).unwrap();
        assert_eq!(world.waiting(), [("robot".to_string(), 300, Some(true))]);
        world.machines.set("robot");
        world.run(1600).unwrap();
        assert_eq!(world.waiting(), []);
    }

    #[test]
    fn one_that_cant_be_read_doesnt_hold_up_the_others() {
        let world = World::new();
        world.thing("issues/1", "someone", None, &[]);
        world.answer("issues/2", "broken".into());
        world.notify("Issue", 1, 1000);
        world.notify("Issue", 2, 1001);
        assert!(world.run(1001).is_err());
        assert_eq!(world.unknown(), 1);
        world.run(1060).unwrap();
        assert_eq!(world.waiting().len(), 1);
        // GitHub doesn't show this one.
        world.notify("Issue", 3, 1070);
        world.run(1070).unwrap();
        assert_eq!(world.unknown(), 2);
    }

    const NO_ACCESS: &str = r#"{"message":"Resource not accessible by integration"}"#;

    #[test]
    fn no_access_to_a_private_repository_is_no_failure() {
        let repo = |private| format!(r#"{{"id":5,"full_name":"x","private":{private}}}"#);
        let limit = r#"{"message":"You have exceeded a secondary rate limit."}"#;
        let suspended = r#"{"message":"This installation has been suspended"}"#;
        let used_up = NO_ACCESS.replace('}', r#","note":"used up"}"#);
        let wait = NO_ACCESS.replace('}', r#","note":"wait"}"#);
        for (name, refusal, repo, hidden) in [
            ("private", NO_ACCESS, Some(repo(true)), true),
            ("gone since", NO_ACCESS, None, true),
            ("public", NO_ACCESS, Some(repo(false)), false),
            ("limit", &used_up, Some(repo(true)), false),
            ("told to wait", &wait, Some(repo(true)), false),
            ("another limit", limit, Some(repo(true)), false),
            ("suspended", suspended, Some(repo(true)), false),
            ("unreadable", NO_ACCESS, Some("broken".into()), false),
        ] {
            let world = World::new();
            world.answer("issues/7", refusal.into());
            if let Some(repo) = repo {
                let path = "repos/example/widget".to_string();
                world.fake.pages.borrow_mut().insert(path, repo);
            }
            world.notify("Issue", 7, 1000);
            assert_eq!(world.run(1000).is_ok(), hidden, "{name}");
            let waiting = ready(world.store.waiting(time(1000))).unwrap();
            let found = (waiting.unseen.len() == 1, waiting.failed == 1);
            assert_eq!(found, (hidden, !hidden), "{name}");
        }
    }

    #[test]
    fn what_was_moved_to_a_private_repository_is_no_failure() {
        for (private, hidden) in [(true, true), (false, false)] {
            let world = World::new();
            let new = "repositories/6";
            world.answer("issues/7", format!("https://api.github.com/{new}/issues/2"));
            let mut pages = world.fake.pages.borrow_mut();
            pages.insert(format!("{new}/issues/2"), NO_ACCESS.into());
            pages.insert(new.into(), format!(r#"{{"private":{private}}}"#));
            // The old one is something else.
            let old = format!(r#"{{"private":{}}}"#, !private);
            pages.insert("repos/example/widget".into(), old);
            drop(pages);
            world.notify("Issue", 7, 1000);
            assert_eq!(world.run(1000).is_ok(), hidden, "{private}");
        }
    }

    #[test]
    fn what_failed_for_lack_of_access_recovers() {
        let world = World::new();
        world.answer("issues/7", NO_ACCESS.into());
        world.notify("Issue", 7, 1000);
        // As an older version saved it.
        let due = ready(world.store.due(time(1000), 1)).unwrap().remove(0);
        let failed = Look::Failed("GitHub answered 403".into());
        let again = Some(time(2800));
        ready(world.store.looked(&due, &failed, again, time(1000))).unwrap();
        // The next one isn't held up anymore.
        world.thing("issues/8", "someone", None, &[]);
        world.notify("Issue", 8, 2700);
        world.run(2800).unwrap();
        let waiting = ready(world.store.waiting(time(2800))).unwrap();
        let counts = (waiting.failed, waiting.unseen.len(), waiting.items.len());
        assert_eq!(counts, (0, 1, 1));
        world.run(2920).unwrap();
        assert!(world.run(99_999).unwrap().iter().all(|p| !p.contains("/7")));
    }

    /// A private pull request with an answer to the user in it.
    fn private_pull() -> World {
        let world = World::new();
        world.thing("issues/7", "me", None, &[("someone", 200)]);
        let path = "pulls/7/reviews?per_page=100&page=1";
        world.answer(path, posts(&[("other", 300)], "submitted_at"));
        world.turn(true);
        world.notify("PullRequest", 7, 1000);
        world
    }

    #[test]
    fn the_app_sees_who_waits_in_a_private_repository_but_keeps_no_text() {
        let world = private_pull();
        let asked = world.run_app(1000).unwrap();
        let own = "repos/example/widget";
        let page = "per_page=100&page=1";
        assert_eq!(
            asked[1..],
            [
                format!("{own}/issues/7"),
                own.to_string(),
                format!("private {own}/issues/7"),
                format!("private {own}/issues/7/comments?{page}"),
                format!("private {own}/pulls/7/reviews?{page}"),
            ]
        );
        assert_eq!(world.waiting(), [("other".into(), 300, Some(true))]);
        assert_eq!(world.text(), None);
        let item = ready(world.store.waiting(time(0))).unwrap().items.remove(0);
        assert!(item.private && item.mine == Some(true));
        assert_eq!(item.created_at, None);
        // Once it is closed, nobody waits anymore. Nothing says so, so guichet looks again.
        world.turn(false);
        world.thing("issues/7", "me", Some(1500), &[("someone", 200)]);
        world.turn(true);
        world.run_app(1600).unwrap();
        assert_eq!((world.waiting(), world.unknown()), (vec![], 0));
    }

    #[test]
    fn a_private_repository_has_a_mark_of_its_own() {
        let world = World::new();
        world.thing("issues/7", "someone", None, &[]);
        world.notify("Issue", 7, 1000);
        world.run_app(1000).unwrap();
        assert_eq!(world.text().as_deref(), Some("Opened"));
        // It becomes private, and is read again in full. The text is gone then.
        world.turn(true);
        world.run_app(1600).unwrap();
        assert_eq!((world.waiting().len(), world.text()), (1, None));
        world.run_app(2200).unwrap();
        let sent: Vec<_> = world
            .fake
            .etags
            .borrow()
            .iter()
            .map(Option::is_some)
            .collect();
        assert_eq!(sent, [false, true]);
        // And public again. A notification can say so before guichet looks.
        world.turn(false);
        world.notify("Issue", 7, 2800);
        world.run_app(2800).unwrap();
        assert_eq!(world.text().as_deref(), Some("Opened"));
    }

    #[test]
    fn a_pull_request_in_a_renamed_repository_has_its_reviews_from_there() {
        let world = private_pull();
        let new = "repositories/6";
        let mut secret = world.fake.secret.borrow_mut();
        let moved = secret.drain().map(|(path, body)| {
            let path = path.replace("repos/example/widget", new);
            (path, body)
        });
        *secret = moved.collect::<Vec<_>>().into_iter().collect();
        drop(secret);
        world.answer("issues/7", format!("https://api.github.com/{new}/issues/7"));
        let mut pages = world.fake.pages.borrow_mut();
        pages.insert(format!("{new}/issues/7"), NO_ACCESS.into());
        pages.insert(new.into(), r#"{"private":true}"#.into());
        drop(pages);
        world.run_app(1000).unwrap();
        // That is the review. The comment is older.
        assert_eq!(world.waiting(), [("other".into(), 300, Some(true))]);
    }

    #[test]
    fn an_issue_that_was_moved_is_read_in_its_new_private_repository() {
        let world = World::new();
        let new = "repositories/6";
        world.answer("issues/7", format!("https://api.github.com/{new}/issues/2"));
        let refusals = [
            (format!("{new}/issues/2"), NO_ACCESS.into()),
            (new.to_string(), r#"{"private":true}"#.into()),
        ];
        world.fake.pages.borrow_mut().extend(refusals);
        let issue = serde_json::json!({ "user": { "login": "someone", "type": "User" },
            "state": "open", "comments": 0, "created_at": time(100), "body": "Opened" });
        let mut secret = world.fake.secret.borrow_mut();
        secret.insert(format!("{new}/issues/2"), issue.to_string());
        drop(secret);
        world.notify("Issue", 7, 1000);
        world.run_app(1000).unwrap();
        assert_eq!(world.waiting(), [("someone".into(), 100, Some(false))]);
        assert_eq!(world.text(), None);
    }

    #[test]
    fn an_issue_that_was_moved_out_of_a_private_repository_is_found() {
        for is_public in [false, true] {
            let world = World::new();
            world.thing("issues/7", "someone", None, &[]);
            world.turn(true);
            let (old, new) = ("repos/example/widget/issues/7", "repositories/6/issues/2");
            let mut secret = world.fake.secret.borrow_mut();
            let issue = secret.remove(old).unwrap();
            secret.insert(old.into(), format!("https://api.github.com/{new}"));
            if is_public {
                world.fake.pages.borrow_mut().insert(new.into(), issue);
            } else {
                secret.insert(new.into(), issue);
            }
            drop(secret);
            world.notify("Issue", 7, 1000);
            world.run_app(1000).unwrap();
            assert_eq!(world.waiting(), [("someone".into(), 100, Some(false))]);
            assert_eq!(world.text().is_some(), is_public);
            let waiting = ready(world.store.waiting(time(1000))).unwrap();
            assert_eq!(waiting.items[0].private, !is_public);
        }
    }

    #[test]
    fn a_wrong_notification_about_privacy_is_corrected() {
        let world = World::new();
        world.thing("issues/7", "someone", None, &[]);
        world.turn(true);
        world.notify("Issue", 7, 1000);
        world.run_app(1000).unwrap();
        // This says that the repository is public, but it isn't, or not anymore.
        world.notify("Issue", 7, 2000);
        world.run_app(2000).unwrap();
        let item = ready(world.store.waiting(time(2000)))
            .unwrap()
            .items
            .remove(0);
        assert!(item.private);
    }

    #[test]
    fn without_access_it_says_why_and_looks_again_later() {
        let world = private_pull();
        let whys = || {
            let unseen = ready(world.store.waiting(time(0))).unwrap().unseen;
            unseen
                .into_iter()
                .map(|one| one.why.unwrap())
                .collect::<Vec<_>>()
        };
        world
            .fake
            .refuses
            .set(Some("the app isn't installed there"));
        world.run_app(1000).unwrap();
        world.run_app(1120).unwrap();
        assert_eq!(whys(), ["the app isn't installed there"]);
        assert!(world.run_app(1120 + 6 * HOUR - 1).unwrap().is_empty());
        world.fake.refuses.set(None);
        world.run_app(1120 + 6 * HOUR).unwrap();
        assert_eq!((whys().len(), world.waiting().len()), (0, 1));

        // A refusal that isn't about access is a failure.
        world.turn(false);
        let suspended = r#"{"message":"This installation has been suspended"}"#;
        world.answer("issues/7", suspended.into());
        world.turn(true);
        world.notify("PullRequest", 7, 50_000);
        assert!(world.run_app(50_000).is_err());

        // It is deleted there, so there is nothing to change about that.
        let world = World::new();
        world.turn(true);
        world.notify("Issue", 7, 1000);
        world.run_app(1000).unwrap();
        world.run_app(1120).unwrap();
        assert!(world.run_app(999_999).unwrap().is_empty());
        assert_eq!(world.unknown(), 1);
    }

    #[test]
    fn links_in_a_private_thread_are_read_with_the_same_login() {
        for (closed, held) in [(None, true), (Some(3000), false)] {
            let it = Claimed::new();
            it.write("me", 2000, "#8 adds this.");
            it.pull(8, closed);
            it.world.turn(true);
            it.world.run_app(2 * DAY).unwrap();
            let claims = ready(it.world.store.in_progress()).unwrap();
            assert_eq!(!claims.is_empty(), held, "{closed:?}");
        }
    }

    #[test]
    fn a_private_thread_can_link_a_public_pull_request() {
        for (closed, held) in [(None, true), (Some(3000), false)] {
            let it = Claimed::new();
            it.write("me", 2000, "example/gadget#8 adds this.");
            it.pull(8, closed);
            it.world.turn(true);
            let fake = &it.world.fake;
            let pull = fake
                .secret
                .borrow_mut()
                .remove("repos/example/widget/issues/8");
            let path = "repos/example/gadget/issues/8".to_string();
            fake.pages.borrow_mut().insert(path, pull.unwrap());
            it.world.run_app(2 * DAY).unwrap();
            let claims = ready(it.world.store.in_progress()).unwrap();
            assert_eq!(!claims.is_empty(), held, "{closed:?}");
        }
    }

    #[test]
    fn it_leaves_most_of_the_limit_to_others() {
        let world = World::new();
        for number in 1..=60 {
            world.thing(
                &format!("issues/{number}"),
                "someone",
                None,
                &[("ci[bot]", 200)],
            );
            world.notify("Issue", number, 1000);
        }
        let asked = world.run(1000).unwrap().len();
        // The other half is for pull requests.
        assert!((50..=52).contains(&asked), "{asked}");
        world.fake.left.set(1600);
        assert_eq!(world.run(1060).unwrap().len(), 1);
    }

    #[test]
    fn an_answer_and_a_closing_are_seen_soon() {
        for (name, action, closed, answer) in [
            ("issue_comment", "created", None, &[("me", 1100)][..]),
            ("issues", "closed", Some(1100), &[]),
        ] {
            let world = World::with_someone_waiting();
            world.thing("issues/7", "someone", closed, answer);
            world.event(name, action, "me", 1100);
            assert_eq!(world.run(1109).unwrap().len(), 0);
            assert!(!world.run(1110).unwrap().is_empty());
            assert_eq!(world.waiting(), [], "{name}");
            // Once more, in case that was too early.
            assert_eq!(world.run(1229).unwrap().len(), 0);
            assert!(!world.run(1230).unwrap().is_empty());
            assert_eq!(world.run(99_999).unwrap().len(), 0);
        }
    }

    #[test]
    fn a_reply_from_someone_else_is_seen_soon() {
        let world = World::with_someone_waiting();
        world.thing("issues/7", "someone", None, &[("me", 1100)]);
        world.event("issue_comment", "created", "me", 1100);
        world.run(1110).unwrap();
        world.run(1230).unwrap();
        world.thing(
            "issues/7",
            "someone",
            None,
            &[("me", 1100), ("other", 1300)],
        );
        world.event("issue_comment", "created", "other", 1300);
        world.run(1310).unwrap();
        assert_eq!(world.waiting(), [("other".into(), 1300, Some(true))]);
        // It was deleted.
        world.thing("issues/7", "someone", None, &[("me", 1100)]);
        world.event("issue_comment", "deleted", "other", 1500);
        world.run(1510).unwrap();
        assert_eq!(world.waiting(), []);
    }

    #[test]
    fn github_can_show_a_change_after_its_event() {
        let world = World::with_someone_waiting();
        world.event("issue_comment", "created", "me", 1100);
        world.event("issues", "closed", "me", 1103);
        world.run(1110).unwrap();
        // Someone still seems to wait, but the next look isn't as late as usual.
        assert_eq!(world.waiting().len(), 1);
        world.thing("issues/7", "someone", Some(1103), &[("me", 1100)]);
        assert_eq!(world.run(1229).unwrap().len(), 0);
        world.run(1230).unwrap();
        assert_eq!(world.waiting(), []);
        assert_eq!(world.run(99_999).unwrap().len(), 0);
    }

    #[test]
    fn a_notification_doesnt_hide_an_event() {
        let world = World::with_someone_waiting();
        world.event("issue_comment", "created", "me", 1100);
        world.notify("Issue", 7, 1101);
        world.run(1101).unwrap();
        world.thing("issues/7", "someone", None, &[("me", 1100)]);
        world.run(1221).unwrap();
        assert_eq!(world.waiting(), []);
    }

    #[test]
    fn only_events_that_can_matter_lead_to_a_look() {
        for (name, action, by, expected) in [
            ("issue_comment", "created", "someone", true),
            ("issue_comment", "edited", "someone", true),
            ("issue_comment", "deleted", "me", true),
            ("issue_comment", "created", "ci[bot]", false),
            ("issue_comment", "edited", "ci[bot]", false),
            ("issue_comment", "pinned", "me", false),
            ("discussion_comment", "created", "someone", true),
            ("discussion_comment", "created", "ci[bot]", false),
            ("pull_request_review", "submitted", "someone", true),
            ("pull_request_review", "submitted", "ci[bot]", false),
            ("pull_request_review", "dismissed", "someone", false),
            ("pull_request_review_comment", "created", "someone", true),
            ("pull_request_review_comment", "created", "ci[bot]", false),
            ("pull_request_review_thread", "resolved", "me", false),
            // A machine can close something, unlike with its comments.
            ("issues", "closed", "ci[bot]", true),
            ("issues", "reopened", "me", true),
            ("issues", "transferred", "me", true),
            ("issues", "labeled", "me", false),
            ("issues", "assigned", "me", false),
            ("pull_request", "closed", "me", true),
            ("pull_request", "reopened", "me", true),
            ("pull_request", "synchronize", "me", false),
            ("pull_request", "labeled", "me", false),
            ("discussion", "closed", "me", true),
            ("discussion", "answered", "me", true),
            ("discussion", "labeled", "me", false),
        ] {
            let world = World::with_someone_waiting();
            world.event(name, action, by, 1100);
            let looks = !world.run(1110).unwrap().is_empty();
            assert_eq!(looks, expected, "{name} {action} {by}");
            // The usual look comes either way.
            assert!(!world.run(1600).unwrap().is_empty(), "{name} {action}");
        }
    }

    #[test]
    fn repeated_and_late_events_change_nothing_by_themselves() {
        let world = World::with_someone_waiting();
        for second in 1100..1105 {
            world.event("issues", "closed", "me", second);
        }
        // It is still open.
        assert_eq!(world.run(1110).unwrap().len(), 2);
        assert_eq!(world.waiting().len(), 1);
        world.run(1230).unwrap();
        assert_eq!(world.run(1829).unwrap().len(), 0);
        assert_eq!(world.run(1830).unwrap().len(), 2);
        // GitHub sends the same one again hours later.
        world.thing(
            "issues/7",
            "someone",
            None,
            &[("me", 1900), ("someone", 2000)],
        );
        world.event("issues", "closed", "me", 9000);
        world.run(9010).unwrap();
        assert_eq!(world.waiting(), [("someone".into(), 2000, Some(true))]);
    }

    #[test]
    fn an_event_doesnt_bring_back_what_is_ignored_or_done() {
        let link = Link::parse("example/widget#7").unwrap();
        for ignored in [true, false] {
            let world = World::with_someone_waiting();
            let item = ready(world.store.find(&link)).unwrap().unwrap().id;
            if ignored {
                ready(world.store.ignore(item, time(1010))).unwrap();
            } else {
                ready(world.store.nothing_to_do(item, time(100), time(1010))).unwrap();
            }
            world.event("issues", "edited", "someone", 1100);
            assert!(!world.run(1110).unwrap().is_empty());
            world.run(1230).unwrap();
            // What is done can be listed for Undo for a while.
            let waiting = || {
                ready(world.store.waiting(time(99_999)))
                    .unwrap()
                    .items
                    .len()
            };
            assert_eq!(waiting(), 0);
            assert_eq!(world.run(9999).unwrap().len(), 0);
            world.thing("issues/7", "someone", None, &[("someone", 10_000)]);
            world.event("issue_comment", "created", "someone", 10_000);
            world.run(10_010).unwrap();
            assert_eq!(waiting(), usize::from(!ignored));
        }
    }

    #[test]
    fn an_event_about_something_unknown_adds_nothing() {
        let world = World::with_someone_waiting();
        world.thing("issues/8", "someone", None, &[]);
        world.event_about(8, "issue_comment", "created", "someone", 1100);
        assert_eq!(world.run(1110).unwrap().len(), 0);
        assert_eq!(world.waiting().len(), 1);
    }

    #[test]
    fn what_was_claimed_is_looked_at_when_the_claim_ends() {
        let world = World::with_someone_waiting();
        let link = Link::parse("example/widget#7").unwrap();
        let item = ready(world.store.find(&link)).unwrap().unwrap().id;
        let who = |session: &str| Worker {
            agent: "claude".into(),
            session: session.into(),
        };
        ready(world.store.start(item, &who("one"), false, time(1010))).unwrap();
        world.run(1600).unwrap();
        // The agent answers without an event, and stops.
        world.thing("issues/7", "someone", None, &[("me", 1700)]);
        ready(world.store.stop(item, Some(&who("two")), time(1701))).unwrap();
        assert_eq!(world.run(1711).unwrap().len(), 0);
        ready(world.store.stop(item, Some(&who("one")), time(1701))).unwrap();
        assert!(!world.run(1711).unwrap().is_empty());
        assert_eq!(world.waiting(), []);
        assert!(!world.run(1831).unwrap().is_empty());
        assert_eq!(world.run(99_999).unwrap().len(), 0);
        // There is nothing to end.
        ready(world.store.stop(item, None, time(99_999))).unwrap();
        assert_eq!(world.run(100_100).unwrap().len(), 0);
    }
}
