//! How the CI queues changed: the last day in half hours, and the waits of the last seven days.
use crate::queues::{JobDetails, JobState, runner};
use crate::{Store, database::sql, parse};
use jdx_err::Result;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// In seconds.
const STEP: i64 = 1800;
const STEPS: usize = 48;
const DAY: i64 = 86400;
const DAYS: usize = 7;
/// Charts that end longer ago aren't shown.
const LATEST: i64 = 3 * STEP;
const MOST_SAMPLES: usize = 20_000;
/// A label that is new in each run makes a new kind of runner each time, and D1 takes at most 2 MB.
const MOST_CHARTS: usize = 100;

/// For one kind of runner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chart {
    /// When the first half hour begins, in seconds.
    pub from: i64,
    pub step: i64,
    /// How many jobs waited, on average in each half hour. `None` before guichet knew of jobs.
    pub waiting: Vec<Option<f64>>,
    pub running: Vec<Option<f64>>,
    /// The last one is the last 24 hours. `None` if no job got a runner.
    pub days: Vec<Option<DayOfWaits>>,
}

/// How long the jobs that ended in 24 hours had waited, in seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DayOfWaits {
    pub jobs: i64,
    pub median: i64,
    /// One job in 20 waited at least about as long.
    pub slow: i64,
}

/// A job waits until it starts or ends, and then runs until it ends.
struct Job {
    created: i64,
    started: Option<i64>,
    ended: i64,
}

/// For how much of each step something lasted, on average.
fn averages(spans: impl Iterator<Item = (i64, i64)>, from: i64, since: i64) -> Vec<Option<f64>> {
    let mut seconds = [0; STEPS];
    for (begin, end) in spans {
        for (i, total) in seconds.iter_mut().enumerate() {
            let at = from + STEP * i as i64;
            *total += (end.min(at + STEP) - begin.max(at)).max(0);
        }
    }
    let average = |(i, total): (usize, i64)| {
        let is_known = from + STEP * i as i64 >= since;
        is_known.then(|| (total as f64 * 10.0 / STEP as f64).round() / 10.0)
    };
    seconds.into_iter().enumerate().map(average).collect()
}

/// From how many jobs waited how long.
fn day(mut waits: Vec<(i64, i64)>) -> Option<DayOfWaits> {
    waits.sort_unstable();
    let jobs: i64 = waits.iter().map(|(_, jobs)| jobs).sum();
    let nth = |n: i64| {
        let mut passed = 0;
        let mut waits = waits.iter();
        waits.find_map(|(wait, jobs)| {
            passed += jobs;
            (passed > n).then_some(*wait)
        })
    };
    Some(DayOfWaits {
        jobs,
        median: nth((jobs - 1) / 2)?,
        slow: nth((95 * jobs - 1) / 100)?,
    })
}

fn labels(profile: &str) -> Vec<String> {
    serde_json::from_str(profile).unwrap_or_default()
}

impl Store {
    /// Work out the charts again if another half hour is over.
    pub async fn refresh_queue_charts(&self, now: Timestamp) -> Result<()> {
        self.chart_queues(now, MOST_SAMPLES).await
    }

    /// From at most so many jobs of the last day.
    async fn chart_queues(&self, now: Timestamp, most: usize) -> Result<()> {
        #[derive(Deserialize)]
        struct Ended {
            profile: String,
            created: i64,
            start: Option<i64>,
            finished: i64,
            assigned: i64,
        }
        #[derive(Deserialize)]
        struct Live {
            details: String,
            state: u8,
            created: i64,
            started: Option<i64>,
        }
        #[derive(Deserialize)]
        struct Waited {
            age: usize,
            profile: String,
            /// `None` for those that never got a runner, and if nobody knows.
            wait: Option<i64>,
            jobs: i64,
        }
        #[derive(Deserialize)]
        struct First {
            finished: Option<i64>,
        }
        let now = now.as_second();
        let end = now - now.rem_euclid(STEP);
        let from = end - STEP * STEPS as i64;
        let made = sql!("SELECT 1 FROM queue_charts WHERE made>=?1", end);
        if !self.db.batch(&[made]).await?[0].is_empty() {
            return Ok(());
        }
        let results = self
            .db
            .batch(&[
                sql!(
                    "SELECT sample->>'profile' AS profile,sample->>'start' AS start,finished,
                       iif(h.job IS NULL,sample->>'created',min(
                         coalesce(h.queued,sample->>'start',finished),
                         coalesce(sample->>'start',finished))) AS created,
                       sample->>'assigned' AS assigned
                     FROM job_samples s LEFT JOIN held_jobs h
                       ON h.repository=s.repository AND h.job=s.job
                     WHERE finished>=?1 ORDER BY finished DESC LIMIT ?2",
                    from,
                    most
                ),
                sql!(
                    "SELECT details,state,started,iif(h.job IS NULL,created,
                         coalesce(h.queued,started,created)) AS created
                     FROM queued_jobs q LEFT JOIN held_jobs h
                       ON h.repository=q.repository AND h.job=q.job
                     WHERE state>0 AND q.repository IN (SELECT github_id FROM feed_repositories)"
                ),
                sql!(
                    "SELECT (?1-finished)/?2 AS age,sample->>'profile' AS profile,
                       iif(h.job IS NULL,sample->>'queue',
                         iif(h.queued<=sample->>'start',sample->>'start'-h.queued,NULL)) AS wait,
                       count(*) AS jobs
                     FROM job_samples s LEFT JOIN held_jobs h
                       ON h.repository=s.repository AND h.job=s.job
                     WHERE finished>?1-?2*?3
                     GROUP BY 1,2,3",
                    now,
                    DAY,
                    DAYS
                ),
                sql!("SELECT min(finished) AS finished FROM job_samples"),
            ])
            .await?;
        // Nothing is known of the time before the first event, so that isn't zero.
        let mut since = match results[3].first() {
            Some(row) => parse::<First>(row)?.finished,
            None => None,
        };
        // They are in order, so what is left out ended before the last one.
        if results[0].len() == most
            && let Some(oldest) = results[0].last()
        {
            since = since.max(Some(parse::<Ended>(oldest)?.finished));
        }
        let mut jobs = BTreeMap::<String, Vec<Job>>::new();
        for row in &results[0] {
            let job: Ended = parse(row)?;
            // GitHub gave no usable start, so nobody knows how long it waited.
            if job.assigned != 0 && job.start.is_none() {
                continue;
            }
            jobs.entry(runner(&labels(&job.profile)))
                .or_default()
                .push(Job {
                    created: job.created,
                    started: job.start,
                    ended: job.finished,
                });
        }
        let mut live = BTreeMap::<String, i64>::new();
        for row in &results[1] {
            let job: Live = parse(row)?;
            let details: JobDetails = serde_json::from_str(&job.details)?;
            let runs = job.state == JobState::Running as u8;
            let name = runner(&details.labels);
            *live.entry(name.clone()).or_default() += 1;
            jobs.entry(name).or_default().push(Job {
                created: job.created,
                started: runs.then(|| job.started.unwrap_or(job.created)),
                ended: end,
            });
        }
        let mut ended = BTreeMap::<String, i64>::new();
        let mut waits = BTreeMap::<String, Vec<Vec<(i64, i64)>>>::new();
        for row in &results[2] {
            let waited: Waited = parse(row)?;
            let name = runner(&labels(&waited.profile));
            *ended.entry(name.clone()).or_default() += waited.jobs;
            let days = waits.entry(name).or_insert_with(|| vec![Vec::new(); DAYS]);
            if let Some(wait) = waited.wait {
                days[DAYS - 1 - waited.age.min(DAYS - 1)].push((wait, waited.jobs));
            }
        }
        for name in waits.keys() {
            jobs.entry(name.clone()).or_default();
        }
        let mut busiest: Vec<_> = jobs
            .keys()
            .map(|name| {
                (
                    ended.get(name).unwrap_or(&0) + live.get(name).unwrap_or(&0),
                    name,
                )
            })
            .collect();
        busiest.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
        let uncharted: BTreeSet<_> = busiest
            .into_iter()
            .skip(MOST_CHARTS)
            .map(|(_, name)| name.clone())
            .collect();
        let charts: BTreeMap<_, _> = jobs
            .into_iter()
            .filter(|(name, _)| !uncharted.contains(name))
            .map(|(name, jobs)| {
                // If none has ended yet, only those that still wait or run tell something, and
                // only about their own runner.
                let since = since
                    .or_else(|| jobs.iter().map(|job| job.created).min())
                    .unwrap_or(end);
                let waiting = jobs
                    .iter()
                    .map(|job| (job.created, job.started.unwrap_or(job.ended)));
                let running = jobs
                    .iter()
                    .filter_map(|job| Some((job.started?, job.ended)));
                let days = waits.remove(&name);
                let chart = Chart {
                    from,
                    step: STEP,
                    waiting: averages(waiting, from, since),
                    running: averages(running, from, since),
                    days: days
                        .unwrap_or_else(|| vec![Vec::new(); DAYS])
                        .into_iter()
                        .map(day)
                        .collect(),
                };
                (name, chart)
            })
            .collect();
        self.db
            .batch(&[sql!(
                "INSERT INTO queue_charts(singleton,made,charts,uncharted) VALUES(1,?1,?2,?3)
                 ON CONFLICT(singleton) DO UPDATE SET made=excluded.made,charts=excluded.charts,
                   uncharted=excluded.uncharted",
                now,
                serde_json::to_string(&charts)?,
                uncharted.len()
            )])
            .await?;
        Ok(())
    }

    /// One for each kind of runner that had a job in the last week, and how many more had one.
    pub(crate) async fn queue_charts(
        &self,
        now: Timestamp,
    ) -> Result<(BTreeMap<String, Chart>, usize)> {
        #[derive(Deserialize)]
        struct Saved {
            charts: String,
            uncharted: usize,
        }
        let rows = self
            .db
            .batch(&[sql!(
                "SELECT charts,uncharted FROM queue_charts WHERE made>?1",
                now.as_second() - LATEST
            )])
            .await?
            .remove(0);
        match rows.first() {
            Some(row) => {
                let saved: Saved = parse(row)?;
                Ok((serde_json::from_str(&saved.charts)?, saved.uncharted))
            }
            None => Ok((BTreeMap::new(), 0)),
        }
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::{queues::LiveJob, ready};
    use serde_json::json;

    /// It is the start of a half hour.
    const NOW: i64 = 1_800_000_000;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(NOW + second).unwrap()
    }

    /// A job that ended, with times relative to now.
    fn sample(store: &Store, id: u64, label: &str, created: i64, start: Option<i64>, end: i64) {
        let sample = json!({"profile": [label], "created": NOW + created, "assigned": start.is_some(),
            "start": start.map(|start| NOW + start), "queue": start.map(|start| start - created)});
        ready(store.sample_job(1, id, at(end), &sample)).unwrap();
    }

    fn live(job: u64, state: JobState, created: i64) -> LiveJob {
        LiveJob {
            job,
            run: 2,
            attempt: None,
            state,
            created: at(created),
            started: None,
            details: JobDetails {
                labels: vec!["large".into()],
                ..JobDetails::default()
            },
        }
    }

    #[test]
    fn the_time_before_an_approval_is_not_a_wait_for_a_runner() {
        let store = Store::in_memory().unwrap();
        ready(store.catalog(&[("example/widget".into(), 1)], at(0))).unwrap();
        sample(&store, 1, "small", -80000, Some(-80000), -79900);
        // All were created ten hours ago. The first one was approved an hour ago.
        ready(store.unqueue_job(1, 2, at(-36000))).unwrap();
        ready(store.queue_job(1, live(2, JobState::Queued, -36000), at(-3600))).unwrap();
        let since = || ready(store.queues(at(0))).unwrap().runners[0].waiting[0].since;
        assert_eq!(since(), NOW - 3600);
        sample(&store, 2, "large", -36000, Some(-1800), -900);
        // Nobody knows when this one was, and the last one never was.
        ready(store.unqueue_job(1, 3, at(-36000))).unwrap();
        sample(&store, 3, "large", -36000, Some(-1800), -900);
        ready(store.unqueue_job(1, 4, at(-36000))).unwrap();
        sample(&store, 4, "large", -36000, None, -900);
        // Another run held this one until half an hour ago, and it still waits.
        ready(store.queue_job(1, live(5, JobState::Held, -36000), at(-36000))).unwrap();
        ready(store.queue_job(1, live(5, JobState::Queued, -36000), at(-1800))).unwrap();
        ready(store.refresh_queue_charts(at(0))).unwrap();
        let chart = ready(store.queue_charts(at(0)))
            .unwrap()
            .0
            .remove("large")
            .unwrap();
        assert_eq!(chart.waiting[45..], [Some(0.0), Some(1.0), Some(1.0)]);
        assert!(
            chart.waiting[28..46]
                .iter()
                .all(|count| *count == Some(0.0))
        );
        let today = DayOfWaits {
            jobs: 1,
            median: 1800,
            slow: 1800,
        };
        assert_eq!(chart.days[6], Some(today));
    }

    #[test]
    fn a_late_hold_does_not_erase_a_known_wait() {
        let store = Store::in_memory().unwrap();
        let waits = |job| ready(store.unqueue_job(1, job, at(-50))).unwrap();
        for id in [1, 2] {
            ready(store.unqueue_job(1, id, at(-900))).unwrap();
            ready(store.queue_job(1, live(id, JobState::Queued, -900), at(-300))).unwrap();
            ready(store.queue_job(1, live(id, JobState::Running, -900), at(-200))).unwrap();
        }
        // The event of one comes while it runs, and that of the other after its end.
        waits(1);
        for id in [1, 2] {
            sample(&store, id, "large", -900, Some(-200), -100);
        }
        waits(2);
        // This one was never held.
        sample(&store, 3, "large", -300, Some(-200), -100);
        ready(store.queue_job(1, live(3, JobState::Held, -300), at(-50))).unwrap();
        ready(store.refresh_queue_charts(at(0))).unwrap();
        let today = DayOfWaits {
            jobs: 3,
            median: 100,
            slow: 100,
        };
        let charts = ready(store.queue_charts(at(0))).unwrap().0;
        assert_eq!(charts["large"].days[6], Some(today));
    }

    #[test]
    fn a_job_that_waits_is_charted_before_any_has_ended() {
        let store = Store::in_memory().unwrap();
        ready(store.catalog(&[("example/widget".into(), 1)], at(0))).unwrap();
        ready(store.queue_job(1, live(1, JobState::Queued, -5400), at(-5400))).unwrap();
        ready(store.refresh_queue_charts(at(0))).unwrap();
        let chart = &ready(store.queue_charts(at(0))).unwrap().0["large"];
        assert_eq!(chart.waiting[44..], [None, Some(1.0), Some(1.0), Some(1.0)]);
    }

    #[test]
    fn a_chart_has_what_ended_and_what_still_waits() {
        let store = Store::in_memory().unwrap();
        ready(store.catalog(&[("example/widget".into(), 1)], at(0))).unwrap();
        // Ten hours ago, the first that guichet knows of.
        sample(&store, 1, "small", -36000, Some(-36000), -35900);
        // It waited for one half hour and ran for half of the next.
        sample(&store, 2, "large;cache=a", -3600, Some(-1800), -900);
        // Someone cancelled it before it got a runner.
        sample(&store, 3, "large", -1800, None, -900);
        ready(store.queue_job(1, live(4, JobState::Queued, -2700), at(-2700))).unwrap();
        ready(store.refresh_queue_charts(at(60))).unwrap();
        let charts = ready(store.queue_charts(at(60))).unwrap().0;
        let large = &charts["large"];
        assert_eq!(large.from, NOW - DAY);
        assert_eq!(large.waiting[45..], [Some(0.0), Some(1.5), Some(1.5)]);
        assert_eq!(large.running[45..], [Some(0.0), Some(0.0), Some(0.5)]);
        // It isn't known until the half hour after the first job.
        assert_eq!(large.waiting[28..30], [None, Some(0.0)]);
        let queues = ready(store.queues(at(60))).unwrap();
        assert_eq!(queues.runners[0].chart.as_ref(), Some(large));
        assert_eq!(queues.idle[0].runner, "small");

        // The next half hour isn't over, and then it is.
        sample(&store, 5, "late", 0, Some(0), 100);
        ready(store.refresh_queue_charts(at(1799))).unwrap();
        assert!(
            !ready(store.queue_charts(at(1799)))
                .unwrap()
                .0
                .contains_key("late")
        );
        ready(store.refresh_queue_charts(at(1800))).unwrap();
        assert!(
            ready(store.queue_charts(at(1800)))
                .unwrap()
                .0
                .contains_key("late")
        );
        assert!(ready(store.queue_charts(at(9000))).unwrap().0.is_empty());
    }

    #[test]
    fn a_limit_hides_only_the_time_before_the_oldest_job() {
        let store = Store::in_memory().unwrap();
        for (id, hours) in [(1, 20), (2, 10), (3, 1)] {
            let end = -hours * 3600;
            sample(&store, id, "large", end - 100, Some(end - 100), end);
        }
        ready(store.chart_queues(at(0), 2)).unwrap();
        let chart = ready(store.queue_charts(at(0)))
            .unwrap()
            .0
            .remove("large")
            .unwrap();
        // Ten hours are 20 half hours.
        let known = chart.waiting.iter().position(Option::is_some);
        assert_eq!(known, Some(STEPS - 20));
    }

    #[test]
    fn only_the_busiest_runners_have_charts() {
        let store = Store::in_memory().unwrap();
        for id in 0..MOST_CHARTS as u64 + 5 {
            sample(&store, id, &format!("run-{id}"), -200, Some(-150), -100);
        }
        for id in [1000, 1001] {
            sample(&store, id, "zeta", -200, Some(-150), -100);
        }
        ready(store.refresh_queue_charts(at(0))).unwrap();
        let (charts, uncharted) = ready(store.queue_charts(at(0))).unwrap();
        assert_eq!((charts.len(), uncharted), (MOST_CHARTS, 6));
        assert!(charts.contains_key("zeta"));
        assert_eq!(ready(store.queues(at(0))).unwrap().uncharted, 6);
    }

    #[test]
    fn a_runner_that_never_took_a_job_has_a_chart_too() {
        let store = Store::in_memory().unwrap();
        sample(&store, 1, "gone", -3 * DAY - 100, None, -3 * DAY);
        ready(store.refresh_queue_charts(at(0))).unwrap();
        let charts = ready(store.queue_charts(at(0))).unwrap().0;
        assert_eq!(charts["gone"].days, [const { None }; DAYS]);
    }

    #[test]
    fn each_day_has_its_own_waits() {
        let store = Store::in_memory().unwrap();
        for id in 0..20 {
            let wait = if id == 0 { 900 } else { 10 };
            sample(&store, id, "large", -wait - 50, Some(-50), -40);
        }
        sample(
            &store,
            50,
            "large",
            -2 * DAY - 70,
            Some(-2 * DAY - 40),
            -2 * DAY - 30,
        );
        ready(store.refresh_queue_charts(at(0))).unwrap();
        let charts = ready(store.queue_charts(at(0))).unwrap().0;
        let days = &charts["large"].days;
        let of = |jobs, median, slow| Some(DayOfWaits { jobs, median, slow });
        assert_eq!(days[6], of(20, 10, 10));
        assert_eq!(days[4], of(1, 30, 30));
        assert_eq!(days[5], None);
        assert_eq!(days.len(), DAYS);
        assert_eq!(day(vec![(900, 2), (10, 18)]), of(20, 10, 900));
    }
}
