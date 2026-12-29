//! Looking at what notifications are about, to see who had the last word.
//!
//! A notification only says that something happened. Whether someone is waiting for
//! the user is on GitHub, and the user's own answers never send one.

use crate::work::follow;
use guichet_github::{GitHub, Response};
use guichet_store::{Due, Look, State, Store};
use jdx_err::{Result, WrapErr, bail};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::cell::Cell;

/// The user's agents share GitHub's hourly limit, so this uses little of it.
const MOST_REQUESTS: u32 = 30;
/// Below one part in this many of the hourly limit, the rest is left to others.
const LEAVE: i64 = 3;
/// The next run starts a minute after this one.
const LONGEST: SignedDuration = SignedDuration::from_secs(40);
/// Nothing tells guichet that the user has answered, so it looks again.
const AGAIN: SignedDuration = SignedDuration::from_mins(10);
/// For some seconds after a review, GitHub can still answer as if nothing changed.
const SETTLED: SignedDuration = SignedDuration::from_mins(2);
const AFTER_FAILURE: SignedDuration = SignedDuration::from_mins(30);
const PER_PAGE: i64 = 100;
/// So many pages with nothing but machines are read for one item.
const MOST_PAGES: i64 = 10;

/// Look at what is due. An `Err` is about the run, or about the last item. That one
/// is tried again later, so it can't hold up the others.
///
/// `machines` are the names of machines that GitHub takes for people, with commas.
pub async fn run(
    github: &impl GitHub,
    store: &Store,
    machines: &str,
    clock: impl Fn() -> Timestamp,
) -> Result<()> {
    let started = clock();
    let due = store.due(started, MOST_REQUESTS as usize).await?;
    if due.is_empty() {
        return Ok(());
    }
    let github = Careful {
        github,
        requests: Cell::new(0),
        low: Cell::new(false),
    };
    let me: User = read(&github.get("user", None).await?)?;
    let people = People {
        me: &me.login,
        machines: machines.split(',').map(str::trim).collect(),
    };
    for at in &due {
        let now = clock();
        let enough = github.low.get() || github.requests.get() >= MOST_REQUESTS;
        if enough || now.duration_since(started) > LONGEST {
            break;
        }
        match look(&github, at, &people, now).await {
            Ok(look) => {
                let waits = match &look {
                    Look::Seen(state) => state.waiting,
                    Look::Unchanged => at.was_waiting(),
                    Look::Hidden | Look::Failed(_) => false,
                };
                let again = match at.was_notified() {
                    _ if waits => Some(now + AGAIN),
                    true => Some(now + SETTLED),
                    false => None,
                };
                store.looked(at, &look, again).await?;
            }
            // Most likely, GitHub fails or refuses. So this doesn't ask for the next one
            // right away.
            Err(err) => {
                let failed = Look::Failed(format!("{err:#}"));
                store.looked(at, &failed, Some(now + AFTER_FAILURE)).await?;
                return Err(err);
            }
        }
    }
    Ok(())
}

/// Counts requests, and notices when little of the hourly limit is left.
struct Careful<'a, G> {
    github: &'a G,
    requests: Cell<u32>,
    low: Cell<bool>,
}

impl<G: GitHub> GitHub for Careful<'_, G> {
    async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        self.requests.set(self.requests.get() + 1);
        let res = self.github.get(path, etag).await?;
        let limit = res.number("x-ratelimit-limit");
        if let (Some(limit), Some(left)) = (limit, res.number("x-ratelimit-remaining")) {
            self.low.set(left < limit / LEAVE);
        }
        Ok(res)
    }
}

#[derive(Debug, Clone, Deserialize)]
struct User {
    login: String,
    #[serde(rename = "type")]
    kind: String,
}

/// An issue, pull request or discussion.
#[derive(Deserialize)]
struct Thing {
    /// `None` if the account was deleted.
    user: Option<User>,
    state: String,
    comments: i64,
    created_at: Timestamp,
    /// GitHub doesn't have this for discussions.
    #[serde(default)]
    closed_at: Option<Timestamp>,
}

/// A comment or a review.
#[derive(Deserialize)]
struct Post {
    user: Option<User>,
    /// A review that isn't submitted yet has no time.
    #[serde(alias = "submitted_at")]
    created_at: Option<Timestamp>,
}

/// What a person wrote.
struct Word {
    who: String,
    at: Timestamp,
}

struct People<'a> {
    me: &'a str,
    machines: Vec<&'a str>,
}

impl People<'_> {
    fn is_me(&self, word: &Word) -> bool {
        word.who.eq_ignore_ascii_case(self.me)
    }

    fn is_machine(&self, who: &str) -> bool {
        self.machines.iter().any(|m| who.eq_ignore_ascii_case(m))
    }

    /// `None` if a machine wrote it.
    fn word(&self, post: Post) -> Option<Word> {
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
        })
    }
}

async fn look(github: &impl GitHub, at: &Due, people: &People<'_>, now: Timestamp) -> Result<Look> {
    let kind = match at.kind.as_str() {
        "Discussion" => "discussions",
        _ => "issues",
    };
    let path = format!("repos/{}/{kind}/{}", at.repo, at.number);
    // If the last word was from someone who counts as a machine now, it has to be read
    // again, even if nothing changed.
    let outdated = at
        .word_by
        .as_deref()
        .is_some_and(|who| people.is_machine(who));
    let etag = at.etag.as_deref().filter(|_| !outdated);
    let res = follow(github, &path, etag).await?;
    let thing: Thing = match res.status {
        304 => return Ok(Look::Unchanged),
        404 | 410 | 451 => return Ok(Look::Hidden),
        _ => read(&res)?,
    };
    let mut state = State {
        etag: res.header("etag").map(Into::into),
        closed: thing.state != "open",
        ..State::default()
    };
    let closed_at = thing.closed_at.filter(|_| state.closed);
    let opening = thing.created_at;
    // GitHub doesn't say when a discussion was closed, only that it was after this.
    state.open_at = if state.closed {
        at.open_at()
    } else {
        Some(now)
    };
    let post = Post {
        user: thing.user,
        created_at: Some(opening),
    };
    let mut words = Vec::from_iter(people.word(post));
    let last = (thing.comments + PER_PAGE - 1) / PER_PAGE;
    let Some(comments) = newest(github, people, &format!("{path}/comments"), last).await? else {
        return Ok(Look::Hidden);
    };
    words.extend(comments.words);
    let mut all = comments.all;
    if at.kind == "PullRequest" {
        // GitHub lists each comment on the code as a review too, also replies.
        let path = format!("repos/{}/pulls/{}/reviews", at.repo, at.number);
        let Some(reviews) = newest(github, people, &path, 1).await? else {
            return Ok(Look::Hidden);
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
            && match closed_at {
                Some(closed) => word.at > closed,
                // If this can't tell, it is better to show too much.
                None => !state.closed || word.at > state.open_at.unwrap_or(opening),
            };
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

fn read<T: DeserializeOwned>(res: &Response) -> Result<T> {
    if res.status != 200 {
        bail!("GitHub answered {}", res.status);
    }
    serde_json::from_str(&res.body).wrap_err("GitHub's answer is unreadable")
}

#[cfg(test)]
mod tests {
    use super::*;
    use guichet_core::Kind;
    use guichet_store::ready;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Answers with these bodies, and with 404 to everything else. The `ETag` is the
    /// body itself.
    #[derive(Default)]
    struct Fake {
        pages: RefCell<HashMap<String, String>>,
        requests: RefCell<Vec<String>>,
        left: Cell<i64>,
    }

    impl GitHub for Fake {
        async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
            self.requests.borrow_mut().push(path.into());
            let body = self.pages.borrow().get(path).cloned();
            let (status, body) = match body {
                Some(body) if body == "broken" => (500, body),
                Some(body) if etag == Some(&body) => (304, body),
                Some(body) => (200, body),
                None => (404, "{}".into()),
            };
            let headers = [
                ("etag", body.clone()),
                ("x-ratelimit-limit", "5000".into()),
                ("x-ratelimit-remaining", self.left.get().to_string()),
            ];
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

        /// Run once, and say what was asked for.
        fn run(&self, second: i64) -> Result<Vec<String>> {
            self.fake.requests.borrow_mut().clear();
            ready(run(&self.fake, &self.store, self.machines.get(), || {
                time(second)
            }))?;
            Ok(self.fake.requests.borrow().clone())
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
        let posts = list
            .iter()
            .map(|(by, at)| format!(r#"{{"user":{},"{name}":"{}"}}"#, user(by), time(*at)));
        format!("[{}]", posts.collect::<Vec<_>>().join(","))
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
        assert_eq!(ready(world.store.waiting(time(0))).unwrap().unknown, 1);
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
        assert_eq!(ready(world.store.waiting(time(0))).unwrap().unknown, 1);
        world.run(1060).unwrap();
        assert_eq!(world.waiting().len(), 1);
        // GitHub doesn't show this one.
        world.notify("Issue", 3, 1070);
        world.run(1070).unwrap();
        assert_eq!(ready(world.store.waiting(time(0))).unwrap().unknown, 2);
    }

    #[test]
    fn it_leaves_most_of_the_limit_to_others() {
        let world = World::new();
        for number in 1..=40 {
            world.thing(
                &format!("issues/{number}"),
                "someone",
                None,
                &[("ci[bot]", 200)],
            );
            world.notify("Issue", number, 1000);
        }
        let asked = world.run(1000).unwrap().len();
        assert!((30..=32).contains(&asked), "{asked}");
        world.fake.left.set(1600);
        assert_eq!(world.run(1060).unwrap().len(), 1);
    }
}
