//! What a run may ask GitHub for once catching is done. Everything that only looks
//! shares it.

use crate::look::{User, read};
use guichet_github::{GitHub, Response};
use jdx_err::Result;
use jiff::{SignedDuration, Timestamp};
use std::cell::{Cell, RefCell};

/// The user's agents share GitHub's hourly limit, so this uses little of it.
pub(crate) const MOST_REQUESTS: u32 = 30;
/// Below one part in this many of the hourly limit, the rest is left to others.
const LEAVE: i64 = 3;
/// The next run starts a minute after this one.
const LONGEST: SignedDuration = SignedDuration::from_secs(40);

/// Counts requests, and notices when little of the hourly limit is left.
pub struct Careful<G> {
    github: G,
    started: Timestamp,
    requests: Cell<u32>,
    low: Cell<bool>,
    me: RefCell<Option<String>>,
}

impl<G: GitHub> Careful<G> {
    pub fn new(github: G, started: Timestamp) -> Self {
        Self {
            github,
            started,
            requests: Cell::new(0),
            low: Cell::new(false),
            me: RefCell::default(),
        }
    }

    /// It is time to stop.
    pub(crate) fn is_spent(&self, now: Timestamp) -> bool {
        self.low.get()
            || self.requests.get() >= MOST_REQUESTS
            || now.duration_since(self.started) > LONGEST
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
        if let (Some(limit), Some(left)) = (limit, res.number("x-ratelimit-remaining")) {
            self.low.set(left < limit / LEAVE);
        }
        Ok(res)
    }
}
