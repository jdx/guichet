//! Waiting for a pull request. This only asks guichet's Worker, which reads it on GitHub when
//! something may have changed.

use crate::watch::{Again, Start, dated_reason, reason};
use guichet_core::{Findings, Need, NeedKind, PullCopy};
use jdx_err::{Result, bail};
use jiff::{SignedDuration, Timestamp};
use std::time::Duration;

pub const PAUSE: Duration = Duration::from_secs(15);
/// Someone else's read ends soon.
pub const BUSY_PAUSE: Duration = Duration::from_secs(2);
/// GitHub can take this long to show a push.
pub const PUSH_SHOWS: Duration = Duration::from_secs(120);
/// Failures for longer than this don't pass by themselves.
const LONGEST_FAILURE: Duration = Duration::from_secs(600);
/// So long after the first new finding, it ends without the bots that are still missing. Usually,
/// the last one is finished within 10 minutes after the first one.
const LONGEST_REVIEW: SignedDuration = SignedDuration::from_mins(15);

/// An answer from guichet.
pub enum Asked {
    Read {
        pull: Box<PullCopy>,
        /// `None` if the Worker doesn't say.
        waiting_for: Option<Vec<String>>,
        /// The same for the checks that have failed.
        failed: Option<Vec<Need>>,
        /// The same for what review bots have found.
        findings: Option<Findings>,
        /// What it may need, for [`crate::watch`].
        needs: Option<Vec<Need>>,
    },
    /// The newest commit is another one, in words.
    OtherCommit(String),
    /// guichet is still reading it for someone else.
    Busy,
}

pub trait World {
    /// Ask guichet, and take at most that long. With `latest`, only for what it has read just
    /// now.
    fn ask(&mut self, latest: bool, time: Duration) -> Result<Asked>;
    fn pause(&mut self, time: Duration);
    /// From now on, the newest commit can be any.
    fn any_commit(&mut self) {}
    /// How long this has been waiting.
    fn waited(&self) -> Duration;
    fn say(&mut self, text: String);
}

/// The last state, and what it was still waiting for if the time ran out.
pub struct Ended {
    pub pull: Box<PullCopy>,
    pub waiting_for: Option<Vec<String>>,
    /// When the first finding was written that it ended for.
    pub oldest: Option<Timestamp>,
}

/// When the waiting ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Until {
    /// Nothing is going on anymore, or the review bots are finished and have found something.
    Finished,
    /// The same, or a check has failed.
    Failure,
    /// The next change of any kind.
    Change,
}

/// Wait for that. The checks in `except` don't count. `start` says which findings were known. If it
/// has no time, those from before the newest commit were.
pub fn wait(
    world: &mut impl World,
    until: Until,
    except: &[String],
    start: &Start,
    timeout: Duration,
) -> Result<Ended> {
    let any = until == Until::Change;
    let mut last: Option<(Box<PullCopy>, Vec<String>)> = None;
    // With `any`, what every state is compared with.
    let mut first: Option<Box<PullCopy>> = None;
    // What to show if a push interrupts the wait and another read fails.
    let mut previous = Vec::new();
    // Only findings present on the first read can be assumed known by time.
    let mut baseline: Option<Vec<Need>> = None;
    let mut announced: Vec<Need> = Vec::new();
    let mut latest = false;
    let mut other_commit = None;
    let mut failing_since = None;
    loop {
        let left = timeout.saturating_sub(world.waited());
        if left.is_zero() {
            let Some((pull, waiting_for)) = last else {
                let why = other_commit.as_deref();
                let why = why.unwrap_or("guichet couldn't read the pull request");
                bail!("the time is over, and {why}");
            };
            if failing_since.is_some() {
                world.say("guichet couldn't read it again, so this may be old".into());
            }
            return Ok(Ended {
                pull,
                waiting_for: Some(waiting_for),
                oldest: None,
            });
        }
        match world.ask(latest, left) {
            Ok(Asked::Read {
                waiting_for: None, ..
            }) => bail!("your Worker is too old for `guichet wait`. Deploy the newest one first"),
            Ok(Asked::Read {
                pull,
                waiting_for: Some(mut waiting_for),
                failed,
                findings,
                ..
            }) => {
                if failed.is_none() && until == Until::Failure {
                    bail!("your Worker is too old for `--fail-fast`. Deploy the newest one first");
                }
                failing_since = None;
                waiting_for.retain(|name| !except.contains(name));
                let mut failed = failed.unwrap_or_default();
                failed.retain(|check| !except.contains(&check.name));
                let Findings {
                    open,
                    mut reviewing,
                } = findings.unwrap_or_default();
                reviewing.retain(|name| !except.contains(name));
                let since = start.since.unwrap_or_else(|| pull.commit_began());
                let known_open = baseline.get_or_insert_with(|| {
                    open.iter()
                        .filter(|need| start.knows(need, since))
                        .cloned()
                        .collect()
                });
                known_open.retain(|need| open.contains(need));
                let new: Vec<_> = open
                    .iter()
                    .filter(|need| !known_open.contains(need))
                    .collect();
                let cutoff = since.max(pull.commit_began());
                let unread_failed = failed
                    .iter()
                    .filter(|need| !announced.contains(need) && !start.reported(need))
                    .cloned()
                    .collect::<Vec<_>>();
                let oldest = new.iter().filter_map(|need| need.at).min();
                // With `--since`, a finding can be older than the commit that the bots review now.
                let is_late = !pull.is_commit_new()
                    && oldest.is_some_and(|at| {
                        pull.read_at >= at.max(pull.commit_began()) + LONGEST_REVIEW
                    });
                let is_reviewed = !new.is_empty() && (reviewing.is_empty() || is_late);
                let ends_early =
                    is_reviewed || until == Until::Failure && !unread_failed.is_empty();
                let done = match any {
                    true => first.as_ref().is_some_and(|first| first.differs(&pull)),
                    false => waiting_for.is_empty() || ends_early,
                };
                if !any && (!done || latest) {
                    for need in known_open.iter().filter(|_| start.since.is_none()) {
                        if !announced.contains(need) {
                            world.say(format!(
                                "Still open from before this commit: {}",
                                reason(need)
                            ));
                            announced.push(need.clone());
                        }
                    }
                    for check in unread_failed {
                        world.say(dated_reason(&check, cutoff).to_string());
                        announced.push(check);
                    }
                }
                if done && (any || latest) {
                    let ends_early = !any && !waiting_for.is_empty();
                    for need in &new {
                        if ends_early || !any && need.at.is_some_and(|at| at < cutoff) {
                            world.say(dated_reason(need, cutoff).to_string());
                        }
                    }
                    // What is shown next looks finished otherwise.
                    if ends_early {
                        world.say(format!("Not finished yet: {}", list(&waiting_for)));
                        let mut handled = open.clone();
                        handled.extend(failed);
                        let again = Again::new(&handled, &[], &pull, except);
                        let why = if is_reviewed {
                            "these findings"
                        } else {
                            "a failed check"
                        };
                        world.say(format!(
                            "It ended early for {why}. After a push, start it again with the \
                             new commit. To wait for the rest without a push, start it again with {again}"
                        ));
                    }
                    if !any && pull.is_open() {
                        for check in pull.checks.iter().filter(|c| !except.contains(&c.name)) {
                            if let Some(missing) = check.missing_review() {
                                world.say(format!("{missing}. So its review is missing"));
                            }
                        }
                    }
                    return Ok(Ended {
                        oldest,
                        pull,
                        waiting_for: None,
                    });
                }
                previous = open;
                previous.extend(failed);
                announced.retain(|need| previous.contains(need));
                if done {
                    // That may be from a copy. Someone will act on it, so look again.
                    latest = true;
                    waiting_for.push("a last look at GitHub".into());
                    last = Some((pull, waiting_for));
                    continue;
                }
                latest = false;
                if any {
                    waiting_for = vec!["a change".into()];
                    let first = first.get_or_insert_with(|| pull.clone());
                    // GitHub has found that out only now.
                    if first.mergeable == "UNKNOWN" {
                        first.mergeable.clone_from(&pull.mergeable);
                        first.merge_state.clone_from(&pull.merge_state);
                    }
                    // The first copy was from a guichet that didn't ask.
                    first.auto_merge = first.auto_merge.or(pull.auto_merge);
                }
                if last
                    .as_ref()
                    .is_none_or(|(_, before)| *before != waiting_for)
                {
                    world.say(format!("Waiting for {}", list(&waiting_for)));
                }
                last = Some((pull, waiting_for));
            }
            Ok(Asked::Busy) => {
                let left = timeout.saturating_sub(world.waited());
                world.pause(left.min(BUSY_PAUSE));
                continue;
            }
            Ok(Asked::OtherCommit(why)) => {
                latest = false;
                if last.is_some() || world.waited() >= PUSH_SHOWS {
                    let fallback = last
                        .as_ref()
                        .map(|(pull, _)| (pull.head.as_str(), previous.as_slice()));
                    after_push(world, timeout, start, except, &announced, fallback);
                    bail!("{why}");
                }
                failing_since = None;
                other_commit = Some(why);
            }
            Err(err) if world.waited() < timeout && !crate::client::temporary(&err) => {
                return Err(err);
            }
            Err(err) => {
                latest = false;
                if world.waited() >= timeout {
                    // It had no more time, so that says nothing about guichet.
                    continue;
                }
                let is_first = failing_since.is_none();
                let since = *failing_since.get_or_insert(world.waited());
                let limit = if last.is_none() {
                    PUSH_SHOWS
                } else {
                    LONGEST_FAILURE
                };
                if world.waited() - since >= limit {
                    return Err(err);
                }
                if is_first {
                    world.say(format!("Trying again: {err:#}"));
                }
            }
        }
        let left = timeout.saturating_sub(world.waited());
        world.pause(left.min(PAUSE));
    }
}

/// OtherCommit only names the new head. Ask once without the pin, within the
/// original deadline. Whatever happens, the pinned wait still fails.
pub fn after_push(
    world: &mut impl World,
    timeout: Duration,
    start: &Start,
    except: &[String],
    announced: &[Need],
    fallback: Option<(&str, &[Need])>,
) {
    let left = timeout.saturating_sub(world.waited());
    world.any_commit();
    let answer = (!left.is_zero()).then(|| world.ask(true, left));
    let latest = match answer {
        Some(Ok(Asked::Read {
            pull,
            findings: Some(mut findings),
            failed,
            ..
        })) => {
            findings.open.extend(failed.unwrap_or_default());
            Some((pull.head, findings.open))
        }
        Some(Ok(Asked::Read {
            pull,
            needs: Some(mut needs),
            ..
        })) => {
            needs.retain(|need| matches!(need.what, NeedKind::Findings | NeedKind::Check));
            Some((pull.head, needs))
        }
        _ => None,
    };
    let (label, results) = if let Some((head, results)) = &latest {
        (
            format!("Latest read of {head} after the commit changed"),
            results.as_slice(),
        )
    } else if let Some((head, results)) = fallback {
        (
            format!("Older results from {head} (may have changed)"),
            results,
        )
    } else {
        world.say("Could not check open findings on the new commit".into());
        return;
    };
    let mut first = true;
    for need in results {
        if !announced.contains(need)
            && !start.reported(need)
            && !(need.what == NeedKind::Check && except.contains(&need.name))
        {
            if first {
                world.say(label.clone());
                first = false;
            }
            world.say(reason(need).to_string());
        }
    }
}

/// The first few of them.
pub fn list(names: &[String]) -> String {
    const MOST: usize = 5;
    let mut text = names[..names.len().min(MOST)].join("; ");
    if names.len() > MOST {
        text += &format!("; and {} more", names.len() - MOST);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use jdx_err::err;
    use serde_json::json;
    use std::cell::Cell;

    /// What guichet answers from a second on.
    type Answer = (u64, fn() -> Result<Asked>);

    /// The answers, and how long this has waited.
    struct Fake {
        answers: Vec<Answer>,
        waited: u64,
        /// How long an answer takes.
        takes: u64,
        /// A real clock never shows the same time twice.
        looks: Cell<u64>,
        asked: Vec<(u64, bool)>,
        said: Vec<String>,
        unpinned: bool,
    }

    impl World for Fake {
        fn ask(&mut self, latest: bool, time: Duration) -> Result<Asked> {
            self.asked.push((self.waited, latest));
            if self.unpinned
                && let Some((u64::MAX, answer)) = self.answers.last()
            {
                assert!(latest);
                return answer();
            }
            let time = time.as_secs_f64().round() as u64;
            self.waited += self.takes.min(time);
            if self.takes > time {
                bail!("no time");
            }
            let mut answers = self.answers.iter().rev();
            let (_, answer) = answers.find(|(from, _)| *from <= self.waited).unwrap();
            answer()
        }

        fn any_commit(&mut self) {
            self.unpinned = true;
        }

        fn pause(&mut self, time: Duration) {
            self.waited += time.as_secs_f64().round() as u64;
        }

        fn waited(&self) -> Duration {
            self.looks.set(self.looks.get() + 1);
            Duration::from_secs(self.waited) + Duration::from_nanos(self.looks.get())
        }

        fn say(&mut self, text: String) {
            self.said.push(text);
        }
    }

    fn read(title: &str, waiting_for: &[&str]) -> Result<Asked> {
        let pull = serde_json::from_value(json!({
            "read_at": "2027-01-15T06:00:00Z", "repo": "example/widget", "number": 7,
            "title": title, "url": "", "state": "OPEN", "draft": false,
            "mergeable": "MERGEABLE", "merge_state": "CLEAN", "review": null, "branch": "topic",
            "onto": "main", "head": "abc", "head_at": "2027-01-15T06:00:00Z",
            "updated_at": "2027-01-15T06:00:00Z", "checks": [], "threads": [], "reviews": [],
            "comments": [],
        }));
        Ok(Asked::Read {
            pull: pull.unwrap(),
            waiting_for: Some(waiting_for.iter().map(ToString::to_string).collect()),
            failed: Some(Vec::new()),
            findings: Some(Findings::default()),
            needs: None,
        })
    }

    fn run(any: bool, timeout: u64, answers: Vec<Answer>) -> (Fake, Result<Ended>) {
        run_slow(any, timeout, 0, answers)
    }

    fn run_until(until: Until, timeout: u64, answers: Vec<Answer>) -> (Fake, Result<Ended>) {
        run_all(until, timeout, 0, answers)
    }

    fn run_slow(
        any: bool,
        timeout: u64,
        takes: u64,
        answers: Vec<Answer>,
    ) -> (Fake, Result<Ended>) {
        let until = match any {
            true => Until::Change,
            false => Until::Finished,
        };
        run_all(until, timeout, takes, answers)
    }

    fn run_all(
        until: Until,
        timeout: u64,
        takes: u64,
        answers: Vec<Answer>,
    ) -> (Fake, Result<Ended>) {
        run_from(&Start::default(), until, timeout, takes, answers)
    }

    fn run_from(
        start: &Start,
        until: Until,
        timeout: u64,
        takes: u64,
        answers: Vec<Answer>,
    ) -> (Fake, Result<Ended>) {
        let mut fake = Fake {
            answers,
            waited: 0,
            takes,
            looks: Cell::new(0),
            asked: Vec::new(),
            said: Vec::new(),
            unpinned: false,
        };
        let except = ["gate".to_string(), "release-window".to_string()];
        let ended = wait(
            &mut fake,
            until,
            &except,
            start,
            Duration::from_secs(timeout),
        );
        (fake, ended)
    }

    /// Some checks have failed, each at a second.
    fn failing(waiting_for: &[&str], failed: &[(&str, i64)]) -> Result<Asked> {
        let mut asked = read("a", waiting_for)?;
        if let Asked::Read { failed: checks, .. } = &mut asked {
            let need = |(name, at): &(&str, i64)| Need {
                what: guichet_core::NeedKind::Check,
                name: name.to_string(),
                url: Some(format!("https://ci.example/{name}")),
                at: Some(
                    "2027-01-15T06:00:00Z".parse::<Timestamp>().unwrap()
                        + SignedDuration::from_secs(*at),
                ),
            };
            *checks = Some(failed.iter().map(need).collect());
        }
        Ok(asked)
    }

    #[test]
    fn a_check_that_fails_is_named_while_others_run() {
        let answers: Vec<Answer> = vec![
            (0, || read("a", &["docs", "test"])),
            (15, || failing(&["test"], &[("docs", 1), ("gate", 1)])),
            (45, || failing(&["docs", "test"], &[])),
            // It ran again.
            (60, || failing(&["test"], &[("docs", 2)])),
            (90, || failing(&[], &[("docs", 2)])),
        ];
        let (fake, ended) = run(false, 600, answers);
        assert_eq!(ended.unwrap().waiting_for, None);
        assert_eq!(fake.waited, 90);
        let docs = "A check failed: docs  https://ci.example/docs";
        let (both, test) = ("Waiting for docs; test", "Waiting for test");
        assert_eq!(fake.said, [both, docs, test, both, docs, test]);
    }

    #[test]
    fn it_can_end_at_the_first_failed_check() {
        let answers = || -> Vec<Answer> {
            vec![
                (0, || failing(&["docs", "test"], &[("gate", 1)])),
                (30, || failing(&["test"], &[("docs", 1), ("gate", 1)])),
            ]
        };
        let (fake, ended) = run_until(Until::Failure, 600, answers());
        assert_eq!(ended.unwrap().waiting_for, None);
        // It looks at GitHub once more, as at the end.
        assert_eq!(fake.asked.last(), Some(&(30, true)));
        assert_eq!(
            fake.said[..3],
            [
                "Waiting for docs; test",
                "A check failed: docs  https://ci.example/docs",
                "Not finished yet: test",
            ]
        );
        let (_, shown) = fake.said[3].split_once(" --shown ").unwrap();
        let start = Start::new(Some("2027-01-15T06:00:00Z".parse().unwrap()), Some(shown));
        let (fake, ended) = run_from(&start, Until::Failure, 60, 0, vec![(0, answers()[1].1)]);
        assert!(ended.unwrap().waiting_for.is_some());
        assert_eq!(fake.said, ["Waiting for test"]);
        let (fake, ended) = run_until(Until::Finished, 60, answers());
        assert_eq!(ended.unwrap().waiting_for, Some(vec!["test".into()]));
        assert_eq!(fake.waited, 60);
        // Without a failure, it ends when all is finished.
        let answers: Vec<Answer> = vec![(0, || read("a", &["test"])), (30, || read("b", &[]))];
        let (fake, ended) = run_until(Until::Failure, 600, answers);
        assert_eq!(ended.unwrap().waiting_for, None);
        assert_eq!(fake.said, ["Waiting for test"]);
    }

    /// The newest commit is from 06:00. It is read at a minute after that, while the checks in
    /// `waiting_for` run, and those in `reviewing` can bring findings. Bots have written some, each
    /// at a second.
    fn reviewed(
        minute: i64,
        waiting_for: &[&str],
        reviewing: &[&str],
        found: &[(&str, i64)],
    ) -> Result<Asked> {
        let mut asked = read("a", waiting_for)?;
        if let Asked::Read { pull, findings, .. } = &mut asked {
            let begin = pull.head_at;
            pull.read_at = begin + SignedDuration::from_mins(minute);
            let need = |(name, second): &(&str, i64)| Need {
                what: guichet_core::NeedKind::Findings,
                name: name.to_string(),
                url: Some(format!("https://example.com/{name}")),
                at: Some(begin + SignedDuration::from_secs(*second)),
            };
            *findings = Some(Findings {
                open: found.iter().map(need).collect(),
                reviewing: reviewing.iter().map(ToString::to_string).collect(),
            });
        }
        Ok(asked)
    }

    #[test]
    fn it_ends_when_all_bots_are_finished_and_one_found_something() {
        let answers = || -> Vec<Answer> {
            vec![
                (0, || {
                    reviewed(1, &["test", "bot", "slow"], &["bot", "slow"], &[])
                }),
                // The other bot can still find something.
                (60, || {
                    reviewed(4, &["test", "slow"], &["slow"], &[("bot", 180)])
                }),
                (120, || {
                    reviewed(9, &["test"], &[], &[("bot", 180), ("slow", 500)])
                }),
            ]
        };
        for until in [Until::Finished, Until::Failure] {
            let (fake, ended) = run_until(until, 600, answers());
            let ended = ended.unwrap();
            assert_eq!((fake.waited, ended.waiting_for), (120, None));
            let begin = ended.pull.head_at;
            assert_eq!(ended.oldest, Some(begin + SignedDuration::from_secs(180)));
            // It looks at GitHub once more, as at the end.
            assert_eq!(fake.asked.last(), Some(&(120, true)));
            assert_eq!(
                fake.said[2..5],
                [
                    "bot may have written findings  https://example.com/bot",
                    "slow may have written findings  https://example.com/slow",
                    "Not finished yet: test",
                ]
            );
            assert!(fake.said[5].starts_with("It ended early for these findings."));
            assert!(fake.said[5].contains("--since 2027-01-15T06:09:00Z --shown v1,"));
        }
        let (fake, ended) = run_until(Until::Change, 30, answers());
        assert!(ended.unwrap().waiting_for.is_some());
        assert_eq!(fake.said, ["Waiting for a change"]);
    }

    #[test]
    fn without_findings_it_waits_for_the_checks() {
        let answers: Vec<Answer> = vec![(0, || reviewed(9, &["test"], &[], &[]))];
        let (fake, ended) = run(false, 60, answers);
        assert_eq!(ended.unwrap().waiting_for, Some(vec!["test".into()]));
        assert_eq!(fake.said, ["Waiting for test"]);
        // An older Worker says nothing about them.
        let old = || {
            let mut asked = reviewed(9, &["test"], &[], &[("bot", 180)])?;
            if let Asked::Read { findings, .. } = &mut asked {
                *findings = None;
            }
            Ok(asked)
        };
        assert!(
            run(false, 60, vec![(0, old)])
                .1
                .unwrap()
                .waiting_for
                .is_some()
        );
        // Once all is finished, nothing about an early end is said.
        let answers: Vec<Answer> = vec![(0, || reviewed(9, &[], &[], &[("bot", 180)]))];
        let (fake, ended) = run(false, 60, answers);
        assert_eq!(ended.unwrap().waiting_for, None);
        assert_eq!(fake.said, [""; 0]);
        // They were closed at the last look.
        let answers: Vec<Answer> = vec![
            (0, || reviewed(9, &["test"], &[], &[("bot", 180)])),
            (2, || reviewed(9, &["test"], &[], &[])),
        ];
        let (_, ended) = run_slow(false, 60, 1, answers);
        assert_eq!(ended.unwrap().waiting_for, Some(vec!["test".into()]));
    }

    #[test]
    fn a_bot_that_never_ends_doesnt_hold_findings_back() {
        let missing = "a review by slow";
        let answers = || -> Vec<Answer> {
            vec![
                (0, || {
                    reviewed(
                        17,
                        &["a review by slow"],
                        &["a review by slow"],
                        &[("bot", 180)],
                    )
                }),
                (60, || {
                    reviewed(
                        18,
                        &["a review by slow"],
                        &["a review by slow"],
                        &[("bot", 180)],
                    )
                }),
            ]
        };
        let (fake, ended) = run(false, 600, answers());
        assert_eq!((fake.waited, ended.unwrap().waiting_for), (60, None));
        let not_finished = format!("Not finished yet: {missing}");
        assert!(fake.said.contains(&not_finished), "{:?}", fake.said);
        // One that is left out holds nothing back.
        let answers: Vec<Answer> = vec![(0, || {
            reviewed(5, &["test", "gate"], &["gate"], &[("bot", 180)])
        })];
        assert_eq!(run(false, 600, answers).0.waited, 0);
    }

    #[test]
    fn a_new_commit_gets_its_time_for_reviews() {
        // The finding is from long before the push, but newer than `--since`.
        let start = Start::new(Some("2027-01-15T05:00:00Z".parse().unwrap()), None);
        let run = |answer| run_from(&start, Until::Finished, 60, 0, vec![(0, answer)]);
        let early = || reviewed(1, &["slow"], &["slow"], &[("bot", -1200)]);
        assert!(run(early).1.unwrap().waiting_for.is_some());
        let later = || reviewed(14, &["slow"], &["slow"], &[("bot", -1200)]);
        assert!(run(later).1.unwrap().waiting_for.is_some());
        let late = || reviewed(15, &["slow"], &["slow"], &[("bot", -1200)]);
        assert_eq!(run(late).1.unwrap().waiting_for, None);
    }

    #[test]
    fn older_findings_are_linked_even_if_it_ends_at_once() {
        let both = || reviewed(9, &["test"], &[], &[("old", -60), ("bot", 180)]);
        let (fake, ended) = run(false, 60, vec![(0, both)]);
        assert_eq!((fake.waited, ended.unwrap().waiting_for), (0, None));
        let counted = |said: &&String| said.starts_with("Still open from before this commit");
        assert_eq!(fake.said.iter().filter(counted).count(), 1);
        assert!(
            fake.said[0].contains("https://example.com/old"),
            "{:?}",
            fake.said
        );
    }

    #[test]
    fn findings_that_were_known_dont_end_it_early() {
        // They are from before the newest commit.
        let old = || reviewed(9, &["test"], &[], &[("bot", -60), ("bot", -90)]);
        let (fake, ended) = run(false, 60, vec![(0, old)]);
        assert!(ended.unwrap().waiting_for.is_some());
        assert_eq!(fake.said.len(), 3);
        assert_eq!(fake.said[2], "Waiting for test");
        // Without a push, it is started again with what it printed, and the bot was just finished.
        let found = || reviewed(9, &["test"], &[], &[("bot", 180), ("late", 535)]);
        let (fake, _) = run(false, 60, vec![(0, found)]);
        let (_, again) = fake.said.last().unwrap().split_once("--since ").unwrap();
        let (since, shown) = again.split_once(" --shown ").unwrap();
        let start = Start::new(Some(since.parse().unwrap()), Some(shown));
        let run = |answers| run_from(&start, Until::Finished, 60, 0, answers);
        let (fake, ended) = run(vec![(0, found)]);
        assert!(ended.unwrap().waiting_for.is_some());
        assert_eq!(fake.said, ["Waiting for test"]);
        // The bot answers in one of the threads.
        let answers: Vec<Answer> = vec![
            (0, found),
            (30, || {
                reviewed(10, &["test"], &[], &[("bot", 570), ("late", 535)])
            }),
        ];
        let (fake, ended) = run(answers);
        assert_eq!((fake.waited, ended.unwrap().waiting_for), (30, None));
        let named = |name: &str| fake.said.iter().any(|said| said.starts_with(name));
        assert!(named("bot may") && !named("late may"), "{:?}", fake.said);
    }

    #[test]
    fn a_failure_that_is_gone_at_the_last_look_ends_nothing() {
        // The first answer is from a copy, and the check runs again by now.
        let answers = || -> Vec<Answer> {
            vec![
                (0, || failing(&["test"], &[("docs", 1)])),
                (2, || failing(&["docs", "test"], &[])),
            ]
        };
        let (fake, ended) = run_all(Until::Failure, 40, 1, answers());
        let left = Some(vec!["docs".to_string(), "test".into()]);
        assert_eq!(ended.unwrap().waiting_for, left);
        assert_eq!(fake.said, ["Waiting for docs; test"]);
        // Without time for the last look, it doesn't sound as if all were finished.
        let (_, ended) = run_all(Until::Failure, 1, 1, answers());
        let left = Some(vec!["test".to_string(), "a last look at GitHub".into()]);
        assert_eq!(ended.unwrap().waiting_for, left);
    }

    #[test]
    fn an_old_worker_doesnt_say_that_no_check_has_failed() {
        let old = || {
            let mut asked = read("a", &[])?;
            if let Asked::Read { failed, .. } = &mut asked {
                *failed = None;
            }
            Ok(asked)
        };
        let error = run_until(Until::Failure, 600, vec![(0, old)]).1.err();
        let error = error.unwrap().to_string();
        assert!(error.contains("too old"), "{error}");
        // The rest works with it.
        assert!(run(false, 600, vec![(0, old)]).1.is_ok());
    }

    #[test]
    fn it_takes_no_longer_than_it_may() {
        let last_look = Some(vec!["a last look at GitHub".to_string()]);
        // There is no time for the last look, or not enough.
        for timeout in [6, 11] {
            let (fake, ended) = run_slow(false, timeout, 6, vec![(0, || read("a", &[]))]);
            assert_eq!(ended.unwrap().waiting_for, last_look);
            assert_eq!(fake.waited, timeout);
        }
        let (fake, ended) = run_slow(false, 13, 6, vec![(0, || read("a", &[]))]);
        assert_eq!(ended.unwrap().waiting_for, None);
        assert_eq!(fake.waited, 12);
        // The last read is cut off, and the state from before is still good.
        let (fake, ended) = run_slow(false, 25, 6, vec![(0, || read("a", &["test"]))]);
        assert_eq!(ended.unwrap().waiting_for, Some(vec!["test".into()]));
        assert_eq!((fake.waited, fake.asked.len()), (25, 2));
        let (_, ended) = run_slow(false, 5, 6, vec![(0, || read("a", &[]))]);
        assert!(ended.is_err());
    }

    #[test]
    fn someone_elses_read_is_no_failure() {
        let busy = || Ok(Asked::Busy);
        let (fake, ended) = run(false, 60, vec![(0, || read("a", &["test"])), (45, busy)]);
        assert_eq!(ended.unwrap().waiting_for, Some(vec!["test".into()]));
        assert_eq!(fake.waited, 60);
        let (fake, ended) = run(false, 60, vec![(0, busy), (4, || read("a", &[]))]);
        assert!(ended.is_ok());
        assert_eq!(fake.waited, 4);
        let (_, ended) = run(false, 60, vec![(0, busy)]);
        assert!(ended.is_err());
    }

    #[test]
    fn an_old_worker_doesnt_say_that_all_is_finished() {
        let old = || {
            let Asked::Read { pull, .. } = read("a", &[])? else {
                unreachable!()
            };
            Ok(Asked::Read {
                pull,
                waiting_for: None,
                failed: None,
                findings: None,
                needs: None,
            })
        };
        let (_, ended) = run(false, 600, vec![(0, old)]);
        let error = ended.err().unwrap().to_string();
        assert!(error.contains("too old"), "{error}");
    }

    #[test]
    fn the_last_look_can_fail_and_is_tried_again() {
        let (fake, ended) = run_slow(
            false,
            600,
            1,
            vec![
                (0, || read("a", &[])),
                (2, || Err(err!("down").code("temporary"))),
                (10, || read("b", &[])),
            ],
        );
        assert_eq!(ended.unwrap().pull.title, "b");
        assert_eq!(fake.said, ["Trying again: down"]);
        let asked = [(0, false), (1, true), (17, false), (18, true)];
        assert_eq!(fake.asked, asked);
    }

    #[test]
    fn it_looks_again_before_it_says_that_all_is_finished() {
        let (fake, ended) = run(
            false,
            600,
            vec![(0, || read("a", &["test"])), (30, || read("b", &[]))],
        );
        let ended = ended.unwrap();
        assert_eq!((&*ended.pull.title, ended.waiting_for), ("b", None));
        let asked = [(0, false), (15, false), (30, false), (30, true)];
        assert_eq!(fake.asked, asked);
        assert_eq!(fake.said, ["Waiting for test"]);
    }

    #[test]
    fn an_excluded_release_window_doesnt_hide_late_jobs() {
        let answers: Vec<Answer> = vec![
            (0, || read("a", &["jobs for CI", "release-window"])),
            (30, || read("b", &["CI / test", "release-window"])),
            (60, || read("c", &["release-window"])),
        ];
        let (fake, ended) = run(false, 600, answers);
        assert_eq!(ended.unwrap().waiting_for, None);
        assert_eq!(fake.waited, 60);
        assert_eq!(
            fake.said,
            ["Waiting for jobs for CI", "Waiting for CI / test"]
        );
    }

    #[test]
    fn a_check_can_be_left_out() {
        let answers: Vec<Answer> = vec![
            (0, || read("a", &["test", "gate"])),
            (30, || read("b", &["gate"])),
        ];
        let (fake, ended) = run(false, 600, answers);
        let ended = ended.unwrap();
        assert_eq!((&*ended.pull.title, ended.waiting_for), ("b", None));
        assert_eq!(fake.waited, 30);
        assert_eq!(fake.said, ["Waiting for test"]);
        // Only the whole name counts.
        let (_, ended) = run(false, 60, vec![(0, || read("a", &["CI / gate"]))]);
        assert_eq!(ended.unwrap().waiting_for, Some(vec!["CI / gate".into()]));
    }

    #[test]
    fn the_time_runs_out() {
        let (fake, ended) = run(false, 40, vec![(0, || read("a", &["test"]))]);
        assert_eq!(ended.unwrap().waiting_for, Some(vec!["test".into()]));
        assert_eq!(fake.waited, 40);
        // Reads that fail or are someone else's don't hide what is known.
        let down = || Err(err!("down").code("temporary"));
        let busy = || Ok(Asked::Busy);
        let answers: Vec<Answer> = vec![(0, || read("a", &["test"])), (15, down), (30, busy)];
        let (fake, ended) = run(false, 40, answers);
        assert_eq!(ended.unwrap().waiting_for, Some(vec!["test".into()]));
        assert!(fake.said.last().unwrap().contains("may be old"));
        // Not even if they have failed for so long that it would give up.
        let answers = || -> Vec<Answer> { vec![(0, || read("a", &["test"])), (15, down)] };
        let (fake, ended) = run_slow(false, 625, 1, answers());
        assert!(ended.is_ok());
        assert_eq!(fake.waited, 625);
        assert!(run_slow(false, 626, 1, answers()).1.is_err());
    }

    #[test]
    fn any_change_is_one_since_the_beginning() {
        let (fake, ended) = run(
            true,
            600,
            vec![(0, || read("a", &[])), (45, || read("b", &["test"]))],
        );
        assert_eq!(ended.unwrap().pull.title, "b");
        assert_eq!(fake.waited, 45);
        let (_, ended) = run(true, 60, vec![(0, || read("a", &[]))]);
        assert_eq!(ended.unwrap().waiting_for, Some(vec!["a change".into()]));
    }

    fn merge(mergeable: &str, state: &str, read_at: &str) -> Result<Asked> {
        let Asked::Read { mut pull, .. } = read("a", &[])? else {
            unreachable!()
        };
        pull.mergeable = mergeable.into();
        pull.merge_state = state.into();
        pull.read_at = read_at.parse().unwrap();
        Ok(Asked::Read {
            pull,
            waiting_for: Some(Vec::new()),
            failed: Some(Vec::new()),
            findings: Some(Findings::default()),
            needs: None,
        })
    }

    #[test]
    fn what_github_finds_out_later_is_where_any_begins() {
        let unknown = || merge("UNKNOWN", "UNKNOWN", "2027-01-15T06:00:00Z");
        let blocked = || merge("MERGEABLE", "BLOCKED", "2027-01-15T06:01:00Z");
        let clean = || merge("MERGEABLE", "CLEAN", "2027-01-15T06:02:00Z");
        let (fake, ended) = run(true, 600, vec![(0, unknown), (30, blocked), (60, clean)]);
        assert_eq!(ended.unwrap().waiting_for, None);
        assert_eq!(fake.waited, 60);
        // At the end of the time, it shows the last state and not the first one.
        let (_, ended) = run(true, 60, vec![(0, unknown), (30, blocked)]);
        let ended = ended.unwrap();
        assert!(ended.waiting_for.is_some());
        assert_eq!(ended.pull.merge_state, "BLOCKED");
        let conflict = || merge("CONFLICTING", "DIRTY", "2027-01-15T06:01:00Z");
        let (fake, ended) = run(true, 600, vec![(0, unknown), (30, conflict)]);
        assert!(ended.is_ok());
        assert_eq!(fake.waited, 30);
    }

    #[test]
    fn any_ends_when_auto_merge_is_turned_on() {
        fn auto_merge(is_on: Option<bool>) -> Result<Asked> {
            let mut asked = read("a", &[])?;
            if let Asked::Read { pull, .. } = &mut asked {
                pull.auto_merge = is_on;
            }
            Ok(asked)
        }
        // The first copy doesn't say it, and finding that out is no change.
        let answers: Vec<Answer> = vec![
            (0, || auto_merge(None)),
            (30, || auto_merge(Some(false))),
            (60, || auto_merge(Some(true))),
        ];
        let (fake, ended) = run(true, 600, answers);
        assert_eq!(ended.unwrap().waiting_for, None);
        assert_eq!(fake.waited, 60);
    }

    #[test]
    fn a_push_can_take_a_while_to_show() {
        let other = || Ok(Asked::OtherCommit("another one".into()));
        let (fake, ended) = run(false, 600, vec![(0, other), (60, || read("a", &[]))]);
        assert!(ended.is_ok());
        assert_eq!(fake.waited, 60);
        let (fake, ended) = run(false, 600, vec![(0, other)]);
        assert_eq!(ended.err().unwrap().to_string(), "another one");
        assert_eq!(fake.waited, 120);
        let error = |answers| run(false, 60, answers).1.err().unwrap().to_string();
        assert!(error(vec![(0, other)]).contains("another one"));
        // Once the commit was there, it isn't about that anymore, also if reads fail later.
        let down = || Err(err!("down").code("temporary"));
        let answers: Vec<Answer> = vec![(0, other), (15, || read("a", &["test"])), (30, down)];
        let ended = run(false, 60, answers).1.unwrap();
        assert_eq!(ended.waiting_for, Some(vec!["test".into()]));
        // Someone has pushed again.
        let (fake, ended) = run(false, 600, vec![(0, || read("a", &["test"])), (30, other)]);
        assert!(ended.is_err());
        assert_eq!(fake.waited, 30);
    }

    #[test]
    fn a_push_shows_open_findings_but_still_fails() {
        let pending = || reviewed(1, &["bot"], &["bot"], &[("pending", 20)]);
        let pushed = || Ok(Asked::OtherCommit("changed".into()));
        let latest = || reviewed(2, &["test"], &[], &[("late", -60)]);
        let (fake, ended) = run(
            false,
            600,
            vec![(0, pending), (15, pushed), (u64::MAX, latest)],
        );
        assert_eq!(ended.err().unwrap().to_string(), "changed");
        assert_eq!(fake.waited, 15);
        let said = fake.said.join("\n");
        assert!(said.contains("https://example.com/late") && !said.contains("/pending"));
        let (fake, ended) = run(false, 600, vec![(0, pending), (15, pushed)]);
        assert!(ended.is_err());
        let said = fake.said.join("\n");
        assert!(said.contains("Older results") && said.contains("https://example.com/pending"));
    }

    #[test]
    fn late_older_findings_end_once() {
        let empty = || reviewed(1, &["test"], &[], &[]);
        let late = || reviewed(2, &["test"], &[], &[("late", -60)]);
        let (fake, ended) = run(false, 600, vec![(0, empty), (30, late)]);
        assert_eq!(fake.waited, 30);
        let pull = ended.unwrap().pull;
        assert!(fake.said[1].contains("Older result"));
        let (_, shown) = fake.said.last().unwrap().split_once(" --shown ").unwrap();
        let start = Start::new(Some(pull.read_at), Some(shown));
        let (fake, ended) = run_from(&start, Until::Finished, 60, 0, vec![(0, late)]);
        assert!(ended.unwrap().waiting_for.is_some());
        assert_eq!(fake.said, ["Waiting for test"]);
    }

    #[test]
    fn a_failure_can_pass() {
        let down = || Err(err!("down").code("temporary"));
        let (fake, ended) = run(
            false,
            6000,
            vec![
                (0, || read("a", &["test"])),
                (15, down),
                (300, || read("a", &[])),
            ],
        );
        assert!(ended.is_ok());
        assert_eq!(fake.said, ["Waiting for test", "Trying again: down"]);
        let (fake, ended) = run(false, 6000, vec![(0, || read("a", &["test"])), (15, down)]);
        assert!(ended.is_err());
        assert_eq!(fake.waited, 615);
        let (fake, ended) = run(false, 600, vec![(0, down), (30, || read("a", &[]))]);
        assert!(ended.is_ok());
        assert_eq!(fake.waited, 30);
        let (fake, ended) = run(false, 6000, vec![(0, down)]);
        assert!(ended.is_err());
        assert_eq!(fake.waited, 120);
        let (fake, ended) = run(false, 600, vec![(0, || bail!("private"))]);
        assert!(ended.is_err());
        assert_eq!(fake.waited, 0);
    }

    #[test]
    fn it_says_at_the_end_which_review_is_missing() {
        fn with(state: &str, name: &str) -> Result<Asked> {
            let mut asked = read("a", &[])?;
            if let Asked::Read { pull, .. } = &mut asked {
                pull.state = state.into();
                let check = json!({ "name": name, "state": "NEUTRAL", "ended": true,
                    "required": false, "url": null, "app": "reviewer", "reviewer": true,
                    "unreviewed": "Review rate limited" });
                pull.checks = vec![serde_json::from_value(check).unwrap()];
            }
            Ok(asked)
        }
        let why = "reviewer didn't finish: Review rate limited. So its review is missing";
        let (fake, ended) = run(false, 60, vec![(0, || with("OPEN", "Review"))]);
        assert_eq!((fake.waited, ended.unwrap().waiting_for), (0, None));
        assert_eq!(fake.said, [why]);
        // It is left out, or nobody needs the review anymore.
        let others: [fn() -> Result<Asked>; 2] =
            [|| with("OPEN", "gate"), || with("MERGED", "Review")];
        for answer in others {
            assert_eq!(run(false, 60, vec![(0, answer)]).0.said, [""; 0]);
        }
    }
}
