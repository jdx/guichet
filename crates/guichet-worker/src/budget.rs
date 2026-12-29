//! What a run may ask GitHub for once catching is done. Everything that only looks
//! shares it.

use crate::look::{User, read};
use guichet_github::{GitHub, Response};
use jdx_err::Result;
use jiff::{SignedDuration, Timestamp};
use std::cell::{Cell, RefCell};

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
    me: RefCell<Option<String>>,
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
            me: RefCell::default(),
        }
    }

    /// It is time to stop.
    pub(crate) fn is_spent(&self, now: Timestamp) -> bool {
        self.low.get()
            || self.requests.get() >= self.most.get()
            || self
                .share
                .get()
                .is_some_and(|share| self.paid.get() >= share)
            || now.duration_since(self.started) > LONGEST
    }

    /// The same for what comes first in a run, so that time and requests are left for the rest.
    pub(crate) fn is_half_spent(&self, now: Timestamp) -> bool {
        self.is_spent(now)
            || self.requests.get() >= MOST_REQUESTS / 2
            || now.duration_since(self.started) > LONGEST / 2
            || self
                .share
                .get()
                .is_some_and(|share| self.paid.get() >= share / 2)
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

    /// The user's name on GitHub: whoever the token belongs to.
    pub(crate) async fn me(&self) -> Result<String> {
        if let Some(me) = &*self.me.borrow() {
            return Ok(me.clone());
        }
        let user: User = read(&self.get("user", None).await?)?;
        *self.me.borrow_mut() = Some(user.login.clone());
        Ok(user.login)
    }
}

impl<G: GitHub> GitHub for Careful<G> {
    async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        self.requests.set(self.requests.get() + 1);
        let res = self.github.get(path, etag).await?;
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
        Ok(res)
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
}
