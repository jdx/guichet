//! Deployments that wait for the user. GitHub says which workflow runs wait, and for what:
//!
//! - **The user is one of the reviewers.** They approve it on the page of the run.
//! - **A GitHub App has to allow it,** such as that of communique's release site. GitHub doesn't
//!   say where the user tells the App. If a setting names the site, that knows what waits for the
//!   user and has a page for each. Release previews are confirmed elsewhere, on guichet's own
//!   approvals site, which another setting names.
//! - **Anything else** is only counted, because the user can't approve it.
//!
//! guichet only reads both, and can't approve anything.

use crate::budget::Lookups;
use crate::look::read;
use crate::pulls::escape;
use crate::work::follow;
use guichet_core::{DeployedPull, Deployment, Deployments};
use guichet_github::GitHub;
use guichet_store::Store;
use jdx_err::{Result, WrapErr, bail};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use std::cell::OnceCell;

/// Without a word from GitHub, a repository is looked at this often.
const OTHERWISE: SignedDuration = SignedDuration::from_mins(30);
const AFTER_FAILURE: SignedDuration = SignedDuration::from_mins(5);
/// While something waits, it is between these two, and longer the longer it waits.
const WHILE_NEW: SignedDuration = SignedDuration::from_mins(2);
const WHILE_OLD: SignedDuration = SignedDuration::from_mins(10);
/// So many repositories in one run, so that the other lists get their turn.
const MOST_REPOS: usize = 10;
/// Each of them takes a request or two.
const MOST_RUNS: usize = 30;

/// The workflow whose job `release-preview` is confirmed on guichet's approvals site.
const PREVIEW: &str = ".github/workflows/release-preview.yml";

/// The user's own site, where they approve what waits for its GitHub App.
/// See <https://communique.jdx.dev/guide/release-site.html>.
#[allow(async_fn_in_trait)] // nothing here moves between threads
pub trait Site {
    /// Its address without a path. `None` if the user has none.
    fn address(&self) -> Option<String>;

    /// Its list of what waits for the user, as JSON.
    async fn waiting(&self) -> Result<String>;

    /// The page where they confirm release previews of that repository. It is on another site:
    /// `docs/approvals/cloudflare.md`.
    fn previews(&self, repo: &str) -> Option<String>;
}

/// What waits there.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Release {
    repository: String,
    commit: String,
    /// Such as its version.
    #[serde(default)]
    name: Option<String>,
    /// Its own page.
    pub(crate) url: String,
}

impl Release {
    /// The workflow run that it is only for. The site ends the key of such a release with
    /// `"RUN/ATTEMPT"]`. If it has another form, the commit has to be enough.
    fn run(&self) -> Option<(u64, u64)> {
        let (_, only) = self.url.strip_suffix("%22%5D")?.rsplit_once("%22")?;
        let (id, attempt) = only.split_once("%2F")?;
        Some((id.parse().ok()?, attempt.parse().ok()?))
    }
}

/// Shares one site response across the check.
pub struct Asked<S> {
    site: S,
    releases: OnceCell<std::result::Result<Vec<Release>, String>>,
}

impl<S: Site> Asked<S> {
    /// A commit can have several runs and attempts. Only link an exact match.
    pub(crate) async fn approval_for(
        &self,
        repo: &str,
        id: u64,
        attempt: u64,
    ) -> Result<Option<Release>> {
        let Some(address) = self.site.address() else {
            return Ok(None);
        };
        let Ok(releases) = self.releases(&address).await else {
            bail!("cannot read deployment site")
        };

        let mut matches = releases.iter().filter(|release| {
            release.repository.eq_ignore_ascii_case(repo) && release.run() == Some((id, attempt))
        });
        Ok(match (matches.next(), matches.next()) {
            (Some(one), None) => Some(one.clone()),
            _ => None,
        })
    }

    pub fn new(site: S) -> Self {
        let releases = OnceCell::new();
        Self { site, releases }
    }

    async fn releases(&self, address: &str) -> &std::result::Result<Vec<Release>, String> {
        if self.releases.get().is_none() {
            let found = self.read(address).await.map_err(|err| format!("{err:#}"));
            let _ = self.releases.set(found);
        }
        self.releases.get().expect("it was set above")
    }

    async fn read(&self, address: &str) -> Result<Vec<Release>> {
        #[derive(Deserialize)]
        struct Answer {
            waiting: Vec<Release>,
        }
        let answer = self.site.waiting().await?;
        let answer: Answer =
            serde_json::from_str(&answer).wrap_err("its answer has an unexpected form")?;
        let is_there = |release: &Release| {
            release.url.starts_with(&format!("{address}/"))
                && !release.url.chars().any(char::is_control)
        };
        if !answer.waiting.iter().all(is_there) {
            bail!("its answer has a link to another site");
        }
        Ok(answer.waiting)
    }
}

/// A run of a workflow, as GitHub's REST API lists it.
#[derive(Debug, Deserialize)]
struct Run {
    /// Seen only before the recheck.
    #[serde(skip)]
    previous: bool,
    id: u64,
    repository: Option<Repository>,
    name: Option<String>,
    html_url: String,
    head_sha: String,
    run_attempt: Option<u64>,
    path: Option<String>,
    event: Option<String>,
    head_branch: Option<String>,
    created_at: Option<Timestamp>,
    status: Option<String>,
    /// Whoever started it first.
    actor: Option<Account>,
    /// Whoever started it, or started it again.
    triggering_actor: Option<Account>,
    /// A run that waits doesn't change.
    updated_at: Timestamp,
}

impl Run {
    /// How it was started if no commit did it. It then runs on whatever was the newest commit.
    fn started(&self) -> Option<String> {
        let login = |by: &Option<Account>| by.as_ref().and_then(|by| by.login.clone());
        let first = match self.event.as_deref()? {
            "schedule" => "on a schedule".into(),
            // That one can have been started in any way.
            "workflow_run" => "after another workflow".into(),
            "workflow_dispatch" | "repository_dispatch" => {
                login(&self.actor).map_or_else(|| "manually".into(), |login| format!("by {login}"))
            }
            _ => return None,
        };
        // Someone else can have started the attempt that waits.
        let again = match login(&self.triggering_actor) {
            _ if self.run_attempt.is_none_or(|attempt| attempt < 2) => String::new(),
            Some(login) => format!(", and again by {login}"),
            None => ", and again later".into(),
        };
        Some(first + &again)
    }
}

#[derive(Debug, Deserialize)]
struct Repository {
    id: i64,
}

#[derive(Debug, Deserialize)]
struct Runs {
    total_count: usize,
    workflow_runs: Vec<Run>,
}

/// An environment that a run waits for.
#[derive(Debug, Deserialize)]
struct Pending {
    environment: Environment,
    /// In minutes. It stays the same when the time has passed.
    #[serde(default)]
    wait_timer: u32,
    #[serde(default)]
    wait_timer_started_at: Option<Timestamp>,
    #[serde(default)]
    reviewers: Vec<Reviewer>,
}

impl Pending {
    /// Whether it still waits for time to pass.
    fn is_early(&self, now: Timestamp) -> bool {
        let time = SignedDuration::from_mins(self.wait_timer.into());
        let ended = |started: Timestamp| started + time <= now;
        self.wait_timer > 0 && !self.wait_timer_started_at.is_some_and(ended)
    }
}

#[derive(Debug, Deserialize)]
struct Environment {
    name: String,
}

#[derive(Debug, Deserialize)]
struct Reviewer {
    reviewer: Account,
}

#[derive(Debug, Deserialize)]
struct Account {
    /// A team has none. GitHub doesn't show guichet who is in it.
    login: Option<String>,
}

/// Where the user approves something, and why that isn't its own page.
struct Place {
    url: String,
    note: Option<String>,
    /// What is released there, if it is sure that this is it.
    release: Option<String>,
}

impl Place {
    fn of(url: &str) -> Self {
        Self {
            url: url.into(),
            note: None,
            release: None,
        }
    }

    fn with_note(url: &str, note: &str) -> Self {
        Self {
            note: Some(note.into()),
            ..Self::of(url)
        }
    }
}

impl From<&Release> for Place {
    fn from(release: &Release) -> Self {
        let name = release.name.clone().filter(|name| !name.trim().is_empty());
        Self {
            release: name,
            ..Self::of(&release.url)
        }
    }
}

/// One look at the runs of a repository.
struct Look<'a, G, S> {
    github: &'a G,
    site: &'a Asked<S>,
    repo: &'a str,
    me: &'a str,
    /// What waited before.
    known: &'a [Deployment],
    /// The pull request that brought the commit, if whoever asks knows it.
    pull: Option<DeployedPull>,
    /// Whether it looks at all runs that wait there, and not only at those of a commit.
    is_all: bool,
    now: Timestamp,
}

impl<G: GitHub, S: Site> Look<'_, G, S> {
    async fn at(mut self, runs: Vec<Run>, mut problems: Vec<String>) -> Deployments {
        let incomplete = !problems.is_empty();
        let mut found = Deployments::default();
        let (mut waiting, others): (Vec<_>, Vec<_>) =
            (runs.into_iter()).partition(|run| run.status.as_deref() == Some("waiting"));
        let going = |run: &&Run| run.status.as_deref() != Some("completed");
        found.running = others.iter().filter(going).count();
        // A sibling job can keep the workflow in progress while signing waits.
        // Check waiting runs first so busy CI cannot crowd them out.
        waiting.extend(
            others
                .into_iter()
                .filter(|r| r.status.as_deref() == Some("in_progress")),
        );
        // Older candidates must not crowd out either current list.
        waiting.sort_by_key(|run| run.previous);
        if waiting.len() > MOST_RUNS {
            found.error = Some(format!(
                "{} waiting or active workflow runs there, and guichet only checks {MOST_RUNS}",
                waiting.len()
            ));
        }
        let mut gates = Vec::new();
        let mut checked = Vec::new();
        let mut unread: Vec<_> = waiting.iter().skip(MOST_RUNS).map(|r| r.id).collect();
        for run in waiting.into_iter().take(MOST_RUNS) {
            let path = format!(
                "repos/{}/actions/runs/{}/pending_deployments",
                self.repo, run.id
            );
            match follow(self.github, &path, None)
                .await
                .and_then(|response| read::<Vec<Pending>>(&response))
            {
                Ok(pending) => gates.push((run, pending)),
                Err(err) => {
                    found.error.get_or_insert(format!(
                        "couldn't read what run {} waits for: {err:#}",
                        run.id
                    ));
                    unread.push(run.id);
                }
            }
        }
        // Never guess a cross-commit link if an unread run could explain it.
        self.is_all &= !incomplete && unread.is_empty();
        // An unrelated CI run cannot explain a release for its commit.
        let commits: Vec<_> = gates
            .iter()
            .filter(|(_, pending)| !pending.is_empty())
            .map(|(run, _)| run.head_sha.clone())
            .collect();
        for (run, pending) in gates {
            match self.for_run(&run, pending, &commits).await {
                Ok(one) => {
                    checked.push(run.id);
                    found.waiting.extend(one.waiting);
                    found.others += one.others;
                    found.error = found.error.or(one.error);
                }
                Err(err) => {
                    found
                        .error
                        .get_or_insert(format!("couldn't check run {}: {err:#}", run.id));
                    unread.push(run.id);
                }
            }
        }
        found.waiting.extend(
            self.known
                .iter()
                .filter(|d| {
                    unread.contains(&d.run_id) || (incomplete && !checked.contains(&d.run_id))
                })
                .cloned(),
        );
        if !problems.is_empty() {
            problems.extend(found.error);
            found.error = Some(problems.join(". "));
        }
        found
    }

    async fn for_run(
        &self,
        run: &Run,
        pending: Vec<Pending>,
        commits: &[String],
    ) -> Result<Deployments> {
        let mut found = Deployments::default();
        // Only read if it is listed, and once for all environments.
        let brought = OnceCell::new();
        if pending.is_empty()
            && let Some(attempt) = run.run_attempt
            && let Some(release) = self.site.approval_for(self.repo, run.id, attempt).await?
        {
            // GitHub can omit App rules. Only a site entry specific to this
            // attempt proves that this run still needs a decision.
            found.waiting.push(
                self.deployment(
                    run,
                    "an environment".into(),
                    Place::from(&release),
                    &brought,
                )
                .await?,
            );
        }
        for one in pending {
            match self.place(run, &one, commits, &mut found.error).await? {
                Some(place) => {
                    let deployment = self.deployment(run, one.environment.name, place, &brought);
                    found.waiting.push(deployment.await?);
                }
                None => found.others += 1,
            }
        }
        Ok(found)
    }

    /// Where the user approves it. `None` if it isn't for them, as far as guichet can tell.
    async fn place(
        &self,
        run: &Run,
        pending: &Pending,
        commits: &[String],
        error: &mut Option<String>,
    ) -> Result<Option<Place>> {
        let is_me = |login: &String| login.eq_ignore_ascii_case(self.me);
        let mut logins = pending.reviewers.iter().map(|r| &r.reviewer.login);
        if logins.any(|login| login.as_ref().is_some_and(is_me)) {
            let started = run.triggering_actor.as_ref();
            let is_own = started.is_some_and(|by| by.login.as_ref().is_some_and(is_me));
            if is_own && !self.may_review_own(&pending.environment.name).await? {
                return Ok(None);
            }
            return Ok(Some(Place::of(&run.html_url)));
        }
        if !pending.reviewers.is_empty() || pending.is_early(self.now) {
            return Ok(None);
        }
        if self.is_preview(run, pending) {
            return Ok(self.place_of_preview(run, error).await);
        }
        Ok(self.place_of_app(run, commits, error).await)
    }

    fn is_preview(&self, run: &Run, pending: &Pending) -> bool {
        pending.environment.name == "release-preview"
            && run.path.as_deref().is_some_and(|path| {
                let path = path.split_once('@').map_or(path, |(file, _)| file);
                path == PREVIEW
                    || path
                        .strip_suffix(PREVIEW)
                        .and_then(|prefix| prefix.strip_suffix('/'))
                        .is_some_and(|repo| repo.eq_ignore_ascii_case(self.repo))
            })
    }

    /// Where the user confirms a release preview. `Preview` in `crates/guichet-approve/worker/github.js`
    /// says which runs that site takes.
    async fn place_of_preview(&self, run: &Run, error: &mut Option<String>) -> Option<Place> {
        // It only takes runs younger than 12 hours. A scheduled one can wait on GitHub long after.
        let limit = SignedDuration::from_hours(12);
        if (run.created_at).is_some_and(|at| self.now.duration_since(at) >= limit) {
            return None;
        }
        let look = |note: &str| Place::with_note(&run.html_url, note);
        if let Some(url) = self.site.site.previews(self.repo) {
            let (path, branch) = (run.path.as_deref())
                .and_then(|path| path.split_once('@'))
                .unzip();
            let is_named = match branch {
                // Without a branch it has no repository either.
                None => run.path.as_deref() == Some(PREVIEW),
                Some(branch) => path.is_some() && branch == "refs/heads/main",
            };
            let is_taken = is_named
                && run.status.as_deref() == Some("waiting")
                && run.run_attempt == Some(1)
                && run.head_branch.as_deref() == Some("main")
                && matches!(run.event.as_deref(), Some("schedule" | "workflow_dispatch"));
            return Some(if is_taken {
                Place::of(&url)
            } else {
                look(
                    "You can't confirm this one, because the approvals site only takes the first \
                     attempt of a manual or scheduled run on main, while the whole run waits",
                )
            });
        }
        // A release there for the same commit can be another run's, so it has to name this one.
        if let Some(attempt) = run.run_attempt {
            match self.site.approval_for(self.repo, run.id, attempt).await {
                Ok(Some(release)) => return Some(Place::from(&release)),
                Ok(None) => {}
                Err(why) => {
                    error.get_or_insert(format!("{why:#}"));
                }
            }
        }
        let (owner, _) = self.repo.split_once('/').unwrap_or_default();
        owner.eq_ignore_ascii_case(self.me).then(|| {
            look(
                "A GitHub App has to allow this release preview, and guichet doesn't know where \
                 you confirm it. Set PREVIEWS to the address of your approvals site and this \
                 repository",
            )
        })
    }

    /// Whether the user may approve what they have started themselves.
    async fn may_review_own(&self, environment: &str) -> Result<bool> {
        #[derive(Deserialize)]
        struct Rules {
            #[serde(default)]
            protection_rules: Vec<Rule>,
        }
        #[derive(Deserialize)]
        struct Rule {
            #[serde(default)]
            prevent_self_review: bool,
        }
        let path = format!("repos/{}/environments/{}", self.repo, escape(environment));
        let rules: Rules = read(&follow(self.github, &path, None).await?)
            .wrap_err("guichet couldn't read who may approve a deployment")?;
        Ok(!rules
            .protection_rules
            .iter()
            .any(|rule| rule.prevent_self_review))
    }

    async fn place_of_app(
        &self,
        run: &Run,
        commits: &[String],
        error: &mut Option<String>,
    ) -> Option<Place> {
        // In their own repository, nobody else would approve it.
        let (owner, _) = self.repo.split_once('/').unwrap_or_default();
        let is_mine = owner.eq_ignore_ascii_case(self.me);
        let Some(address) = self.site.site.address() else {
            let note = "A GitHub App has to allow it, and guichet doesn't know where you approve \
                        that. If it is on a communique release site, set DEPLOYMENTS and \
                        DEPLOYMENTS_KEY";
            return is_mine.then(|| Place::with_note(&run.html_url, note));
        };
        let list = |note: &str| Place::with_note(&format!("{address}/"), note);
        let releases = match self.site.releases(&address).await {
            Ok(releases) => releases,
            Err(why) => {
                let why = format!("the site where you approve deployments can't be read: {why}");
                error.get_or_insert(why);
                let note = "guichet couldn't get the link to its own page";
                return is_mine.then(|| list(note));
            }
        };
        let here = |release: &&Release| release.repository.eq_ignore_ascii_case(self.repo);
        let mut here: Vec<_> = releases.iter().filter(here).collect();
        let unclear = || Some(list("guichet can't tell which release there it is"));
        let named = here.iter().filter(|release| {
            release.run().is_some_and(|(id, attempt)| {
                id == run.id && run.run_attempt.is_none_or(|n| n == attempt)
            })
        });
        match named.collect::<Vec<_>>()[..] {
            [] => {}
            [release] if run.run_attempt.is_some() => return Some((*release).into()),
            _ => return unclear(),
        }
        // What is only for another run is out of the question.
        here.retain(|release| release.run().is_none());
        let same = here.iter().filter(|release| release.commit == run.head_sha);
        match same.collect::<Vec<_>>()[..] {
            [] => {}
            [release] => return Some((*release).into()),
            _ => return unclear(),
        }
        // A workflow can release another commit than the one that it runs on.
        let others = here
            .iter()
            .filter(|release| !commits.contains(&release.commit));
        match others.map(|release| &release.url).collect::<Vec<_>>()[..] {
            [] => None,
            [url] if self.is_all => Some(Place::with_note(
                url,
                "The release there is for another commit, so check that it is the right one",
            )),
            _ => unclear(),
        }
    }

    async fn deployment(
        &self,
        run: &Run,
        environment: String,
        place: Place,
        brought: &OnceCell<Option<DeployedPull>>,
    ) -> Result<Deployment> {
        let known = || self.known.iter().filter(|known| known.run_id == run.id);
        // A run can wait for one environment after another.
        let waited = known().find(|known| known.environment == environment);
        let started = run.started();
        let pull = match (&self.pull, known().next()) {
            _ if started.is_some() => None,
            (Some(pull), _) => Some(pull.clone()),
            (None, Some(known)) => known.pull.clone(),
            (None, None) => {
                if brought.get().is_none() {
                    let _ = brought.set(self.pull_of(&run.head_sha).await?);
                }
                brought.get().cloned().flatten()
            }
        };
        let deployment = Deployment {
            repo: self.repo.into(),
            workflow: run.name.clone().unwrap_or_else(|| "a workflow".into()),
            environment,
            commit: run.head_sha.clone(),
            pull,
            started,
            release: place.release,
            since: waited.map_or(run.updated_at, |known| known.since.min(run.updated_at)),
            url: place.url,
            run: run.html_url.clone(),
            run_id: run.id,
            note: place.note,
        };
        Ok(deployment.cleaned())
    }

    /// The pull request that brought a commit into its branch.
    async fn pull_of(&self, commit: &str) -> Result<Option<DeployedPull>> {
        #[derive(Deserialize)]
        struct Brought {
            number: u64,
            title: String,
            merge_commit_sha: Option<String>,
        }
        let path = format!("repos/{}/commits/{commit}/pulls?per_page=30", self.repo);
        let pulls: Vec<Brought> = read(&follow(self.github, &path, None).await?)
            .wrap_err("guichet couldn't read which pull request a commit is from")?;
        let mut pulls = pulls.into_iter();
        let pull = pulls.find(|pull| pull.merge_commit_sha.as_deref() == Some(commit));
        Ok(pull.map(|Brought { number, title, .. }| DeployedPull { number, title }))
    }
}

const PAGE_SIZE: usize = 100;

async fn runs(
    github: &impl GitHub,
    repo: &str,
    filter: &str,
    label: &str,
    can_retry: impl FnOnce() -> bool,
    problems: &mut Vec<String>,
) -> Result<Vec<Run>> {
    let path = format!("repos/{repo}/actions/runs?{filter}&per_page={PAGE_SIZE}");
    let fetch = async || -> Result<_> {
        let response = follow(github, &path, None).await?;
        let page: Runs = read(&response).wrap_err("guichet couldn't read the workflow runs")?;
        let more = response
            .header("link")
            .is_some_and(|link| link.contains(r#"rel="next""#))
            || response.last_page().is_some_and(|last| last > 1);
        Ok((page, more))
    };
    let (mut page, mut more) = fetch().await?;
    let mut previous = Vec::new();
    let n = page.workflow_runs.len();
    // A status can change between GitHub counting the runs and listing them.
    if !more && n < PAGE_SIZE && n != page.total_count && can_retry() {
        match fetch().await {
            Ok(next) => {
                previous = page.workflow_runs;
                (page, more) = next;
            }
            Err(err) => problems.push(format!("Couldn't recheck {label} workflow runs: {err:#}")),
        }
    }
    let Runs {
        total_count,
        mut workflow_runs,
    } = page;
    let n = workflow_runs.len();
    if more || (n == PAGE_SIZE && total_count > n) {
        problems.push(format!("GitHub lists more pages of {label} workflow runs. guichet reads only the first page ({n} returned, {total_count} reported)"));
    } else if total_count != n {
        problems.push(format!(
            "GitHub reported {total_count} {label} workflow runs but returned {n}"
        ));
    }
    // A run can leave in_progress for waiting after we listed waiting runs.
    // Even a consistent recheck cannot tell us whether it needs approval.
    for mut run in previous {
        if !workflow_runs.iter().any(|r| r.id == run.id) {
            run.previous = true;
            workflow_runs.push(run);
        }
    }
    Ok(workflow_runs)
}

/// When to look again if GitHub sends no event.
fn again(waiting: &[Deployment], others: usize, now: Timestamp) -> SignedDuration {
    let newest = waiting.iter().map(|deployment| deployment.since).max();
    // The user may be next, such as after a time that has to pass.
    let otherwise = if others > 0 { WHILE_OLD } else { OTHERWISE };
    newest.map_or(otherwise, |since| {
        (now.duration_since(since) / 6).clamp(WHILE_NEW, WHILE_OLD)
    })
}

/// Look at the repositories that are due. What can't be read is saved, for the page to say so.
pub async fn run(
    github: &Lookups<impl GitHub>,
    store: &Store,
    site: &Asked<impl Site>,
    clock: impl Fn() -> Timestamp,
) -> Result<()> {
    let check = store.begin_site_check().await?;
    let mut repos = Vec::new();
    let mut error = None;
    if let Some(address) = site.site.address() {
        match site.releases(&address).await {
            Ok(releases) => repos.extend(
                releases
                    .iter()
                    .map(|r| (r.repository.as_str(), r.url.as_str())),
            ),
            Err(why) => error = Some(why.as_str()),
        }
    }
    let due = store
        .release_waiting(&repos, error, check, clock(), MOST_REPOS)
        .await?;
    if due.is_empty() {
        return Ok(());
    }
    let me = github.me(store, clock()).await?;
    for (i, at) in due.iter().enumerate() {
        let now = clock();
        // The first always has its turn. One look takes few requests, because it reads few runs.
        if github.is_spent(now) || (i > 0 && github.is_quarter_spent(now)) {
            break;
        }
        let mut look = Look {
            github,
            site,
            repo: &at.repo,
            me: &me,
            known: &at.waiting,
            pull: None,
            is_all: true,
            now,
        };
        let mut problems = Vec::new();
        let can_retry = || !github.is_quarter_spent(clock());
        let found = match runs(
            github,
            &at.repo,
            "status=waiting",
            "waiting",
            can_retry,
            &mut problems,
        )
        .await
        {
            Ok(mut listed) => {
                if at.check_active
                    || repos
                        .iter()
                        .any(|(repo, _)| repo.eq_ignore_ascii_case(&at.repo))
                {
                    match runs(
                        github,
                        &at.repo,
                        "status=in_progress",
                        "in_progress",
                        can_retry,
                        &mut problems,
                    )
                    .await
                    {
                        Ok(active) => {
                            listed.retain(|old| {
                                !old.previous
                                    || !active.iter().any(|run| !run.previous && run.id == old.id)
                            });
                            for run in active {
                                if !listed.iter().any(|r| r.id == run.id) {
                                    listed.push(run);
                                }
                            }
                        }
                        Err(err) => {
                            problems.push(format!("couldn't check active workflows: {err:#}"))
                        }
                    }
                }

                // All runs are from this repository. Its number distinguishes a
                // replacement from an archive, even after the pull has closed.
                let id = listed
                    .iter()
                    .find_map(|run| run.repository.as_ref().map(|r| r.id))
                    .or(at.repo_id);
                // Rows saved before schema 30 have no ID yet. Only a confirmed
                // change of repository invalidates the previous run details.
                if at.repo_id.is_some() && id != at.repo_id {
                    look.known = &[];
                }
                let found = look.at(listed, problems).await;
                Ok((id, found))
            }
            Err(err) => Err(err),
        };
        match found {
            Ok((id, found)) => {
                let next = match found.error {
                    Some(_) => AFTER_FAILURE,
                    None => again(&found.waiting, found.others, now),
                };
                store
                    .looked_at_deploys(at, id, &found, now, now + next)
                    .await?;
            }
            Err(err) => {
                let why = format!("{err:#}");
                store.deploys_failed(at, &why, now + AFTER_FAILURE).await?;
            }
        }
    }
    Ok(())
}

/// The deployments that a merge has started.
pub async fn of_merge(
    github: &impl GitHub,
    store: &Store,
    site: &Asked<impl Site>,
    repo: &str,
    commit: Option<&str>,
    pull: DeployedPull,
    now: Timestamp,
) -> Deployments {
    let found = async {
        let Some(commit) = commit else {
            bail!("GitHub doesn't show the merge commit");
        };
        let Some((me, _)) = store.me().await? else {
            bail!("guichet doesn't know your name on GitHub yet");
        };
        let mut problems = Vec::new();
        let workflow_runs = runs(
            github,
            repo,
            &format!("head_sha={commit}"),
            "merge commit",
            || true,
            &mut problems,
        )
        .await?;
        let look = Look {
            github,
            site,
            repo,
            me: &me,
            known: &[],
            pull: Some(pull),
            is_all: false,
            now,
        };
        Ok(look.at(workflow_runs, problems).await)
    };
    found.await.unwrap_or_else(|err| Deployments {
        error: Some(format!("{err:#}")),
        ..Deployments::default()
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use guichet_github::Response;
    use guichet_store::{Deploys, ready};
    use serde_json::{Value, json};
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    const START: i64 = 1_800_000_000;
    const WAITING: &str = "repos/me/widget/actions/runs?status=waiting&per_page=100";
    const ACTIVE: &str = "repos/me/widget/actions/runs?status=in_progress&per_page=100";
    const PENDING: &str = "repos/me/widget/actions/runs/1/pending_deployments";
    const PULLS: &str = "repos/me/widget/commits/abc/pulls?per_page=30";
    const OF_MERGE: &str = "repos/me/widget/actions/runs?head_sha=abc&per_page=100";

    fn time(minute: i64) -> Timestamp {
        Timestamp::from_second(START + 60 * minute).unwrap()
    }

    #[derive(Default)]
    pub struct Pages {
        pub pages: RefCell<HashMap<String, Value>>,
        pub requests: RefCell<Vec<String>>,
        first: RefCell<HashMap<String, Value>>,
    }

    impl Pages {
        pub fn set(&self, path: &str, page: Value) {
            self.pages.borrow_mut().insert(path.into(), page);
        }
    }

    impl GitHub for Pages {
        async fn get(&self, path: &str, _: Option<&str>) -> Result<Response> {
            self.requests.borrow_mut().push(path.into());
            let page = self
                .first
                .borrow_mut()
                .remove(path)
                .or_else(|| self.pages.borrow().get(path).cloned());
            let status = if page.is_some() { 200 } else { 404 };
            let body = page.unwrap_or_default().to_string();
            Ok(Response::new(status, &[], body))
        }
    }

    /// The site, if there is one, and what it answers.
    #[derive(Default)]
    pub struct Fake {
        pub answer: Option<Result<Value>>,
        /// Whether the other site has release previews of `me/widget`.
        previews: bool,
        asked: Cell<usize>,
    }

    impl Site for &Fake {
        fn address(&self) -> Option<String> {
            let address = "https://releases.example.org".to_string();
            self.answer.is_some().then_some(address)
        }

        async fn waiting(&self) -> Result<String> {
            self.asked.set(self.asked.get() + 1);
            match self.answer.as_ref().unwrap() {
                Ok(answer) => Ok(answer.to_string()),
                Err(err) => bail!("{err}"),
            }
        }

        fn previews(&self, repo: &str) -> Option<String> {
            let is_there = self.previews && repo == "me/widget";
            is_there.then(|| "https://approve.example.org/previews".into())
        }
    }

    fn site(releases: &[(&str, &str)]) -> Fake {
        let waiting = releases.iter().map(|(commit, page)| {
            json!({ "repository": "Me/widget", "commit": commit, "jobs": 1, "name": format!("1.2.{}", page.len()),
                "url": format!("https://releases.example.org/release?key={page}") })
        });
        Fake {
            answer: Some(Ok(json!({ "waiting": waiting.collect::<Value>() }))),
            ..Fake::default()
        }
    }

    pub fn workflow_run(id: u64, commit: &str, status: &str) -> Value {
        json!({ "id": id, "run_attempt": 1, "name": "deploy", "head_sha": commit, "status": status,
            "html_url": format!("https://github.com/me/widget/actions/runs/{id}"),
            "updated_at": time(-12) })
    }

    pub fn list(runs: &[Value]) -> Value {
        json!({ "total_count": runs.len(), "workflow_runs": runs })
    }

    fn pending(timer: u32, reviewers: Value) -> Value {
        json!([{ "environment": { "name": "live" }, "wait_timer": timer,
            "wait_timer_started_at": time(-12), "reviewers": reviewers }])
    }

    fn user(login: &str) -> Value {
        json!([{ "type": "User", "reviewer": { "login": login } }])
    }

    /// GitHub with one run that waits for `what`.
    fn github(what: Value) -> Pages {
        let github = Pages::default();
        github.set("user", json!({ "login": "me", "type": "User" }));
        github.set(WAITING, list(&[workflow_run(1, "abc", "waiting")]));
        github.set(ACTIVE, list(&[]));
        github.set(PENDING, what);
        let pull = |number, commit: &str| json!({ "number": number, "title": "Add\u{202e} a lever", "merge_commit_sha": commit });
        github.set(PULLS, json!([pull(6, "def"), pull(7, "abc")]));
        github
    }

    struct World {
        github: Pages,
        store: Store,
    }

    impl World {
        fn new(github: Pages) -> Self {
            let store = Store::in_memory().unwrap();
            ready(store.deploy_changed("me/widget", time(-1))).unwrap();
            Self { github, store }
        }

        /// Look at that minute, and then at what the page gets.
        fn look(&self, site: &Fake, minute: i64) -> Deploys {
            let clock = || time(minute);
            let lookups = Lookups::new(&self.github, None, clock());
            ready(run(&lookups, &self.store, &Asked::new(site), clock)).unwrap();
            ready(self.store.deploys(time(minute))).unwrap()
        }
    }

    #[test]
    fn deployments_follow_the_repository_id_when_a_name_is_reused() {
        let world = World::new(github(pending(0, user("Me"))));
        let repo = "me/widget";
        ready(
            world
                .store
                .update_catalog(&[], &[(repo.into(), 5)], &[], time(-1)),
        )
        .unwrap();
        let set = |id| {
            let mut run = workflow_run(1, "abc", "waiting");
            run["repository"] = json!({ "id": id });
            world.github.set(WAITING, list(&[run]));
        };
        set(5);
        assert!(world.look(&Fake::default(), 0).waiting.is_empty());
        // A different repository uses the name without joining the installation
        // or having an open pull request.
        set(6);
        ready(world.store.deploy_changed(repo, time(1))).unwrap();
        assert_eq!(world.look(&Fake::default(), 2).waiting.len(), 1);
        world.github.set(WAITING, list(&[]));
        ready(world.store.deploy_changed(repo, time(3))).unwrap();
        assert!(world.look(&Fake::default(), 4).waiting.is_empty());
        world.github.pages.borrow_mut().remove(WAITING);
        ready(world.store.deploy_changed(repo, time(5))).unwrap();
        assert_eq!(world.look(&Fake::default(), 6).failed.len(), 1);
        ready(
            world
                .store
                .update_catalog(&[], &[("me/new".into(), 6)], &[], time(7)),
        )
        .unwrap();
        assert!(
            ready(world.store.deploys(time(7)))
                .unwrap()
                .failed
                .is_empty()
        );
    }

    #[test]
    fn learning_the_repository_id_preserves_the_wait() {
        let world = World::new(github(pending(0, user("Me"))));
        let before = world.look(&Fake::default(), 0);
        assert_eq!(before.waiting.len(), 1);
        let mut run = workflow_run(1, "abc", "waiting");
        run["repository"] = json!({ "id": 6 });
        run["updated_at"] = json!(time(1));
        world.github.set(WAITING, list(&[run]));
        world.github.pages.borrow_mut().remove(PULLS);
        ready(world.store.deploy_changed("me/widget", time(1))).unwrap();
        assert_eq!(world.look(&Fake::default(), 2).waiting, before.waiting);
    }

    #[test]
    fn a_reviewer_gets_the_link_to_the_run() {
        let world = World::new(github(pending(0, user("Me"))));
        let found = world.look(&Fake::default(), 0);
        let run = "https://github.com/me/widget/actions/runs/1";
        assert_eq!(
            found.waiting,
            [Deployment {
                repo: "me/widget".into(),
                workflow: "deploy".into(),
                environment: "live".into(),
                commit: "abc".into(),
                pull: Some(DeployedPull {
                    number: 7,
                    title: "Add a lever".into()
                }),
                started: None,
                release: None,
                since: time(-12),
                url: run.into(),
                run: run.into(),
                run_id: 1,
                note: None,
            }]
        );
        assert_eq!((found.others, found.failed.len()), (0, 0));
        // Both environments of a run are from the same one.
        let mut both = pending(0, user("me"));
        let mut docs = both[0].clone();
        docs["environment"]["name"] = "docs".into();
        both.as_array_mut().unwrap().push(docs);
        let two = World::new(github(both));
        assert_eq!(two.look(&Fake::default(), 0).waiting.len(), 2);
        let asked = two.github.requests.borrow();
        assert_eq!(asked.iter().filter(|path| *path == PULLS).count(), 1);
        // It is known already which pull request that was, and looks are rare.
        world.github.requests.borrow_mut().clear();
        world.look(&Fake::default(), 1);
        assert!(world.github.requests.borrow().is_empty());
        world.look(&Fake::default(), 2);
        assert_eq!(
            *world.github.requests.borrow(),
            ["user", WAITING, ACTIVE, PENDING]
        );
    }

    #[test]
    fn a_pull_request_isnt_what_a_scheduled_or_manual_run_is_about() {
        let looked = |event: &str, actor: Value, site: &Fake| {
            let world = World::new(github(pending(0, json!([]))));
            // An earlier version of guichet saved the pull request.
            world.look(site, 0);
            let mut run = workflow_run(1, "abc", "waiting");
            run["event"] = event.into();
            run["actor"] = actor;
            world.github.set(WAITING, list(&[run]));
            world.github.requests.borrow_mut().clear();
            let one = world.look(site, 10).waiting.remove(0);
            (one.pull.map(|pull| pull.number), one.started, one.release)
        };
        let ann = || json!({ "login": "ann" });
        let here = site(&[("abc", "1")]);
        let version = || Some("1.2.1".to_string());
        for (event, actor, started) in [
            ("schedule", ann(), "on a schedule"),
            ("workflow_dispatch", ann(), "by ann"),
            ("workflow_dispatch", Value::Null, "manually"),
            ("repository_dispatch", ann(), "by ann"),
            ("workflow_run", ann(), "after another workflow"),
        ] {
            let expected = (None, Some(started.to_string()), version());
            assert_eq!(looked(event, actor, &here), expected);
        }
        assert_eq!(looked("push", ann(), &here), (Some(7), None, version()));
        // It isn't sure that the release is this one, or what it is called.
        let other = site(&[("def", "1")]);
        assert_eq!(looked("schedule", ann(), &other).2, None);
        let mut nameless = site(&[("abc", "1")]);
        let Some(Ok(answer)) = &mut nameless.answer else {
            unreachable!()
        };
        answer["waiting"][0].as_object_mut().unwrap().remove("name");
        assert_eq!(looked("schedule", ann(), &nameless).2, None);

        // Someone else can start it again.
        for (event, attempt, started) in [
            ("workflow_dispatch", 1, "by ann"),
            ("workflow_dispatch", 2, "by ann, and again by bob"),
            ("schedule", 3, "on a schedule, and again by bob"),
        ] {
            let world = World::new(github(pending(0, user("me"))));
            let mut run = workflow_run(1, "abc", "waiting");
            run["event"] = event.into();
            run["run_attempt"] = attempt.into();
            run["actor"] = ann();
            run["triggering_actor"] = json!({ "login": "bob" });
            world.github.set(WAITING, list(&[run]));
            let found = world.look(&Fake::default(), 0).waiting.remove(0);
            assert_eq!(found.started.as_deref(), Some(started));
        }

        // Without one it doesn't ask for the pull request either.
        let world = World::new(github(pending(0, user("me"))));
        let mut run = workflow_run(1, "abc", "waiting");
        run["event"] = "schedule".into();
        world.github.set(WAITING, list(&[run]));
        assert_eq!(world.look(&Fake::default(), 0).waiting[0].pull, None);
        let asked = world.github.requests.borrow();
        assert!(!asked.iter().any(|path| path == PULLS));
    }

    #[test]
    fn an_approved_or_replaced_run_leaves_the_list() {
        // It goes on, or was cancelled for a newer one, which doesn't wait yet.
        for (runs, pending_) in [(vec![], None), (vec![1], Some(json!([])))] {
            let world = World::new(github(pending(0, user("me"))));
            assert_eq!(world.look(&Fake::default(), 0).waiting.len(), 1);
            let runs: Vec<_> = (runs.into_iter())
                .map(|id| workflow_run(id, "abc", "waiting"))
                .collect();
            world.github.set(WAITING, list(&runs));
            if let Some(pending) = pending_ {
                world.github.set(PENDING, pending);
            }
            assert_eq!(world.look(&Fake::default(), 2), Deploys::default());
        }
        // The newer one waits instead.
        let world = World::new(github(pending(0, user("me"))));
        world.look(&Fake::default(), 0);
        let newer = "repos/me/widget/actions/runs/2/pending_deployments";
        world.github.set(newer, pending(0, user("me")));
        world
            .github
            .set(WAITING, list(&[workflow_run(2, "abc", "waiting")]));
        let found = world.look(&Fake::default(), 2).waiting;
        assert_eq!(found.iter().map(|d| d.run_id).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn what_someone_else_approves_is_only_counted() {
        let team = json!([{ "type": "Team", "reviewer": { "slug": "owners" } }]);
        for what in [
            pending(0, user("ann")),
            pending(0, team),
            pending(30, json!([])),
        ] {
            let world = World::new(github(what));
            let site = site(&[("abc", "1")]);
            let found = world.look(&site, 0);
            assert_eq!((found.waiting.len(), found.others), (0, 1));
            assert_eq!(site.asked.get(), 1);
        }
    }

    #[test]
    fn what_the_user_started_can_need_someone_else() {
        for (prevented, expected) in [(true, (0, 1)), (false, (1, 0))] {
            let mut what = pending(0, user("me"));
            what[0]["environment"]["name"] = "live/eu".into();
            let world = World::new(github(what));
            let mut run = workflow_run(1, "abc", "waiting");
            run["triggering_actor"] = json!({ "login": "Me" });
            world.github.set(WAITING, list(&[run]));
            let rules = json!({ "protection_rules": [{ "type": "branch_policy" },
                { "type": "required_reviewers", "prevent_self_review": prevented }] });
            let path = "repos/me/widget/environments/live%2Feu";
            world.github.set(path, rules);
            assert_eq!(list_at(&world, 0), expected);
        }
    }

    #[test]
    fn whoever_starts_a_run_again_counts() {
        let world = World::new(github(pending(0, user("me"))));
        let started = |by: &str| {
            let mut run = workflow_run(1, "abc", "waiting");
            run["triggering_actor"] = json!({ "login": by });
            world.github.set(WAITING, list(&[run]));
        };
        started("ann");
        assert_eq!(list_at(&world, 0), (1, 0));
        started("me");
        let rules = json!({ "protection_rules": [{ "prevent_self_review": true }] });
        world.github.set("repos/me/widget/environments/live", rules);
        assert_eq!(list_at(&world, 10), (0, 1));
    }

    /// How many are listed, and how many are only counted.
    fn list_at(world: &World, minute: i64) -> (usize, usize) {
        let found = world.look(&Fake::default(), minute);
        (found.waiting.len(), found.others)
    }

    #[test]
    fn what_waits_for_an_app_leads_to_the_site() {
        let page = |id: &str| format!("https://releases.example.org/release?key={id}");
        let look = |releases: &[(&str, &str)]| {
            let world = World::new(github(pending(0, json!([]))));
            let mut found = world.look(&site(releases), 0);
            let links = found.waiting.pop().map(|d| (d.url, d.note.is_some()));
            (links, found.others)
        };
        assert_eq!(
            look(&[("def", "2"), ("abc", "1")]),
            (Some((page("1"), false)), 0)
        );
        // It releases another commit than the one that it runs on.
        assert_eq!(look(&[("def", "2")]), (Some((page("2"), true)), 0));
        let all = Some(("https://releases.example.org/".into(), true));
        assert_eq!(look(&[("def", "2"), ("012", "3")]), (all.clone(), 0));
        // Two for the same commit, unless their pages say for which run they are.
        assert_eq!(look(&[("abc", "2"), ("abc", "3")]), (all.clone(), 0));
        let [other, this] = ["12", "1"].map(|run| format!("%5B7%2C%22{run}%2F1%22%5D"));
        assert_eq!(
            look(&[("abc", &other), ("abc", &this)]),
            (Some((page(&this), false)), 0)
        );
        assert_eq!(look(&[("abc", &other)]), (None, 1));
        let again = this.replace("%2F1", "%2F2");
        assert_eq!(
            look(&[("abc", &this), ("abc", &again)]),
            (Some((page(&this), false)), 0)
        );
        // The user has just approved it, or it isn't one for that site.
        assert_eq!(look(&[]), (None, 1));
    }

    #[test]
    fn a_site_wakes_a_public_repository_before_a_check_event() {
        let world = World::new(github(json!([])));
        world.github.set(WAITING, list(&[]));
        // No waiting run, so the next routine check is in half an hour.
        world.github.set(ACTIVE, list(&[]));
        assert!(world.look(&Fake::default(), 0).waiting.is_empty());
        ready(
            world
                .store
                .update_catalog(&[("me/widget".into(), 7)], &[], &[], time(0)),
        )
        .unwrap();
        let mut active = workflow_run(1, "abc", "in_progress");
        active["run_attempt"] = json!(2);
        world.github.set(ACTIVE, list(&[active]));
        let key = "%5B7%2C%221%2F2%22%5D";
        let exact = site(&[("other", key)]);
        let found = world.look(&exact, 1);
        assert_eq!(found.waiting.len(), 1);
        assert!(found.waiting[0].url.ends_with(key));
        assert!(found.waiting[0].note.is_none());
        assert_eq!(exact.asked.get(), 1);
        world.github.set(PENDING, pending(0, json!([])));
        let old = site(&[("abc", "%5B7%2C%221%2F1%22%5D")]);
        assert!(world.look(&old, 2).waiting.is_empty());
        let found = world.look(&exact, 3);
        assert_eq!(found.waiting[0].environment, "live");
        assert!(found.waiting[0].url.ends_with(key));
    }

    fn short(runs: &[Value]) -> Value {
        json!({"total_count": runs.len()+1, "workflow_runs": runs})
    }

    #[test]
    fn a_consistent_recheck_clears_the_warning_for_either_status() {
        for (path, status) in [(WAITING, "waiting"), (ACTIVE, "in_progress")] {
            let world = World::new(github(pending(0, user("me"))));
            world.github.set(WAITING, list(&[]));
            world
                .github
                .first
                .borrow_mut()
                .insert(path.into(), short(&[]));
            world
                .github
                .set(path, list(&[workflow_run(1, "abc", status)]));
            let found = world.look(&Fake::default(), 0);
            assert!(found.failed.is_empty());
            assert_eq!(found.waiting.len(), 1);
            assert_eq!(
                world
                    .github
                    .requests
                    .borrow()
                    .iter()
                    .filter(|p| *p == path)
                    .count(),
                2
            );
        }
    }

    #[test]
    fn a_run_can_start_waiting_between_active_lists() {
        let world = World::new(github(pending(0, user("me"))));
        assert_eq!(world.look(&Fake::default(), 0).waiting.len(), 1);
        world.github.set(WAITING, list(&[]));
        world.github.first.borrow_mut().insert(
            ACTIVE.into(),
            short(&[workflow_run(1, "abc", "in_progress")]),
        );
        world.github.requests.borrow_mut().clear();
        let found = world.look(&Fake::default(), 10);
        assert!(found.failed.is_empty());
        assert_eq!(found.waiting.len(), 1);
        assert!(world.github.requests.borrow().iter().any(|p| p == PENDING));
    }

    #[test]
    fn current_active_runs_take_priority_over_first_only_waits() {
        let world = World::new(github(pending(0, user("me"))));
        let old: Vec<_> = (2..=32)
            .map(|id| workflow_run(id, "abc", "waiting"))
            .collect();
        world
            .github
            .first
            .borrow_mut()
            .insert(WAITING.into(), short(&old));
        world.github.set(WAITING, list(&[]));
        world.github.set(
            ACTIVE,
            list(&[
                workflow_run(1, "abc", "in_progress"),
                workflow_run(32, "abc", "in_progress"),
            ]),
        );
        for id in 2..=32 {
            world.github.set(
                &format!("repos/me/widget/actions/runs/{id}/pending_deployments"),
                json!([]),
            );
        }
        let found = world.look(&Fake::default(), 0);
        assert_eq!(found.waiting.len(), 1);
        assert!(found.failed[0].why.contains("32 waiting or active"));
        let requests = world.github.requests.borrow();
        let checked: Vec<_> = requests
            .iter()
            .filter(|p| p.ends_with("/pending_deployments"))
            .collect();
        assert_eq!(checked.len(), MOST_RUNS);
        assert_eq!(checked[0], PENDING);
        assert!(checked[1].ends_with("/32/pending_deployments"));
    }

    #[test]
    fn inconsistent_lists_keep_known_approvals_and_check_both_snapshots() {
        let world = World::new(github(pending(0, user("me"))));
        assert_eq!(world.look(&Fake::default(), 0).waiting.len(), 1);
        world.github.set(WAITING, list(&[]));
        let active = |id| short(&[workflow_run(id, "abc", "in_progress")]);
        world
            .github
            .first
            .borrow_mut()
            .insert(ACTIVE.into(), active(2));
        world.github.set(ACTIVE, active(3));
        for id in [2, 3] {
            world.github.set(
                &format!("repos/me/widget/actions/runs/{id}/pending_deployments"),
                json!([]),
            );
        }
        world.github.requests.borrow_mut().clear();
        let exact = site(&[
            ("abc", "%5B7%2C%222%2F1%22%5D"),
            ("abc", "%5B7%2C%223%2F1%22%5D"),
        ]);
        let found = world.look(&exact, 10);
        assert_eq!(found.waiting.len(), 3);
        assert_eq!(exact.asked.get(), 1);
        assert!(
            found.failed[0]
                .why
                .contains("2 in_progress workflow runs but returned 1")
        );
        assert_eq!(
            world
                .github
                .requests
                .borrow()
                .iter()
                .filter(|p| *p == ACTIVE)
                .count(),
            2
        );
    }

    #[test]
    fn failed_recheck_keeps_the_first_page() {
        let world = World::new(github(pending(0, user("me"))));
        world
            .github
            .first
            .borrow_mut()
            .insert(WAITING.into(), short(&[workflow_run(1, "abc", "waiting")]));
        world.github.pages.borrow_mut().remove(WAITING);
        let found = world.look(&Fake::default(), 0);
        assert_eq!(found.waiting.len(), 1);
        let why = &found.failed[0].why;
        assert!(why.contains("404") && why.contains("2 waiting workflow runs but returned 1"));
    }

    #[test]
    fn no_retry_budget_leaves_the_warning() {
        let github = Pages::default();
        github.set(WAITING, short(&[]));
        let mut problems = Vec::new();
        ready(runs(
            &github,
            "me/widget",
            "status=waiting",
            "waiting",
            || false,
            &mut problems,
        ))
        .unwrap();
        assert_eq!(github.requests.borrow().len(), 1);
        assert_eq!(problems.len(), 1);
    }

    #[test]
    fn pagination_and_the_inspection_limit_are_separate() {
        for n in [30, 31, 100] {
            let world = World::new(github(pending(0, user("me"))));
            let runs: Vec<_> = (1..=n)
                .map(|id| workflow_run(id, "abc", "waiting"))
                .collect();
            world
                .github
                .set(WAITING, if n == 100 { short(&runs) } else { list(&runs) });
            for id in 2..=30 {
                world.github.set(
                    &format!("repos/me/widget/actions/runs/{id}/pending_deployments"),
                    json!([]),
                );
            }
            let found = world.look(&Fake::default(), 0);
            if n == 30 {
                assert!(found.failed.is_empty());
            } else {
                let why = &found.failed[0].why;
                assert!(why.contains(&format!("{n} waiting or active")));
                assert!(why.contains("only checks 30"));
                assert_eq!(why.contains("100 returned, 101 reported"), n == 100);
            }
            assert_eq!(found.waiting.len(), 1);
            let requests = world.github.requests.borrow();
            assert_eq!(requests.iter().filter(|p| *p == WAITING).count(), 1);
            assert_eq!(
                requests
                    .iter()
                    .filter(|p| p.ends_with("/pending_deployments"))
                    .count(),
                MOST_RUNS
            );
        }
    }

    #[test]
    fn a_failed_active_listing_warns_without_hiding_waiting_runs() {
        let world = World::new(github(pending(0, user("me"))));
        world.github.pages.borrow_mut().remove(ACTIVE);
        let found = world.look(&Fake::default(), 0);
        assert_eq!(found.waiting.len(), 1);
        assert!(found.failed[0].why.contains("active workflows"));
    }

    #[test]
    fn partial_checks_keep_known_gates_and_add_new_ones() {
        let world = World::new(github(pending(0, user("me"))));
        let other = "repos/me/widget/actions/runs/2/pending_deployments";
        world
            .github
            .set(ACTIVE, list(&[workflow_run(2, "abc", "in_progress")]));
        world.github.set(other, pending(0, user("me")));
        world.github.set(WAITING, list(&[]));
        assert_eq!(world.look(&Fake::default(), 0).waiting[0].run_id, 2);
        world
            .github
            .set(WAITING, list(&[workflow_run(1, "abc", "waiting")]));
        world.github.pages.borrow_mut().remove(other);
        for minute in [2, 7] {
            let found = world.look(&Fake::default(), minute);
            assert_eq!(found.waiting.len(), 2);
            assert_eq!(found.failed.len(), 1);
            world.github.pages.borrow_mut().remove(ACTIVE);
        }
        world.github.set(ACTIVE, list(&[]));
        assert_eq!(world.look(&Fake::default(), 12).waiting.len(), 1);
    }

    #[test]
    fn a_complete_listing_retires_finished_gates_even_when_busy() {
        let world = World::new(github(pending(0, user("me"))));
        assert_eq!(world.look(&Fake::default(), 0).waiting.len(), 1);
        let mut busy = Vec::new();
        for id in 2..=32 {
            busy.push(workflow_run(id, "abc", "waiting"));
            world.github.set(
                &format!("repos/me/widget/actions/runs/{id}/pending_deployments"),
                json!([]),
            );
        }
        world.github.set(WAITING, list(&busy));
        let found = world.look(&Fake::default(), 2);
        assert!(found.waiting.is_empty());
        assert_eq!(found.failed.len(), 1);
    }

    #[test]
    fn ordinary_ci_does_not_explain_a_release() {
        let world = World::new(github(pending(0, json!([]))));
        world
            .github
            .set(ACTIVE, list(&[workflow_run(2, "def", "in_progress")]));
        world.github.set(
            "repos/me/widget/actions/runs/2/pending_deployments",
            json!([]),
        );
        let found = world.look(&site(&[("def", "2")]), 0);
        assert_eq!(found.waiting[0].run_id, 1);
        assert!(found.waiting[0].note.is_some());
        assert!(found.waiting[0].url.ends_with("?key=2"));
        world
            .github
            .pages
            .borrow_mut()
            .remove("repos/me/widget/actions/runs/2/pending_deployments");
        let partial = world.look(&site(&[("def", "2")]), 2);
        assert_eq!(partial.failed.len(), 1);
        assert_eq!(partial.waiting[0].url, "https://releases.example.org/");
        assert!(partial.waiting[0].note.is_some());
    }

    #[test]
    fn preview_expiry_matches_only_this_repository() {
        for (prefix, expected) in [("", 0), ("Me/widget/", 0), ("other/widget/", 1)] {
            let mut preview = pending(0, json!([]));
            preview[0]["environment"]["name"] = "release-preview".into();
            let world = World::new(github(preview));
            let mut run = workflow_run(1, "abc", "waiting");
            run["path"] =
                format!("{prefix}.github/workflows/release-preview.yml@refs/heads/main").into();
            run["created_at"] = json!(time(-720));
            world.github.set(WAITING, list(&[run]));
            assert_eq!(world.look(&Fake::default(), 0).waiting.len(), expected);
        }
    }

    /// A release preview that started 12 minutes ago.
    fn preview(change: impl Fn(&mut Value)) -> World {
        let mut waits = pending(0, json!([]));
        waits[0]["environment"]["name"] = "release-preview".into();
        let world = World::new(github(waits));
        let mut run = workflow_run(1, "abc", "waiting");
        run["path"] = ".github/workflows/release-preview.yml@refs/heads/main".into();
        run["event"] = "schedule".into();
        run["head_branch"] = "main".into();
        run["created_at"] = json!(time(-12));
        change(&mut run);
        world.github.set(WAITING, list(&[run]));
        world
    }

    #[test]
    fn a_preview_is_confirmed_on_the_approvals_site() {
        // The release site has a release for the same commit, which isn't this run.
        let both = || Fake {
            previews: true,
            ..site(&[("abc", "1")])
        };
        let one = |world: World, site: &Fake| {
            let found = world.look(site, 0);
            assert!(found.failed.is_empty(), "{found:?}");
            let [waiting] = &found.waiting[..] else {
                panic!("{found:?}")
            };
            (waiting.url.clone(), waiting.note.clone())
        };
        let approvals = "https://approve.example.org/previews".to_string();
        assert_eq!(one(preview(|_| ()), &both()), (approvals, None));

        let run = "https://github.com/me/widget/actions/runs/1";
        for (field, value) in [
            ("run_attempt", json!(2)),
            ("head_branch", json!("dev")),
            ("event", json!("push")),
            // Another job of it still runs.
            ("status", json!("in_progress")),
            ("path", json!(".github/workflows/release-preview.yml@main")),
        ] {
            let (url, note) = one(preview(|run| run[field] = value.clone()), &both());
            assert_eq!(url, run, "{field}");
            assert!(note.unwrap().contains("can't confirm this one"), "{field}");
        }

        for site in [Fake::default(), site(&[("abc", "1")])] {
            let (url, note) = one(preview(|_| ()), &site);
            assert_eq!(url, run);
            let note = note.unwrap();
            assert!(note.contains("Set PREVIEWS"), "{note}");
            assert!(!note.contains("DEPLOYMENTS"), "{note}");
        }
        // A release site can still be the one that has it.
        let exact = "%5B%22%22%2C%22me%2Fwidget%22%2C%221%2F1%22%5D";
        let (url, note) = one(preview(|_| ()), &site(&[("abc", exact)]));
        assert!(url.starts_with("https://releases.example.org/release?key="));
        assert_eq!(note, None);
    }

    #[test]
    fn other_deployments_dont_go_to_the_approvals_site() {
        let world = World::new(github(pending(0, json!([]))));
        let site = Fake {
            previews: true,
            ..site(&[("abc", "1")])
        };
        let found = world.look(&site, 0);
        assert_eq!(
            found.waiting[0].url,
            "https://releases.example.org/release?key=1"
        );
    }

    #[test]
    fn an_expired_preview_does_not_hide_a_parallel_signing_gate() {
        let mut preview = pending(0, json!([]));
        preview[0]["environment"]["name"] = "release-preview".into();
        let world = World::new(github(preview));
        let mut run = workflow_run(1, "abc", "waiting");
        run["path"] = ".github/workflows/release-preview.yml@refs/heads/main".into();
        run["created_at"] = json!(time(-720));
        world.github.set(WAITING, list(&[run.clone()]));
        world
            .github
            .set(ACTIVE, list(&[run, workflow_run(2, "abc", "in_progress")]));
        world.github.set(
            "repos/me/widget/actions/runs/2/pending_deployments",
            pending(0, json!([])),
        );
        let found = world.look(&Fake::default(), 0);
        assert_eq!(found.others, 1);
        assert_eq!(found.waiting.len(), 1);
        assert_eq!(found.waiting[0].run_id, 2);
        assert!(found.waiting[0].note.is_some());
        assert!(found.failed.is_empty());
    }

    #[test]
    fn after_the_time_it_waits_for_the_app() {
        let world = World::new(github(pending(30, json!([]))));
        let site = site(&[("abc", "1")]);
        let look = |minute| {
            let found = world.look(&site, minute);
            (found.waiting.len(), found.others)
        };
        // It began 12 minutes before.
        assert_eq!([0, 10, 20].map(look), [(0, 1), (0, 1), (1, 0)]);
    }

    #[test]
    fn the_next_environment_has_its_own_time() {
        let world = World::new(github(pending(0, user("me"))));
        assert_eq!(world.look(&Fake::default(), 0).waiting[0].since, time(-12));
        let mut run = workflow_run(1, "abc", "waiting");
        run["updated_at"] = json!(time(1));
        world.github.set(WAITING, list(&[run]));
        let since = |minute| world.look(&Fake::default(), minute).waiting[0].since;
        assert_eq!(since(2), time(-12));
        let mut next = pending(0, user("me"));
        next[0]["environment"]["name"] = "docs".into();
        world.github.set(PENDING, next);
        assert_eq!(since(20), time(1));
    }

    #[test]
    fn other_lists_get_their_turn() {
        let world = World::new(github(pending(0, user("me"))));
        let busy = "repos/me/busy/actions/runs?status=waiting&per_page=100";
        let runs: Vec<_> = (1..=10)
            .map(|id| workflow_run(id, "abc", "waiting"))
            .collect();
        for repo in ["busy", "also"] {
            world.github.set(&busy.replace("busy", repo), list(&runs));
            for id in 1..=10 {
                let path = format!("repos/me/{repo}/actions/runs/{id}/pending_deployments");
                world.github.set(&path, pending(0, user("me")));
            }
            let pulls = format!("repos/me/{repo}/commits/abc/pulls?per_page=30");
            world.github.set(&pulls, json!([]));
            ready(world.store.deploy_changed(&format!("me/{repo}"), time(-2))).unwrap();
        }
        world.look(&Fake::default(), 0);
        let due = ready(world.store.due_deploys(time(0), 9)).unwrap();
        let left: Vec<_> = due.into_iter().map(|due| due.repo).collect();
        assert_eq!(left, ["me/widget"]);
    }

    #[test]
    fn without_the_site_the_page_says_so() {
        let world = World::new(github(pending(0, json!([]))));
        let found = world.look(&Fake::default(), 0);
        assert!(found.waiting[0].url.ends_with("/actions/runs/1"));
        assert!(
            found.waiting[0]
                .note
                .as_ref()
                .unwrap()
                .contains("set DEPLOYMENTS and DEPLOYMENTS_KEY")
        );

        let elsewhere = json!({ "waiting": [{ "repository": "me/widget", "commit": "abc",
            "url": "https://releases.example.org.example.com/" }] });
        for (answer, why) in [
            (bail_("it answered 503"), "can't be read: it answered 503"),
            (Ok(json!({})), "unexpected form"),
            (Ok(elsewhere), "another site"),
        ] {
            let world = World::new(github(pending(0, json!([]))));
            let site = Fake {
                answer: Some(answer),
                ..Fake::default()
            };
            let found = world.look(&site, 0);
            assert_eq!(found.waiting[0].url, "https://releases.example.org/");
            assert!(found.failed[0].why.contains(why), "{found:?}");
            assert!(found.site_error.is_some());
            assert!(world.look(&Fake::default(), 1).site_error.is_none());
            // It is tried again after 5 minutes.
            assert_eq!(ready(world.store.due_deploys(time(4), 9)).unwrap().len(), 0);
            assert_eq!(ready(world.store.due_deploys(time(5), 9)).unwrap().len(), 1);
        }
    }

    fn bail_(why: &str) -> Result<Value> {
        bail!("{why}")
    }

    #[test]
    fn a_repository_that_cant_be_read_is_named() {
        let world = World::new(github(pending(0, user("me"))));
        world.look(&Fake::default(), 0);
        for path in [PENDING, WAITING] {
            world.github.pages.borrow_mut().remove(path);
            ready(world.store.deploy_changed("me/widget", time(9))).unwrap();
            let found = world.look(&Fake::default(), 10);
            // What waited before may still do.
            assert_eq!((found.waiting.len(), found.failed.len()), (1, 1));
            assert_eq!(found.failed[0].repo, "me/widget");
            assert!(found.failed[0].why.contains("404"), "{found:?}");
        }
    }

    #[test]
    fn a_merge_knows_its_deployments() {
        let world = World::new(github(pending(0, user("me"))));
        let from = |site: &Fake, commit: Option<&str>| {
            let pull = DeployedPull {
                number: 7,
                title: "Mine".into(),
            };
            let site = Asked::new(site);
            ready(of_merge(
                &world.github,
                &world.store,
                &site,
                "me/widget",
                commit,
                pull,
                time(0),
            ))
        };
        let of_merge = |commit| from(&Fake::default(), commit);
        assert!(of_merge(Some("abc")).error.unwrap().contains("your name"));
        ready(world.store.save_me("me", time(0))).unwrap();
        assert!(of_merge(None).error.unwrap().contains("merge commit"));
        assert!(of_merge(Some("abc")).error.unwrap().contains("404"));
        let runs = [
            workflow_run(1, "abc", "waiting"),
            workflow_run(2, "abc", "in_progress"),
            workflow_run(3, "abc", "completed"),
        ];
        world.github.set(OF_MERGE, list(&runs));
        world.github.set(
            "repos/me/widget/actions/runs/2/pending_deployments",
            json!([]),
        );
        let found = of_merge(Some("abc"));
        assert_eq!((found.waiting.len(), found.running), (1, 1));
        assert_eq!(found.waiting[0].pull.as_ref().unwrap().title, "Mine");
        assert_eq!(found.error, None);
        // A commit filter includes all statuses. A missing run has not
        // necessarily completed, but a fresh status for the same ID wins.
        world.github.first.borrow_mut().insert(
            OF_MERGE.into(),
            short(&[
                workflow_run(3, "abc", "in_progress"),
                workflow_run(4, "abc", "queued"),
            ]),
        );
        let rechecked = of_merge(Some("abc"));
        assert_eq!(rechecked.running, 2);
        assert_eq!(rechecked.error, None);
        let mut long = list(&runs);
        long["total_count"] = 101.into();
        world.github.set(OF_MERGE, long);
        assert!(
            of_merge(Some("abc"))
                .error
                .unwrap()
                .contains("101 merge commit workflow runs but returned 3")
        );
        // The release there can be the one of another run that waits, which isn't read here.
        world.github.set(PENDING, pending(0, json!([])));
        let found = from(&site(&[("def", "2")]), Some("abc"));
        assert_eq!(found.waiting[0].url, "https://releases.example.org/");
        assert!(found.waiting[0].note.is_some());
    }
}
