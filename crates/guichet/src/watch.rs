//! Watching a pull request until someone has to do something about it, maybe for days. The Worker
//! says what it may need, and this only looks for what is new in there.

use crate::wait::{Asked, BUSY_PAUSE, PAUSE, PUSH_SHOWS, World, list};
use guichet_core::{Check, Need, NeedKind, PullCopy};
use jdx_err::{Result, WrapErr, bail};
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Display, Formatter};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

/// Many of these run at the same time, each for hours.
const LONG_PAUSE: Duration = Duration::from_secs(60);
/// The network can be gone for a while. After this long, whoever started it has to know that
/// nobody is watching.
const LONGEST_GAP: Duration = Duration::from_secs(60 * 60);
/// GitHub may not have shown something yet when it was read right after.
const SHOWS_LATE: SignedDuration = SignedDuration::from_secs(10);

/// Why it ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reason {
    pub what: &'static str,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl Display for Reason {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.text)?;
        self.url.iter().try_for_each(|url| write!(f, "  {url}"))
    }
}

// Older CLIs saved only recent IDs. Only a complete set makes absence meaningful.
const SNAPSHOT: &str = "v1";

fn tracked(need: &Need) -> bool {
    matches!(need.what, NeedKind::Check | NeedKind::Findings)
}

/// What whoever starts this knows already.
#[derive(Debug, Default)]
pub struct Start {
    /// Everything that is older. Without it, everything that is there at the start.
    pub since: Option<Timestamp>,
    /// The IDs that the last answer included.
    pub shown: Vec<String>,
}

impl Start {
    /// `shown` is what [`Again`] printed.
    pub fn new(since: Option<Timestamp>, shown: Option<&str>) -> Self {
        let ids = shown.unwrap_or_default().split(',');
        let ids = ids.filter(|id| !id.is_empty());
        Self {
            since,
            shown: ids.map(Into::into).collect(),
        }
    }

    /// Whether this was known, if everything before `since` was.
    pub fn knows(&self, need: &Need, since: Timestamp) -> bool {
        self.reported(need) || (is_older(need, since) && !(tracked(need) && self.snapshot()))
    }

    pub fn reported(&self, need: &Need) -> bool {
        let key = id(need);
        self.shown
            .iter()
            .any(|shown| key == *shown || key.strip_prefix("c-") == Some(shown))
    }

    fn snapshot(&self) -> bool {
        self.shown.iter().any(|id| id == SNAPSHOT)
    }
}

/// How to start it again, so that nothing is missed or repeated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Again {
    pub since: Timestamp,
    pub shown: Vec<String>,
}

impl Again {
    /// `open` are IDs that GitHub says nothing about at the moment.
    pub fn new(known: &[Need], open: &[String], pull: &PullCopy, except: &[String]) -> Self {
        let since = pull.read_at;
        let mut shown = vec![SNAPSHOT.to_string()];
        shown.extend(
            known
                .iter()
                .filter(|need| tracked(need) || !is_older(need, since))
                .map(id),
        );
        shown.extend(open.iter().cloned());
        for (app, review) in reviews(pull, except) {
            match review {
                Review::Missing(check, _) => shown.push(missing_id(pull, app, check)),
                Review::Finished(check) if check.ended_at > Some(since) => {
                    shown.push(review_id(app, check))
                }
                _ => {}
            }
        }
        shown.extend(
            pull.threads
                .iter()
                .filter(|t| t.resolved)
                .map(|t| resolved_id(&t.id)),
        );
        Self { since, shown }
    }
}

impl Display for Again {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "--since {}", self.since)?;
        match self.shown.is_empty() {
            true => Ok(()),
            false => write!(f, " --shown {}", self.shown.join(",")),
        }
    }
}

/// Whether it was there before `since`, and not so shortly before that GitHub may not have shown
/// it. GitHub doesn't say since when there is a conflict.
fn is_older(need: &Need, since: Timestamp) -> bool {
    need.at.is_some_and(|at| at < since - SHOWS_LATE)
}

/// Another version of Rust may make another one of it. Then it only counts as new once more.
fn id(need: &Need) -> String {
    let mut hash = DefaultHasher::new();
    let what = reason(need).what;
    (what, &need.name, &need.url, need.at).hash(&mut hash);
    let prefix = if need.what == NeedKind::Conflict {
        "c-"
    } else {
        ""
    };
    format!("{prefix}{:016x}", hash.finish())
}

/// How far the review bots are with the newest commit, by the name of each bot's app.
enum Review<'a> {
    /// It has ended without a review.
    Missing(&'a Check, String),
    Running,
    Finished(&'a Check),
}

fn reviews<'a>(pull: &'a PullCopy, except: &[String]) -> BTreeMap<&'a str, Review<'a>> {
    let mut reviews = BTreeMap::new();
    let checks = pull.checks.iter().filter(|check| check.reviewer);
    for check in checks.filter(|check| !except.contains(&check.name)) {
        let Some(app) = check.app.as_deref() else {
            continue;
        };
        let new = match check.missing_review() {
            Some(missing) => Review::Missing(check, missing.to_string()),
            None if !check.ended => Review::Running,
            None => Review::Finished(check),
        };
        // With several checks, all of them have to be finished.
        match (reviews.get(app), &new) {
            (Some(Review::Missing(..)), _) | (Some(Review::Running), Review::Finished(_)) => {}
            (Some(Review::Finished(old)), Review::Finished(new)) if old.ended_at > new.ended_at => {
            }
            _ => {
                reviews.insert(app, new);
            }
        }
    }
    reviews
}

/// The same as [`id`] for a review that is finished.
fn review_id(app: &str, check: &Check) -> String {
    let mut hash = DefaultHasher::new();
    ("review", app, &check.name, check.ended_at).hash(&mut hash);
    format!("{:016x}", hash.finish())
}

fn missing_id(pull: &PullCopy, app: &str, check: &Check) -> String {
    let mut hash = DefaultHasher::new();
    (
        &pull.head,
        review_id(app, check),
        &check.unreviewed,
        &check.url,
    )
        .hash(&mut hash);
    format!("m{:016x}", hash.finish())
}

fn resolved_id(thread: &str) -> String {
    let mut hash = DefaultHasher::new();
    thread.hash(&mut hash);
    format!("r{:016x}", hash.finish())
}

pub struct Watched {
    pub pull: Box<PullCopy>,
    /// Empty if the time ran out.
    pub why: Vec<Reason>,
    /// What was written since then can be new to whoever started this.
    pub since: Timestamp,
    pub again: Again,
    /// The last reads failed, so this may be old.
    pub is_old: bool,
}

/// Watch it until it is merged or closed, or needs something that it didn't need at the start.
/// `start` can say what was known at the start.
pub fn watch(
    world: &mut impl World,
    except: &[String],
    start: &Start,
    timeout: Duration,
) -> Result<Watched> {
    /// The first read, and the newest one.
    struct Seen {
        first: Timestamp,
        known: Vec<Need>,
        /// While GitHub works out again whether there is a conflict: the IDs of those that were known.
        open: Vec<String>,
        /// The bots whose review isn't missing. A push doesn't change that, because the next review
        /// usually comes by itself. But it is missing once the bot couldn't finish it.
        reviewed: BTreeSet<String>,
        missing_ids: Vec<String>,
        pull: Box<PullCopy>,
    }
    let since = start.since;
    let mut seen: Option<Seen> = None;
    let mut other_commit = None;
    let mut failing_since = None;
    loop {
        let left = timeout.saturating_sub(world.waited());
        if left.is_zero() {
            let Some(Seen {
                first,
                known,
                open,
                pull,
                ..
            }) = seen
            else {
                let why = other_commit.as_deref();
                let why = why.unwrap_or("guichet couldn't read the pull request");
                bail!("the time is over, and {why}");
            };
            return Ok(Watched {
                again: Again::new(&known, &open, &pull, except),
                pull,
                why: Vec::new(),
                since: since.unwrap_or(first),
                is_old: failing_since.is_some(),
            });
        }
        match world.ask(false, left) {
            Ok(Asked::Read { needs: None, .. }) => {
                bail!("your Worker is too old for `--until-needed`. Deploy the newest one first")
            }
            Ok(Asked::Read {
                pull,
                needs: Some(mut needs),
                ..
            }) => {
                failing_since = None;
                // Whoever watches may push again.
                world.any_commit();
                needs.retain(|need| need.what != NeedKind::Check || !except.contains(&need.name));
                let first = seen.as_ref().map_or(pull.read_at, |seen| seen.first);
                let is_known = |need: &&Need| match (&seen, since) {
                    (Some(seen), _) => {
                        let is_open = || seen.open.contains(&id(need));
                        seen.known.contains(need) || need.what == NeedKind::Conflict && is_open()
                    }
                    (None, Some(since)) => start.knows(need, since),
                    (None, None) => true,
                };
                let new: Vec<_> = needs.iter().filter(|need| !is_known(need)).collect();
                let open: Vec<String> = match &seen {
                    _ if pull.mergeable != "UNKNOWN" => Vec::new(),
                    None if start.snapshot() => start
                        .shown
                        .iter()
                        .filter(|id| id.starts_with("c-"))
                        .cloned()
                        .collect(),
                    None => start.shown.iter().map(|key| format!("c-{key}")).collect(),
                    Some(seen) => {
                        let known = seen.known.iter();
                        let conflicts = known.filter(|need| need.what == NeedKind::Conflict);
                        conflicts.map(id).chain(seen.open.clone()).collect()
                    }
                };
                let mut reviewed = match &mut seen {
                    Some(seen) => std::mem::take(&mut seen.reviewed),
                    None => BTreeSet::new(),
                };
                let mut came = Vec::new();
                let mut missing = Vec::new();
                let mut missing_ids = Vec::new();
                for (app, review) in reviews(&pull, except) {
                    match review {
                        Review::Missing(check, why) => {
                            let key = missing_id(&pull, app, check);
                            let changed = match &seen {
                                Some(last) => !last.missing_ids.contains(&key),
                                None => {
                                    since.is_some_and(|since| {
                                        start.snapshot() || check.ended_at > Some(since)
                                    }) && !start.shown.contains(&key)
                                }
                            };
                            if changed {
                                came.push(Reason {
                                    what: "missing_review",
                                    text: why.clone(),
                                    url: check.url.clone(),
                                });
                            }
                            if !start.shown.contains(&key) {
                                missing.push(why);
                            }
                            missing_ids.push(key);
                            reviewed.remove(app);
                        }
                        Review::Running if !reviewed.contains(app) => {
                            missing.push(format!("{app} is still reviewing"));
                        }
                        Review::Running => {}
                        Review::Finished(check) => {
                            // Unlike a text, GitHub shows it right away. So whoever read the pull
                            // request after that has seen it.
                            let is_later = |than| check.ended_at.is_some_and(|at| at > than);
                            let is_new = match (&seen, since) {
                                (Some(_), since) => is_later(since.unwrap_or(first)),
                                (None, Some(since)) => is_later(since),
                                (None, None) => false,
                            } && !start.shown.contains(&review_id(app, check));
                            if reviewed.insert(app.into()) && is_new {
                                came.push(Reason {
                                    what: "review",
                                    text: format!("{app} has finished a review that was missing"),
                                    url: check.url.clone(),
                                });
                            }
                        }
                    }
                }
                let mut oldest = new.iter().filter_map(|need| need.at).min();
                for thread in pull.threads.iter().filter(|t| !t.resolved) {
                    let reopened = match &seen {
                        Some(last) => last
                            .pull
                            .threads
                            .iter()
                            .any(|t| t.resolved && t.id == thread.id),
                        None => start.shown.contains(&resolved_id(&thread.id)),
                    };
                    if reopened && let Some(post) = thread.posts.first() {
                        oldest = Some(oldest.map_or(post.at, |at| at.min(post.at)));
                        came.push(Reason {
                            what: "reopened",
                            text: format!("A thread on {} reopened", thread.path),
                            url: Some(post.url.clone()),
                        });
                    }
                }
                if !pull.is_open() || !new.is_empty() || !came.is_empty() {
                    let since = since.unwrap_or(first);
                    return Ok(Watched {
                        why: over(&pull)
                            .into_iter()
                            .chain(new.into_iter().map(|need| dated_reason(need, since)))
                            .chain(came)
                            .collect(),
                        again: Again::new(&needs, &open, &pull, except),
                        since: oldest.map_or(since, |oldest| oldest.min(since)),
                        pull,
                        is_old: false,
                    });
                }
                if seen.is_none() {
                    let known: Vec<_> = needs
                        .iter()
                        .filter(|need| !start.reported(need))
                        .map(|need| reason(need).text)
                        .collect();
                    let known = match known.is_empty() {
                        true => String::new(),
                        false => format!(". Known already: {}", list(&known)),
                    };
                    let missing = match missing.is_empty() {
                        true => String::new(),
                        false => format!(". Reviews that are missing: {}", list(&missing)),
                    };
                    world.say(format!("Watching until it needs something{known}{missing}"));
                }
                // What is gone and comes back is new again, such as a check that fails twice.
                seen = Some(Seen {
                    first,
                    known: needs,
                    open,
                    reviewed,
                    missing_ids,
                    pull,
                });
            }
            Ok(Asked::Busy) => {
                let left = timeout.saturating_sub(world.waited());
                world.pause(left.min(BUSY_PAUSE));
                continue;
            }
            Ok(Asked::OtherCommit(why)) => {
                if world.waited() >= PUSH_SHOWS {
                    crate::wait::after_push(world, timeout, start, except, &[], None);
                    bail!("{why}");
                }
                failing_since = None;
                other_commit = Some(why);
            }
            // It had no more time, so that says nothing about guichet.
            Err(_) if world.waited() >= timeout => continue,
            Err(err) if !crate::client::temporary(&err) => return Err(err),
            Err(err) => {
                let is_first = failing_since.is_none();
                let now = world.waited();
                let failing = now - *failing_since.get_or_insert(now);
                // At the start, it is more likely about the request or the setup.
                let longest = match seen {
                    Some(_) => LONGEST_GAP,
                    None => PUSH_SHOWS,
                };
                if failing >= longest {
                    let again = (seen.as_ref())
                        .map(|seen| Again::new(&seen.known, &seen.open, &seen.pull, except));
                    let again = again.map(|again| format!(". Start it again with {again}"));
                    let again = again.unwrap_or_default();
                    return Err(err)
                        .wrap_err(format!("nobody watches this pull request anymore{again}"));
                }
                if is_first {
                    world.say(format!("Trying again: {err:#}"));
                }
            }
        }
        let left = timeout.saturating_sub(world.waited());
        world.pause(left.min(match seen {
            Some(_) => LONG_PAUSE,
            None => PAUSE,
        }));
    }
}

fn over(pull: &PullCopy) -> Option<Reason> {
    let (what, text) = match &*pull.state {
        "OPEN" => return None,
        "MERGED" => ("merged", "It was merged"),
        _ => ("closed", "It was closed without a merge"),
    };
    Some(Reason {
        what,
        text: text.into(),
        url: None,
    })
}

pub fn dated_reason(need: &Need, since: Timestamp) -> Reason {
    let mut why = reason(need);
    if tracked(need)
        && let Some(at) = need.at.filter(|at| *at < since)
    {
        why.text = format!("Older result ({at}) — {}", why.text);
    }
    why
}

pub fn reason(need: &Need) -> Reason {
    let name = &need.name;
    let (what, text) = match need.what {
        NeedKind::Check => ("check", format!("A check failed: {name}")),
        NeedKind::Conflict => ("conflict", format!("It conflicts with {name}")),
        NeedKind::Findings => ("findings", format!("{name} may have written findings")),
        NeedKind::Person => ("person", format!("{name} wrote something")),
        NeedKind::Other => (
            "other",
            format!("Something that this version doesn't know: {name}"),
        ),
    };
    Reason {
        what,
        text,
        url: need.url.clone(),
    }
}

/// Before the pull request itself. Once it is merged or closed, there is nothing to go on with.
pub fn text(why: &[Reason], again: Option<&Again>) -> String {
    let mut out = String::from("Ended because of this:\n");
    for reason in why {
        out += &format!("  {reason}\n");
    }
    if let Some(again) = again {
        out += &format!("Once you have handled it, start this again with {again}\n");
    }
    out + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use NeedKind::*;
    use jdx_err::err;
    use serde_json::json;
    use std::cell::Cell;

    /// 2027-01-15T08:00:00Z, when it is read first.
    const START: i64 = 1_800_000_000;
    const HOUR: u64 = 3600;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(START + second).unwrap()
    }

    /// What guichet answers from a second on.
    type Answer = (u64, Box<dyn Fn() -> Result<Asked>>);

    #[derive(Default)]
    struct Fake {
        answers: Vec<Answer>,
        waited: u64,
        asked: Vec<u64>,
        said: Vec<String>,
        any_commit: bool,
        /// A real clock never shows the same time twice.
        looks: Cell<u64>,
    }

    impl World for Fake {
        fn ask(&mut self, _: bool, _: Duration) -> Result<Asked> {
            self.asked.push(self.waited);
            let mut answers = self.answers.iter().rev();
            let (_, answer) = answers.find(|(from, _)| *from <= self.waited).unwrap();
            answer()
        }

        fn pause(&mut self, time: Duration) {
            self.waited += time.as_secs_f64().round() as u64;
        }

        fn any_commit(&mut self) {
            self.any_commit = true;
        }

        fn waited(&self) -> Duration {
            self.looks.set(self.looks.get() + 1);
            Duration::from_secs(self.waited) + Duration::from_nanos(self.looks.get())
        }

        fn say(&mut self, text: String) {
            self.said.push(text);
        }
    }

    fn need(what: NeedKind, name: &str, second: i64) -> Need {
        Need {
            what,
            name: name.into(),
            url: Some(format!("https://example.com/{name}")),
            at: (what != Conflict).then(|| at(second)),
        }
    }

    fn pull(state: &str, mergeable: &str) -> Box<PullCopy> {
        let pull = json!({
            "read_at": at(0), "repo": "example/widget", "number": 7, "title": "Example", "url": "",
            "state": state, "draft": false, "mergeable": mergeable, "merge_state": "CLEAN",
            "review": null, "branch": "topic", "onto": "main", "head": "abc", "head_at": at(0),
            "updated_at": at(0), "checks": [], "threads": [], "reviews": [], "comments": [],
        });
        serde_json::from_value(pull).unwrap()
    }

    fn read(second: u64, state: &'static str, mergeable: &'static str, needs: &[Need]) -> Answer {
        let needs = needs.to_vec();
        let answer = move || {
            Ok(Asked::Read {
                pull: pull(state, mergeable),
                waiting_for: None,
                failed: None,
                findings: None,
                needs: Some(needs.clone()),
            })
        };
        (second, Box::new(answer))
    }

    fn open(second: u64, needs: &[Need]) -> Answer {
        read(second, "OPEN", "MERGEABLE", needs)
    }

    fn down(second: u64) -> Answer {
        (second, Box::new(|| Err(err!("down").code("temporary"))))
    }

    fn run_since(since: Option<i64>, answers: Vec<Answer>) -> (Fake, Result<Watched>) {
        let start = Start {
            since: since.map(at),
            shown: Vec::new(),
        };
        run_from(&start, answers)
    }

    fn run_from(start: &Start, answers: Vec<Answer>) -> (Fake, Result<Watched>) {
        let mut fake = Fake {
            answers,
            ..Fake::default()
        };
        let except = ["gate".to_string()];
        let time = Duration::from_secs(24 * HOUR);
        let watched = watch(&mut fake, &except, start, time);
        (fake, watched)
    }

    /// When it ended, and why.
    fn run(answers: Vec<Answer>) -> (u64, Vec<String>) {
        let (fake, watched) = run_since(None, answers);
        let why = watched.unwrap().why.into_iter().map(|why| why.text);
        (fake.waited, why.collect())
    }

    const OVER: u64 = 24 * HOUR;

    #[test]
    fn it_ends_for_what_is_new() {
        for (need, why) in [
            (need(Check, "test", 100), "A check failed: test"),
            (need(Conflict, "main", 0), "It conflicts with main"),
            (need(Findings, "bot", 100), "bot may have written findings"),
            (need(Person, "ann", 100), "ann wrote something"),
        ] {
            let ended = run(vec![open(0, &[]), open(120, &[need])]);
            assert_eq!(ended, (120, vec![why.into()]));
        }
        for (state, why) in [
            ("MERGED", "It was merged"),
            ("CLOSED", "It was closed without a merge"),
        ] {
            let ended = run(vec![open(0, &[]), read(120, state, "UNKNOWN", &[])]);
            assert_eq!(ended, (120, vec![why.into()]));
            assert_eq!(run(vec![read(0, state, "UNKNOWN", &[])]).0, 0);
        }
    }

    #[test]
    fn it_doesnt_end_for_anything_else() {
        let known = [
            need(Check, "test", -100),
            need(Conflict, "main", 0),
            need(Person, "ann", -100),
        ];
        let gate = need(Check, "gate", 200);
        // What was there at the start, less of it, and a check that is left out.
        let answers = vec![
            open(0, &known),
            open(300, &[known[0].clone(), gate]),
            open(600, &[]),
        ];
        assert_eq!(run(answers), (OVER, vec![]));
        let (fake, watched) = run_since(None, vec![open(0, &known)]);
        assert!(watched.unwrap().why.is_empty());
        let known = "Known already: A check failed: test; It conflicts with main; ann wrote";
        assert!(fake.said[0].contains(known), "{:?}", fake.said);
        assert!(fake.any_commit, "a push doesn't end it");
        // Once a minute.
        assert_eq!(fake.asked.len() as u64, 24 * 60);
    }

    #[test]
    fn what_happens_again_is_new() {
        let failed = |second| need(Check, "test", second);
        // It ran again, and nobody saw it running.
        let answers = vec![open(0, &[failed(-100)]), open(300, &[failed(200)])];
        assert_eq!(run(answers).0, 300);
        let conflict = [need(Conflict, "main", 0)];
        let conflicts = |second| read(second, "OPEN", "CONFLICTING", &conflict);
        let answers = vec![conflicts(0), open(300, &[]), conflicts(600)];
        assert_eq!(run(answers).0, 600);
        // GitHub only works it out again.
        let unknown = |second| read(second, "OPEN", "UNKNOWN", &[]);
        assert_eq!(
            run(vec![conflicts(0), unknown(300), conflicts(600)]).0,
            OVER
        );
        assert_eq!(run(vec![unknown(0), conflicts(300)]).0, 300);
    }

    #[test]
    fn since_says_what_was_known() {
        let ended = |since, need| {
            let (fake, watched) = run_since(Some(since), vec![open(0, &[need])]);
            let watched = watched.unwrap();
            (fake.waited, watched.since)
        };
        let person = || need(Person, "ann", -100);
        assert_eq!(ended(-50, person()), (OVER, at(-50)));
        assert_eq!(ended(-200, person()), (0, at(-200)));
        // GitHub may not have shown it right away. It is shown then, although it is older.
        assert_eq!(ended(-95, person()), (0, at(-100)));
        // Nobody knows since when.
        assert_eq!(ended(-50, need(Conflict, "main", 0)).0, 0);
    }

    #[test]
    fn it_shows_what_it_ended_for() {
        let late = need(Person, "ann", -30);
        let (_, watched) = run_since(None, vec![open(0, &[]), open(60, &[late])]);
        assert_eq!(watched.as_ref().unwrap().since, at(-30));
        let Watched { why, again, .. } = watched.unwrap();
        let ended = "Ended because of this:\n  ann wrote something  https://example.com/ann\n";
        assert_eq!(text(&why, None), format!("{ended}\n"));
        assert_eq!(
            text(&why, Some(&again)),
            format!(
                "{ended}Once you have handled it, start this again with --since 2027-01-15T08:00:00Z --shown v1\n\n"
            )
        );
    }

    #[test]
    fn starting_it_again_misses_nothing_and_repeats_nothing() {
        // The copy is the same for some minutes, and has all of this in it.
        let handled = [
            need(Check, "old", -100),
            need(Conflict, "main", 0),
            need(Findings, "bot", -6),
        ];
        let (_, watched) = run_since(None, vec![open(0, &[]), open(60, &handled)]);
        let again = watched.unwrap().again;
        assert_eq!((again.since, again.shown.len()), (at(0), 4));
        let run = |needs: &[Need]| {
            let start = Start {
                since: Some(again.since),
                shown: again.shown.clone(),
            };
            let (fake, watched) = run_from(&start, vec![open(0, needs)]);
            let why = watched.unwrap().why.into_iter().map(|why| why.text);
            (fake.waited, why.collect::<Vec<_>>())
        };
        assert_eq!(run(&handled), (OVER, vec![]));
        // GitHub shows this one late, although it is as old, or older.
        for second in [-6, -7] {
            let late = [&handled[..], &[need(Person, "ann", second)]].concat();
            assert_eq!(run(&late), (0, vec!["ann wrote something".into()]));
        }
        // GitHub works out again whether there is a conflict, at the start or when it ends.
        let start = Start {
            since: Some(again.since),
            shown: again.shown.clone(),
        };
        let unknown = |second, needs: &[Need]| read(second, "OPEN", "UNKNOWN", needs);
        let others = [handled[0].clone(), handled[2].clone()];
        let later = vec![
            unknown(0, &others),
            unknown(60, &others),
            open(120, &handled),
        ];
        assert_eq!(run_from(&start, later).0.waited, OVER);
        let answers = vec![open(0, &handled), unknown(60, &[need(Person, "ann", 50)])];
        let (fake, watched) = run_from(&start, answers);
        assert_eq!(fake.waited, 60);
        let shown = watched.unwrap().again.shown;
        assert!(shown.contains(&id(&handled[1])), "{shown:?}");
        // Its thread was closed, and is open again.
        let answers = vec![unknown(0, &handled[..1]), unknown(60, &others)];
        assert_eq!(run_from(&start, answers).0.waited, 60);
        // It was solved in between.
        let answers = vec![unknown(0, &[]), open(60, &[]), open(120, &handled[1..2])];
        assert_eq!(run_from(&start, answers).0.waited, 120);
        // It was edited, or there is a conflict with another commit.
        assert_eq!(run(&[need(Findings, "bot", 5)]).0, 0);
        assert_eq!(run(&[need(Conflict, "other", 0)]).0, 0);
    }

    #[test]
    fn without_anything_shown_there_is_nothing_to_repeat() {
        // GitHub never says whether there is a conflict.
        let answers = vec![read(0, "OPEN", "UNKNOWN", &[])];
        let (_, watched) = run_from(&Start::new(Some(at(0)), None), answers);
        let again = watched.unwrap().again;
        assert_eq!(
            again.to_string(),
            format!("--since {} --shown v1", again.since)
        );
        let start = Start::new(None, Some("0a,0b"));
        assert_eq!(start.shown, ["0a", "0b"]);
    }

    #[test]
    fn a_failure_doesnt_end_it_soon() {
        let failed = need(Check, "test", 100);
        let answers = || vec![open(0, &[]), down(60)];
        let mut passes = answers();
        passes.push(open(50 * 60, &[failed]));
        assert_eq!(run(passes).0, 50 * 60);
        let (fake, watched) = run_since(None, answers());
        let error = format!("{:#}", watched.err().unwrap());
        assert!(error.contains("nobody watches") && error.contains("down"));
        assert_eq!(fake.waited, 60 + HOUR);
        // At the start too, but not for as long.
        assert_eq!(run(vec![down(0), open(30, &[])]).0, OVER);
        let (fake, watched) = run_since(None, vec![down(0)]);
        assert!(watched.is_err());
        assert_eq!(fake.waited, 120);
        let (_, watched) = run_since(None, vec![open(0, &[]), down(OVER - 120)]);
        assert!(watched.unwrap().is_old);
    }

    #[test]
    fn it_begins_with_the_commit_that_was_pushed() {
        let other = || -> Answer { (0, Box::new(|| Ok(Asked::OtherCommit("another".into())))) };
        let (fake, watched) = run_since(None, vec![other(), open(30, &[])]);
        assert!(watched.is_ok() && fake.any_commit);
        let (fake, watched) = run_since(None, vec![other()]);
        assert_eq!(watched.err().unwrap().to_string(), "another");
        assert!(fake.waited == 120 && fake.any_commit);
        let busy = (0, Box::new(|| Ok(Asked::Busy)) as _);
        assert_eq!(run(vec![busy, open(4, &[])]).0, OVER);
    }

    #[test]
    fn an_old_worker_doesnt_say_that_it_needs_nothing() {
        let old = || {
            Ok(Asked::Read {
                pull: pull("OPEN", "MERGEABLE"),
                waiting_for: None,
                failed: None,
                findings: None,
                needs: None,
            })
        };
        let (_, watched) = run_since(None, vec![(0, Box::new(old))]);
        let error = watched.err().unwrap().to_string();
        assert!(error.contains("too old"), "{error}");
        // One that is newer than this command can know more.
        let need: Need =
            serde_json::from_value(json!({ "what": "new", "name": "a", "url": null, "at": null }))
                .unwrap();
        assert_eq!(run(vec![open(0, &[]), open(60, &[need])]).0, 60);
    }

    /// How a review bot's check is from a second on. It ended at a second, or still runs.
    fn review(second: u64, checks: &[(&str, Option<i64>, Option<&str>)]) -> Answer {
        let check = |(name, ended, why): &(&str, Option<i64>, Option<&str>)| {
            json!({ "name": name, "state": if ended.is_some() { "NEUTRAL" } else { "QUEUED" },
                "ended": ended.is_some(), "ended_at": ended.map(at), "required": false,
                "url": "https://example.com/review", "app": "reviewer", "reviewer": true,
                "unreviewed": why })
        };
        let checks: Vec<_> = checks.iter().map(check).collect();
        let answer = move || {
            let mut pull = pull("OPEN", "MERGEABLE");
            pull.checks = serde_json::from_value(json!(checks)).unwrap();
            Ok(Asked::Read {
                pull,
                waiting_for: None,
                failed: None,
                findings: None,
                needs: Some(Vec::new()),
            })
        };
        (second, Box::new(answer))
    }

    const LIMIT: Option<&str> = Some("Review rate limited");

    #[test]
    fn a_missing_review_that_comes_in_ends_it() {
        let came = || vec!["reviewer has finished a review that was missing".to_string()];
        let limited = || review(0, &[("Review", Some(-100), LIMIT)]);
        let finished = |second: u64| review(second, &[("Review", Some(second as i64 - 5), None)]);
        // It was at its limit, still ran, or hadn't begun.
        for start in [
            limited(),
            review(0, &[("Review", None, None)]),
            open(0, &[]),
        ] {
            assert_eq!(run(vec![start, finished(120)]), (120, came()));
        }
        // It runs in between, or is at its limit again.
        let answers = vec![
            limited(),
            review(60, &[("Review", None, None)]),
            review(120, &[("Review", Some(110), LIMIT)]),
            finished(180),
        ];
        assert_eq!(
            run(answers),
            (
                120,
                vec!["reviewer didn't finish: Review rate limited".into()]
            )
        );
        // All checks of a bot have to be finished.
        let half = [("Review", Some(50), None), ("More", None, None)];
        let both = [("Review", Some(50), None), ("More", Some(170), None)];
        let answers = vec![limited(), review(60, &half), review(180, &both)];
        assert_eq!(run(answers), (180, came()));
        let (fake, _) = run_since(None, vec![limited()]);
        let missing = "Reviews that are missing: reviewer didn't finish: Review rate limited";
        assert!(fake.said[0].contains(missing), "{:?}", fake.said);
    }

    #[test]
    fn a_review_after_a_push_doesnt_end_it() {
        let finished = |second: u64, ended| review(second, &[("Review", Some(ended), None)]);
        let running = |second| review(second, &[("Review", None, None)]);
        let answers = vec![
            finished(0, -100),
            open(60, &[]),
            running(120),
            finished(180, 170),
        ];
        assert_eq!(run(answers), (OVER, vec![]));
        // But the bot couldn't finish the one after the push.
        let limited = review(120, &[("Review", Some(110), LIMIT)]);
        let answers = vec![finished(0, -100), limited, running(180), finished(240, 230)];
        assert_eq!(run(answers).0, 120);
        // One that is left out doesn't count.
        let gate = |second, ended, why| review(second, &[("gate", Some(ended), why)]);
        assert_eq!(run(vec![gate(0, -100, LIMIT), gate(60, 50, None)]).0, OVER);
    }

    #[test]
    fn a_new_pause_ends_once_even_after_a_restart() {
        let paused = || review(0, &[("Review", Some(-100), Some("Paused"))]);
        let (_, watched) = run_since(
            None,
            vec![
                open(0, &[]),
                review(60, &[("Review", Some(-100), Some("Paused"))]),
            ],
        );
        let watched = watched.unwrap();
        assert_eq!(watched.why[0].what, "missing_review");
        let start = Start::new(
            Some(watched.again.since),
            Some(&watched.again.shown.join(",")),
        );
        let (fake, watched) = run_from(
            &start,
            vec![paused(), review(60, &[("Review", Some(50), None)])],
        );
        assert_eq!(fake.waited, 60);
        assert_eq!(watched.unwrap().why[0].what, "review");
        assert_eq!(run_since(Some(-120), vec![paused()]).0.waited, 0);
        assert_eq!(run_since(Some(-90), vec![paused()]).0.waited, OVER);
    }

    #[test]
    fn late_findings_and_failures_survive_restarts() {
        let (_, watched) = run_since(
            None,
            vec![open(0, &[]), open(60, &[need(Person, "ann", -40)])],
        );
        let again = watched.unwrap().again;
        let start = Start::new(Some(again.since), Some(&again.shown.join(",")));
        let late = [need(Findings, "bot", -100), need(Check, "test", -90)];
        let (_, watched) = run_from(&start, vec![open(0, &late)]);
        let watched = watched.unwrap();
        assert_eq!(watched.since, at(-100));
        assert_eq!(watched.why.len(), 2);
        assert!(
            watched
                .why
                .iter()
                .all(|why| why.text.starts_with("Older result"))
        );
        let start = Start::new(
            Some(watched.again.since),
            Some(&watched.again.shown.join(",")),
        );
        assert_eq!(run_from(&start, vec![open(0, &late)]).0.waited, OVER);
    }

    #[test]
    fn reopened_without_an_edit() {
        let thread = |second, resolved| -> Answer {
            (
                second,
                Box::new(move || {
                    let mut pull = pull("OPEN", "MERGEABLE");
                    pull.threads = serde_json::from_value(
                        json!([{"id":"one", "resolved":resolved, "outdated":false, "path":"lib.rs",
                    "posts":[{"at":at(-100),"url":"https://example.com/post","body":"check"}]}]),
                    )
                    .unwrap();
                    Ok(Asked::Read {
                        pull,
                        waiting_for: None,
                        findings: None,
                        failed: None,
                        needs: Some(vec![]),
                    })
                }),
            )
        };
        let (_, watched) = run_since(None, vec![thread(0, true)]);
        let again = watched.unwrap().again;
        let start = Start::new(Some(again.since), Some(&again.shown.join(",")));
        let (_, watched) = run_from(&start, vec![thread(0, false)]);
        let watched = watched.unwrap();
        assert_eq!(watched.why[0].what, "reopened");
        assert_eq!(watched.since, at(-100));
        let start = Start::new(
            Some(watched.again.since),
            Some(&watched.again.shown.join(",")),
        );
        assert_eq!(run_from(&start, vec![thread(0, false)]).0.waited, OVER);
        assert_eq!(run(vec![thread(0, true), thread(60, false)]).0, 60);
    }

    #[test]
    fn permanent_errors_end_watches_immediately() {
        let (fake, result) = run_since(None, vec![(0, Box::new(|| bail!("private")))]);
        assert!(result.is_err());
        assert_eq!(fake.waited, 0);
    }

    #[test]
    fn a_review_that_came_before_the_start_counts_once() {
        let since = |since| {
            let finished = review(0, &[("Review", Some(-30), None)]);
            let (fake, watched) = run_since(Some(since), vec![finished]);
            (fake.waited, watched.unwrap())
        };
        // The last answer was from before it, so that said that it is missing.
        let (waited, watched) = since(-60);
        assert_eq!((waited, watched.why[0].what), (0, "review"));
        // Whoever read it after that knows it, even if that was only some seconds later.
        assert_eq!(since(-25).0, OVER);
        let again = watched.again.since.as_second() - START;
        assert_eq!(since(again).0, OVER);
        // It was finished while guichet read.
        let during = || vec![review(0, &[("Review", Some(1), None)])];
        assert_eq!(run(during()), (OVER, vec![]));
        let (fake, watched) = run_since(Some(-60), during());
        assert_eq!(fake.waited, 0);
        let again = watched.unwrap().again;
        let start = |shown| Start {
            since: Some(again.since),
            shown,
        };
        assert_eq!(
            run_from(&start(again.shown.clone()), during()).0.waited,
            OVER
        );
        assert_eq!(run_from(&start(Vec::new()), during()).0.waited, 0);
    }
}
