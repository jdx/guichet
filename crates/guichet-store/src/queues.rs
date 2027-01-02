//! Which jobs of GitHub Actions run, and which wait for a runner.
use crate::queue_charts::Chart;
use crate::{Statement, Store, database::sql, parse};
use jdx_err::Result;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// A repository with jobs is checked this often.
const WHILE_BUSY: SignedDuration = SignedDuration::from_mins(5);
const AFTER_FAILURE: SignedDuration = SignedDuration::from_mins(15);
/// Events usually show when a repository gets jobs.
const WHILE_IDLE: SignedDuration = SignedDuration::from_hours(1);
/// How late a check can be before the page says so.
const LATE: SignedDuration = SignedDuration::from_mins(15);
const USUAL_LASTS: SignedDuration = SignedDuration::from_mins(30);
/// Fewer jobs than this don't show what is usual.
const FEWEST_SAMPLES: usize = 5;
const MOST_JOBS: usize = 500;

/// What a job waits for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JobState {
    /// For another job or run to end.
    Held = 0,
    /// For a runner.
    Queued = 1,
    Running = 2,
}

impl JobState {
    /// `None` if it has ended, or waits for something else, such as an approval.
    pub fn of(status: &str) -> Option<Self> {
        match status {
            "pending" | "requested" => Some(Self::Held),
            "queued" => Some(Self::Queued),
            "in_progress" => Some(Self::Running),
            _ => None,
        }
    }
}

/// A job that hasn't ended.
#[derive(Debug)]
pub struct LiveJob {
    pub job: u64,
    pub run: u64,
    pub attempt: Option<u64>,
    pub state: JobState,
    pub created: Timestamp,
    pub started: Option<Timestamp>,
    pub details: JobDetails,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct JobDetails {
    pub workflow: Option<String>,
    pub name: String,
    pub branch: Option<String>,
    pub labels: Vec<String>,
}

/// A run that has no jobs yet, because another one has to end first.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct HeldRun {
    pub run: u64,
    /// A rerun has the same number as the run before it.
    pub attempt: u64,
    pub workflow: Option<String>,
    pub branch: Option<String>,
    pub created: i64,
}

#[derive(Debug, Deserialize)]
pub struct DueQueue {
    pub repo: String,
    pub repository: u64,
}

#[derive(Debug, Serialize)]
pub struct EndedJob {
    pub job: u64,
    pub finished: i64,
    /// As an event would have saved it.
    pub sample: String,
}

/// What a check found in one repository.
#[derive(Debug, Default)]
pub struct QueueCheck {
    pub jobs: Vec<LiveJob>,
    /// Jobs that have ended, and maybe without an event.
    pub ended: Vec<EndedJob>,
    /// The runs of which every job was read.
    pub read: Vec<u64>,
    /// `None` if they couldn't be read.
    pub held: Option<Vec<HeldRun>>,
    pub error: Option<String>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Queues {
    /// One for each kind of runner. Those where the most jobs wait come first.
    pub runners: Vec<Runner>,
    /// Those that had jobs in the last week and have none now. Empty if the list is truncated.
    pub idle: Vec<Runner>,
    /// How many less busy kinds of runners have no chart, and aren't among the idle ones.
    pub uncharted: usize,
    /// What waits for another job or run to end, the oldest first.
    pub held: Vec<Waits>,
    /// Where the last check couldn't read everything, and why.
    pub problems: Vec<Problem>,
    /// So many repositories weren't checked when they should have been.
    pub behind: usize,
    /// Whether GitHub sent an event about a job in the last day.
    pub events: bool,
    pub truncated: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Runner {
    pub runner: String,
    /// How many seconds a job usually waits.
    pub usual: Option<i64>,
    /// The oldest first.
    pub waiting: Vec<Waits>,
    pub running: Vec<Waits>,
    pub chart: Option<Chart>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Waits {
    pub repo: String,
    pub workflow: Option<String>,
    /// `None` for a run that has no jobs yet.
    pub job: Option<String>,
    pub branch: Option<String>,
    /// Since when it waits or runs, in seconds.
    pub since: i64,
    pub url: String,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Problem {
    pub repo: String,
    pub why: String,
}

/// What kind of runner these labels ask for.
pub fn runner(labels: &[String]) -> String {
    // What comes after a `;` only changes how a hosted runner is set up. GitHub ignores the case.
    let mut names: Vec<_> = labels
        .iter()
        .map(|label| {
            label
                .split(';')
                .next()
                .unwrap_or_default()
                .trim()
                .to_lowercase()
        })
        .filter(|name| !name.is_empty())
        .collect();
    if names.len() > 1 {
        names.retain(|name| name != "self-hosted");
    }
    names.sort_unstable();
    names.dedup();
    if names.is_empty() {
        return "no label".into();
    }
    names.join(", ")
}

/// The median for each kind of runner.
fn usual(jobs: &Value, held: &BTreeMap<u64, Option<i64>>) -> BTreeMap<String, i64> {
    let mut waits = BTreeMap::<String, Vec<i64>>::new();
    for job in jobs.as_array().into_iter().flatten() {
        let wait = match job["job"].as_u64().and_then(|job| held.get(&job)) {
            // Only from when it wasn't held anymore.
            Some(queued) => queued
                .and_then(|queued| Some(job["start"].as_i64()? - queued))
                .filter(|wait| *wait >= 0),
            None => job["queue"].as_i64(),
        };
        let Some(wait) = wait else {
            continue;
        };
        let labels: Vec<String> =
            serde_json::from_value(job["profile"].clone()).unwrap_or_default();
        waits.entry(runner(&labels)).or_default().push(wait);
    }
    waits.retain(|_, waits| waits.len() >= FEWEST_SAMPLES);
    let medians = waits.into_iter().map(|(name, mut waits)| {
        waits.sort_unstable();
        (name, waits[(waits.len() - 1) / 2])
    });
    medians.collect()
}

impl Store {
    pub(crate) fn leaves_queue(repository: u64, job: u64) -> Statement {
        sql!(
            "DELETE FROM queued_jobs WHERE repository=?1 AND job=?2",
            repository,
            job
        )
    }

    /// It is checked from now on.
    pub(crate) fn has_jobs(repository: u64, now: Timestamp) -> Statement {
        sql!(
            "INSERT INTO queue_checks(repository,added,active) VALUES(?1,?2,?2)
             ON CONFLICT(repository) DO UPDATE SET active=excluded.active
             WHERE active<excluded.active-86400",
            repository,
            now.as_second()
        )
    }

    /// A run with a job isn't held anymore, also after that job has ended.
    pub(crate) fn has_begun(repository: u64, run: Option<u64>, attempt: Option<u64>) -> Statement {
        sql!(
            "UPDATE queue_checks SET held=(SELECT json_group_array(json(value))
               FROM json_each(queue_checks.held)
               WHERE value->>'run'<>?2 OR value->>'attempt'>?3)
             WHERE repository=?1 AND EXISTS(
               SELECT 1 FROM json_each(queue_checks.held)
               WHERE value->>'run'=?2 AND value->>'attempt'<=?3)",
            repository,
            run,
            attempt.unwrap_or(1)
        )
    }

    /// Events can arrive in any order, so a job never goes back, and one that has ended stays away.
    /// A hold since `asked` is newer than what a check read.
    fn joins_queue(
        repository: u64,
        jobs: &[LiveJob],
        seen: Timestamp,
        asked: i64,
    ) -> Result<Statement> {
        let jobs = jobs
            .iter()
            .map(|job| {
                Ok(json!({
                    "job": job.job, "run": job.run, "attempt": job.attempt.unwrap_or(1), "state": job.state as u8,
                    "created": job.created.as_second(),
                    "started": job.started.map(Timestamp::as_second),
                    "details": serde_json::to_string(&job.details)?,
                }))
            })
            .collect::<Result<Value>>()?;
        Ok(sql!(
            "INSERT INTO queued_jobs(repository,job,run,attempt,state,created,started,seen,details)
             SELECT ?1,e.value->>'job',e.value->>'run',e.value->>'attempt',e.value->>'state',
               e.value->>'created',
               e.value->>'started',?3,e.value->>'details' FROM json_each(?2) e
             WHERE NOT EXISTS(SELECT 1 FROM job_samples WHERE repository=?1 AND job=e.value->>'job')
               AND NOT EXISTS(SELECT 1 FROM held_jobs WHERE repository=?1 AND job=e.value->>'job'
                 AND queued IS NULL AND held>=?4 AND e.value->>'state'>0)
             ON CONFLICT(repository,job) DO UPDATE SET state=max(state,excluded.state),
               started=coalesce(started,excluded.started),seen=max(seen,excluded.seen)",
            repository,
            jobs.to_string(),
            seen.as_millisecond(),
            asked
        ))
    }

    /// Since when those that were held wait for a runner.
    fn holds(
        repository: u64,
        jobs: &[LiveJob],
        seen: Timestamp,
        asked: i64,
    ) -> Result<Vec<Statement>> {
        let in_state = |state| -> Vec<u64> {
            let jobs = jobs.iter().filter(|job| job.state == state);
            jobs.map(|job| job.job).collect()
        };
        let (held, queued) = (in_state(JobState::Held), in_state(JobState::Queued));
        let mut statements = Vec::new();
        if !held.is_empty() {
            statements.push(sql!(
                "INSERT INTO held_jobs(repository,job,held) SELECT ?1,value,?3 FROM json_each(?2)
                 WHERE NOT EXISTS(
                   SELECT 1 FROM queued_jobs WHERE repository=?1 AND job=value AND state>0)
                 AND NOT EXISTS(SELECT 1 FROM job_samples WHERE repository=?1 AND job=value)
                 ON CONFLICT DO NOTHING",
                repository,
                serde_json::to_string(&held)?,
                seen.as_second()
            ));
        }
        if !queued.is_empty() {
            statements.push(sql!(
                "UPDATE held_jobs SET queued=?3 WHERE repository=?1 AND queued IS NULL
                 AND held<?4 AND job IN (SELECT value FROM json_each(?2))",
                repository,
                serde_json::to_string(&queued)?,
                seen.as_second(),
                asked
            ));
        }
        Ok(statements)
    }

    /// An event about a job that hasn't ended.
    pub async fn queue_job(&self, repository: u64, job: LiveJob, now: Timestamp) -> Result<()> {
        let (run, attempt) = (job.run, job.attempt);
        let jobs = [job];
        let mut statements = vec![
            Self::joins_queue(repository, &jobs, now, i64::MAX)?,
            Self::has_jobs(repository, now),
            Self::has_begun(repository, Some(run), attempt),
        ];
        statements.extend(Self::holds(repository, &jobs, now, i64::MAX)?);
        self.db.batch(&statements).await?;
        Ok(())
    }

    /// It waits for something other than a runner, or ended long ago. That event can be late too,
    /// and nothing in it tells. So a job that runs stays, and GitHub is asked at the next check.
    pub async fn unqueue_job(&self, repository: u64, job: u64, now: Timestamp) -> Result<()> {
        self.db
            .batch(&[
                sql!(
                    "DELETE FROM queued_jobs WHERE repository=?1 AND job=?2 AND state<2",
                    repository,
                    job
                ),
                // If it has begun, the event is late, and what is known of the hold stays. If nothing
                // is, the event still tells that its wait can't be known.
                sql!(
                    "INSERT INTO held_jobs(repository,job,held) VALUES(?1,?2,?3)
                     ON CONFLICT(repository,job) DO UPDATE SET held=excluded.held,queued=NULL
                     WHERE NOT EXISTS(SELECT 1 FROM queued_jobs WHERE repository=?1 AND job=?2)
                       AND NOT EXISTS(SELECT 1 FROM job_samples WHERE repository=?1 AND job=?2)",
                    repository,
                    job,
                    now.as_second()
                ),
                Self::has_jobs(repository, now),
                sql!(
                    "UPDATE queue_checks SET attempted=NULL WHERE repository=?1",
                    repository
                ),
            ])
            .await?;
        Ok(())
    }

    /// Those with jobs come first, and one that is overdue has its turn among them.
    pub async fn due_queues(&self, now: Timestamp) -> Result<Vec<DueQueue>> {
        let ago = |time: SignedDuration| (now - time).as_second();
        let rows = self
            .db
            .batch(&[sql!(
                "SELECT repo,repository FROM (
                   SELECT f.repo,f.github_id AS repository,c.attempted,c.error,
                     c.held<>'[]' OR c.repository IN (SELECT repository FROM queued_jobs) AS busy
                   FROM queue_checks c JOIN feed_repositories f ON f.github_id=c.repository)
                 WHERE attempted IS NULL OR attempted<=CASE
                   WHEN error IS NOT NULL THEN ?2 WHEN busy THEN ?1 ELSE ?3 END
                 ORDER BY (busy OR coalesce(attempted,0)<?4) DESC,attempted,repo LIMIT 20",
                ago(WHILE_BUSY),
                ago(AFTER_FAILURE),
                ago(WHILE_IDLE),
                ago(WHILE_IDLE + WHILE_BUSY)
            )])
            .await?
            .remove(0);
        rows.iter().map(parse).collect()
    }

    /// The runs that had jobs there, the ones that nothing showed for the longest time first.
    pub async fn queued_runs(&self, repository: u64) -> Result<Vec<u64>> {
        #[derive(Deserialize)]
        struct Run {
            run: u64,
        }
        let rows = self
            .db
            .batch(&[sql!(
                "SELECT run FROM queued_jobs WHERE repository=?1 GROUP BY run ORDER BY min(seen)",
                repository
            )])
            .await?
            .remove(0);
        rows.iter().map(|row| Ok(parse::<Run>(row)?.run)).collect()
    }

    /// `started` is when the check began. What an event showed since then stays.
    pub async fn checked_queue(
        &self,
        repository: u64,
        found: &QueueCheck,
        started: Timestamp,
    ) -> Result<()> {
        let listed: Vec<_> = found.jobs.iter().map(|job| job.job).collect();
        let ended: Vec<_> = found.ended.iter().map(|job| job.job).collect();
        let latest = if found.jobs.is_empty() {
            let latest = found.ended.iter().map(|job| job.finished).max();
            latest.map(Timestamp::from_second).transpose()?
        } else {
            Some(started)
        };
        let mut statements = vec![
            // A late event must not bring them back, and they count for the usual wait.
            sql!(
                "INSERT INTO job_samples SELECT ?1,e.value->>'job',e.value->>'finished',
                       e.value->>'sample' FROM json_each(?2) e WHERE e.value->>'finished'>=?3
                     ON CONFLICT DO NOTHING",
                repository,
                serde_json::to_string(&found.ended)?,
                (started - SignedDuration::from_hours(7 * 24)).as_second()
            ),
            // Also if the rest of their run couldn't be read.
            sql!(
                "DELETE FROM queued_jobs WHERE repository=?1
                     AND job IN (SELECT value FROM json_each(?2))",
                repository,
                serde_json::to_string(&ended)?
            ),
            Self::joins_queue(repository, &found.jobs, started, started.as_second())?,
            sql!(
                "DELETE FROM queued_jobs WHERE repository=?1 AND seen<?4
                     AND run IN (SELECT value FROM json_each(?2))
                     AND job NOT IN (SELECT value FROM json_each(?3))",
                repository,
                serde_json::to_string(&found.read)?,
                serde_json::to_string(&listed)?,
                started.as_millisecond()
            ),
            // A held run can have begun and ended since the check read the list of them. And an
            // event that arrived meanwhile can have asked for another check.
            sql!(
                "INSERT INTO queue_checks(repository,added,active,attempted,checked,error,held)
                     VALUES(?1,?2,?2,?2,iif(?3 IS NULL,?2,NULL),?3,(
                       SELECT json_group_array(json(h.value)) FROM json_each(coalesce(?4,'[]')) h
                       WHERE NOT EXISTS(SELECT 1 FROM job_samples WHERE finished>=?5
                         AND repository=?1 AND sample->>'run'=h.value->>'run'
                         AND coalesce(sample->>'attempt',1)>=h.value->>'attempt')))
                     ON CONFLICT(repository) DO UPDATE SET attempted=iif(EXISTS(
                         SELECT 1 FROM held_jobs WHERE repository=?1 AND queued IS NULL AND held>=?2),
                         NULL,excluded.attempted),
                       checked=coalesce(excluded.checked,checked),error=excluded.error,
                       held=iif(?4 IS NULL,held,excluded.held)",
                repository,
                started.as_second(),
                found.error,
                found.held.as_ref().map(serde_json::to_string).transpose()?,
                (started - SignedDuration::from_mins(1)).as_second()
            ),
        ];
        statements.extend(latest.map(|at| Self::has_jobs(repository, at)));
        statements.extend(Self::holds(
            repository,
            &found.jobs,
            started,
            started.as_second(),
        )?);
        self.db.batch(&statements).await?;
        Ok(())
    }

    /// Work out again how long jobs usually wait, if that is due.
    pub async fn refresh_usual_waits(&self, now: Timestamp) -> Result<()> {
        let rows = self
            .db
            .batch(&[sql!(
                "SELECT 1 FROM queue_usual WHERE made>?1",
                (now - USUAL_LASTS).as_second()
            )])
            .await?;
        if !rows[0].is_empty() {
            return Ok(());
        }
        #[derive(Deserialize)]
        struct Hold {
            job: u64,
            queued: Option<i64>,
        }
        let held = self
            .db
            .batch(&[sql!("SELECT job,queued FROM held_jobs")])
            .await?
            .remove(0);
        let held = held
            .iter()
            .map(|row| parse::<Hold>(row).map(|hold| (hold.job, hold.queued)))
            .collect::<Result<_>>()?;
        let waits = usual(&self.jobs(now).await?["jobs"], &held);
        self.db
            .batch(&[sql!(
                "INSERT INTO queue_usual VALUES(1,?1,?2)
                 ON CONFLICT(singleton) DO UPDATE SET made=excluded.made,waits=excluded.waits",
                now.as_second(),
                serde_json::to_string(&waits)?
            )])
            .await?;
        Ok(())
    }

    pub async fn queues(&self, now: Timestamp) -> Result<Queues> {
        #[derive(Deserialize)]
        struct Job {
            repo: String,
            job: u64,
            run: u64,
            attempt: u64,
            state: u8,
            created: i64,
            started: Option<i64>,
            details: String,
        }
        #[derive(Deserialize)]
        struct Check {
            repo: String,
            error: Option<String>,
            held: String,
            late: usize,
        }
        #[derive(Deserialize)]
        struct Usual {
            waits: String,
        }
        let results = self
            .db
            .batch(&[
                sql!(
                    "SELECT f.repo,q.job,q.run,q.attempt,q.state,
                       coalesce(h.queued,q.created) AS created,q.started,q.details
                     FROM queued_jobs q JOIN feed_repositories f ON f.github_id=q.repository
                     LEFT JOIN held_jobs h ON h.repository=q.repository AND h.job=q.job
                     ORDER BY q.state,coalesce(h.queued,q.created),q.job LIMIT ?1",
                    MOST_JOBS + 1
                ),
                // An old failure can leave jobs in the list that have ended.
                sql!(
                    "SELECT f.repo,c.error,c.held,coalesce(c.checked,c.added)<iif(c.held<>'[]'
                       OR c.repository IN (SELECT repository FROM queued_jobs),?1,?2)
                       OR EXISTS(SELECT 1 FROM queued_jobs q
                         WHERE q.repository=c.repository AND q.seen<?1*1000) AS late
                     FROM queue_checks c JOIN feed_repositories f ON f.github_id=c.repository
                     ORDER BY f.repo",
                    (now - WHILE_BUSY - LATE).as_second(),
                    (now - WHILE_IDLE - LATE).as_second()
                ),
                sql!("SELECT waits FROM queue_usual"),
                sql!(
                    "SELECT 1 FROM events WHERE name='workflow_job' AND hour>?1 LIMIT 1",
                    crate::events::hour(now - SignedDuration::from_hours(24))
                ),
            ])
            .await?;
        let usual: BTreeMap<String, i64> = match results[2].first() {
            Some(row) => serde_json::from_str(&parse::<Usual>(row)?.waits)?,
            None => BTreeMap::new(),
        };
        let (mut charts, uncharted) = self.queue_charts(now).await?;
        let mut found = Queues {
            truncated: results[0].len() > MOST_JOBS,
            uncharted,
            events: !results[3].is_empty(),
            ..Queues::default()
        };
        let mut runners = BTreeMap::<String, Runner>::new();
        let mut with_jobs = Vec::new();
        for row in results[0].iter().take(MOST_JOBS) {
            let job: Job = parse(row)?;
            let details: JobDetails = serde_json::from_str(&job.details)?;
            let name = runner(&details.labels);
            let waits = Waits {
                url: format!(
                    "https://github.com/{}/actions/runs/{}/job/{}",
                    job.repo, job.run, job.job
                ),
                repo: job.repo,
                workflow: details.workflow,
                job: Some(details.name),
                branch: details.branch,
                since: job.started.unwrap_or(job.created),
            };
            with_jobs.push((job.run, job.attempt));
            if job.state == JobState::Held as u8 {
                found.held.push(waits);
                continue;
            }
            let at = runners.entry(name.clone()).or_insert_with(|| Runner {
                usual: usual.get(&name).copied(),
                chart: charts.remove(&name),
                runner: name,
                waiting: Vec::new(),
                running: Vec::new(),
            });
            if job.state == JobState::Running as u8 {
                at.running.push(waits);
            } else {
                at.waiting.push(waits);
            }
        }
        for row in &results[1] {
            let check: Check = parse(row)?;
            let held: Vec<HeldRun> = serde_json::from_str(&check.held)?;
            // It may have begun since the check. A job of an attempt before it doesn't tell that.
            let begun = |held: &HeldRun| {
                let mut jobs = with_jobs.iter();
                jobs.any(|&(run, attempt)| run == held.run && attempt >= held.attempt)
            };
            let held = held.into_iter().filter(|run| !begun(run));
            found.held.extend(held.map(|run| Waits {
                url: format!("https://github.com/{}/actions/runs/{}", check.repo, run.run),
                repo: check.repo.clone(),
                workflow: run.workflow,
                job: None,
                branch: run.branch,
                since: run.created,
            }));
            match check.error {
                Some(why) => found.problems.push(Problem {
                    repo: check.repo,
                    why,
                }),
                None => found.behind += check.late,
            }
        }
        found.held.sort_by_key(|waits| waits.since);
        found.runners = runners.into_values().collect();
        let idle = charts.into_iter().map(|(name, chart)| Runner {
            usual: usual.get(&name).copied(),
            runner: name,
            waiting: Vec::new(),
            running: Vec::new(),
            chart: Some(chart),
        });
        // With only a part of the jobs, nobody can tell which runners have none.
        if !found.truncated {
            found.idle = idle.collect();
        }
        for runner in &mut found.runners {
            runner.running.sort_by_key(|waits| waits.since);
        }
        found
            .runners
            .sort_by_key(|runner| std::cmp::Reverse((runner.waiting.len(), runner.running.len())));
        Ok(found)
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ready;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + second).unwrap()
    }

    fn job(job: u64, run: u64, state: JobState) -> LiveJob {
        LiveJob {
            job,
            run,
            attempt: None,
            state,
            created: at(0),
            started: (state == JobState::Running).then(|| at(5)),
            details: JobDetails {
                name: format!("job {job}"),
                labels: vec!["self-hosted".into(), "large".into()],
                ..JobDetails::default()
            },
        }
    }

    fn store() -> Store {
        let store = Store::in_memory().unwrap();
        ready(store.catalog(
            &[("example/widget".into(), 1), ("example/quiet".into(), 2)],
            at(0),
        ))
        .unwrap();
        ready(store.db.batch(&[Store::has_jobs(1, at(0))])).unwrap();
        store
    }

    /// How many wait and run.
    fn counts(store: &Store) -> (usize, usize) {
        let found = ready(store.queues(at(10))).unwrap();
        let sum = |count: fn(&Runner) -> usize| found.runners.iter().map(count).sum();
        (sum(|r| r.waiting.len()), sum(|r| r.running.len()))
    }

    #[test]
    fn labels_that_ask_for_the_same_runner_share_a_queue() {
        let name =
            |labels: &[&str]| runner(&labels.iter().map(|&label| label.into()).collect::<Vec<_>>());
        assert_eq!(name(&["self-hosted", "large"]), "large");
        assert_eq!(name(&["self-hosted"]), "self-hosted");
        assert_eq!(name(&["hosted-linux;cache=a"]), name(&["hosted-linux"]));
        assert_eq!(name(&["macOS", "ARM64"]), "arm64, macos");
        assert_eq!(name(&["Self-Hosted", "Linux", "linux"]), "linux");
        assert_eq!(name(&[]), "no label");
    }

    #[test]
    fn late_events_never_bring_a_job_back() {
        let store = store();
        let queue = |state| ready(store.queue_job(1, job(7, 3, state), at(6))).unwrap();
        queue(JobState::Running);
        queue(JobState::Queued);
        assert_eq!(counts(&store), (0, 1));
        ready(store.sample_job(1, 7, at(8), &json!({}))).unwrap();
        assert_eq!(counts(&store), (0, 0));
        queue(JobState::Queued);
        assert_eq!(counts(&store), (0, 0));
    }

    #[test]
    fn a_check_does_not_bring_back_what_began_to_wait_for_an_approval() {
        let store = store();
        let found = QueueCheck {
            jobs: vec![job(7, 3, JobState::Queued)],
            ..QueueCheck::default()
        };
        // It read the job, and then the event arrived.
        ready(store.unqueue_job(1, 7, at(6))).unwrap();
        ready(store.checked_queue(1, &found, at(5))).unwrap();
        assert_eq!(counts(&store), (0, 0));
        assert_eq!(ready(store.due_queues(at(7))).unwrap().len(), 1);
        // The next one is newer.
        ready(store.checked_queue(1, &found, at(7))).unwrap();
        assert_eq!(counts(&store), (1, 0));
        assert!(ready(store.due_queues(at(8))).unwrap().is_empty());
        // So is any event.
        ready(store.unqueue_job(1, 7, at(9))).unwrap();
        ready(store.queue_job(1, job(7, 3, JobState::Queued), at(9))).unwrap();
        assert_eq!(counts(&store), (1, 0));
    }

    #[test]
    fn a_late_wait_for_approval_is_checked_soon() {
        let store = store();
        ready(store.checked_queue(1, &QueueCheck::default(), at(0))).unwrap();
        for (id, state) in [(7, JobState::Running), (8, JobState::Queued)] {
            ready(store.queue_job(1, job(id, 3, state), at(1))).unwrap();
        }
        assert!(ready(store.due_queues(at(2))).unwrap().is_empty());
        for id in [7, 8] {
            ready(store.unqueue_job(1, id, at(2))).unwrap();
        }
        assert_eq!(counts(&store), (0, 1));
        assert_eq!(ready(store.due_queues(at(2))).unwrap().len(), 1);
    }

    #[test]
    fn an_overdue_repository_has_its_turn_among_busy_ones() {
        let store = store();
        ready(store.checked_queue(1, &QueueCheck::default(), at(0))).unwrap();
        ready(store.queue_job(2, job(7, 3, JobState::Queued), at(0))).unwrap();
        let first = |second| {
            ready(store.checked_queue(2, &QueueCheck::default(), at(second - 300))).unwrap();
            ready(store.due_queues(at(second)))
                .unwrap()
                .remove(0)
                .repository
        };
        assert_eq!(first(3700), 2);
        assert_eq!(first(4000), 1);
    }

    #[test]
    fn a_lost_end_is_saved_by_the_check() {
        let store = store();
        ready(store.queue_job(1, job(7, 3, JobState::Queued), at(1))).unwrap();
        let ended = |job| EndedJob {
            job,
            finished: at(2).as_second(),
            sample: json!({"job": job}).to_string(),
        };
        // All events of job 8 are late, and the rest of the run couldn't be read.
        let found = QueueCheck {
            ended: vec![ended(7), ended(8)],
            ..QueueCheck::default()
        };
        ready(store.checked_queue(1, &found, at(5))).unwrap();
        assert_eq!(counts(&store), (0, 0));
        let samples = ready(store.jobs(at(6))).unwrap();
        assert_eq!(samples["jobs"], json!([{"job": 8}, {"job": 7}]));
        for id in [7, 8] {
            ready(store.queue_job(1, job(id, 3, JobState::Queued), at(6))).unwrap();
        }
        assert_eq!(counts(&store), (0, 0));

        // The end of a long job keeps the repository among those that are checked.
        let week = 7 * 86400;
        let mut found = QueueCheck {
            ended: vec![ended(9)],
            ..QueueCheck::default()
        };
        found.ended[0].finished += week;
        ready(store.checked_queue(1, &found, at(week + 5))).unwrap();
        ready(store.forget_events(at(week + 86400))).unwrap();
        assert_eq!(ready(store.due_queues(at(week + 86400))).unwrap().len(), 1);
    }

    #[test]
    fn a_run_that_began_and_ended_during_a_check_is_not_held() {
        let store = store();
        ready(store.sample_job(1, 7, at(6), &json!({"run": 9}))).unwrap();
        let held = |run, attempt| HeldRun {
            run,
            attempt,
            workflow: None,
            branch: None,
            created: 1,
        };
        let found = QueueCheck {
            // The rerun of 9 isn't what ended.
            held: Some(vec![held(9, 1), held(9, 2), held(10, 1)]),
            ..QueueCheck::default()
        };
        ready(store.checked_queue(1, &found, at(5))).unwrap();
        let runs = || {
            let held = ready(store.queues(at(7))).unwrap().held;
            let runs = held
                .iter()
                .map(|run| run.url.rsplit('/').next().unwrap().to_string());
            runs.collect::<Vec<_>>()
        };
        assert_eq!(runs(), ["9", "10"]);
        // An event about the first attempt is late, and then the second one begins.
        ready(store.sample_job(1, 8, at(6), &json!({"run": 9, "attempt": 1}))).unwrap();
        assert_eq!(runs(), ["9", "10"]);
        ready(store.sample_job(1, 9, at(6), &json!({"run": 9, "attempt": 2}))).unwrap();
        assert_eq!(runs(), ["10"]);
    }

    #[test]
    fn a_job_hides_only_its_own_attempt_of_a_held_run() {
        let store = store();
        let held = |attempt| QueueCheck {
            held: Some(vec![HeldRun {
                run: 9,
                attempt,
                workflow: None,
                branch: None,
                created: 1,
            }]),
            ..QueueCheck::default()
        };
        ready(store.queue_job(1, job(7, 9, JobState::Running), at(4))).unwrap();
        let count = || ready(store.queues(at(7))).unwrap().held.len();
        ready(store.checked_queue(1, &held(1), at(5))).unwrap();
        assert_eq!(count(), 0);
        // The end of job 7 got lost, and the run was started again.
        ready(store.checked_queue(1, &held(2), at(6))).unwrap();
        assert_eq!(count(), 1);
    }

    #[test]
    fn a_job_that_checks_never_reach_is_a_doubt() {
        let store = store();
        ready(store.queue_job(1, job(7, 3, JobState::Queued), at(0))).unwrap();
        // The check had no requests left for its run.
        ready(store.checked_queue(1, &QueueCheck::default(), at(1300))).unwrap();
        assert_eq!(ready(store.queues(at(1100))).unwrap().behind, 0);
        assert_eq!(ready(store.queues(at(1301))).unwrap().behind, 1);
    }

    #[test]
    fn a_check_corrects_only_what_it_read_and_keeps_newer_events() {
        let store = store();
        let queue = |id, run, second| {
            ready(store.queue_job(1, job(id, run, JobState::Queued), at(second))).unwrap();
        };
        queue(1, 3, 1); // ended, without an event
        queue(2, 4, 1); // its run couldn't be read
        queue(3, 3, 9); // after the check began
        let found = QueueCheck {
            jobs: vec![job(4, 3, JobState::Running)],
            read: vec![3],
            held: Some(vec![]),
            ..QueueCheck::default()
        };
        ready(store.checked_queue(1, &found, at(5))).unwrap();
        assert_eq!(counts(&store), (2, 1));
        assert_eq!(ready(store.queued_runs(1)).unwrap(), [4, 3]);
    }

    #[test]
    fn what_was_not_checked_is_never_silent() {
        let store = store();
        // A new one has an hour, and one without jobs costs no requests.
        assert_eq!(ready(store.queues(at(4499))).unwrap().behind, 0);
        assert_eq!(ready(store.queues(at(4501))).unwrap().behind, 1);
        assert_eq!(ready(store.due_queues(at(0))).unwrap().len(), 1);
        let held = HeldRun {
            run: 9,
            attempt: 1,
            workflow: Some("deploy".into()),
            branch: None,
            created: 1,
        };
        let mut found = QueueCheck {
            held: Some(vec![held]),
            ..QueueCheck::default()
        };
        ready(store.checked_queue(1, &found, at(0))).unwrap();
        assert!(ready(store.due_queues(at(60))).unwrap().is_empty());
        assert_eq!(ready(store.due_queues(at(300))).unwrap().len(), 1);
        assert_eq!(ready(store.queues(at(60))).unwrap().behind, 0);
        assert_eq!(ready(store.queues(at(1260))).unwrap().behind, 1);

        // A failed check keeps what was known, and says why it may be old.
        found.held = None;
        found.error = Some("GitHub answered 500".into());
        ready(store.checked_queue(1, &found, at(300))).unwrap();
        let queues = ready(store.queues(at(301))).unwrap();
        assert_eq!((queues.held.len(), queues.problems.len()), (1, 1));
        // The run has a job now, so it isn't held anymore.
        ready(store.queue_job(1, job(7, 9, JobState::Queued), at(302))).unwrap();
        assert!(ready(store.queues(at(303))).unwrap().held.is_empty());
        ready(store.sample_job(1, 7, at(304), &json!({"run": 9}))).unwrap();
        assert!(ready(store.queues(at(305))).unwrap().held.is_empty());
    }

    #[test]
    fn a_repository_without_jobs_for_a_week_is_not_checked_anymore() {
        let store = store();
        let day = 86400;
        ready(store.sample_job(1, 7, at(0), &json!({}))).unwrap();
        ready(store.forget_events(at(6 * day))).unwrap();
        assert_eq!(ready(store.due_queues(at(6 * day))).unwrap().len(), 1);
        ready(store.forget_events(at(8 * day))).unwrap();
        assert!(ready(store.due_queues(at(8 * day))).unwrap().is_empty());

        // An event can be faster than the list of the app's repositories.
        let now = at(8 * day);
        ready(store.queue_job(3, job(9, 4, JobState::Queued), now)).unwrap();
        ready(store.forget_events(now)).unwrap();
        ready(store.catalog(&[("example/new".into(), 3)], now)).unwrap();
        assert_eq!(ready(store.due_queues(now)).unwrap().len(), 1);
    }

    #[test]
    fn a_truncated_list_calls_no_runner_idle() {
        let store = store();
        let sample = json!({"profile": ["small"], "created": at(0).as_second(), "assigned": false});
        ready(store.sample_job(1, 1, at(1), &sample)).unwrap();
        ready(store.refresh_queue_charts(at(2))).unwrap();
        assert_eq!(ready(store.queues(at(2))).unwrap().idle.len(), 1);
        let found = QueueCheck {
            jobs: (0..=MOST_JOBS as u64)
                .map(|id| job(id + 10, 3, JobState::Queued))
                .collect(),
            ..QueueCheck::default()
        };
        ready(store.checked_queue(1, &found, at(2))).unwrap();
        let queues = ready(store.queues(at(3))).unwrap();
        assert!(queues.truncated && queues.idle.is_empty());
    }

    #[test]
    fn what_is_usual_needs_enough_jobs() {
        let store = store();
        for id in 0..5 {
            let sample = json!({"profile": ["large", "self-hosted"], "queue": id * 10});
            ready(store.sample_job(1, id, at(0), &sample)).unwrap();
        }
        let sample = json!({"profile": ["small"], "queue": 1});
        ready(store.sample_job(1, 9, at(0), &sample)).unwrap();
        // Five more were held for hours, and nobody knows until when.
        for id in 20..25 {
            ready(store.unqueue_job(1, id, at(0))).unwrap();
            let sample = json!({"job": id, "profile": ["large"], "start": 9000, "queue": 9000});
            ready(store.sample_job(1, id, at(0), &sample)).unwrap();
        }
        ready(store.refresh_usual_waits(at(1))).unwrap();
        for (id, label) in [(11, "large"), (12, "small")] {
            let mut job = job(id, 3, JobState::Queued);
            job.details.labels = vec![label.into()];
            ready(store.queue_job(1, job, at(2))).unwrap();
        }
        let runners = ready(store.queues(at(3))).unwrap().runners;
        let usual: Vec<_> = runners.iter().map(|r| (&*r.runner, r.usual)).collect();
        assert_eq!(usual, [("large", Some(20)), ("small", None)]);
    }
}
