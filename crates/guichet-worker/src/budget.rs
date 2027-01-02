//! What a run may ask GitHub for once catching is done. Everything that only looks
//! shares it.
//!
//! With an app, there are two hourly limits: the app's for almost everything, and the
//! user's. Each has a budget of its own, so one that is used up doesn't stop the other.

use crate::look::{User, read};
use guichet_github::{GitHub, Response};
use guichet_store::Store;
use jdx_err::{Result, bail};
use jiff::{SignedDuration, Timestamp};
use std::cell::{Cell, RefCell};
use std::time::Duration;

/// As many as fit into [`LONGEST`].
pub(crate) const MOST_REQUESTS: u32 = 100;
/// One part in this many of the hourly limit is left to others, and to catching.
const LEAVE: i64 = 3;
/// A run may use so many times its even share of the hour, so that a lot of work at once
/// is done soon. The share of later runs is smaller then.
const BURST: i64 = 2;
/// The next run starts a minute after this one.
const LONGEST: SignedDuration = SignedDuration::from_secs(40);

/// Counts requests, and spreads what may be used of the hourly limit over the hour.
pub struct Careful<G> {
    github: G,
    started: Timestamp,
    requests: Cell<u32>,
    /// How many of them this run may make.
    most: Cell<u32>,
    /// Requests that count against the hourly limit. An unchanged page doesn't.
    paid: Cell<i64>,
    /// How many of those this run may make. GitHub's first answer tells.
    share: Cell<Option<i64>>,
    low: Cell<bool>,
    /// The same for GraphQL, which has another limit.
    few_queries: Cell<bool>,
}

impl<G: GitHub> Careful<G> {
    pub fn new(github: G, started: Timestamp) -> Self {
        Self {
            github,
            started,
            requests: Cell::new(0),
            most: Cell::new(MOST_REQUESTS),
            paid: Cell::new(0),
            share: Cell::new(None),
            low: Cell::new(false),
            few_queries: Cell::new(false),
        }
    }

    /// It is time to stop.
    pub(crate) fn is_spent(&self, now: Timestamp) -> bool {
        self.low.get()
            || self.few_queries.get()
            || self.requests.get() >= self.most.get()
            || self
                .share
                .get()
                .is_some_and(|share| self.paid.get() >= share)
            || now.duration_since(self.started) > LONGEST
    }

    /// The same for what comes first in a run, so that time and requests are left for the rest.
    pub(crate) fn is_half_spent(&self, now: Timestamp) -> bool {
        self.is_part_spent(2, now)
    }

    /// Whether one part in so many is used up.
    fn is_part_spent(&self, parts: u32, now: Timestamp) -> bool {
        self.is_spent(now)
            || self.requests.get() >= MOST_REQUESTS / parts
            || now.duration_since(self.started) > LONGEST / parts as i32
            || self
                .share
                .get()
                .is_some_and(|share| self.paid.get() >= share / i64::from(parts))
    }

    /// What comes next has its half of the requests, even if what came first has used more
    /// than its own. It only stops between two looks, and one look can take many.
    pub(crate) fn begin_second_half(&self) {
        let own = self.requests.get() + MOST_REQUESTS / 2;
        self.most.set(self.most.get().max(own));
        if let Some(share) = self.share.get() {
            let own = self.paid.get() + (share + 1) / 2;
            self.share.set(Some(share.max(own)));
        }
    }
}

impl<G: GitHub> GitHub for Careful<G> {
    async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        self.requests.set(self.requests.get() + 1);
        let res = self.github.get(path, etag).await?;
        self.count(&res);
        Ok(res)
    }

    async fn query(&self, body: &str) -> Result<Response> {
        self.requests.set(self.requests.get() + 1);
        let res = self.github.query(body).await?;
        // This limit is for whoever asks for a pull request too.
        if let (Some(limit), Some(left)) = (
            res.number("x-ratelimit-limit"),
            res.number("x-ratelimit-remaining"),
        ) && left < limit / LEAVE
        {
            self.few_queries.set(true);
        }
        Ok(res)
    }

    async fn no_access(&self, repo_id: i64, kind: &str) -> Result<Option<String>> {
        // Asking for the login doesn't count against this limit, but it takes time.
        self.requests.set(self.requests.get() + 1);
        self.github.no_access(repo_id, kind).await
    }

    async fn get_private(&self, repo_id: i64, path: &str, etag: Option<&str>) -> Result<Response> {
        self.requests.set(self.requests.get() + 1);
        let res = self.github.get_private(repo_id, path, etag).await?;
        // This can be the limit of another installation. It must not hide that the usual one is low.
        let was_low = self.low.get();
        self.count(&res);
        self.low.set(was_low || self.low.get());
        Ok(res)
    }

    async fn pause(&self, time: Duration) -> Result<()> {
        self.github.pause(time).await
    }
}

impl<G> Careful<G> {
    fn count(&self, res: &Response) {
        // Searches have a limit of their own.
        let counts = res.header("x-ratelimit-resource") != Some("search");
        let limit = res.number("x-ratelimit-limit").filter(|_| counts);
        if counts && res.status != 304 {
            self.paid.set(self.paid.get() + 1);
        }
        if let (Some(limit), Some(left)) = (limit, res.number("x-ratelimit-remaining")) {
            let free = left - limit / LEAVE;
            self.low.set(free < 0);
            if self.share.get().is_none() {
                let reset = res.number("x-ratelimit-reset").unwrap_or_default();
                let seconds = (reset - self.started.as_second()).clamp(60, 3600);
                self.share.set(Some(free * 60 / seconds * BURST));
            }
        }
    }
}

/// With an app, the user's name is asked for this often. It only changes with their token.
const NAME_LASTS: SignedDuration = SignedDuration::from_hours(1);

/// GitHub for everything that only looks. What it reads with [`GitHub::get`] is public, and
/// is read with the app's login if there is an app. Only [`GitHub::get_private`] can read more.
pub struct Lookups<G> {
    /// With the user's own login.
    user: Careful<G>,
    app: Option<Careful<G>>,
    me: RefCell<Option<String>>,
}

impl<G: GitHub> Lookups<G> {
    pub fn new(user: G, app: Option<G>, started: Timestamp) -> Self {
        Self {
            user: Careful::new(user, started),
            app: app.map(|app| Careful::new(app, started)),
            me: RefCell::default(),
        }
    }

    pub(crate) fn has_app(&self) -> bool {
        self.app.is_some()
    }

    /// The budget that lookups use.
    fn budget(&self) -> &Careful<G> {
        self.app.as_ref().unwrap_or(&self.user)
    }

    pub(crate) fn is_spent(&self, now: Timestamp) -> bool {
        self.budget().is_spent(now)
    }

    pub(crate) fn is_half_spent(&self, now: Timestamp) -> bool {
        self.budget().is_half_spent(now)
    }

    /// For what comes before the first half, and takes from it.
    pub(crate) fn is_quarter_spent(&self, now: Timestamp) -> bool {
        self.budget().is_part_spent(4, now)
    }

    pub(crate) fn begin_second_half(&self) {
        self.budget().begin_second_half();
    }

    /// Read what GitHub only tells the user's own login. With an app, this has the user's
    /// budget. Without one, whoever asks has looked at it already.
    pub(crate) async fn get_as_user(&self, path: &str, now: Timestamp) -> Result<Response> {
        if self.has_app() && self.user.is_spent(now) {
            bail!("too little of the user's own limit is left");
        }
        self.user.get(path, None).await
    }

    /// The user's name on GitHub: whoever their token belongs to. With an app, it is
    /// remembered, so that lookups go on while the user's own limit is used up.
    pub(crate) async fn me(&self, store: &Store, now: Timestamp) -> Result<String> {
        if let Some(me) = &*self.me.borrow() {
            return Ok(me.clone());
        }
        let known = if self.has_app() {
            store.me().await?
        } else {
            None
        };
        let me = match known {
            Some((me, at)) if now.duration_since(at) < NAME_LASTS => me,
            known => match (self.ask_who(now).await, known) {
                (Ok(me), _) => {
                    // Ownership and signed reopen events need a verified name
                    // even without an app. Only app lookups reuse the cache.
                    store.save_me(&me, now).await?;
                    me
                }
                // Asking again every minute wouldn't help while the limit is used up.
                (Err(_), Some((me, _))) => {
                    store.save_me(&me, now).await?;
                    me
                }
                (Err(err), None) => return Err(err),
            },
        };
        *self.me.borrow_mut() = Some(me.clone());
        Ok(me)
    }

    async fn ask_who(&self, now: Timestamp) -> Result<String> {
        let user: User = read(&self.get_as_user("user", now).await?)?;
        Ok(user.login)
    }
}

impl<G: GitHub> GitHub for Lookups<G> {
    async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        self.budget().get(path, etag).await
    }

    async fn query(&self, body: &str) -> Result<Response> {
        match &self.app {
            Some(app) => app.query(body).await,
            None => bail!("only guichet's GitHub App may ask this"),
        }
    }

    async fn no_access(&self, repo_id: i64, kind: &str) -> Result<Option<String>> {
        self.budget().no_access(repo_id, kind).await
    }

    async fn get_private(&self, repo_id: i64, path: &str, etag: Option<&str>) -> Result<Response> {
        self.budget().get_private(repo_id, path, etag).await
    }

    async fn pause(&self, time: Duration) -> Result<()> {
        self.budget().pause(time).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use guichet_store::ready;

    /// GitHub with so many requests left, for so many seconds.
    struct Limit(i64, i64);

    impl GitHub for Limit {
        async fn get(&self, path: &str, _: Option<&str>) -> Result<Response> {
            let headers = [
                ("x-ratelimit-limit", "5000".into()),
                ("x-ratelimit-remaining", self.0.to_string()),
                ("x-ratelimit-reset", self.1.to_string()),
                ("x-ratelimit-resource", path.into()),
            ];
            let status = if path == "same" { 304 } else { 200 };
            Ok(Response::new(status, &headers, String::new()))
        }

        async fn query(&self, _: &str) -> Result<Response> {
            self.get("graphql", None).await
        }
    }

    /// How many requests one run makes, and how many for what comes first.
    fn most(left: i64, seconds: i64, path: &str) -> (u32, u32) {
        let now = Timestamp::UNIX_EPOCH;
        let github = Careful::new(Limit(left, seconds), now);
        let mut half = None;
        while !github.is_spent(now) {
            if github.is_half_spent(now) {
                half.get_or_insert(github.requests.get());
            }
            ready(github.get(path, None)).unwrap();
        }
        let all = github.requests.get();
        (all, half.unwrap_or(all))
    }

    #[test]
    fn what_comes_first_leaves_time_and_requests() {
        let now = Timestamp::UNIX_EPOCH;
        let after = |seconds| now + SignedDuration::from_secs(seconds);
        let github = Careful::new(Limit(5000, 3600), now);
        assert!(!github.is_half_spent(after(20)));
        assert!(github.is_half_spent(after(21)));
        assert!(!github.is_spent(after(40)));
        assert!(github.is_spent(after(41)));

        let ask = |github: &Careful<_>, times| {
            for _ in 0..times {
                ready(github.get("core", None)).unwrap();
            }
        };
        // A run may make 4 requests now, and the first look took all of them.
        let github = Careful::new(Limit(1740, 1800), now);
        ask(&github, 4);
        assert!(github.is_spent(now));
        github.begin_second_half();
        ask(&github, 1);
        assert!(!github.is_spent(now));
        ask(&github, 1);
        assert!(github.is_spent(now));
        // Without that, nothing is added.
        let github = Careful::new(Limit(1740, 1800), now);
        ask(&github, 2);
        github.begin_second_half();
        ask(&github, 2);
        assert!(github.is_spent(now));
        // The same for requests that don't count against the limit.
        let left = |first| {
            let github = Careful::new(Limit(5000, 3600), now);
            for _ in 0..first {
                ready(github.get("same", None)).unwrap();
            }
            github.begin_second_half();
            let mut left = 0;
            while !github.is_spent(now) {
                ready(github.get("same", None)).unwrap();
                left += 1;
            }
            left
        };
        assert_eq!([0, 50, 60, 120].map(left), [100, 50, 50, 50]);
        // What is left to others stays theirs.
        let github = Careful::new(Limit(1600, 1800), now);
        ask(&github, 1);
        github.begin_second_half();
        assert!(github.is_spent(now));
    }

    #[test]
    fn looks_leave_graphql_to_whoever_asks() {
        let now = Timestamp::UNIX_EPOCH;
        let spent = |left| {
            let github = Careful::new(Limit(left, 1800), now);
            ready(github.query("")).unwrap();
            // It isn't taken from the other limit.
            assert_eq!((github.paid.get(), github.share.get()), (0, None));
            github.is_spent(now)
        };
        assert_eq!([1666, 1665].map(spent), [false, true]);
        // Without an app, nobody can.
        let github = Lookups::new(Limit(5000, 1800), None, now);
        assert!(ready(github.query("")).is_err());
    }

    #[test]
    fn a_run_uses_its_share_of_the_hour() {
        assert_eq!(most(5000, 3600, "core"), (100, 50));
        // 334 of them are free, for half an hour.
        assert_eq!(most(2000, 1800, "core"), (22, 11));
        // The limit is about to start again.
        assert_eq!(most(2000, 20, "core"), (100, 50));
        // The rest is for others.
        assert_eq!(most(1600, 1800, "core"), (1, 1));
        // What hasn't changed is free, and searches have their own limit.
        assert_eq!(most(2000, 1800, "same"), (100, 50));
        assert_eq!(most(2000, 1800, "search"), (100, 50));
    }

    /// Notes who asks for what. The user's limit has so many requests left.
    struct Login<'a>(&'static str, i64, &'a RefCell<Vec<String>>);

    impl GitHub for Login<'_> {
        async fn get(&self, path: &str, _: Option<&str>) -> Result<Response> {
            self.2.borrow_mut().push(format!("{} {path}", self.0));
            let headers = [
                ("x-ratelimit-limit", "5000".into()),
                ("x-ratelimit-remaining", self.1.to_string()),
                ("x-ratelimit-reset", "1800".into()),
            ];
            let status = if self.1 == 0 { 403 } else { 200 };
            let body = r#"{"login":"me","type":"User"}"#;
            Ok(Response::new(status, &headers, body.into()))
        }
    }

    #[test]
    fn the_two_limits_have_separate_budgets() {
        let now = Timestamp::UNIX_EPOCH;
        let asked = RefCell::default();
        let lookups = |user, app: Option<i64>| {
            let app = app.map(|left| Login("app", left, &asked));
            Lookups::new(Login("user", user, &asked), app, now)
        };
        // Little of the user's own limit is left.
        let github = lookups(1000, Some(5000));
        ready(github.get_as_user("a", now)).unwrap();
        assert!(!github.is_spent(now));
        assert!(ready(github.get_as_user("b", now)).is_err());
        ready(github.get("c", None)).unwrap();
        assert!(!github.is_spent(now));
        // Of what is left for others, a run only takes its share, which is 2 here.
        let github = lookups(1700, Some(5000));
        ready(github.get_as_user("a", now)).unwrap();
        ready(github.get_as_user("a", now)).unwrap();
        assert!(ready(github.get_as_user("b", now)).is_err());
        assert!(!github.is_spent(now));
        // Little of the app's limit is left.
        let github = lookups(5000, Some(1000));
        ready(github.get("d", None)).unwrap();
        assert!(github.is_spent(now));
        ready(github.get_as_user("e", now)).unwrap();
        // Without an app, there is only one.
        let github = lookups(1000, None);
        ready(github.get("f", None)).unwrap();
        assert!(github.is_spent(now));
        ready(github.get_as_user("g", now)).unwrap();
        let asked = asked.borrow();
        assert_eq!(
            asked[..],
            [
                "user a", "app c", "user a", "user a", "app d", "user e", "user f", "user g"
            ]
        );
    }

    #[test]
    fn with_an_app_the_users_name_is_remembered() {
        let store = Store::in_memory().unwrap();
        let asked = RefCell::new(Vec::new());
        let me = |left, app: bool, second| {
            asked.borrow_mut().clear();
            let now = Timestamp::from_second(second).unwrap();
            let app = app.then_some(Login("app", 5000, &asked));
            let github = Lookups::new(Login("user", left, &asked), app, now);
            let me = ready(github.me(&store, now)).ok();
            assert_eq!(ready(github.me(&store, now)).ok(), me);
            (me, asked.borrow().first().cloned())
        };
        let (name, ask) = (Some("me".to_string()), Some("user user".to_string()));
        assert_eq!(me(0, true, 0), (None, ask.clone()));
        // Without an app, every run asks, as ever.
        for _ in 0..2 {
            assert_eq!(me(5000, false, 0), (name.clone(), ask.clone()));
        }
        // A signed reopen can use the last verified name immediately.
        let now = Timestamp::from_second(0).unwrap();
        let pull = guichet_store::Found {
            repo: "example/widget".into(),
            number: 7,
            title: "Example".into(),
            created_at: None,
            updated_at: now,
        };
        ready(store.pull_opened("me", &pull, now)).unwrap();
        assert_eq!(
            ready(store.due_pulls(Timestamp::from_second(300).unwrap(), 1))
                .unwrap()
                .len(),
            1
        );
        assert_eq!(me(5000, true, 0), (name.clone(), None));
        assert_eq!(me(5000, true, 3599), (name.clone(), None));
        assert_eq!(me(0, true, 3600), (name.clone(), ask.clone()));
        assert_eq!(me(0, true, 3601), (name.clone(), None));
        assert_eq!(me(5000, true, 7200), (name, ask));
    }
}
