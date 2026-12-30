//! "Merge it when it's done", as this program does it. The rules are in
//! [`guichet_approval::later`].

use crate::desk::Desk;
use crate::github::{Api, until, wait};
use crate::pending;
use guichet_approval::done::Rules;
pub use guichet_approval::later::Later;
use guichet_approval::later::with_reasons;
use guichet_approval::pending::{Memory, Pending, Progress};
use guichet_approval::text::plain;
use jdx_err::Result;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::MutexGuard;
use std::time::{Duration, Instant};

/// Between two looks at everything.
const EVERY: Duration = Duration::from_secs(60);
/// How long GitHub gets to merge after a mark.
pub const TO_MERGE: Duration = Duration::from_secs(60);

impl Desk {
    /// Never ends. `done` runs after each round.
    pub fn keep_looking(&self, done: impl Fn()) -> ! {
        loop {
            self.round();
            done();
            std::thread::sleep(EVERY);
        }
    }

    /// Look at every go-ahead once. A problem with one doesn't stop the others.
    pub fn round(&self) {
        let all = match pending::all(&self.config.dir) {
            Ok(all) => all,
            Err(e) => return eprintln!("Go-aheads can't be read: {e:#}"),
        };
        self.progress.keep_only(&all);
        for pending in all {
            let pending = match pending {
                Ok(pending) => pending,
                Err(e) => {
                    eprintln!("A go-ahead can't be read: {e:#}");
                    continue;
                }
            };
            let result = catch_unwind(AssertUnwindSafe(|| wait(self.later().attend(&pending))));
            let problem = match result {
                Ok(Ok(())) => continue,
                Ok(Err(e)) => format!("{e:#}"),
                Err(_) => "the program failed".into(),
            };
            let (repository, number) = (&pending.repository, pending.number);
            eprintln!("{repository}#{number}: {}", plain(&problem, 1000));
            if let Err(e) = wait(self.later().failed(&pending, &problem)) {
                eprintln!("{repository}#{number}: {e:#}");
            }
        }
    }

    pub fn later(&self) -> Later<'_, crate::github::GitHub, Self> {
        Later {
            api: Api(&self.github),
            memory: self,
        }
    }

    /// The go-ahead with why it is over, also if only the log or this process knows that.
    pub fn with_reasons(&self, pending: Pending) -> Pending {
        with_reasons(self, pending)
    }
}

impl Memory for Desk {
    type Turn<'a> = MutexGuard<'a, ()>;

    async fn turn(&self) -> MutexGuard<'_, ()> {
        Desk::turn(self)
    }

    fn rules(&self, repository: &str) -> Option<Rules> {
        self.config.rules(repository)
    }

    fn has_passkey(&self, id: &str) -> Result<bool> {
        let passkeys = self.passkeys.load()?.passkeys;
        Ok(passkeys.iter().any(|named| named.id() == id))
    }

    fn get(&self, repository: &str, number: u64) -> Result<Option<Pending>> {
        pending::get(&self.config.dir, repository, number)
    }

    fn save(&self, pending: &Pending) -> Result<()> {
        pending::save(&self.config.dir, pending)
    }

    fn remove(&self, repository: &str, number: u64) -> Result<()> {
        pending::remove(&self.config.dir, repository, number)
    }

    fn progress(&self) -> &Progress {
        &self.progress
    }

    async fn pause(&self) {
        std::thread::sleep(self.pace);
    }

    fn to_merge(&self) -> Duration {
        self.to_merge
    }

    fn report(&self, pending: &Pending, problem: &str) {
        let (repository, number) = (&pending.repository, pending.number);
        eprintln!("{repository}#{number}: {}", plain(problem, 1000));
    }

    fn elapsed(&self) -> Duration {
        self.since.elapsed()
    }

    async fn within<T>(&self, limit: Duration, work: impl Future<Output = T>) -> Option<T> {
        // The work fails by itself then.
        Some(until(Instant::now() + limit, work).await)
    }
}
