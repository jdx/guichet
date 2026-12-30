//! Checks of a run that GitHub cancelled because a newer one took its place.

use serde::Deserialize;

/// A run of a workflow, as GitHub's REST API lists it.
#[derive(Debug, Clone, Deserialize)]
pub struct WorkflowRun {
    check_suite_id: u64,
    workflow_id: u64,
    event: String,
    /// Counted for each workflow.
    run_number: u64,
    head_sha: String,
    head_branch: Option<String>,
    /// The open ones with its branch, whichever of them it is for. Empty for those from
    /// forks.
    #[serde(default)]
    pull_requests: Vec<Number>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Number {
    number: u64,
}

/// GitHub's answer to [`workflow_runs_of`].
#[derive(Debug, Default, Deserialize)]
pub struct WorkflowRuns {
    pub workflow_runs: Vec<WorkflowRun>,
}

/// Where the runs for a commit are. The newest 100 are enough: without the others, a
/// check only counts that wouldn't have to.
pub fn workflow_runs_of(repository: &str, commit: &str) -> String {
    format!("repos/{repository}/actions/runs?head_sha={commit}&per_page=100")
}

impl WorkflowRun {
    /// Whether this is a newer run of the same workflow for the same thing.
    fn replaces(&self, old: &Self) -> bool {
        self.run_number > old.run_number
            && self.workflow_id == old.workflow_id
            && self.event == old.event
            && self.head_sha == old.head_sha
            && self.head_branch == old.head_branch
            && self.pull_requests == old.pull_requests
            // Without exactly one, two runs can be for different ones, which are merged into
            // different branches.
            && (!self.event.starts_with("pull_request") || self.pull_requests.len() == 1)
    }
}

/// What matters about a check here.
#[derive(Debug, Clone, Copy)]
pub struct RunCheck<'a> {
    pub name: &'a str,
    /// The check suite that it belongs to. Each run of a workflow has its own.
    pub suite: Option<u64>,
    pub cancelled: bool,
}

/// Which of the `checks` of one commit don't count, in the same order.
///
/// When GitHub starts a workflow twice for a commit and cancels the first run, the checks of
/// both stay on the commit. A cancelled one is left out only if a newer run of the same
/// workflow has a check with that name, which then counts, whatever it says. The name alone
/// isn't enough, because another workflow can use it too. Whatever isn't known counts.
pub fn replaced(checks: &[RunCheck<'_>], runs: &[WorkflowRun]) -> Vec<bool> {
    let run_of = |check: &RunCheck<'_>| {
        let suite = check.suite?;
        runs.iter().find(|run| run.check_suite_id == suite)
    };
    (checks.iter())
        .map(|old| {
            old.cancelled
                && run_of(old).is_some_and(|old_run| {
                    (checks.iter())
                        .filter(|new| new.name == old.name)
                        .filter_map(run_of)
                        .any(|new_run| new_run.replaces(old_run))
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run number `number` of a workflow, with the check suite `suite`.
    fn run(suite: u64, workflow: u64, number: u64) -> WorkflowRun {
        WorkflowRun {
            check_suite_id: suite,
            workflow_id: workflow,
            event: "pull_request".into(),
            run_number: number,
            head_sha: "abc".into(),
            head_branch: Some("fix".into()),
            pull_requests: vec![Number { number: 7 }],
        }
    }

    fn check(name: &str, suite: u64, cancelled: bool) -> RunCheck<'_> {
        RunCheck {
            name,
            suite: Some(suite),
            cancelled,
        }
    }

    #[test]
    fn a_newer_run_takes_the_place_of_a_cancelled_one() {
        let runs = [run(1, 5, 10), run(2, 5, 11)];
        let old = check("test", 1, true);
        // Only that it is there matters, not what it says.
        assert_eq!(
            replaced(&[old, check("test", 2, false)], &runs),
            [true, false]
        );
        // The newest one counts, also if it was cancelled.
        assert_eq!(
            replaced(&[check("test", 2, true), old], &runs),
            [false, true]
        );
        // One that wasn't cancelled always counts.
        let failed = check("test", 1, false);
        assert_eq!(
            replaced(&[failed, check("test", 2, false)], &runs),
            [false, false]
        );
    }

    #[test]
    fn a_cancelled_one_counts_without_a_newer_one() {
        let runs = [run(1, 5, 10), run(2, 5, 11)];
        let old = check("test", 1, true);
        let new = check("test", 2, false);
        assert_eq!(replaced(&[old], &runs), [false]);
        // The newer run doesn't have it, or not yet.
        assert_eq!(
            replaced(&[old, check("lint", 2, false)], &runs),
            [false, false]
        );
        // The other run is older.
        assert_eq!(
            replaced(&[check("test", 1, false), check("test", 2, true)], &runs),
            [false, false]
        );
        // It isn't known which runs they are from.
        assert_eq!(replaced(&[old, new], &[]), [false, false]);
        assert_eq!(replaced(&[old, new], &runs[..1]), [false, false]);
        assert_eq!(replaced(&[old, new], &runs[1..]), [false, false]);
        let unknown = RunCheck { suite: None, ..old };
        assert_eq!(replaced(&[unknown, new], &runs), [false, false]);
    }

    #[test]
    fn a_run_has_to_say_which_pull_request_it_is_for() {
        let checks = [check("test", 1, true), check("test", 2, false)];
        let runs = |event: &str, pulls: &[u64]| {
            [(1, 10), (2, 11)].map(|(suite, number)| WorkflowRun {
                event: event.into(),
                pull_requests: pulls.iter().map(|&number| Number { number }).collect(),
                ..run(suite, 5, number)
            })
        };
        for event in ["pull_request", "pull_request_target"] {
            assert_eq!(replaced(&checks, &runs(event, &[7])), [true, false]);
            // From a fork, or with a branch that two of them have.
            for pulls in [&[][..], &[7, 8]] {
                assert_eq!(replaced(&checks, &runs(event, pulls)), [false, false]);
            }
        }
        // Without a pull request, the branch says enough.
        assert_eq!(replaced(&checks, &runs("push", &[])), [true, false]);
    }

    #[test]
    fn another_kind_of_run_does_not_take_its_place() {
        type Change = fn(&mut WorkflowRun);
        let changes: [(&str, Change); 5] = [
            ("workflow", |run| run.workflow_id = 6),
            ("event", |run| run.event = "workflow_dispatch".into()),
            ("commit", |run| run.head_sha = "def".into()),
            ("branch", |run| run.head_branch = None),
            ("pull request", |run| run.pull_requests[0].number = 8),
        ];
        for (what, change) in changes {
            let mut other = run(2, 5, 11);
            change(&mut other);
            let checks = [check("test", 1, true), check("test", 2, false)];
            assert_eq!(
                replaced(&checks, &[run(1, 5, 10), other]),
                [false, false],
                "{what}"
            );
        }
    }
}
