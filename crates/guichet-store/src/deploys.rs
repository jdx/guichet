//! Deployments that wait for the user, for each repository.

use crate::database::sql;
use crate::{Statement, Store, parse};
use guichet_core::{Deployment, Deployments};
use jdx_err::Result;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

const FORGOTTEN: SignedDuration = SignedDuration::from_hours(7 * 24);
/// So often is it noted that a repository is still in use.
const NOTED: SignedDuration = SignedDuration::from_hours(24);
/// GitHub may not show a change yet when it sends the event.
const SETTLES: SignedDuration = SignedDuration::from_secs(10);
/// Looks can be late by this much.
const BEHIND: SignedDuration = SignedDuration::from_mins(15);

/// A repository to look at.
#[derive(Debug, Clone)]
pub struct DueDeploys {
    pub repo_id: Option<i64>,
    pub repo: String,
    due_at: i64,
    wake: i64,
    /// A recent environment event or a previous wait warrants checking parallel jobs.
    pub check_active: bool,
    /// What waited at the last look.
    pub waiting: Vec<Deployment>,
}

/// For the page.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Deploys {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site_error: Option<String>,
    /// What the user can approve, the oldest first.
    pub waiting: Vec<Deployment>,
    /// So many wait for something or someone else.
    pub others: usize,
    /// Where guichet couldn't read everything, and why.
    pub failed: Vec<Unread>,
    /// So many repositories should have been looked at by now.
    pub behind: usize,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Unread {
    pub repo: String,
    pub why: String,
}

// Installation membership is explicit monitoring. An authored pull on its own
// only warrants looking at that pull. Both tables use the column name repo.
macro_rules! monitored {
    () => {
        "(lower(substr(repo, 1, instr(repo, '/') - 1)) = (SELECT lower(me) FROM app_login)
          OR lower(repo) IN (SELECT repo FROM feed_repositories))"
    };
}
pub(crate) fn seen(now: Timestamp) -> Statement {
    sql!(
        concat!(
            "INSERT INTO deploys (repo, seen_at, due_at)
         SELECT DISTINCT repo, ?1, ?1 FROM pulls WHERE ",
            monitored!(),
            " ON CONFLICT (repo) DO UPDATE SET seen_at = excluded.seen_at WHERE seen_at < ?2"
        ),
        now.as_second(),
        (now - NOTED).as_second(),
    )
}

/// Keep known approvals beyond GitHub's 35-day workflow lifetime, even
/// through failed reads. A deleted repository must eventually expire too.
/// https://docs.github.com/en/actions/reference/limits
pub(crate) fn forget(now: Timestamp) -> Statement {
    sql!(
        "DELETE FROM deploys WHERE seen_at < CASE
           WHEN waiting IS NOT NULL THEN ?3 WHEN error IS NULL THEN ?1 ELSE ?2 END",
        (now - FORGOTTEN).as_second(),
        (now - FORGOTTEN * 2).as_second(),
        (now - FORGOTTEN * 6).as_second(),
    )
}

/// What waited, from the database. One from another version of guichet may be unreadable. The
/// next look replaces it.
fn waiting(text: Option<&str>) -> Option<Vec<Deployment>> {
    text.map_or(Some(Vec::new()), |text| serde_json::from_str(text).ok())
}

impl Store {
    /// GitHub says that a job there has begun to wait, or doesn't wait anymore. A look that is
    /// going on now may have missed that, so there is another one in any case.
    pub async fn deploy_changed(&self, repo: &str, now: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                "INSERT INTO deploys (repo, seen_at, due_at, check_active) VALUES (?1, ?2, ?3, 2)
                 ON CONFLICT (repo) DO UPDATE SET seen_at = excluded.seen_at,
                   due_at = excluded.due_at, check_active = max(2, deploys.check_active + 1)",
                repo,
                now.as_second(),
                (now + SETTLES).as_second(),
            )])
            .await?;
        Ok(())
    }

    /// Reserve a unique sequence before requesting the site, even for checks
    /// starting in the same millisecond.
    pub async fn begin_site_check(&self) -> Result<i64> {
        #[derive(Deserialize)]
        struct Check {
            site_check: i64,
        }
        let results = self
            .db
            .batch(&[sql!(
                "UPDATE app_login SET site_check = site_check + 1 RETURNING site_check"
            )])
            .await?;
        Ok(crate::one::<Check>(&results[0])?.site_check)
    }

    /// A site can see a gate before the check event arrives. Only wake repositories
    /// already known to be public from the installation catalog.
    /// Take the due rows in the same batch as the site signal. A check with
    /// an older response must never pick up the newer check's wake counter.
    pub async fn release_waiting(
        &self,
        releases: &[(&str, &str)],
        error: Option<&str>,
        check: i64,
        now: Timestamp,
        most: usize,
    ) -> Result<Vec<DueDeploys>> {
        let mut batch = vec![sql!(
            "UPDATE app_login SET site_error = ?1 WHERE site_check = ?2 AND site_error IS NOT ?1",
            error,
            check
        )];
        if !releases.is_empty() {
            let mut repos = std::collections::BTreeMap::new();
            for &(repo, url) in releases {
                repos
                    .entry(repo.to_ascii_lowercase())
                    .or_insert_with(std::collections::BTreeSet::new)
                    .insert(url);
            }
            batch.push(sql!(
                    "INSERT INTO deploys (repo, seen_at, due_at, repo_id, check_active, site_signal)
                 SELECT f.repo, ?2, ?2, f.github_id, 2, r.value
                 FROM json_each(?1) r JOIN feed_repositories f ON f.repo = r.key
                 WHERE (SELECT site_check FROM app_login) = ?3 ON CONFLICT (repo) DO UPDATE SET
                   due_at = min(deploys.due_at, excluded.due_at),
                   seen_at = max(deploys.seen_at, excluded.seen_at),
                   site_signal = excluded.site_signal,
                   check_active = max(2, deploys.check_active + (deploys.site_signal IS NOT excluded.site_signal))",
                    serde_json::to_string(&repos)?,
                    now.as_second(),
                    check,
                ));
        }
        self.due_with(batch, Some(check), now, most).await
    }

    /// The repositories to look at now, at most `most`.
    pub async fn due_deploys(&self, now: Timestamp, most: usize) -> Result<Vec<DueDeploys>> {
        self.due_with(Vec::new(), None, now, most).await
    }

    async fn due_with(
        &self,
        mut batch: Vec<Statement>,
        check: Option<i64>,
        now: Timestamp,
        most: usize,
    ) -> Result<Vec<DueDeploys>> {
        #[derive(Deserialize)]
        struct DueRow {
            repo_id: Option<i64>,
            repo: String,
            due_at: i64,
            check_active: i64,
            others: usize,
            waiting: Option<String>,
        }
        // Old Workers seeded every pull with check_active = 1. A new
        // environment event reserves 2 or higher until nothing waits.
        // NULL login makes NOT monitored unknown, so startup loses nothing.
        // During rollout an older Worker can still read a new event and
        // write 1 on a partial result. Leave time for its five-minute retry.
        batch.push(sql!(
            concat!(
                "DELETE FROM deploys WHERE waiting IS NULL AND site_signal IS NULL
             AND (check_active = 0 OR (check_active = 1 AND (seen_at < ?1 OR (others > 0 AND error IS NULL)))) AND NOT ",
                monitored!()
            ),
            (now - SignedDuration::from_mins(10)).as_second()
        ));
        let index = batch.len();
        batch.push(sql!(
                "SELECT repo_id, repo, due_at, check_active, others, waiting FROM deploys WHERE due_at <= ?1
                 AND (?3 IS NULL OR (SELECT site_check FROM app_login) = ?3)
                 ORDER BY due_at, repo LIMIT ?2",
                now.as_second(),
                most as i64,
                check,
            ));
        let results = self.db.batch(&batch).await?;
        let due = |row| -> Result<DueDeploys> {
            let row: DueRow = parse(row)?;
            Ok(DueDeploys {
                repo_id: row.repo_id,
                repo: row.repo,
                due_at: row.due_at,
                wake: row.check_active,
                check_active: row.waiting.is_some() || row.others > 0 || row.check_active != 0,
                waiting: waiting(row.waiting.as_deref()).unwrap_or_default(),
            })
        };
        results[index].iter().map(due).collect()
    }

    /// Save what a look found, and when to look again. If GitHub has said meanwhile that something
    /// changed, or another look was faster, this one is out of date, and nothing is saved.
    pub async fn looked_at_deploys(
        &self,
        at: &DueDeploys,
        repo_id: Option<i64>,
        found: &Deployments,
        now: Timestamp,
        again: Timestamp,
    ) -> Result<()> {
        let waiting = match found.waiting.as_slice() {
            [] => None,
            some => Some(serde_json::to_string(some)?),
        };
        self.db
            .batch(&[sql!(
                concat!("UPDATE deploys SET site_signal = iif(?4 IS NULL, NULL, site_signal), check_active =
                   iif(?4 IS NOT NULL OR ?2 IS NOT NULL OR ?3 > 0, max(1, check_active), 0),
                   repo_id = ?8, waiting = ?2, others = ?3, error = ?4, due_at = ?6,
                   -- Other waiters are always fresh. A partial result may
                   -- carry the previous approval list forward unchanged.
                   -- A timer alone cannot extend a legacy external pull's grace.
                   seen_at = iif((?3 > 0 AND (check_active >= 2 OR site_signal IS NOT NULL OR ",
                   monitored!(),
                   ")) OR (?2 IS NOT NULL AND (?4 IS NULL OR ?2 IS NOT waiting)),
                                 max(seen_at, ?7), seen_at)
                 WHERE repo = ?1 AND due_at = ?5 AND check_active = ?9"),
                at.repo,
                waiting,
                found.others as i64,
                found.error,
                at.due_at,
                again.as_second(),
                now.as_second(),
                repo_id,
                at.wake,
            )])
            .await?;
        Ok(())
    }

    /// Nothing could be read, so what waited before may still wait.
    pub async fn deploys_failed(
        &self,
        at: &DueDeploys,
        error: &str,
        again: Timestamp,
    ) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE deploys SET error = ?2, due_at = ?4 WHERE repo = ?1 AND due_at = ?3 AND check_active = ?5",
                at.repo,
                error,
                at.due_at,
                again.as_second(),
                at.wake,
            )])
            .await?;
        Ok(())
    }

    pub async fn deploys(&self, now: Timestamp) -> Result<Deploys> {
        #[derive(Deserialize)]
        struct DeployRow {
            repo: String,
            due_at: i64,
            waiting: Option<String>,
            others: usize,
            error: Option<String>,
        }
        let results = self
            .db
            .batch(&[
                sql!(
                    "SELECT repo, due_at, waiting, others, error FROM deploys
                 WHERE CASE WHEN repo_id IS NULL
                   THEN repo NOT IN (SELECT repo FROM archived_names)
                   ELSE repo_id NOT IN (SELECT repo_id FROM archived) END
                 ORDER BY repo"
                ),
                sql!("SELECT site_error FROM app_login"),
            ])
            .await?;
        let mut deploys = Deploys {
            site_error: results[1][0]["site_error"].as_str().map(String::from),
            ..Deploys::default()
        };
        for row in &results[0] {
            let row: DeployRow = parse(row)?;
            let found = waiting(row.waiting.as_deref());
            let unknown = found.is_none().then(|| "it has to be read again".into());
            if let Some(why) = row.error.or(unknown) {
                let repo = row.repo;
                deploys.failed.push(Unread { repo, why });
            }
            deploys.waiting.extend(found.unwrap_or_default());
            deploys.others += row.others;
            deploys.behind += usize::from(row.due_at < (now - BEHIND).as_second());
        }
        deploys.waiting.sort_by_key(|deployment| deployment.since);
        Ok(deploys)
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::{Found, ready};

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    fn deployment(run_id: u64, since: i64) -> Deployment {
        Deployment {
            repo: "example/widget".into(),
            workflow: "deploy".into(),
            environment: "live".into(),
            commit: "abc".into(),
            pull: None,
            since: at(since),
            url: String::new(),
            run: String::new(),
            run_id,
            note: None,
            started: None,
            release: None,
        }
    }

    fn due(store: &Store, second: i64) -> Vec<DueDeploys> {
        ready(store.due_deploys(at(second), 10)).unwrap()
    }

    #[test]
    fn an_older_worker_clearing_waits_cannot_disable_the_active_scan() {
        let store = Store::in_memory().unwrap();
        ready(store.db.batch(&[sql!(
            "INSERT INTO deploys (repo,seen_at,due_at) VALUES ('example/widget',1,1)"
        )]))
        .unwrap();
        let first = due(&store, 1).remove(0);
        assert!(first.check_active);
        let found = Deployments {
            waiting: vec![deployment(9, 1)],
            ..Deployments::default()
        };
        ready(store.looked_at_deploys(&first, None, &found, at(1), at(10))).unwrap();
        ready(
            store
                .db
                .batch(&[sql!("UPDATE deploys SET waiting=NULL, others=0")]),
        )
        .unwrap();
        assert!(due(&store, 10)[0].check_active);
    }

    #[test]
    fn a_site_signal_survives_cleanup_and_a_concurrent_lookup() {
        let store = Store::in_memory().unwrap();
        let repo = "example/widget";
        ready(store.update_catalog(&[(repo.into(), 7)], &[], &[], at(1))).unwrap();
        ready(store.deploy_changed(repo, at(1))).unwrap();
        let first = due(&store, 11).remove(0);
        ready(store.looked_at_deploys(&first, Some(7), &Deployments::default(), at(11), at(100)))
            .unwrap();
        let old = due(&store, 100).remove(0);
        assert!(!old.check_active);
        let now = at(100) + FORGOTTEN;
        let first_check = ready(store.begin_site_check()).unwrap();
        ready(store.release_waiting(
            &[(repo, "one"), ("example/unknown", "two")],
            None,
            first_check,
            now,
            10,
        ))
        .unwrap();
        ready(store.db.batch(&[forget(now)])).unwrap();
        ready(store.deploys_failed(&old, "late failure", now + SETTLES)).unwrap();
        ready(store.looked_at_deploys(&old, Some(7), &Deployments::default(), now, now + SETTLES))
            .unwrap();
        let pending = ready(store.due_deploys(now, 10)).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].repo, repo);
        assert!(pending[0].check_active);
        assert_eq!(pending[0].due_at, old.due_at);
        // A different release supersedes an already active look.
        let check = ready(store.begin_site_check()).unwrap();
        ready(store.release_waiting(&[(repo, "two")], None, check, now, 10)).unwrap();
        ready(store.deploys_failed(&pending[0], "late failure", now + SETTLES)).unwrap();
        let pending = ready(store.due_deploys(now, 10)).unwrap();
        // A delayed answer from the previous check cannot claim this newer wake.
        assert!(
            ready(store.release_waiting(&[(repo, "one")], None, first_check, now, 10))
                .unwrap()
                .is_empty()
        );
        // A second poll still sees the release. The active look can finish.
        let check = ready(store.begin_site_check()).unwrap();
        ready(store.release_waiting(&[(repo, "two")], None, check, now, 10)).unwrap();
        ready(store.looked_at_deploys(
            &pending[0],
            Some(7),
            &Deployments::default(),
            now,
            now + SETTLES,
        ))
        .unwrap();
        assert!(ready(store.due_deploys(now, 10)).unwrap().is_empty());
    }

    #[test]
    fn a_partial_site_check_retries_even_after_catalog_removal() {
        let store = Store::in_memory().unwrap();
        ready(store.save_me("me", at(0))).unwrap();
        let repo = "team/widget";
        ready(store.update_catalog(&[(repo.into(), 7)], &[], &[], at(1))).unwrap();
        let check = ready(store.begin_site_check()).unwrap();
        let due_site =
            ready(store.release_waiting(&[(repo, "release")], None, check, at(2), 10)).unwrap();
        ready(store.update_catalog(&[], &[], &[], at(3))).unwrap();
        let partial = Deployments {
            error: Some("active runs".into()),
            ..Default::default()
        };
        ready(store.looked_at_deploys(&due_site[0], Some(7), &partial, at(3), at(303))).unwrap();
        let retry = due(&store, 900);
        assert_eq!(retry.len(), 1);
        ready(store.looked_at_deploys(
            &retry[0],
            Some(7),
            &Deployments::default(),
            at(900),
            at(1000),
        ))
        .unwrap();
        assert!(due(&store, 1000).is_empty());
    }

    #[test]
    fn a_change_during_a_look_isnt_lost() {
        let store = Store::in_memory().unwrap();
        ready(store.deploy_changed("Example/Widget", at(100))).unwrap();
        assert!(due(&store, 109).is_empty());
        let look = due(&store, 110).remove(0);
        // Another way to write its name is the same repository.
        ready(store.deploy_changed("example/widget", at(111))).unwrap();
        let found = [deployment(2, 60), deployment(1, 50)];
        let save = |look: &DueDeploys, found: &[Deployment], others| {
            ready(store.looked_at_deploys(
                look,
                None,
                &Deployments {
                    waiting: found.to_vec(),
                    others,
                    ..Default::default()
                },
                at(121),
                at(900),
            ))
            .unwrap();
        };
        save(&look, &[deployment(3, 1)], 0);
        let next = due(&store, 121).remove(0);
        assert!(next.waiting.is_empty(), "it is from before the change");
        save(&next, &found, 1);
        // Another look at the same time was slower.
        save(&next, &[], 0);
        ready(store.deploys_failed(&next, "no", at(130))).unwrap();
        assert!(due(&store, 899).is_empty());

        let page = ready(store.deploys(at(900))).unwrap();
        let runs: Vec<_> = page.waiting.iter().map(|d| d.run_id).collect();
        assert_eq!((runs, page.others, page.behind), (vec![1, 2], 1, 0));
        assert_eq!(ready(store.deploys(at(1801))).unwrap().behind, 1);
    }

    #[test]
    fn a_failure_is_said_and_keeps_what_waited() {
        let store = Store::in_memory().unwrap();
        ready(store.deploy_changed("example/widget", at(0))).unwrap();
        let look = due(&store, 10).remove(0);
        ready(store.looked_at_deploys(
            &look,
            None,
            &Deployments {
                waiting: vec![deployment(1, 0)],
                ..Default::default()
            },
            at(10),
            at(20),
        ))
        .unwrap();
        let look = due(&store, 20).remove(0);
        ready(store.deploys_failed(&look, "no", at(30))).unwrap();
        let page = ready(store.deploys(at(20))).unwrap();
        assert_eq!((page.waiting.len(), &*page.failed[0].why), (1, "no"));
        let look = due(&store, 30).remove(0);
        ready(store.looked_at_deploys(&look, None, &Deployments::default(), at(30), at(40)))
            .unwrap();
        let page = ready(store.deploys(at(30))).unwrap();
        assert_eq!(page, Deploys::default());
    }

    #[test]
    fn external_pulls_only_schedule_their_own_checks() {
        let store = Store::in_memory().unwrap();
        ready(store.save_me("Me", at(0))).unwrap();
        ready(store.update_catalog(&[("team/widget".into(), 5)], &[], &[], at(1))).unwrap();
        let search = |list: &[(&str, u64)], now| {
            let pulls = list
                .iter()
                .map(|&(repo, number)| Found {
                    created_at: None,
                    repo: repo.into(),
                    number,
                    title: String::new(),
                    updated_at: at(1),
                })
                .collect::<Vec<_>>();
            ready(store.searched(&pulls, false, at(now), at(now))).unwrap();
        };
        let external = "else/widget";
        let first = (external, 1);
        let second = (external, 2);
        search(&[first, second, ("me/widget", 3), ("TEAM/widget", 4)], 100);
        let repos = due(&store, 100)
            .into_iter()
            .map(|r| r.repo)
            .collect::<Vec<_>>();
        assert_eq!(repos, ["me/widget", "TEAM/widget"]);
        let pulls = || ready(store.due_pulls(at(1000), 10)).unwrap();
        let failed = pulls().into_iter().find(|p| p.number == 2).unwrap();
        ready(store.pull_failed(&failed, "retry", at(800))).unwrap();
        search(&[second], 200);
        assert_eq!(pulls().len(), 1);
        search(&[], 300);
        assert!(pulls().is_empty());
        search(&[second], 400);
        assert_eq!(pulls()[0].number, 2);
        assert!(due(&store, 1000).iter().all(|r| r.repo != external));
    }

    #[test]
    fn an_old_worker_can_still_retry_a_recent_environment_event() {
        let store = Store::in_memory().unwrap();
        ready(store.save_me("me", at(0))).unwrap();
        ready(store.deploy_changed("else/widget", at(1))).unwrap();
        ready(store.db.batch(&[sql!(
            "UPDATE deploys SET check_active=1, error='partial', due_at=311"
        )]))
        .unwrap();
        let retry = due(&store, 311).remove(0);
        assert!(retry.check_active);
        let partial = Deployments {
            others: 1,
            error: Some("unread sibling".into()),
            ..Default::default()
        };
        ready(store.looked_at_deploys(&retry, None, &partial, at(311), at(611))).unwrap();
        assert!(due(&store, 650).is_empty());
    }

    #[test]
    fn a_partial_read_can_still_confirm_a_timer() {
        let store = Store::in_memory().unwrap();
        ready(store.save_me("me", at(0))).unwrap();
        ready(store.deploy_changed("else/widget", at(1))).unwrap();
        let partial = Deployments {
            others: 1,
            error: Some("unread sibling".into()),
            ..Default::default()
        };
        for day in [1, 10, 16] {
            let now = at(day * 86400);
            ready(store.db.batch(&[forget(now)])).unwrap();
            let look = due(&store, now.as_second()).remove(0);
            ready(store.looked_at_deploys(&look, None, &partial, now, now + SETTLES)).unwrap();
        }
        let page = ready(store.deploys(at(16 * 86400))).unwrap();
        assert_eq!((page.others, page.failed.len()), (1, 1));
    }

    #[test]
    fn a_timer_can_give_way_to_an_approval_that_eventually_expires() {
        let store = Store::in_memory().unwrap();
        ready(store.save_me("me", at(0))).unwrap();
        ready(store.deploy_changed("else/widget", at(1))).unwrap();
        let timer = Deployments {
            others: 1,
            ..Default::default()
        };
        ready(store.looked_at_deploys(&due(&store, 11)[0], None, &timer, at(11), at(611))).unwrap();
        let found = Deployments {
            waiting: vec![deployment(7, 10)],
            ..Default::default()
        };
        ready(store.looked_at_deploys(&due(&store, 650)[0], None, &found, at(650), at(700)))
            .unwrap();
        ready(store.deploys_failed(&due(&store, 700)[0], "gone", at(800))).unwrap();
        for (weeks, count) in [(5, 1), (7, 0)] {
            let now = at(700) + FORGOTTEN * weeks;
            ready(store.db.batch(&[forget(now)])).unwrap();
            assert_eq!(ready(store.deploys(now)).unwrap().waiting.len(), count);
        }
    }

    #[test]
    fn stale_external_errors_go_but_a_direct_approval_survives_failures() {
        let store = Store::in_memory().unwrap();
        ready(store.save_me("me", at(0))).unwrap();
        ready(store.db.batch(&[sql!(
            "INSERT INTO deploys(repo,seen_at,due_at,error) VALUES
             ('me-too/widget',-1000,1,'stale'), ('me/widget',1,9999999,'incomplete')"
        )]))
        .unwrap();
        assert!(due(&store, 2).is_empty());
        let shown = || ready(store.deploys(at(2))).unwrap();
        assert_eq!(shown().failed.len(), 1);
        assert_eq!(shown().failed[0].repo, "me/widget");
        ready(store.deploy_changed("me-too/widget", at(3))).unwrap();
        let look = due(&store, 13).remove(0);
        ready(store.deploys_failed(&look, "retry", at(14))).unwrap();
        let found = Deployments {
            waiting: vec![deployment(7, 10)],
            ..Default::default()
        };
        ready(store.looked_at_deploys(&due(&store, 14)[0], None, &found, at(14), at(15))).unwrap();
        ready(store.deploys_failed(&due(&store, 15)[0], "retry", at(16))).unwrap();
        ready(store.db.batch(&[forget(at(16) + FORGOTTEN * 3)])).unwrap();
        assert_eq!(shown().waiting.len(), 1);
        ready(store.looked_at_deploys(
            &due(&store, 16)[0],
            None,
            &Deployments::default(),
            at(16),
            at(17),
        ))
        .unwrap();
        assert!(due(&store, 17).is_empty());
        assert_eq!(shown(), Deploys::default());
    }

    #[test]
    fn repositories_come_from_the_search_and_go_after_a_week() {
        let store = Store::in_memory().unwrap();
        ready(store.save_me("Example", at(0))).unwrap();
        let search_some = |repos: &[&str], partial, second| {
            let found = repos.iter().zip(1..).map(|(repo, number)| Found {
                created_at: None,
                repo: repo.to_string(),
                number,
                title: String::new(),
                updated_at: at(0),
            });
            let found: Vec<_> = found.collect();
            ready(store.searched(&found, partial, at(second), at(second))).unwrap();
        };
        let search = |repos: &[&str], second| search_some(repos, false, second);
        let repos = |second| {
            let due = due(&store, second).into_iter();
            due.map(|due| due.repo).collect::<Vec<_>>()
        };
        const DAY: i64 = 24 * 60 * 60;
        search(&["example/a", "example/b", "example/b"], 0);
        assert_eq!(repos(0), ["example/a", "example/b"]);
        search(&["example/b"], DAY);
        // What a partial search leaves out is still open.
        search_some(&[], true, 2 * DAY + 1);
        search(&[], 7 * DAY + 1);
        assert_eq!(repos(7 * DAY + 1), ["example/b"]);
        // Where something waits, it stays, also if that is for someone else.
        for (day, found, others) in [(8, vec![deployment(1, 0)], 0), (14, vec![], 1)] {
            let look = due(&store, day * DAY).remove(0);
            let now = at(day * DAY);
            ready(store.looked_at_deploys(
                &look,
                None,
                &Deployments {
                    waiting: found.to_vec(),
                    others,
                    ..Default::default()
                },
                now,
                now,
            ))
            .unwrap();
            search(&[], (day + 6) * DAY);
            assert_eq!(repos((day + 6) * DAY), ["example/b"]);
        }
        // If it can't be read, the page says so for longer, but not forever.
        let look = due(&store, 20 * DAY).remove(0);
        ready(store.deploys_failed(&look, "no", at(20 * DAY))).unwrap();
        search(&[], 27 * DAY);
        assert_eq!(repos(27 * DAY), ["example/b"]);
        search(&[], 29 * DAY);
        assert!(repos(29 * DAY).is_empty());
    }
}
