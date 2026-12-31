//! Waiting for a pull request. This only asks guichet's Worker, which reads it on GitHub when
//! something may have changed.

use guichet_core::PullCopy;
use jdx_err::{Result, bail};
use std::time::Duration;

const PAUSE: Duration = Duration::from_secs(15);
/// GitHub can take this long to show a push.
const PUSH_SHOWS: Duration = Duration::from_secs(120);
/// Failures for longer than this don't pass by themselves.
const LONGEST_FAILURE: Duration = Duration::from_secs(600);

/// An answer from guichet.
pub enum Asked {
    Read {
        pull: Box<PullCopy>,
        waiting_for: Vec<String>,
    },
    /// The newest commit is another one, in words.
    OtherCommit(String),
}

pub trait World {
    /// Ask guichet. With `latest`, only for what it has read just now.
    fn ask(&mut self, latest: bool) -> Result<Asked>;
    fn pause(&mut self, time: Duration);
    /// How long this has been waiting.
    fn waited(&self) -> Duration;
    fn say(&mut self, text: String);
}

/// The last state, and what it was still waiting for if the time ran out.
pub struct Ended {
    pub pull: Box<PullCopy>,
    pub waiting_for: Option<Vec<String>>,
}

/// Wait until nothing is going on anymore, or with `any` for the next change.
pub fn wait(world: &mut impl World, any: bool, timeout: Duration) -> Result<Ended> {
    let mut last: Option<(Box<PullCopy>, Vec<String>)> = None;
    // With `any`, what every state is compared with.
    let mut first: Option<Box<PullCopy>> = None;
    let mut latest = false;
    let mut failing_since = None;
    loop {
        match world.ask(latest) {
            Ok(Asked::Read {
                pull,
                mut waiting_for,
            }) => {
                failing_since = None;
                let done = match any {
                    true => first.as_ref().is_some_and(|first| first.differs(&pull)),
                    false => waiting_for.is_empty(),
                };
                if done && (any || latest) {
                    return Ok(Ended {
                        pull,
                        waiting_for: None,
                    });
                }
                if done {
                    // That may be from a copy. Someone will act on it, so look again.
                    latest = true;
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
                }
                if last
                    .as_ref()
                    .is_none_or(|(_, before)| *before != waiting_for)
                {
                    world.say(format!("Waiting for {}", list(&waiting_for)));
                }
                last = Some((pull, waiting_for));
            }
            Ok(Asked::OtherCommit(why)) => {
                latest = false;
                if last.is_some() || world.waited() >= PUSH_SHOWS {
                    bail!("{why}");
                }
            }
            Err(err) => {
                latest = false;
                let since = *failing_since.get_or_insert(world.waited());
                if last.is_none() || world.waited() - since >= LONGEST_FAILURE {
                    return Err(err);
                }
                if since == world.waited() {
                    world.say(format!("Trying again: {err:#}"));
                }
            }
        }
        let left = timeout.saturating_sub(world.waited());
        if left.is_zero() {
            // An older state could pass for the one at the end.
            return match (last, failing_since) {
                (Some((pull, waiting_for)), None) => Ok(Ended {
                    pull,
                    waiting_for: Some(waiting_for),
                }),
                _ => bail!("the time is over, and guichet couldn't read the pull request"),
            };
        }
        world.pause(left.min(PAUSE));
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

    /// What guichet answers from a second on.
    type Answer = (u64, fn() -> Result<Asked>);

    /// The answers, and how long this has waited.
    struct Fake {
        answers: Vec<Answer>,
        waited: u64,
        asked: Vec<(u64, bool)>,
        said: Vec<String>,
    }

    impl World for Fake {
        fn ask(&mut self, latest: bool) -> Result<Asked> {
            self.asked.push((self.waited, latest));
            let mut answers = self.answers.iter().rev();
            let (_, answer) = answers.find(|(from, _)| *from <= self.waited).unwrap();
            answer()
        }

        fn pause(&mut self, time: Duration) {
            self.waited += time.as_secs();
        }

        fn waited(&self) -> Duration {
            Duration::from_secs(self.waited)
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
            waiting_for: waiting_for.iter().map(ToString::to_string).collect(),
        })
    }

    fn run(any: bool, timeout: u64, answers: Vec<Answer>) -> (Fake, Result<Ended>) {
        let mut fake = Fake {
            answers,
            waited: 0,
            asked: Vec::new(),
            said: Vec::new(),
        };
        let ended = wait(&mut fake, any, Duration::from_secs(timeout));
        (fake, ended)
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
    fn the_time_runs_out() {
        let (fake, ended) = run(false, 40, vec![(0, || read("a", &["test"]))]);
        assert_eq!(ended.unwrap().waiting_for, Some(vec!["test".into()]));
        assert_eq!(fake.waited, 40);
        // The last answer failed, so nothing is known about the end.
        let (_, ended) = run(
            false,
            40,
            vec![(0, || read("a", &["test"])), (30, || Err(err!("down")))],
        );
        assert!(ended.is_err());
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
            waiting_for: Vec::new(),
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
    fn a_push_can_take_a_while_to_show() {
        let other = || Ok(Asked::OtherCommit("another one".into()));
        let (fake, ended) = run(false, 600, vec![(0, other), (60, || read("a", &[]))]);
        assert!(ended.is_ok());
        assert_eq!(fake.waited, 60);
        let (fake, ended) = run(false, 600, vec![(0, other)]);
        assert_eq!(ended.err().unwrap().to_string(), "another one");
        assert_eq!(fake.waited, 120);
        // Someone has pushed again.
        let (fake, ended) = run(false, 600, vec![(0, || read("a", &["test"])), (30, other)]);
        assert!(ended.is_err());
        assert_eq!(fake.waited, 30);
    }

    #[test]
    fn a_failure_can_pass() {
        let down = || Err(err!("down"));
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
        // The first one is about the request or the setup.
        let (fake, ended) = run(false, 6000, vec![(0, down)]);
        assert!(ended.is_err());
        assert_eq!(fake.waited, 0);
    }
}
