//! Finding the user's open pull requests, and seeing how far along they are.
//!
//! Anything unexpected keeps one from being ready. With an app, what was written there is from
//! [`copy::read`], which also knows which review threads are resolved. GitHub's REST API doesn't
//! say that, and the user's login never asks the other one, because it only takes `POST`.
//! [`talk`] describes what counts instead.

use crate::budget::{Lookups, MOST_REQUESTS};
use crate::copy;
use crate::look::{People, Post, User, Word, read};
use crate::work::follow;
use guichet_core::reviews::{announced, has_findings, in_thread};
use guichet_core::{
    Blocker, Facts, PullCopy, RunCheck, Size, Talk, WorkflowRuns, replaced, workflow_runs_of,
};
use guichet_github::GitHub;
use guichet_store::{DuePull, Found, Store};
use jdx_err::{Result, WrapErr, bail};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;

/// The names of the review bots' apps, unless a setting says otherwise.
pub const REVIEWERS: &str = "coderabbitai, cursor, greptile-apps";
/// The check that `guichet-approve` adds, unless a setting says otherwise.
pub const APPROVAL_CHECK: &str = "owner-approval";

const SEARCH_EVERY: SignedDuration = SignedDuration::from_mins(5);
/// Something is running, or has just changed.
const SOON: SignedDuration = SignedDuration::from_mins(5);
const WHILE_READY: SignedDuration = SignedDuration::from_mins(10);
/// A conflict or a check that ran again doesn't show up in the search.
const OTHERWISE: SignedDuration = SignedDuration::from_mins(30);
/// The same if nothing has changed there for a day or longer.
const WHILE_QUIET: SignedDuration = SignedDuration::from_hours(2);
/// What was written is read again after this long, even if GitHub says that nothing
/// changed.
const TALK_LASTS: SignedDuration = SignedDuration::from_hours(1);
/// What a bot wrote within this time belongs to one review.
pub(crate) const SAME_REVIEW: SignedDuration = SignedDuration::from_secs(30);
/// GitHub lists at most 1000 results of a search.
const SEARCH_PAGES: i64 = 10;
/// A longer list of checks or comments isn't read, and counts as unreadable. So one pull
/// request can't use up what a run may ask for.
const MOST_PAGES: i64 = 3;

/// What the user can change.
pub struct Settings<'a> {
    /// The names of machines that GitHub takes for people, with commas.
    pub machines: &'a str,
    /// The names of the review bots' apps, with commas.
    pub reviewers: &'a str,
    /// The name of the check that says that the user has approved a commit.
    pub approval_check: &'a str,
}

impl Settings<'_> {
    fn reviewers(&self) -> impl Iterator<Item = &str> {
        let names = self.reviewers.split(',').map(str::trim);
        names.filter(|name| !name.is_empty())
    }

    /// The name of the review bot, if it is one.
    pub(crate) fn reviewer(&self, name: &str) -> Option<&str> {
        self.reviewers().find(|r| r.eq_ignore_ascii_case(name))
    }

    /// The same for the account that a review bot writes with.
    fn reviewer_account(&self, user: Option<&User>) -> Option<&str> {
        let user = user.filter(|user| user.kind == "Bot")?;
        self.reviewer(user.login.strip_suffix("[bot]")?)
    }
}

/// Search if it is time to, and look at what is due. An `Err` is about the run, or about
/// the last pull request, which is tried again later.
pub async fn run(
    github: &Lookups<impl GitHub>,
    store: &Store,
    settings: &Settings<'_>,
    clock: impl Fn() -> Timestamp,
) -> Result<()> {
    github.begin_second_half();
    if github.is_spent(clock()) {
        return Ok(());
    }
    if store.should_search(clock()).await? {
        let now = clock();
        match search(github, store, now).await {
            Ok((found, partial)) => {
                let next = now + SEARCH_EVERY;
                store.searched(&found, partial, now, next).await?;
            }
            Err(err) => {
                let next = now + SEARCH_EVERY;
                store.search_failed(&format!("{err:#}"), next).await?;
                return Err(err);
            }
        }
    }
    let due = store.due_pulls(clock(), MOST_REQUESTS as usize).await?;
    if due.is_empty() {
        return Ok(());
    }
    let me = github.me(store, clock()).await?;
    let people = People::new(&me, settings.machines);
    for at in &due {
        let now = clock();
        if github.is_spent(now) {
            break;
        }
        match look(github, store, at, &people, settings, &clock).await {
            Ok(Looked::Closed(closed_at)) => store.forget_pull(at, closed_at, now).await?,
            Ok(Looked::Open(facts)) => {
                store
                    .looked_at_pull(at, &facts, now + again(&facts, now))
                    .await?;
            }
            Err(err) => {
                store
                    .pull_failed(at, &format!("{err:#}"), now + OTHERWISE)
                    .await?;
                return Err(err);
            }
        }
    }
    Ok(())
}

/// How long to wait until the next look. The longer nothing has changed, the longer that is,
/// except while it is ready. Then a mistake is worse.
fn again(facts: &Facts, now: Timestamp) -> SignedDuration {
    let quiet = now.duration_since(facts.updated_at);
    let runs = |b: &Blocker| {
        matches!(
            b,
            Blocker::Reviewing(_)
                | Blocker::ChecksRunning(_)
                | Blocker::CheckMissing(_)
                | Blocker::Unknown(_)
        )
    };
    if facts.is_fresh() {
        // Once is enough, but only after that time.
        now.duration_until(facts.settled_at())
            .max(SignedDuration::from_mins(1))
    } else if facts.checks.iter().any(runs) {
        (quiet / 6).clamp(SOON, OTHERWISE)
    } else if !facts.finished {
        (quiet / 6).clamp(SOON, WHILE_QUIET)
    } else if facts.checks.iter().all(Blocker::gave_up) && facts.talk.blockers.is_empty() {
        WHILE_READY
    } else {
        (quiet / 12).clamp(OTHERWISE, WHILE_QUIET)
    }
}

/// All the open pull requests of the user that GitHub shows to guichet, except drafts,
/// and whether some may be missing.
async fn search(
    github: &Lookups<impl GitHub>,
    store: &Store,
    now: Timestamp,
) -> Result<(Vec<Found>, bool)> {
    #[derive(Deserialize)]
    struct Page {
        total_count: usize,
        incomplete_results: bool,
        items: Vec<Hit>,
    }
    #[derive(Deserialize)]
    struct Hit {
        repository_url: String,
        number: u64,
        title: String,
        created_at: Option<Timestamp>,
        updated_at: Timestamp,
    }
    let me = github.me(store, now).await?;
    let query = format!("is:pr+is:open+draft:false+archived:false+author:{me}");
    let mut found: BTreeMap<(String, u64), Found> = BTreeMap::new();
    let mut partial = false;
    for page in 1..=SEARCH_PAGES {
        let path =
            format!("search/issues?q={query}&sort=created&order=asc&per_page=100&page={page}");
        let answer: Page = read(&github.get(&path, None).await?)?;
        partial |= answer.incomplete_results;
        let last = answer.items.len() < 100;
        for hit in answer.items {
            let Some((_, repo)) = hit.repository_url.split_once("/repos/") else {
                bail!("GitHub answered with a repository that guichet doesn't know");
            };
            let pull = Found {
                repo: repo.into(),
                number: hit.number,
                title: hit.title,
                created_at: hit.created_at.map(Timestamp::as_second),
                updated_at: hit.updated_at,
            };
            found.insert((pull.repo.clone(), pull.number), pull);
        }
        if last || page == SEARCH_PAGES {
            partial |= found.len() < answer.total_count;
            break;
        }
    }
    Ok((found.into_values().collect(), partial))
}

#[derive(Deserialize)]
struct PullRequest {
    node_id: Option<String>,
    state: String,
    draft: bool,
    updated_at: Timestamp,
    author_association: String,
    mergeable: Option<bool>,
    mergeable_state: Option<String>,
    #[serde(default, deserialize_with = "copy::is_there")]
    auto_merge: Option<bool>,
    stack: Option<guichet_core::Stack>,
    head: Head,
    base: Base,
    #[serde(flatten)]
    size: Size,
    labels: Vec<Label>,
}

#[derive(Deserialize)]
struct Label {
    name: String,
}

#[derive(Deserialize)]
struct Head {
    sha: String,
}

#[derive(Deserialize)]
struct Base {
    #[serde(rename = "ref")]
    branch: String,
    /// The newest commit of the branch that is part of the pull request.
    sha: String,
    repo: Repository,
}

#[derive(Deserialize)]
struct Repository {
    id: i64,
    /// Its name now. guichet may still know it by an older one.
    full_name: String,
    default_branch: String,
}

enum Looked {
    Open(Box<Facts>),
    Closed(Timestamp),
}

/// See how far along a pull request is, or when it was last updated if closed or a draft.
async fn look(
    github: &Lookups<impl GitHub>,
    store: &Store,
    at: &DuePull,
    people: &People<'_>,
    settings: &Settings<'_>,
    clock: &impl Fn() -> Timestamp,
) -> Result<Looked> {
    let now = clock();
    let path = format!("repos/{}/pulls/{}", at.repo, at.number);
    let answer = follow(github, &path, None).await?;
    let pull: PullRequest = read(&answer)?;
    if pull.state != "open" || pull.draft {
        return Ok(Looked::Closed(pull.updated_at));
    }
    let mut checks = checks(github, &at.repo, &pull.head.sha, settings).await?;
    let copy = match github.has_app() {
        true => read_copy(github, store, at, settings, clock).await?,
        false => None,
    };
    let talk = match (&copy, &at.facts) {
        (Some(copy), _) => talk_in(copy, people, settings, now),
        // Commits, comments, reviews and edits of them all change `updated_at`.
        (None, Some(before))
            if before.updated_at == pull.updated_at
                && !before.is_fresh()
                && now.duration_since(before.talk.read_at) < TALK_LASTS =>
        {
            before.talk.clone()
        }
        _ => talk(github, at, people, settings, now).await?,
    };
    let mut blockers = std::mem::take(&mut checks.blockers);
    let mut check_counts = Some(copy.as_ref().map_or(checks.counts, PullCopy::check_counts));
    let mut changed = || {
        check_counts = None;
        Blocker::Unknown("it changed while guichet looked".into())
    };
    if (copy.as_ref()).is_some_and(|copy| copy.head != pull.head.sha) {
        blockers.push(changed());
    }
    // This is also about the older branch protection, whose rules can't be read.
    let review = copy.as_ref().and_then(|copy| copy.review.as_deref());
    if review.is_some_and(|review| review != "APPROVED") {
        let why = "GitHub requires a review by someone else";
        blockers.push(Blocker::Blocked(why.into()));
    }
    if let Some(blocker) = obstacle(&pull, &checks) {
        blockers.push(blocker);
    }
    // What else is in the way has to be known too if only CI seems to be left, or a review that
    // won't come by itself.
    let is_ci = |blocker: &Blocker| matches!(blocker, Blocker::ChecksRunning(_));
    let only_ci = blockers.iter().all(|b| is_ci(b) || b.gave_up()) && talk.blockers.is_empty();
    let ready = only_ci && blockers.iter().all(Blocker::gave_up);
    let state = pull.mergeable_state.as_deref();
    // Without the approval, GitHub would say that merging is blocked. It can also have been taken
    // back where nothing requires it.
    let mut needs_approval = only_ci.then_some(
        (pull.stack.is_none() || state != Some("clean")) && checks.approved == Some(false),
    );
    if only_ci && state == Some("blocked") {
        let branch = &pull.base.branch;
        let threads = talk.threads > 0;
        let approved = review == Some("APPROVED");
        let (why, requires_approval) = blocked(
            github, &at.repo, branch, &checks, threads, approved, settings,
        )
        .await?;
        blockers.extend(why);
        if requires_approval && checks.approved != Some(true) {
            needs_approval = Some(true);
        }
    }
    if only_ci && pull.author_association != "OWNER" {
        let repo = &pull.base.repo.full_name;
        blockers.extend(match can_merge(github, repo, now).await {
            Ok(true) => None,
            Ok(false) => {
                let why = "only others can merge it in this project";
                Some(Blocker::Blocked(why.into()))
            }
            // The user's own limit can be used up while the app's isn't.
            Err(_) if github.has_app() => {
                let why = "guichet couldn't read whether you may merge it";
                Some(Blocker::Unknown(why.into()))
            }
            Err(err) => return Err(err),
        });
    }
    if ready {
        // There may be a new commit, comment or conflict since the first request.
        let still = follow(github, &path, answer.header("etag")).await?;
        let facts = |p: &PullRequest| {
            let merge = (p.mergeable, p.mergeable_state.clone());
            (
                p.head.sha.clone(),
                p.updated_at,
                merge,
                p.auto_merge,
                p.stack,
            )
        };
        if still.status != 304 && facts(&read(&still)?) != facts(&pull) {
            blockers.push(changed());
        }
    }
    let before = at.facts.as_ref().filter(|f| f.head == pull.head.sha);
    // A push changes `updated_at` too, and the checks begin after it. So the commit is at
    // least as old as both say.
    let pushed = checks
        .began
        .max(Some(pull.updated_at))
        .unwrap_or(now)
        .min(now);
    // REST may omit a request covering the stack from farther up.
    let auto_merge = if pull.stack.is_some()
        && copy
            .as_ref()
            .is_some_and(|c| c.head == pull.head.sha && c.auto_merge == Some(true))
    {
        Some(true)
    } else {
        pull.auto_merge
    };
    let merged_prefix = match pull.stack {
        Some(stack)
            if stack.position > 1
                && pull.base.branch == pull.base.repo.default_branch
                && github.has_app() =>
        {
            copy::Reader::new(github, &at.repo, at.number, clock)
                .merged_prefix(stack, &pull.head.sha)
                .await?
        }
        _ => false,
    };
    let base = pull.base;
    let onto = Some(base.branch).filter(|branch| *branch != base.repo.default_branch);
    let below = match &onto {
        Some(branch) => below(github, &base.repo, branch).await?,
        None => Some(Vec::new()),
    };
    // Normal for a while after a push to the lower one. Approving is refused until then.
    let behind = (below.iter().flatten()).find(|lower| lower.head.sha != base.sha);
    if let Some(lower) = behind {
        let why = format!(
            "it doesn't have the newest commits of #{} yet",
            lower.number
        );
        blockers.push(Blocker::Blocked(why));
    }
    Ok(Looked::Open(Box::new(Facts {
        node_id: pull.node_id,
        base: Some(base.sha),
        repo_id: base.repo.id,
        head_at: before.map_or(pushed, |f| f.head_at.min(pushed)),
        head: pull.head.sha,
        looked_at: now,
        updated_at: pull.updated_at,
        below: below.map(|all| all.iter().map(|lower| lower.number).collect()),
        stack: pull.stack,
        merged_prefix,
        size: Some(pull.size),
        release: pull.labels.iter().any(|label| label.name == "release"),
        onto,
        check_counts,
        finished: checks.finished,
        approved: checks.approved == Some(true),
        needs_approval,
        auto_merge,
        reviewers: checks.reviewers,
        checks: blockers,
        talk,
    })))
}

/// Read all of it, also for everyone who asks for it next. `None` if it isn't public.
async fn read_copy(
    github: &Lookups<impl GitHub>,
    store: &Store,
    at: &DuePull,
    settings: &Settings<'_>,
    clock: &impl Fn() -> Timestamp,
) -> Result<Option<PullCopy>> {
    let before = at.facts.as_ref().map(|facts| (&*facts.head, facts.head_at));
    let began = clock();
    let found = copy::read(github, &at.repo, at.number, before, settings, clock).await;
    if let Err(err) = &found {
        let why = format!("{err:#}");
        store
            .read_failed(&at.repo, at.number, &why, began, None)
            .await?;
    }
    match found.wrap_err("guichet couldn't read what was written")? {
        copy::Found::Copy(copy) => {
            store.save_copy(&at.repo, at.number, &*copy, None).await?;
            Ok(Some(*copy))
        }
        copy::Found::Gone(_) | copy::Found::Pull => {
            store.forget_copy(&at.repo, at.number, clock()).await?;
            Ok(None)
        }
    }
}

/// A pull request that another one is on top of.
#[derive(Deserialize)]
struct Lower {
    number: u64,
    head: LowerHead,
}

#[derive(Deserialize)]
struct LowerHead {
    sha: String,
    /// `None` if the fork is gone.
    repo: Option<LowerRepo>,
}

#[derive(Deserialize)]
struct LowerRepo {
    id: i64,
}

/// The open pull requests that want to merge this branch of the repository, also drafts and
/// those of others. `None` if there are more than guichet reads.
async fn below(
    github: &impl GitHub,
    repo: &Repository,
    branch: &str,
) -> Result<Option<Vec<Lower>>> {
    // With the owner from before a move, GitHub finds nothing, and doesn't say why.
    let name = &repo.full_name;
    let (owner, _) = name.split_once('/').unwrap_or_default();
    let head = escape(branch);
    let path = format!("repos/{name}/pulls?state=open&head={owner}:{head}&per_page=100");
    let answer = follow(github, &path, None).await?;
    let found: Vec<Lower> = read(&answer)?;
    // Only a list with more than one page has links.
    if found.len() >= 100 || answer.header("link").is_some() {
        return Ok(None);
    }
    // The owner can have a fork too, with a branch of the same name.
    let is_here = |lower: &Lower| lower.head.repo.as_ref().is_some_and(|r| r.id == repo.id);
    let here = found.into_iter().filter(is_here);
    Ok(Some(here.collect()))
}

/// The user may push to a repository. An organization's members don't always.
///
/// An app only hears about its own permissions, so this takes the user's login.
async fn can_merge(github: &Lookups<impl GitHub>, repo: &str, now: Timestamp) -> Result<bool> {
    #[derive(Deserialize)]
    struct Answer {
        #[serde(default)]
        permissions: Permissions,
    }
    #[derive(Default, Deserialize)]
    struct Permissions {
        push: bool,
    }
    let answer: Answer = read(&github.get_as_user(&format!("repos/{repo}"), now).await?)?;
    Ok(answer.permissions.push)
}

/// Why GitHub wouldn't merge it, as far as `mergeable_state` says. What `blocked` means
/// takes another request.
fn obstacle(pull: &PullRequest, checks: &Checks) -> Option<Blocker> {
    let state = pull.mergeable_state.as_deref().unwrap_or("unknown");
    match (pull.mergeable, state) {
        (Some(false), _) | (_, "dirty") => Some(Blocker::Conflict),
        (Some(true), "clean" | "has_hooks" | "blocked") => None,
        // An approval that isn't required, and that the user hasn't given or took back.
        (Some(true), "unstable") if checks.approved == Some(false) => None,
        // GitHub counts a cancelled check that a newer one replaced. All others were looked at.
        (Some(true), "unstable") if checks.replaced => None,
        // It is about these.
        (Some(true), "unstable") if !checks.unfinished.is_empty() => None,
        (Some(true), "unstable") => Some(Blocker::Blocked(
            "GitHub says that something hasn't passed".into(),
        )),
        (_, "behind") => Some(Blocker::Blocked("it has to be updated first".into())),
        _ => Some(Blocker::Unknown(
            "GitHub doesn't know yet if it can be merged".into(),
        )),
    }
}

/// What checks and commit statuses say about a commit.
#[derive(Default)]
struct Checks {
    counts: guichet_core::CheckCounts,
    blockers: Vec<Blocker>,
    finished: bool,
    passed: Vec<Named>,
    /// Those that are still running, without those of review bots.
    unfinished: Vec<Named>,
    reviewers: BTreeMap<String, Timestamp>,
    /// `None` if there is no such check.
    approved: Option<bool>,
    /// Whether one was left out, because a newer one took its place.
    replaced: bool,
    /// When the first one began.
    began: Option<Timestamp>,
}

/// A check, and the app that it is from. GitHub doesn't say the app of a commit status.
struct Named {
    name: String,
    app: Option<i64>,
}

/// A check that has to pass before merging.
#[derive(Deserialize)]
struct Required {
    context: String,
    /// Only a check from this app counts.
    #[serde(alias = "app_id")]
    integration_id: Option<i64>,
}

impl Required {
    fn is_in(&self, checks: &[Named]) -> bool {
        // -1 is any app too.
        let app = self.integration_id.filter(|id| *id >= 0);
        checks
            .iter()
            .any(|p| p.name == self.context && (app.is_none() || p.app == app))
    }
}

#[derive(Deserialize)]
struct CheckRun {
    name: String,
    head_sha: String,
    /// Missing until it begins.
    started_at: Option<Timestamp>,
    conclusion: Option<String>,
    app: Option<App>,
    check_suite: Option<Suite>,
    output: Output,
}

#[derive(Deserialize)]
struct Suite {
    id: u64,
}

#[derive(Deserialize)]
struct App {
    id: i64,
    slug: String,
}

#[derive(Deserialize)]
struct Output {
    title: Option<String>,
    summary: Option<String>,
}

async fn checks(
    github: &impl GitHub,
    repo: &str,
    head: &str,
    settings: &Settings<'_>,
) -> Result<Checks> {
    #[derive(Deserialize)]
    struct Runs {
        total_count: usize,
        check_runs: Vec<CheckRun>,
    }
    #[derive(Deserialize)]
    struct Statuses {
        total_count: usize,
        statuses: Vec<Status>,
    }
    #[derive(Deserialize)]
    struct Status {
        context: String,
        state: String,
    }
    let path = format!("repos/{repo}/commits/{head}");
    let mut runs: Vec<CheckRun> = Vec::new();
    for page in 1..=MOST_PAGES {
        let path = format!("{path}/check-runs?per_page=100&page={page}");
        let answer: Runs = read(&follow(github, &path, None).await?)?;
        let last = answer.check_runs.is_empty();
        runs.extend(answer.check_runs);
        if runs.len() >= answer.total_count {
            break;
        }
        if last || page == MOST_PAGES {
            bail!("GitHub didn't list every check");
        }
    }
    let path = format!("{path}/status?per_page=100");
    let statuses: Statuses = read(&follow(github, &path, None).await?)?;
    if statuses.statuses.len() < statuses.total_count {
        bail!("GitHub didn't list every commit status");
    }

    let mut checks = Checks {
        began: runs.iter().filter_map(|run| run.started_at).min(),
        ..Checks::default()
    };
    let known: Vec<_> = (runs.iter())
        .map(|run| RunCheck {
            name: &run.name,
            suite: run.check_suite.as_ref().map(|suite| suite.id),
            cancelled: run.conclusion.as_deref() == Some("cancelled"),
        })
        .collect();
    let mut workflows = WorkflowRuns::default();
    if known.iter().any(|check| check.cancelled) {
        let res = follow(github, &workflow_runs_of(repo, head), None).await?;
        // If GitHub doesn't say, every check counts.
        if res.status == 200 {
            workflows = read(&res)?;
        }
    }
    let replaced = replaced(&known, &workflows.workflow_runs);
    let mut failed = Vec::new();
    for (run, replaced) in runs.into_iter().zip(replaced) {
        if run.head_sha != head {
            bail!("GitHub answered with another commit");
        }
        if replaced {
            checks.replaced = true;
            continue;
        }
        let conclusion = run.conclusion.as_deref();
        checks.counts.total += 1;
        match conclusion {
            None => checks.counts.running += 1,
            Some("success" | "neutral" | "skipped") => {}
            Some(_) => checks.counts.failed += 1,
        }
        let slug = run.app.as_ref().map_or("", |app| &app.slug);
        let app = run.app.as_ref().map(|app| app.id);
        if run.name == settings.approval_check {
            checks.approved = Some(conclusion == Some("success"));
        } else if let Some(name) = settings.reviewer(slug) {
            // One that hasn't begun doesn't show that the bot still reviews here.
            let started = run.started_at.unwrap_or(Timestamp::UNIX_EPOCH);
            let began = checks.reviewers.entry(name.into()).or_insert(started);
            *began = started.max(*began);
            checks.finished |= conclusion.is_some();
            let output = &run.output;
            let (title, summary) = (output.title.as_deref(), output.summary.as_deref());
            let unfinished = match conclusion {
                None => Some(Blocker::Reviewing(name.into())),
                Some(conclusion) => unreviewed(slug, conclusion, title, summary).map(|why| {
                    match gives_up(slug, conclusion, title) {
                        true => Blocker::GaveUp(name.into(), why),
                        false => Blocker::Unreviewed(name.into(), why),
                    }
                }),
            };
            // GitHub counts it as passed.
            let gave_up = unfinished.as_ref().is_some_and(Blocker::gave_up);
            // GitHub's rules can require it too.
            if unfinished.is_none() && conclusion == Some("failure") {
                failed.push(run.name);
            } else if unfinished.is_none() || gave_up {
                checks.passed.push(Named {
                    name: run.name,
                    app,
                });
            }
            checks.blockers.extend(unfinished);
        } else {
            checks.finished |= conclusion.is_some();
            match conclusion {
                None => checks.unfinished.push(Named {
                    name: run.name,
                    app,
                }),
                Some("success" | "neutral" | "skipped") => {
                    checks.passed.push(Named {
                        name: run.name,
                        app,
                    });
                }
                Some(_) => failed.push(run.name),
            }
        }
    }
    for Status { context, state } in statuses.statuses {
        checks.counts.total += 1;
        checks.counts.running += usize::from(state == "pending");
        checks.counts.failed += usize::from(!matches!(state.as_str(), "success" | "pending"));
        checks.finished |= state != "pending";
        match state.as_str() {
            "pending" => checks.unfinished.push(Named {
                name: context,
                app: None,
            }),
            "success" => checks.passed.push(Named {
                name: context,
                app: None,
            }),
            _ => failed.push(context),
        }
    }
    if !failed.is_empty() {
        checks.blockers.push(Blocker::ChecksFailed(failed));
    }
    if !checks.unfinished.is_empty() {
        let running = checks.unfinished.len();
        checks.blockers.push(Blocker::ChecksRunning(running));
    }
    Ok(checks)
}

/// Why the check of a review bot has ended without a finished review.
///
/// The conclusion doesn't tell. CodeRabbit is `neutral` when it is rate-limited, and
/// Bugbot when it has findings. So only what is known to mean a review is one.
pub(crate) fn unreviewed(
    app: &str,
    conclusion: &str,
    title: Option<&str>,
    summary: Option<&str>,
) -> Option<String> {
    let title = title.unwrap_or_default();
    let summary = summary.unwrap_or_default();
    let done = match conclusion {
        "success" => true,
        "failure" => guichet_core::reviews::below_threshold(app, title),
        // Bugbot. Its findings have threads.
        "neutral" => ["completed review", "no file changed since the last review"]
            .iter()
            .any(|result| summary.contains(result)),
        // CodeRabbit. The user has decided that it doesn't review these.
        "skipped" => matches!(
            title,
            "No files to review" | "Review skipped: ignored keyword in the PR title"
        ),
        _ => false,
    };
    let why = if title.is_empty() { conclusion } else { title };
    (!done).then(|| why.chars().take(100).collect())
}

/// Whether a review that didn't happen stays like that until someone asks for it. CodeRabbit
/// doesn't come back by itself after these. Anything else could still change, or is unknown.
fn gives_up(app: &str, conclusion: &str, title: Option<&str>) -> bool {
    app == "coderabbitai"
        && matches!(conclusion, "neutral" | "skipped")
        && matches!(title, Some("Review paused" | "Review rate limited"))
}

/// GitHub doesn't allow merging, although no check has failed. That is fine if only the
/// user's approval or a check that is still running is missing. Any rule that could be another
/// reason counts as one, because GitHub doesn't say which it is. Also whether the user's approval is
/// required, which is only sure if there is no such reason.
async fn blocked(
    github: &impl GitHub,
    repo: &str,
    branch: &str,
    checks: &Checks,
    has_threads: bool,
    is_approved: bool,
    settings: &Settings<'_>,
) -> Result<(Option<Blocker>, bool)> {
    #[derive(Deserialize)]
    struct Rule {
        #[serde(rename = "type")]
        kind: String,
        #[serde(default)]
        parameters: Option<Parameters>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Parameters {
        required_status_checks: Vec<Required>,
        strict_required_status_checks_policy: bool,
        required_reviewers: Vec<serde::de::IgnoredAny>,
        required_review_thread_resolution: bool,
        required_approving_review_count: i64,
        require_code_owner_review: bool,
        require_last_push_approval: bool,
    }
    let blocked = |why: String| Ok((Some(Blocker::Blocked(why)), false));
    let hasnt_passed = |name: &str| blocked(format!("the required check {name} hasn't passed"));
    let is_running = !checks.unfinished.is_empty();
    // A job only shows up on GitHub once those that it needs have ended.
    let (mut awaited, mut missing) = (false, None);
    let branch = escape(branch);
    let path = format!("repos/{repo}/rules/branches/{branch}?per_page=100");
    let answer = follow(github, &path, None).await?;
    let rules: Vec<Rule> = read(&answer)?;
    // Only a list with more than one page has links. The last page can be missing there.
    if rules.len() >= 100 || answer.header("link").is_some() {
        return blocked("it has more rules than guichet reads".into());
    }
    let mut approval = false;
    for Rule { kind, parameters } in rules {
        match kind.as_str() {
            // These don't get in the way of merging, or are looked at below.
            "creation"
            | "deletion"
            | "non_fast_forward"
            | "required_linear_history"
            | "required_status_checks"
            | "pull_request" => {}
            _ => return blocked(format!("GitHub's rule {kind} may not allow merging it")),
        }
        let rule = parameters.unwrap_or_default();
        for check in rule.required_status_checks {
            if check.context == settings.approval_check {
                approval = true;
            } else if check.is_in(&checks.unfinished) {
                awaited = true;
            } else if !check.is_in(&checks.passed) {
                if !is_running {
                    return hasnt_passed(&check.context);
                }
                missing.get_or_insert(check.context);
            }
        }
        if rule.strict_required_status_checks_policy {
            return blocked("it may have to be updated first".into());
        }
        if rule.required_review_thread_resolution && has_threads {
            return blocked("a review thread may have to be resolved first".into());
        }
        // GitHub's verdict may not cover the last two.
        let is_approval_missing = !is_approved
            && (rule.required_approving_review_count > 0 || rule.require_code_owner_review);
        if is_approval_missing
            || rule.require_last_push_approval
            || !rule.required_reviewers.is_empty()
        {
            return blocked("GitHub may require a review by someone else".into());
        }
    }
    let unexplained =
        || blocked("GitHub doesn't allow merging it, and guichet can't see why".into());
    if !approval && !is_running {
        return unexplained();
    }

    // The older branch protection isn't in the rules. Without an administrator's token,
    // GitHub only shows which checks it requires.
    #[derive(Deserialize)]
    struct Branch {
        protection: Protection,
    }
    #[derive(Deserialize)]
    struct Protection {
        required_status_checks: Classic,
    }
    #[derive(Deserialize)]
    struct Classic {
        checks: Vec<Required>,
    }
    let path = format!("repos/{repo}/branches/{branch}");
    let answer: Branch = read(&follow(github, &path, None).await?)?;
    for check in answer.protection.required_status_checks.checks {
        if check.context == settings.approval_check {
            approval = true;
        } else if check.is_in(&checks.unfinished) {
            awaited = true;
        } else if !check.is_in(&checks.passed) {
            if !is_running {
                return hasnt_passed(&check.context);
            }
            missing.get_or_insert(check.context);
        }
    }
    if !approval && !awaited && missing.is_none() {
        return unexplained();
    }
    Ok((missing.map(Blocker::CheckMissing), approval))
}

/// A branch's name as a part of a path.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(byte.into()),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// A comment or a review, with its text.
#[derive(Deserialize)]
struct Text {
    #[serde(flatten)]
    post: Post,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    updated_at: Option<Timestamp>,
    /// Only a review has one.
    #[serde(default)]
    state: Option<String>,
}

/// A comment on the code.
#[derive(Deserialize)]
struct Remark {
    id: i64,
    /// The first comment of its thread.
    #[serde(default)]
    in_reply_to_id: Option<i64>,
    user: Option<User>,
    created_at: Timestamp,
    body: String,
}

/// A review thread, with the oldest comment first.
struct Thread {
    remarks: Vec<Remark>,
    /// `None` if GitHub didn't say.
    resolved: Option<bool>,
}

impl Thread {
    /// This bot began it with that review. GitHub creates both within a second or so, in
    /// any order.
    fn is_of(&self, review: &Text, name: &str, settings: &Settings<'_>) -> bool {
        let (Some(first), Some(at)) = (self.remarks.first(), review.post.created_at) else {
            return false;
        };
        settings.reviewer_account(first.user.as_ref()) == Some(name)
            && first.created_at.duration_since(at).abs() <= SAME_REVIEW
    }

    /// How many findings CodeRabbit wrote into it.
    fn findings(&self) -> usize {
        in_thread(self.remarks.first().map_or("", |first| &first.body))
    }
}

/// Read what was written, and find what is still open:
///
/// - A review thread, until it is resolved. If GitHub doesn't say that, until the user had the
///   last word in it, or the bot that began it says that it is done.
/// - Findings that a review bot wrote in a review or a comment without a thread, until
///   the user has written about them.
/// - A person who had the last word, or whose latest review asks for changes.
async fn talk(
    github: &impl GitHub,
    at: &DuePull,
    people: &People<'_>,
    settings: &Settings<'_>,
    now: Timestamp,
) -> Result<Talk> {
    let DuePull { repo, number, .. } = at;
    let remarks: Vec<Remark> =
        all(github, &format!("repos/{repo}/pulls/{number}/comments")).await?;
    let mut texts: Vec<Text> = all(github, &format!("repos/{repo}/pulls/{number}/reviews")).await?;
    texts.extend(all(github, &format!("repos/{repo}/issues/{number}/comments")).await?);

    let mut threads: BTreeMap<i64, Vec<Remark>> = BTreeMap::new();
    for remark in remarks {
        let thread = remark.in_reply_to_id.unwrap_or(remark.id);
        threads.entry(thread).or_default().push(remark);
    }
    let threads = threads.into_values().map(|mut remarks| {
        remarks.sort_by_key(|remark| remark.id);
        Thread {
            remarks,
            resolved: None,
        }
    });
    Ok(judge_talk(threads.collect(), texts, people, settings, now))
}

/// Whether someone or a review bot still waits for an answer in it.
pub(crate) fn is_unanswered(
    copy: &PullCopy,
    me: &str,
    settings: &Settings<'_>,
    now: Timestamp,
) -> bool {
    let people = People::new(me, settings.machines);
    !talk_in(copy, &people, settings, now).blockers.is_empty()
}

/// The same for what is in a copy.
fn talk_in(copy: &PullCopy, people: &People<'_>, settings: &Settings<'_>, now: Timestamp) -> Talk {
    let user = |post: &guichet_core::Post| {
        let by = post.by.as_ref()?;
        // Only the REST API adds this to a bot's name.
        let suffix = if by.kind == "Bot" { "[bot]" } else { "" };
        Some(User {
            login: format!("{}{suffix}", by.name),
            kind: by.kind.clone(),
        })
    };
    let text = |post: &guichet_core::Post, state: Option<&String>| Text {
        post: Post {
            user: user(post),
            created_at: Some(post.at),
            body: None,
        },
        body: Some(post.body.clone()),
        updated_at: post.edited_at,
        state: state.cloned(),
    };
    let remark = |post: &guichet_core::Post| Remark {
        id: 0,
        in_reply_to_id: None,
        user: user(post),
        created_at: post.at,
        body: post.body.clone(),
    };
    let threads = copy.threads.iter().map(|thread| Thread {
        remarks: thread.posts.iter().map(remark).collect(),
        resolved: Some(thread.resolved),
    });
    let reviews = (copy.reviews.iter()).map(|review| text(&review.post, Some(&review.state)));
    let comments = copy
        .comments
        .iter()
        .map(|comment| text(&comment.post, None));
    let texts = reviews.chain(comments).collect();
    judge_talk(threads.collect(), texts, people, settings, now)
}

fn judge_talk(
    threads: Vec<Thread>,
    mut texts: Vec<Text>,
    people: &People<'_>,
    settings: &Settings<'_>,
    now: Timestamp,
) -> Talk {
    let mut reviewers: BTreeMap<String, Timestamp> = BTreeMap::new();
    let remarked = threads
        .iter()
        .flat_map(|thread| &thread.remarks)
        .map(|r| (r.user.as_ref(), Some(r.created_at)));
    let written = texts
        .iter()
        .map(|t| (t.post.user.as_ref(), t.post.created_at));
    for (user, at) in remarked.chain(written) {
        if let (Some(name), Some(at)) = (settings.reviewer_account(user), at) {
            let last = reviewers.entry(name.into()).or_insert(at);
            *last = at.max(*last);
        }
    }

    let mut blockers = Vec::new();
    let unresolved = threads.iter().filter(|t| t.resolved != Some(true)).count();
    let open = threads.iter().filter(|t| is_open(t, people)).count();
    if open > 0 {
        blockers.push(Blocker::Threads(open));
    }

    // The user's last answer to findings without a thread.
    let answered = texts
        .iter()
        .filter(|text| people.is_mine(&text.post) && answers(text, &reviewers))
        .filter_map(|text| text.post.created_at)
        .max();
    let mut findings: Vec<&str> = Vec::new();
    for text in &texts {
        let Some(name) = settings.reviewer_account(text.post.user.as_ref()) else {
            continue;
        };
        // A bot can add findings to a comment that it wrote before.
        let written = text.updated_at.max(text.post.created_at);
        let is_new = answered.is_none_or(|answered| written.is_none_or(|at| at >= answered));
        let body = text.body.as_deref().unwrap_or_default();
        // CodeRabbit says how many findings with a thread it has. If there are others, one
        // may be without a thread. One that could be of two reviews is of none.
        let has_all = || {
            let announces = |text: &&Text| {
                text.state.is_some()
                    && settings.reviewer_account(text.post.user.as_ref()) == Some(name)
                    && announced(text.body.as_deref().unwrap_or_default()) > 0
            };
            let is_own = |thread: &&Thread| {
                let of = |review: &&Text| thread.is_of(review, name, settings);
                of(&text) && texts.iter().filter(announces).filter(of).count() == 1
            };
            let own = threads.iter().filter(is_own).map(Thread::findings);
            announced(body) == 0 || own.sum::<usize>() == announced(body)
        };
        if is_new
            && !findings.contains(&name)
            && (has_findings(body, text.state.is_some()) || !has_all())
        {
            findings.push(name);
        }
    }
    blockers.extend(
        findings
            .into_iter()
            .map(|name| Blocker::Findings(name.into())),
    );

    // Someone's approval without a text isn't a word.
    let mut opinions: BTreeMap<String, bool> = BTreeMap::new();
    let mut last: Option<Word> = None;
    texts.sort_by_key(|text| text.post.created_at);
    for text in texts {
        let state = text.state.unwrap_or_default();
        let silent = state == "APPROVED" && text.body.as_deref().unwrap_or_default().is_empty();
        let Some(word) = people.word(text.post) else {
            continue;
        };
        if matches!(&*state, "APPROVED" | "DISMISSED" | "CHANGES_REQUESTED") {
            opinions.insert(word.who.clone(), state == "CHANGES_REQUESTED");
        }
        if !silent {
            last = Some(word);
        }
    }
    let waiting = last.filter(|word| !people.is_me(word)).map(|word| word.who);
    let against = opinions.into_iter().find(|(_, against)| *against);
    let person = waiting.or(against.map(|(who, _)| who));
    blockers.extend(person.map(Blocker::Person));
    Talk {
        read_at: now,
        blockers,
        reviewers,
        threads: unresolved,
    }
}

/// Every entry of a list, or an error.
async fn all<T: DeserializeOwned>(github: &impl GitHub, path: &str) -> Result<Vec<T>> {
    let mut entries = Vec::new();
    for page in 1..=MOST_PAGES {
        let path = format!("{path}?per_page=100&page={page}");
        let more: Vec<T> = read(&follow(github, &path, None).await?)
            .wrap_err("guichet couldn't read what was written")?;
        let last = more.len() < 100;
        entries.extend(more);
        if last {
            return Ok(entries);
        }
    }
    bail!("there are too many comments")
}

fn is_open(thread: &Thread, people: &People<'_>) -> bool {
    if let Some(resolved) = thread.resolved {
        return !resolved;
    }
    let (Some(first), Some(last)) = (thread.remarks.first(), thread.remarks.last()) else {
        return false;
    };
    let by = |remark: &Remark| remark.user.as_ref().map(|user| user.login.clone());
    let bot = first.user.as_ref().is_some_and(|user| user.kind == "Bot");
    // CodeRabbit writes these into its own comments.
    let done = bot
        && (first.body.contains("<review_comment_addressed>")
            || by(first) == by(last) && last.body.contains("<review_comment_withdrawn>"));
    let mine = last
        .user
        .as_ref()
        .is_some_and(|user| people.is_my_name(&user.login));
    !(done || mine)
}

/// The user writes about a review here, and doesn't just give a bot a command.
fn answers(text: &Text, reviewers: &BTreeMap<String, Timestamp>) -> bool {
    let body = text.body.as_deref().unwrap_or_default().to_lowercase();
    let about = |name: &str| {
        let name = name.to_lowercase();
        body.contains(name.trim_end_matches("ai").trim_end_matches("-apps"))
    };
    !body.trim_start().starts_with(['@', '/'])
        && (body.contains("finding") || reviewers.keys().any(|name| about(name)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::copy::example;
    use guichet_core::PullState::{self, *};
    use guichet_github::Response;
    use guichet_store::{Pulls, ready};
    use serde_json::{Value, json};
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    const PULL: &str = "repos/example/widget/pulls/7";
    const RUNS: &str = "repos/example/widget/commits/abc/check-runs?per_page=100&page=1";
    const STATUS: &str = "repos/example/widget/commits/abc/status?per_page=100";
    const THREADS: &str = "repos/example/widget/pulls/7/comments?per_page=100&page=1";
    const REVIEWS: &str = "repos/example/widget/pulls/7/reviews?per_page=100&page=1";
    const COMMENTS: &str = "repos/example/widget/issues/7/comments?per_page=100&page=1";
    const RULES: &str = "repos/example/widget/rules/branches/main?per_page=100";
    const BRANCH: &str = "repos/example/widget/branches/main";
    const SEARCH: &str = "search/issues?q=is:pr+is:open+draft:false+archived:false+author:me&sort=created&order=asc&per_page=100&page=1";
    const START: i64 = 1_800_000_000;

    fn time(minute: i64) -> Timestamp {
        Timestamp::from_second(START + minute * 60).unwrap()
    }

    /// GitHub with one pull request that is ready.
    struct World {
        pages: RefCell<HashMap<String, Value>>,
        requests: RefCell<Vec<String>>,
        /// Answer this path differently from the second time on.
        later: RefCell<Option<(String, Value)>>,
        left: Cell<i64>,
        /// The rules go on, on another page.
        more_rules: Cell<bool>,
        /// What GraphQL answers.
        graph: RefCell<Value>,
        store: Store,
    }

    impl GitHub for World {
        async fn get(&self, path: &str, _: Option<&str>) -> Result<Response> {
            self.requests.borrow_mut().push(path.into());
            let body = self.pages.borrow().get(path).cloned();
            if let Some((_, page)) = self.later.borrow_mut().take_if(|(p, _)| p == path) {
                self.pages.borrow_mut().insert(path.into(), page);
            }
            let status = match &body {
                Some(Value::Null) => 500,
                Some(_) => 200,
                None => 404,
            };
            let mut headers = vec![
                ("x-ratelimit-limit", "5000".into()),
                ("x-ratelimit-remaining", self.left.get().to_string()),
            ];
            if path == RULES && self.more_rules.get() {
                let next = r#"<https://api.github.com/example?page=2>; rel="next""#;
                headers.push(("link", next.into()));
            }
            let body = body.unwrap_or_default().to_string();
            Ok(Response::new(status, &headers, body))
        }

        async fn query(&self, _: &str) -> Result<Response> {
            self.requests.borrow_mut().push("graphql".into());
            let body = self.graph.borrow().to_string();
            Ok(Response::new(200, &[], body))
        }
    }

    fn user(name: &str) -> Value {
        let kind = if name.ends_with("[bot]") {
            "Bot"
        } else {
            "User"
        };
        json!({ "login": name, "type": kind })
    }

    fn run(app: &str, name: &str, conclusion: Option<&str>, title: &str) -> Value {
        json!({ "name": name, "head_sha": "abc", "started_at": time(-60), "conclusion": conclusion, "app": { "id": app.len(), "slug": app },
            "output": { "title": title, "summary": null } })
    }

    fn classic(checks: Value) -> Value {
        json!({ "protection": { "required_status_checks": { "checks": checks } } })
    }

    fn test_run(conclusion: Option<&str>) -> Value {
        run("github-actions", "test", conclusion, "")
    }

    fn rabbit(conclusion: Option<&str>, title: &str) -> Value {
        run("coderabbitai", "CodeRabbit", conclusion, title)
    }

    fn runs(list: &[Value]) -> Value {
        json!({ "total_count": list.len(), "check_runs": list })
    }

    fn remark(id: i64, thread: Option<i64>, by: &str, body: &str) -> Value {
        json!({ "id": id, "in_reply_to_id": thread, "user": user(by),
            "created_at": time(-70), "body": body })
    }

    /// A comment, or a review if it has a state.
    fn text(by: &str, minute: i64, state: Option<&str>, body: &str) -> Value {
        match state {
            Some(state) => {
                json!({ "user": user(by), "submitted_at": time(minute), "state": state, "body": body })
            }
            None => {
                json!({ "user": user(by), "created_at": time(minute), "updated_at": time(minute), "body": body })
            }
        }
    }

    impl World {
        fn new() -> Self {
            let world = Self {
                pages: RefCell::default(),
                requests: RefCell::default(),
                later: RefCell::default(),
                left: Cell::new(5000),
                more_rules: Cell::new(false),
                graph: RefCell::new(example::reply(example::pull("abc"))),
                store: Store::in_memory().unwrap(),
            };
            world.answer("user", user("me"));
            world.answer(SEARCH, search(&[(7, -60)]));
            world.answer(PULL, pull());
            let checks = [
                test_run(Some("success")),
                rabbit(Some("success"), "Finished"),
            ];
            world.answer(RUNS, runs(&checks));
            world.answer(STATUS, json!({ "total_count": 0, "statuses": [] }));
            world.answer(BRANCH, classic(json!([])));
            for path in [THREADS, REVIEWS, COMMENTS] {
                world.answer(path, json!([]));
            }
            world
        }

        fn answer(&self, path: &str, body: Value) {
            self.pages.borrow_mut().insert(path.into(), body);
        }

        fn change(&self, path: &str, change: Value) {
            let mut pages = self.pages.borrow_mut();
            let page = pages.get_mut(path).unwrap().as_object_mut().unwrap();
            page.extend(change.as_object().unwrap().clone());
        }

        /// Run once, and say what was asked for.
        fn run(&self, minute: i64) -> Result<Vec<String>> {
            self.requests.borrow_mut().clear();
            let settings = Settings {
                machines: "robot",
                reviewers: REVIEWERS,
                approval_check: APPROVAL_CHECK,
            };
            let clock = || time(minute);
            let github = Lookups::new(self, None, clock());
            ready(super::run(&github, &self.store, &settings, clock))?;
            Ok(self.requests.borrow().clone())
        }

        fn pulls(&self, minute: i64) -> Pulls {
            let hours = SignedDuration::from_hours(4);
            ready(self.store.pulls(hours, time(minute))).unwrap()
        }

        fn now(&self, minute: i64) -> (PullState, String) {
            let pulls = self.pulls(minute);
            let mut all = (pulls.ready.into_iter().chain(pulls.ci))
                .chain(pulls.unreviewed)
                .chain(pulls.stuck)
                .chain(pulls.rest);
            let pull = all.next().unwrap();
            (pull.state, pull.why.join("; "))
        }

        /// Its state once the commit isn't new anymore.
        fn state(&self) -> (PullState, String) {
            // A look that fails is part of some tests.
            let _ = self.run(0);
            let _ = self.run(5);
            self.now(5)
        }
    }

    fn pull() -> Value {
        json!({ "state": "open", "draft": false, "updated_at": time(-60),
            "author_association": "OWNER", "mergeable": true,
            "mergeable_state": "clean", "additions": 41, "deletions": 9, "labels": [],
            "head": { "sha": "abc" },
            "base": { "ref": "main", "sha": "low", "repo": { "id": 5, "full_name": "example/widget", "default_branch": "main" } } })
    }

    fn search(list: &[(u64, i64)]) -> Value {
        let items = list.iter().map(|(number, minute)| {
            json!({ "repository_url": "https://api.github.com/repos/example/widget",
                "number": number, "title": "Example", "updated_at": time(*minute) })
        });
        json!({ "total_count": list.len(), "incomplete_results": false,
            "items": items.collect::<Vec<_>>() })
    }

    #[test]
    fn it_knows_the_size_what_is_below_and_a_release() {
        let seen = |change: Value| {
            let world = World::new();
            world.change(PULL, change);
            // It has moved. For the old owner, GitHub finds nothing.
            let old = "repos/example/widget/pulls?state=open&head=example:a%2Fb&per_page=100";
            world.answer(old, json!([]));
            world.answer(
                "repos/new/widget/pulls?state=open&head=new:a%2Fb&per_page=100",
                json!([
                    { "number": 5, "draft": true, "head": { "sha": "low", "repo": { "id": 5 } } },
                    { "number": 6, "head": { "sha": "low", "repo": { "id": 5 } } },
                    // Branches with the same name in a fork, and in one that is gone.
                    { "number": 7, "head": { "sha": "low", "repo": { "id": 8 } } },
                    { "number": 8, "head": { "sha": "low", "repo": null } },
                ]),
            );
            world.run(0).unwrap();
            let far = Timestamp::from_second(i64::from(u32::MAX)).unwrap();
            let mut due = ready(world.store.due_pulls(far, 9)).unwrap();
            due.remove(0).facts
        };
        let facts = seen(json!({})).unwrap();
        let size = facts.size.unwrap();
        assert_eq!((size.additions, size.deletions), (41, 9));
        assert_eq!((facts.below, facts.release), (Some(vec![]), false));
        assert_eq!(facts.stack, None);
        let stacked = json!({ "stack": { "number": 31, "position": 1, "size": 3 } });
        let stack = seen(stacked).unwrap().stack.unwrap();
        assert_eq!((stack.number, stack.position, stack.size), (31, 1, 3));
        let release = json!({ "labels": [{ "name": "bug" }, { "name": "release" }] });
        assert!(seen(release).unwrap().release);
        let onto = |branch| json!({ "base": { "ref": branch, "sha": "low", "repo": { "id": 5, "full_name": "new/widget", "default_branch": "main" } } });
        let facts = seen(onto("a/b")).unwrap();
        assert_eq!(
            (facts.onto.as_deref(), facts.below),
            (Some("a/b"), Some(vec![5, 6]))
        );
    }

    #[test]
    fn it_isnt_ready_without_the_newest_commits_of_what_is_below() {
        let with = |newest: &str| {
            let world = World::new();
            let onto = json!({ "ref": "a", "sha": "low", "repo": { "id": 5, "full_name": "example/widget", "default_branch": "main" } });
            world.change(PULL, json!({ "base": onto }));
            world.answer(
                "repos/example/widget/pulls?state=open&head=example:a&per_page=100",
                json!([{ "number": 6, "head": { "sha": newest, "repo": { "id": 5 } } }]),
            );
            world.run(0).unwrap();
            world.now(0)
        };
        let why = "it doesn't have the newest commits of #6 yet";
        assert_eq!(with("new"), (Settled, why.into()));
        // #6 itself isn't known here, so it still isn't ready, but not because of this.
        assert!(!with("low").1.contains(why));
    }

    #[test]
    fn it_isnt_ready_on_top_of_more_than_guichet_reads() {
        let world = World::new();
        let onto = json!({ "ref": "a/b", "sha": "low", "repo": { "id": 5, "full_name": "example/widget", "default_branch": "main" } });
        world.change(PULL, json!({ "base": onto }));
        let below = "repos/example/widget/pulls?state=open&head=example:a%2Fb&per_page=100";
        let many = |n: u64| {
            (100..100 + n)
                .map(|n| json!({ "number": n, "head": { "sha": "low", "repo": null } }))
                .collect()
        };
        world.answer(below, Value::Array(many(100)));
        world.run(0).unwrap();
        world.run(5).unwrap();
        let why = world.now(5).1;
        assert!(
            why.contains("doesn't know everything that it is on top of"),
            "{why}"
        );
        assert!(world.pulls(5).ready.is_empty());
    }

    #[test]
    fn a_new_commit_isnt_ready_right_away() {
        let world = World::new();
        world.answer(SEARCH, search(&[(7, -1)]));
        world.change(PULL, json!({ "updated_at": time(-1) }));
        // GitHub may not show all of it yet.
        assert_eq!(world.run(0).unwrap(), ["user", SEARCH]);
        assert_eq!(world.run(1).unwrap().len(), 8);
        assert_eq!(world.now(1), (Working, "it has just changed".into()));
        assert!(world.run(3).unwrap().is_empty());
        let late = "it had just changed when guichet looked";
        assert_eq!(world.now(4), (Working, late.into()));
        // What was written is read again, as long as something may still arrive.
        assert_eq!(world.run(4).unwrap().len(), 8);
        assert_eq!(world.now(4), (Ready, String::new()));
        assert_eq!(world.pulls(4).ready[0].name, "example/widget#7");

        // Another commit, before guichet looks: the search says that something changed.
        world.answer(SEARCH, search(&[(7, 9)]));
        world.change(
            PULL,
            json!({ "head": { "sha": "def" }, "updated_at": time(9) }),
        );
        world.answer(&RUNS.replace("abc", "def"), runs(&[]));
        world.answer(
            &STATUS.replace("abc", "def"),
            json!({ "total_count": 0, "statuses": [] }),
        );
        world.run(10).unwrap();
        assert_eq!(world.now(10).1, "it changed after guichet's last look");
        world.run(11).unwrap();
        let (state, why) = world.now(11);
        assert_eq!(state, Working);
        assert!(
            why.contains("no check of the newest commit has finished"),
            "{why}"
        );
        // No review of it has begun either.
        assert!(
            why.contains("coderabbitai hasn't reviewed the newest commit"),
            "{why}"
        );
        world.run(20).unwrap();
        assert_eq!(world.now(20).0, Working);
    }

    #[test]
    fn search_fills_in_creation_time_even_without_a_new_update() {
        let world = World::new();
        world.run(0).unwrap();
        assert_eq!(world.pulls(0).ready[0].created_at, None);
        let mut page = search(&[(7, -60)]);
        page["items"][0]["created_at"] = json!(time(-100));
        world.answer(SEARCH, page);
        world.run(15).unwrap();
        assert_eq!(
            world.pulls(15).ready[0].created_at,
            Some(time(-100).as_second())
        );
    }

    #[test]
    fn an_old_one_is_ready_at_the_first_look() {
        let world = World::new();
        assert_eq!(world.run(0).unwrap().len(), 9);
        assert_eq!(world.now(0), (Ready, String::new()));
        // Unless its checks have only just begun, whatever GitHub says about the rest.
        let world = World::new();
        let mut test = test_run(Some("success"));
        test["started_at"] = json!(time(-2));
        world.answer(RUNS, runs(&[test]));
        world.run(0).unwrap();
        assert_eq!(world.now(0), (Working, "it has just changed".into()));
        world.run(3).unwrap();
        assert_eq!(world.now(3).0, Ready);
    }

    #[test]
    fn what_is_quiet_is_looked_at_less_often() {
        // When it is looked at after the first time.
        let looks = |hours: i64, change: Value, conclusion: Option<&str>| {
            let world = World::new();
            world.answer(SEARCH, search(&[(7, -60 * hours)]));
            world.change(PULL, json!({ "updated_at": time(-60 * hours) }));
            world.change(PULL, change);
            world.answer(RUNS, runs(&[test_run(conclusion)]));
            let looks = |minute: &i64| world.run(*minute).unwrap().iter().any(|path| path == PULL);
            (0..=130).filter(looks).skip(1).take(2).collect::<Vec<_>>()
        };
        assert_eq!(looks(1, json!({}), Some("failure")), [30, 60]);
        assert_eq!(looks(48, json!({}), Some("failure")), [120]);
        assert_eq!(looks(48, json!({}), None), [30, 60]);
        assert_eq!(
            looks(48, json!({ "mergeable": null }), Some("success")),
            [30, 60]
        );
        // Being wrong is worst while it is ready.
        assert_eq!(looks(48, json!({}), Some("success")), [10, 20]);
    }

    #[test]
    fn a_commit_during_the_look_is_noticed() {
        let world = World::new();
        let mut later = pull();
        later["head"]["sha"] = "def".into();
        *world.later.borrow_mut() = Some((PULL.into(), later));
        world.run(0).unwrap();
        assert_eq!(
            world.now(0),
            (Working, "it changed while guichet looked".into())
        );
    }

    #[test]
    fn a_change_that_guichet_hasnt_looked_at_is_not_ready() {
        let world = World::new();
        assert_eq!(world.state().0, Ready);
        // The search has seen it, and then the limit is used up.
        world.answer(SEARCH, search(&[(7, 9)]));
        world.left.set(100);
        world.run(10).unwrap();
        assert_eq!(
            world.now(10),
            (Working, "it changed after guichet's last look".into())
        );
        // If nothing works anymore, the list doesn't stay as it was.
        let world = World::new();
        assert_eq!(world.state().0, Ready);
        assert_eq!(world.now(45).0, Ready);
        assert_eq!(
            world.now(46),
            (Working, "guichet hasn't looked at it for a while".into())
        );
        assert!(world.pulls(46).partial);
        assert_eq!(world.pulls(46).behind, 1);
    }

    #[test]
    fn a_review_bot_has_to_finish() {
        let with = |run: Value| {
            let world = World::new();
            world.answer(RUNS, runs(&[test_run(Some("success")), run]));
            world.state()
        };
        let bugbot = |conclusion, summary: &str| {
            let mut run = run("cursor", "Cursor Bugbot", Some(conclusion), "Bugbot Review");
            run["output"]["summary"] = summary.into();
            with(run)
        };
        let running = "coderabbitai is still reviewing".to_string();
        assert_eq!(
            with(rabbit(None, "Review in progress")),
            (Settling, running)
        );
        for (conclusion, title) in [
            ("neutral", "Review rate limited"),
            ("skipped", "Review paused"),
            ("cancelled", "Review cancelled"),
            ("failure", "Something new"),
            ("skipped", "Something new"),
        ] {
            let why = match title {
                "Review rate limited" => {
                    "CodeRabbit reached its limit, no other bot reviewed this commit".into()
                }
                "Review paused" => "CodeRabbit paused, no other bot reviewed this commit".into(),
                _ => format!("coderabbitai didn't finish: {title}"),
            };
            assert_eq!(with(rabbit(Some(conclusion), title)), (Settling, why));
        }
        assert_eq!(bugbot("neutral", "Bugbot is out of credits.").0, Settling);
        // GitHub doesn't say when a check began before it has.
        for (conclusion, why) in [
            (None, "coderabbitai is still reviewing"),
            (Some("cancelled"), "coderabbitai didn't finish: Queued"),
        ] {
            let mut queued = rabbit(conclusion, "Queued");
            queued["started_at"] = Value::Null;
            assert_eq!(with(queued), (Settling, why.into()));
        }

        assert_eq!(with(rabbit(Some("skipped"), "No files to review")).0, Ready);
        let title = "Review skipped: ignored keyword in the PR title";
        assert_eq!(with(rabbit(Some("skipped"), title)).0, Ready);
        assert_eq!(
            bugbot(
                "neutral",
                "Bugbot completed review and found 1 potential issue."
            )
            .0,
            Ready
        );
        let skipped = "Bugbot skipped this commit because no file changed since the last review.";
        assert_eq!(bugbot("neutral", skipped).0, Ready);

        let title = "Base review: Confidence 3/5 — below your required 4/5";
        let greptile = |title| {
            with(run(
                "greptile-apps",
                "Greptile Review",
                Some("failure"),
                title,
            ))
        };
        assert_eq!(greptile(title), (Settled, "failed: Greptile Review".into()));
        assert_eq!(with(rabbit(Some("failure"), title)).0, Settling);
        for unknown in [
            "Base review: Confidence 3/5",
            "Base review: Confidence 4/5 — below your required 4/5",
            "Base review: Confidence 3/5 — below your required 6/5",
            "Base review: Confidence 3/5 — below your required 4/5 (cancelled)",
        ] {
            assert_eq!(greptile(unknown).0, Settling);
        }
    }

    #[test]
    fn a_review_bot_that_never_answers_is_missed() {
        let world = World::new();
        // It has written something here, but not about the newest commit.
        let review = text("greptile-apps[bot]", -70, Some("COMMENTED"), "");
        world.answer(REVIEWS, json!([review]));
        let why = "greptile-apps hasn't reviewed the newest commit".to_string();
        assert_eq!(world.state(), (Settling, why));

        // Or only somewhere else in the repository.
        let world = World::new();
        world.answer(SEARCH, search(&[(7, -60), (8, -60)]));
        let other = |path: &str| path.replace("/7", "/8").replace("abc", "def");
        let mut pull = pull();
        pull["head"]["sha"] = "def".into();
        world.answer(&other(PULL), pull);
        let mut bugbot = run("cursor", "Cursor Bugbot", Some("success"), "");
        bugbot["head_sha"] = "def".into();
        world.answer(&other(RUNS), runs(&[bugbot]));
        world.answer(&other(STATUS), json!({ "total_count": 0, "statuses": [] }));
        for path in [THREADS, REVIEWS, COMMENTS] {
            world.answer(&other(path), json!([]));
        }
        world.run(0).unwrap();
        world.run(5).unwrap();
        let pulls = world.pulls(5);
        assert!(pulls.ready.is_empty());
        let why: Vec<_> = pulls.rest.iter().map(|p| p.why.join("; ")).collect();
        let silent = |name: &str| format!("{name} hasn't reviewed the newest commit");
        assert_eq!(why, [silent("cursor"), silent("coderabbitai")]);
        // After two weeks without a review, a bot isn't used there anymore.
        let later = 60 * 24 * 15;
        world.run(later).unwrap();
        world.run(later + 5).unwrap();
        assert_eq!(world.pulls(later + 5).ready.len(), 2);
    }

    #[test]
    fn a_thread_is_open_until_the_user_had_the_last_word() {
        let bot = "coderabbitai[bot]";
        let with = |remarks: &[Value]| {
            let world = World::new();
            world.answer(THREADS, json!(remarks));
            world.state()
        };
        let found = || remark(1, None, bot, "A bug.");
        let one = (Settling, "1 open review thread".to_string());
        assert_eq!(with(&[found()]), one);
        assert_eq!(with(&[remark(1, None, "someone", "Why?")]), one);
        let reply = || remark(3, Some(1), "Me", "Fixed.");
        assert_eq!(with(&[found(), reply()]).0, Ready);
        // In another order, and with a second thread.
        assert_eq!(with(&[reply(), found()]).0, Ready);
        assert_eq!(
            with(&[found(), remark(2, None, bot, "Another."), reply()]),
            one
        );
        assert_eq!(
            with(&[found(), reply(), remark(4, Some(1), bot, "It isn't.")]),
            one
        );
        let withdrawn = remark(4, Some(1), bot, "<!-- <review_comment_withdrawn> -->");
        assert_eq!(with(&[found(), reply(), withdrawn]).0, Ready);
        let done = "A bug.\n<!-- <review_comment_addressed> -->";
        assert_eq!(with(&[remark(1, None, bot, done)]).0, Ready);
        assert_eq!(with(&[remark(1, None, "someone", done)]), one);
    }

    #[test]
    fn findings_without_a_thread_need_a_look() {
        let bot = "coderabbitai[bot]";
        let with = |reviews: &[Value], comments: &[Value]| {
            let world = World::new();
            world.answer(REVIEWS, json!(reviews));
            world.answer(COMMENTS, json!(comments));
            world.state()
        };
        let look = "needs a look: coderabbitai wrote findings without a thread";
        let look = (Settling, look.to_string());
        let start = "<!-- coderabbit-ai-generated:v1 -->\n## Review comments\n";
        let review = |body: &str| text(bot, -70, Some("COMMENTED"), &format!("{start}{body}"));
        assert_eq!(
            with(&[review("#### Inline Comments\nA list.")], &[]).0,
            Ready
        );
        for body in [
            "#### Architecture Findings",
            "### Outside the diff (1)",
            "#### Something new",
        ] {
            assert_eq!(with(&[review(body)], &[]), look, "{body}");
        }
        assert_eq!(
            with(&[text(bot, -70, Some("COMMENTED"), "Another layout")], &[]),
            look
        );

        let found = || review("#### Architecture Findings");
        let answer = |minute, body: &str| text("me", minute, None, body);
        assert_eq!(
            with(&[found()], &[answer(-60, "On CodeRabbit's review: fixed.")]).0,
            Ready
        );
        assert_eq!(
            with(&[found()], &[answer(-60, "Both findings are fixed.")]).0,
            Ready
        );
        for body in ["Rebased.", "@coderabbitai review"] {
            assert_eq!(with(&[found()], &[answer(-60, body)]), look, "{body}");
        }
        assert_eq!(with(&[found()], &[answer(-80, "No findings.")]), look);
        // A comment that the bot has edited since.
        let mut summary = text(bot, -90, None, "**Architecture findings**");
        summary["updated_at"] = json!(time(-50));
        let comments = [summary, answer(-60, "On the findings: fixed.")];
        assert_eq!(with(&[], &comments), look);
        assert_eq!(
            with(&[], &[text(bot, -90, None, "## Walkthrough")]).0,
            Ready
        );
    }

    /// A review by CodeRabbit in the layout that only repeats what has a thread.
    pub(crate) fn repeating(count: usize) -> String {
        let one = include_str!("../../guichet-core/src/reviews/review.md");
        let mark = "<!-- actionable-inline:0a1b -->\n";
        let entry = "- Line 7: Update the example, because\nof this:\nnothing.\n";
        one.replace("posted: [1]", &format!("posted: [{count}]"))
            .replace(mark, &mark.repeat(count))
            .replace(entry, &entry.repeat(count))
    }

    #[test]
    fn a_review_that_repeats_its_threads_has_no_findings_of_its_own() {
        let bot = "coderabbitai[bot]";
        let look = "needs a look: coderabbitai wrote findings without a thread";
        let look = (Settling, look.to_string());
        let with = |body: &str, marks: usize, comments: &[Value]| {
            let world = World::new();
            world.answer(REVIEWS, json!([text(bot, -70, Some("COMMENTED"), body)]));
            // Two findings about the same lines share a thread.
            let found = "A bug.\n<!-- cr-indicator-types:potential_issue -->\n<!-- cr-comment:v1:0a -->\n```\n<!-- cr-indicator-types:potential_issue -->\n<!-- cr-comment:v1:0b -->\n```\n";
            let found = found.repeat(marks);
            let done = format!("{found}<!-- <review_comment_addressed> -->");
            world.answer(THREADS, json!([remark(1, None, bot, &done)]));
            world.answer(COMMENTS, json!(comments));
            world.state()
        };
        assert_eq!(with(&repeating(1), 1, &[]).0, Ready);
        assert_eq!(with(&repeating(2), 2, &[]).0, Ready);

        // GitHub doesn't have as many as CodeRabbit announced.
        assert_eq!(with(&repeating(2), 1, &[]), look);
        assert_eq!(with(&repeating(1), 0, &[]), look);
        assert_eq!(with(&repeating(1), 2, &[]), look);
        let old = "<!-- coderabbit-ai-generated:v1 -->\n## Review comments\n#### Inline Comments\n\
                   <li>One<!-- actionable-inline:0a --></li>";
        assert_eq!(with(old, 1, &[]).0, Ready);
        assert_eq!(with(old, 0, &[]), look);
        let answer = text("me", -60, None, "The other finding is fixed too.");
        assert_eq!(with(&repeating(2), 1, &[answer]).0, Ready);

        // Each review needs its own threads. An older one can't lend them, and what was
        // answered there doesn't come back.
        let two = |first_marks: usize, second_marks: usize, comments: &[Value]| {
            let world = World::new();
            let review = |minute| text(bot, minute, Some("COMMENTED"), &repeating(1));
            // An answer to someone in a thread is a review too.
            let mut reply = text(bot, -50, Some("COMMENTED"), "");
            reply["submitted_at"] = json!(time(-50) + SignedDuration::from_secs(9));
            world.answer(REVIEWS, json!([review(-70), review(-50), reply]));
            let thread = |id, minute, marks: usize| {
                let body =
                    "<!-- cr-indicator-types:potential_issue -->\n<!-- cr-comment:v1:0a -->\n"
                        .repeat(marks);
                let body = format!("{body}<!-- <review_comment_addressed> -->");
                let mut thread = remark(id, None, bot, &body);
                thread["created_at"] = json!(time(minute) + SignedDuration::from_secs(1));
                thread
            };
            let threads = [thread(1, -70, first_marks), thread(2, -50, second_marks)];
            world.answer(THREADS, json!(threads));
            world.answer(COMMENTS, json!(comments));
            world.state()
        };
        assert_eq!(two(1, 1, &[]).0, Ready);
        assert_eq!(two(2, 0, &[]), look);
        assert_eq!(two(0, 1, &[]), look);
        let answer = [text("me", -60, None, "The finding is fixed.")];
        assert_eq!(two(0, 1, &answer).0, Ready);
        assert_eq!(two(1, 0, &answer), look);

        // It could be a thread of either.
        let world = World::new();
        let review = |second| {
            let mut review = text(bot, -70, Some("COMMENTED"), &repeating(1));
            review["submitted_at"] = json!(time(-70) + SignedDuration::from_secs(second));
            review
        };
        world.answer(REVIEWS, json!([review(0), review(20)]));
        let done = "<!-- cr-indicator-types:potential_issue -->\n<!-- cr-comment:v1:0a -->\n<!-- <review_comment_addressed> -->";
        world.answer(THREADS, json!([remark(1, None, bot, done)]));
        assert_eq!(world.state(), look);

        // A comment, or what another bot writes at the same time, can quote the mark.
        for (who, state) in [("me", None), ("cursor[bot]", Some("COMMENTED"))] {
            let world = World::new();
            let review = text(bot, -70, Some("COMMENTED"), &repeating(1));
            let quote = text(who, -70, state, "Like `<!-- actionable-inline:0a -->`.");
            let (reviews, comments) = match state {
                Some(_) => (vec![review, quote], vec![]),
                None => (vec![review], vec![quote]),
            };
            world.answer(REVIEWS, json!(reviews));
            world.answer(COMMENTS, json!(comments));
            world.answer(THREADS, json!([remark(1, None, bot, done)]));
            assert!(!world.state().1.contains("coderabbitai"), "{who}");
        }

        // Only a review is written like this.
        let world = World::new();
        world.answer(COMMENTS, json!([text(bot, -70, None, &repeating(1))]));
        assert_eq!(world.state(), look);
    }

    #[test]
    fn a_person_is_answered_first() {
        let with = |reviews: &[Value], comments: &[Value]| {
            let world = World::new();
            world.answer(REVIEWS, json!(reviews));
            world.answer(COMMENTS, json!(comments));
            world.state()
        };
        let waits = (Settling, "someone is waiting for an answer".to_string());
        let comment = |by, minute| text(by, minute, None, "Hm.");
        assert_eq!(with(&[], &[comment("someone", -80)]), waits);
        assert_eq!(
            with(&[], &[comment("someone", -80), comment("me", -70)]).0,
            Ready
        );
        assert_eq!(with(&[], &[comment("robot", -80)]).0, Ready);
        let review = |minute, state| text("someone", minute, Some(state), "");
        assert_eq!(with(&[review(-80, "APPROVED")], &[]).0, Ready);
        let against = review(-80, "CHANGES_REQUESTED");
        let answer = [comment("me", -70)];
        assert_eq!(with(std::slice::from_ref(&against), &answer), waits);
        assert_eq!(with(&[against, review(-60, "APPROVED")], &answer).0, Ready);
    }

    #[test]
    fn ship_counts_checks_and_statuses_even_while_reviews_run() {
        let world = World::new();
        world.answer(
            RUNS,
            runs(&[
                test_run(Some("skipped")),
                test_run(Some("failure")),
                rabbit(None, ""),
            ]),
        );
        world.answer(
            STATUS,
            json!({"total_count": 2, "statuses": [
                {"context": "build", "state": "pending"},
                {"context": "docs", "state": "error"}
            ]}),
        );
        world.run(0).unwrap();
        let pulls = world.pulls(0);
        let pull = pulls.rest.iter().chain(&pulls.stuck).next().unwrap();
        assert_eq!(
            pull.check_counts,
            Some(guichet_core::CheckCounts {
                total: 5,
                running: 2,
                failed: 2
            })
        );
    }

    #[test]
    fn ci_has_to_be_green() {
        let with = |run: Value, status: Option<&str>| {
            let world = World::new();
            world.answer(RUNS, runs(&[run, rabbit(Some("success"), "Finished")]));
            let list = Vec::from_iter(status.map(|s| json!({ "context": "build", "state": s })));
            world.answer(
                STATUS,
                json!({ "total_count": list.len(), "statuses": list }),
            );
            world.state()
        };
        let green = || test_run(Some("success"));
        assert_eq!(with(green(), Some("success")).0, Ready);
        for fine in ["neutral", "skipped"] {
            assert_eq!(with(test_run(Some(fine)), None).0, Ready);
        }
        let running = (Settled, "1 check still running".to_string());
        assert_eq!(with(test_run(None), None), running);
        assert_eq!(with(green(), Some("pending")), running);
        for bad in [
            "failure",
            "cancelled",
            "timed_out",
            "action_required",
            "something_new",
        ] {
            assert_eq!(
                with(test_run(Some(bad)), None),
                (Settled, "failed: test".into())
            );
        }
        assert_eq!(
            with(green(), Some("error")),
            (Settled, "failed: build".into())
        );

        let world = World::new();
        world.answer(RUNS, runs(&[]));
        assert_eq!(world.state().0, Working);
    }

    #[test]
    fn a_newer_run_takes_the_place_of_a_cancelled_one() {
        const WORKFLOWS: &str = "repos/example/widget/actions/runs?head_sha=abc&per_page=100";
        let workflow = |suite: u64, workflow: u64, number: u64| {
            json!({ "check_suite_id": suite, "workflow_id": workflow, "event": "pull_request",
                "run_number": number, "head_sha": "abc", "head_branch": "fix",
                "pull_requests": [{ "number": 7 }] })
        };
        let test = |suite: u64, conclusion: Option<&str>| {
            let mut test = test_run(conclusion);
            test["check_suite"] = json!({ "id": suite });
            test
        };
        let with = |list: &[Value], workflows: &[Value]| {
            let world = World::new();
            world.answer(RUNS, runs(list));
            world.answer(WORKFLOWS, json!({ "workflow_runs": workflows }));
            // GitHub counts the cancelled one.
            world.change(PULL, json!({ "mergeable_state": "unstable" }));
            world.state()
        };
        let old = || test(1, Some("cancelled"));
        let both = [workflow(1, 5, 10), workflow(2, 5, 11)];
        let failed = (Settled, "failed: test".to_string());
        assert_eq!(with(&[old(), test(2, Some("success"))], &both).0, Ready);
        assert_eq!(with(&[old(), test(2, Some("failure"))], &both), failed);
        // The cancelled one doesn't count as a finished check either.
        let (state, why) = with(&[old(), test(2, None)], &both);
        assert_eq!(state, Working);
        assert!(why.contains("1 check still running"), "{why}");
        // Nothing took its place, or only a check of another workflow.
        assert!(with(&[old()], &both).1.contains("failed: test"));
        let others = [workflow(1, 5, 10), workflow(2, 6, 11)];
        let passed = || test(2, Some("success"));
        assert!(with(&[old(), passed()], &others).1.contains("failed: test"));
        assert!(with(&[old(), passed()], &[]).1.contains("failed: test"));

        // GitHub doesn't say.
        let world = World::new();
        world.answer(RUNS, runs(&[old(), passed()]));
        assert_eq!(world.state(), failed);
        // It is only asked if there is a cancelled one.
        let world = World::new();
        assert!(world.run(0).unwrap().iter().all(|path| path != WORKFLOWS));
    }

    #[test]
    fn github_has_to_allow_merging() {
        let with = |mergeable: Option<bool>, state: &str| {
            let world = World::new();
            world.change(
                PULL,
                json!({ "mergeable": mergeable, "mergeable_state": state }),
            );
            world.state()
        };
        let conflict = (Settled, "it has a conflict".to_string());
        assert_eq!(with(Some(false), "dirty"), conflict);
        assert_eq!(with(Some(false), "clean"), conflict);
        for (mergeable, state) in [
            (None, "unknown"),
            (None, "clean"),
            (Some(true), "something_new"),
        ] {
            assert_eq!(with(mergeable, state).0, Working, "{state}");
        }
        for state in ["behind", "unstable"] {
            assert_eq!(with(Some(true), state).0, Settled, "{state}");
        }
        assert_eq!(with(Some(true), "has_hooks").0, Ready);
        // Only the owner is sure to have the permission.
        for association in ["MEMBER", "COLLABORATOR", "CONTRIBUTOR"] {
            for (push, state) in [(true, Ready), (false, Settled)] {
                let world = World::new();
                world.change(PULL, json!({ "author_association": association }));
                let repo = json!({ "permissions": { "push": push } });
                world.answer("repos/example/widget", repo);
                assert_eq!(world.state().0, state, "{association}");
            }
        }
        // The rules can't be read, so guichet can't know why it is blocked.
        assert_eq!(with(Some(true), "blocked").0, Working);
    }

    /// Notes whose login asks. The user's own limit can be used up.
    struct Login<'a>(&'a World, &'static str, bool);

    impl GitHub for Login<'_> {
        async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
            let Self(world, who, used_up) = self;
            let res = world.get(path, etag).await?;
            let last = world.requests.borrow_mut().pop().unwrap();
            world.requests.borrow_mut().push(format!("{who} {last}"));
            Ok(match used_up {
                true => Response::new(403, &[], "{}".into()),
                false => res,
            })
        }

        async fn query(&self, body: &str) -> Result<Response> {
            assert_eq!(self.1, "app");
            let res = self.0.query(body).await;
            let last = self.0.requests.borrow_mut().pop().unwrap();
            self.0.requests.borrow_mut().push(format!("app {last}"));
            res
        }
    }

    #[test]
    fn a_search_that_doesnt_know_the_user_has_failed() {
        let world = World::new();
        world.answer("user", Value::Null);
        assert!(world.run(0).is_err());
        assert!(world.run(4).unwrap().is_empty(), "it waits for the next");
        world.answer("user", user("me"));
        assert!(world.run(5).unwrap().iter().any(|path| path == SEARCH));
    }

    #[test]
    fn an_app_asks_for_all_but_what_only_the_user_can_see() {
        const REPO: &str = "repos/example/widget";
        let world = World::new();
        world.change(PULL, json!({ "author_association": "MEMBER" }));
        world.answer(REPO, json!({ "permissions": { "push": true } }));
        let run = |minute, used_up| {
            world.requests.borrow_mut().clear();
            let settings = Settings {
                machines: "",
                reviewers: REVIEWERS,
                approval_check: APPROVAL_CHECK,
            };
            let user = Login(&world, "user", used_up);
            let app = Some(Login(&world, "app", false));
            let github = Lookups::new(user, app, time(minute));
            let clock = || time(minute);
            ready(super::run(&github, &world.store, &settings, clock)).unwrap();
            let mut asked = world.requests.borrow().clone();
            asked.retain(|request| !request.starts_with("app "));
            (asked, world.requests.borrow().len())
        };
        let own = ["user user".to_string(), format!("user {REPO}")];
        assert_eq!(run(0, false), (own.to_vec(), 8));
        assert_eq!(world.now(0).0, Ready);
        // The user's own limit is used up. All else goes on.
        let (asked, all) = run(65, true);
        assert_eq!(asked, own);
        assert!(all > 6, "{all}");
        let why = "guichet couldn't read whether you may merge it";
        assert_eq!(world.now(65).1, why);
        let (asked, _) = run(95, false);
        assert_eq!(asked, own[1..], "the last try was half an hour ago");
        assert_eq!(world.now(95).0, Ready);
    }

    impl World {
        /// Its state for a look with an app, and how often each way to read it was used.
        fn with_app(&self, minute: i64) -> (PullState, String, [usize; 2]) {
            self.requests.borrow_mut().clear();
            let settings = Settings {
                machines: "robot",
                reviewers: REVIEWERS,
                approval_check: APPROVAL_CHECK,
            };
            let (user, app) = (Login(self, "user", false), Login(self, "app", false));
            let github = Lookups::new(user, Some(app), time(minute));
            // A look that fails is part of some tests.
            let _ = ready(super::run(&github, &self.store, &settings, || time(minute)));
            let (state, why) = self.now(minute);
            let asked = self.requests.borrow();
            let count = |path: &str| {
                asked
                    .iter()
                    .filter(|a| **a == format!("app {path}"))
                    .count()
            };
            (state, why, [count("graphql"), count(THREADS)])
        }
    }

    #[test]
    fn with_an_app_github_says_what_is_resolved() {
        let bot = |body| example::post("coderabbitai", "Bot", body);
        let with = |change: Value| {
            let world = World::new();
            let mut pull = example::pull("abc");
            let change = change.as_object().unwrap().clone();
            pull.as_object_mut().unwrap().extend(change);
            world.graph.replace(example::reply(pull));
            let seen = world.with_app(0);
            assert_eq!(seen.2, [1, 0]);
            // It is there for everyone who asks.
            let copy = ready(world.store.copy::<guichet_core::PullCopy>(
                "example/widget",
                7,
                time(0),
            ))
            .unwrap();
            assert!(copy.copy.is_some());
            (seen.0, seen.1)
        };
        let threads = |list: &[(bool, Value)]| {
            let list = list
                .iter()
                .map(|(resolved, posts)| example::thread(*resolved, posts.clone()));
            json!({ "reviewThreads": example::page(list.collect()) })
        };
        let one = (Settling, "1 open review thread".to_string());
        let found = json!([bot("A bug.")]);
        let answered = json!([bot("A bug."), example::post("me", "User", "No.")]);
        assert_eq!(with(json!({})).0, Ready);
        // Without an answer, but resolved, and the other way around.
        assert_eq!(with(threads(&[(true, found.clone())])).0, Ready);
        assert_eq!(with(threads(&[(false, answered.clone())])), one);
        assert_eq!(with(threads(&[(true, answered), (false, found)])), one);

        // The rest counts as before.
        let mut comment = example::post("someone", "User", "Why?");
        comment["isMinimized"] = false.into();
        let why = "someone is waiting for an answer".to_string();
        let comments = json!({ "comments": example::page(json!([comment])) });
        assert_eq!(with(comments), (Settling, why));
        let mut review = bot("## Outside diff range");
        review["state"] = "COMMENTED".into();
        let reviews = json!({ "reviews": example::page(json!([review])) });
        assert!(with(reviews).1.contains("coderabbitai wrote findings"));

        // The older branch protection can require one, and nothing else says so.
        for (review, state) in [
            ("REVIEW_REQUIRED", Settled),
            ("CHANGES_REQUESTED", Settled),
            ("APPROVED", Ready),
        ] {
            assert_eq!(with(json!({ "reviewDecision": review })).0, state);
        }
    }

    #[test]
    fn a_review_that_wont_come_has_its_own_list() {
        let greptile = |conclusion| run("greptile-apps", "Greptile Review", conclusion, "Review");
        let paused = || rabbit(Some("skipped"), "Review paused");
        let good = || greptile(Some("success"));
        let listed = |checks: &[Value], change: &dyn Fn(&World)| {
            let world = World::new();
            world.answer(RUNS, runs(checks));
            change(&world);
            let (state, why) = world.state();
            let all = world.pulls(5);
            // It never counts as ready.
            assert!(all.ready.is_empty() && state != Ready, "{why}");
            (all.unreviewed.len() == 1, why)
        };
        let passed = || test_run(Some("success"));
        let none = |_: &World| ();
        for (run, why) in [
            (paused(), "CodeRabbit paused, Greptile reviewed this commit"),
            (
                rabbit(Some("neutral"), "Review rate limited"),
                "CodeRabbit reached its limit, Greptile reviewed this commit",
            ),
        ] {
            assert_eq!(listed(&[passed(), run, good()], &none), (true, why.into()));
        }

        // Anything else in the way still holds it back.
        for checks in [
            vec![passed(), paused(), greptile(None)],
            vec![passed(), paused(), greptile(Some("cancelled"))],
            vec![test_run(None), paused(), good()],
            vec![test_run(Some("failure")), paused(), good()],
            vec![passed(), rabbit(None, "Review paused"), good()],
            vec![passed(), rabbit(Some("cancelled"), "Review paused"), good()],
            vec![passed(), rabbit(Some("skipped"), "Review paused?"), good()],
            vec![passed(), rabbit(Some("success"), "Done"), {
                let title = "Review paused";
                run("cursor", "Cursor Bugbot", Some("skipped"), title)
            }],
        ] {
            let (is_listed, why) = listed(&checks, &none);
            assert!(!is_listed, "{why}");
        }
        let merge_state = |state: &'static str| {
            move |world: &World| {
                let mut pull = pull();
                pull["mergeable_state"] = state.into();
                world.answer(PULL, pull);
            }
        };
        let checks = [passed(), paused(), good()];
        for state in ["dirty", "behind", "unknown", "unstable"] {
            let (is_listed, why) = listed(&checks, &merge_state(state));
            assert!(!is_listed, "{state}: {why}");
        }
        // GitHub's rules are read for it too.
        let (is_listed, why) = listed(&checks, &|world| {
            merge_state("blocked")(world);
            world.answer(RULES, json!([{ "type": "merge_queue" }]));
        });
        assert!(!is_listed && why.contains("merge_queue"), "{why}");
    }

    #[test]
    fn a_required_review_isnt_only_ci() {
        for (review, is_ci) in [(Value::Null, true), ("REVIEW_REQUIRED".into(), false)] {
            let world = World::new();
            world.answer(
                RUNS,
                runs(&[test_run(None), rabbit(Some("success"), "Finished")]),
            );
            let mut pull = example::pull("abc");
            pull["reviewDecision"] = review;
            world.graph.replace(example::reply(pull));
            assert_eq!(world.with_app(0).0, Settled);
            assert_eq!(world.pulls(0).ci.len() == 1, is_ci);
        }
    }

    #[test]
    fn auto_merge_takes_it_off_the_lists_unless_the_user_has_to_approve() {
        let on = json!({ "auto_merge": { "merge_method": "squash" } });
        // Whether it is ready, has only CI left or is with the others.
        let lists = |auto: &Value, required: &[&str], checks: &[&Value]| {
            let world = World::new();
            world.change(PULL, auto.clone());
            if !required.is_empty() {
                world.change(PULL, json!({ "mergeable_state": "blocked" }));
                let required = required.iter().map(|name| json!({ "context": name }));
                let required = required.collect::<Vec<_>>();
                let rule = json!({ "type": "required_status_checks", "parameters":
                    { "required_status_checks": required } });
                world.answer(RULES, json!([rule]));
            }
            let mut checks: Vec<_> = checks.iter().map(|check| (*check).clone()).collect();
            checks.push(rabbit(Some("success"), "Finished"));
            world.answer(RUNS, runs(&checks));
            world.state();
            let all = world.pulls(5);
            for pull in &all.rest {
                let fails = pull.why.iter().any(|why| why.starts_with("failed"));
                assert_eq!(pull.merges_itself, !fails);
            }
            [&all.ready, &all.ci, &all.rest].map(Vec::len)
        };
        let approval = |conclusion| run("example-app", APPROVAL_CHECK, conclusion, "");
        let (passed, running) = (test_run(Some("success")), test_run(None));
        const IN_READY: [usize; 3] = [1, 0, 0];
        const IN_CI: [usize; 3] = [0, 1, 0];
        const IN_REST: [usize; 3] = [0, 0, 1];

        assert_eq!(lists(&on, &[], &[&passed]), IN_REST);
        assert_eq!(lists(&on, &["test"], &[&running]), IN_REST);
        // It is off, or GitHub doesn't say.
        for auto in [json!({ "auto_merge": null }), json!({})] {
            assert_eq!(lists(&auto, &[], &[&passed]), IN_READY);
            assert_eq!(lists(&auto, &["test"], &[&running]), IN_CI);
        }
        let failed = test_run(Some("failure"));
        assert_eq!(lists(&on, &[], &[&failed]), IN_REST);

        // The user hasn't approved it, or took the approval back.
        let both = ["test", APPROVAL_CHECK];
        assert_eq!(lists(&on, &both, &[&passed]), IN_READY);
        assert_eq!(lists(&on, &both, &[&running]), IN_CI);
        let back = approval(Some("failure"));
        assert_eq!(lists(&on, &both, &[&passed, &back]), IN_READY);
        assert_eq!(lists(&on, &[], &[&passed, &back]), IN_READY);
        // They have.
        let given = approval(Some("success"));
        assert_eq!(lists(&on, &both, &[&running, &given]), IN_REST);
        assert_eq!(lists(&on, &[], &[&passed, &given]), IN_REST);
    }

    #[test]
    fn a_review_that_was_given_isnt_missing() {
        let state = |review: Value, rule: Value| {
            let world = World::new();
            world.change(PULL, json!({ "mergeable_state": "blocked" }));
            world.answer(
                RUNS,
                runs(&[test_run(None), rabbit(Some("success"), "Finished")]),
            );
            let checks = json!({ "type": "required_status_checks", "parameters":
                { "required_status_checks": [{ "context": "test" }] } });
            let review_rule = json!({ "type": "pull_request", "parameters": rule });
            world.answer(RULES, json!([checks, review_rule]));
            let mut pull = example::pull("abc");
            pull["reviewDecision"] = review;
            world.graph.replace(example::reply(pull));
            world.with_app(0);
            world.pulls(0).ci.len() == 1
        };
        let count = json!({ "required_approving_review_count": 1 });
        let owner = json!({ "require_code_owner_review": true });
        assert!(state("APPROVED".into(), count.clone()));
        assert!(state("APPROVED".into(), owner));
        assert!(!state(Value::Null, count));
        // GitHub's verdict may not say this.
        let last = json!({ "require_last_push_approval": true });
        assert!(!state("APPROVED".into(), last));
    }

    #[test]
    fn with_an_app_resolving_a_thread_is_noticed() {
        let world = World::new();
        let threads = |resolved| {
            let mut pull = example::pull("abc");
            let post = example::post("coderabbitai", "Bot", "A bug.");
            pull["reviewThreads"] =
                example::page(json!([example::thread(resolved, json!([post]))]));
            world.graph.replace(example::reply(pull));
        };
        threads(false);
        assert_eq!(world.with_app(0).0, Settling);
        // Nothing else has changed for GitHub.
        threads(true);
        assert_eq!(world.with_app(30).0, Ready);

        // GitHub may require it, but only of what isn't resolved.
        world.change(PULL, json!({ "mergeable_state": "blocked" }));
        let checks = json!({ "type": "required_status_checks", "parameters":
            { "required_status_checks": [{ "context": APPROVAL_CHECK }] } });
        let resolve = json!({ "type": "pull_request",
            "parameters": { "required_review_thread_resolution": true } });
        world.answer(RULES, json!([checks, resolve]));
        assert_eq!(world.with_app(60).0, Ready);
    }

    #[test]
    fn with_an_app_only_a_whole_read_counts() {
        let world = World::new();
        world.graph.replace(example::reply(example::pull("new")));
        let (state, why, _) = world.with_app(0);
        assert_eq!((state, &*why), (Working, "it changed while guichet looked"));

        let world = World::new();
        let copy = || {
            let known = ready(world.store.copy::<guichet_core::PullCopy>(
                "example/widget",
                7,
                time(0),
            ))
            .unwrap();
            known.copy
        };
        world.with_app(0);
        assert!(copy().is_some());
        world
            .graph
            .replace(json!({ "errors": [{ "message": "Something went wrong" }] }));
        let (state, why, _) = world.with_app(60);
        assert_eq!(state, Working);
        assert!(why.contains("Something went wrong"), "{why}");
        assert!(copy().is_none(), "nobody gets the copy from before");

        // What isn't public is read as before, and isn't copied.
        let world = World::new();
        world.graph.borrow_mut()["data"]["repository"]["isPrivate"] = true.into();
        let (state, _, asked) = world.with_app(0);
        assert_eq!((state, asked), (Ready, [1, 1]));
        let copy = ready(
            world
                .store
                .copy::<guichet_core::PullCopy>("example/widget", 7, time(0)),
        )
        .unwrap();
        assert!(copy.copy.is_none());
    }

    #[test]
    fn a_bots_name_is_found_in_any_case() {
        let text = |body: &str| -> Text {
            serde_json::from_value(json!({ "user": user("me"), "created_at": time(0),
                "body": body }))
            .unwrap()
        };
        let reviewers = BTreeMap::from([("CodeRabbitAI".into(), time(0))]);
        assert!(answers(&text("On CodeRabbit's review: fixed."), &reviewers));
        assert!(!answers(&text("Thanks!"), &reviewers));
    }

    #[test]
    fn only_ci_is_left_if_no_rule_is_in_the_way() {
        let with = |state: &str, rules: Value, classic_checks: Value, change: Value| {
            let world = World::new();
            let build = run("github-actions", "build", Some("success"), "");
            let checks = [test_run(None), build, rabbit(Some("success"), "Finished")];
            world.answer(RUNS, runs(&checks));
            world.change(PULL, json!({ "mergeable_state": state }));
            world.change(PULL, change);
            world.answer(RULES, rules);
            world.answer(BRANCH, classic(classic_checks));
            let (state, why) = world.state();
            assert_eq!(state, Settled);
            (world.pulls(5).ci.len() == 1, why)
        };
        let required = |names: &[&str]| {
            let checks: Vec<_> = names.iter().map(|n| json!({ "context": n })).collect();
            json!({ "type": "required_status_checks", "parameters": { "required_status_checks": checks } })
        };
        let running = "1 check still running";
        let none = || json!([]);
        let blocked = |rules, classic| with("blocked", rules, classic, json!({}));

        // GitHub calls it unstable because of the check that is running.
        for state in ["unstable", "clean"] {
            assert_eq!(
                with(state, none(), none(), json!({})),
                (true, running.into())
            );
        }
        let rules = json!([required(&["test", "build", "owner-approval"])]);
        assert_eq!(blocked(rules, none()), (true, running.into()));
        // That it runs is the reason, also without `owner-approval`.
        assert_eq!(
            blocked(json!([required(&["test"])]), none()),
            (true, running.into())
        );
        let classic = json!([{ "context": "test", "app_id": null }]);
        assert_eq!(blocked(none(), classic), (true, running.into()));
        // It only shows up once the others have ended.
        let later = "1 check still running; the required check final hasn't begun";
        assert_eq!(
            blocked(json!([required(&["test", "final"])]), none()),
            (true, later.into())
        );
        let classic = json!([{ "context": "final", "app_id": null }]);
        assert_eq!(blocked(none(), classic), (true, later.into()));

        // Something else is in the way too.
        let review = json!({ "type": "pull_request",
            "parameters": { "required_approving_review_count": 1 } });
        let mut strict = required(&["test"]);
        strict["parameters"]["strict_required_status_checks_policy"] = json!(true);
        let other = json!({ "type": "something_new" });
        for rule in [review, strict, other] {
            let rules = json!([required(&["test", "final"]), rule]);
            assert!(!blocked(rules, none()).0, "{rule}");
        }
        let (is_ci, why) = blocked(json!([required(&["build"])]), none());
        assert!(!is_ci && why.contains("guichet can't see why"), "{why}");
        for change in [
            json!({ "mergeable_state": "behind" }),
            json!({ "mergeable": false, "mergeable_state": "dirty" }),
            // The user may not push.
            json!({ "author_association": "MEMBER" }),
        ] {
            let world = World::new();
            world.answer(
                RUNS,
                runs(&[test_run(None), rabbit(Some("success"), "Finished")]),
            );
            world.answer(
                "repos/example/widget",
                json!({ "permissions": { "push": false } }),
            );
            world.change(PULL, change.clone());
            assert_eq!(world.state().0, Settled, "{change}");
            assert!(world.pulls(5).ci.is_empty(), "{change}");
        }
    }

    #[test]
    fn waiting_for_the_users_approval_doesnt_matter() {
        let with = |rules: Value, approval: Option<Value>| {
            let world = World::new();
            let checks = [
                test_run(Some("success")),
                rabbit(Some("success"), "Finished"),
            ];
            world.answer(
                RUNS,
                runs(&checks.into_iter().chain(approval).collect::<Vec<_>>()),
            );
            world.change(PULL, json!({ "mergeable_state": "blocked" }));
            world.answer(RULES, rules);
            world.state()
        };
        let required = |names: &[&str]| {
            let checks: Vec<_> = names.iter().map(|n| json!({ "context": n })).collect();
            json!({ "type": "required_status_checks", "parameters": { "required_status_checks": checks } })
        };
        let approval = |c| run("my-app", "owner-approval", c, "");
        let rule = || required(&["owner-approval", "test"]);
        let deletion = json!({ "type": "deletion" });
        assert_eq!(with(json!([deletion, rule()]), None).0, Ready);
        // The user took it back.
        assert_eq!(
            with(json!([rule()]), Some(approval(Some("failure")))).0,
            Ready
        );

        let (state, why) = with(json!([required(&["owner-approval", "final"])]), None);
        assert_eq!(
            (state, &*why),
            (Settled, "the required check final hasn't passed")
        );
        let unclear = "GitHub doesn't allow merging it, and guichet can't see why";
        assert_eq!(with(json!([]), None), (Settled, unclear.into()));
        let review = json!({ "type": "pull_request",
            "parameters": { "required_approving_review_count": 1 } });
        assert_eq!(with(json!([rule(), review]), None).0, Settled);
        // Whatever else could be the reason, known or not.
        let mut strict = rule();
        strict["parameters"]["strict_required_status_checks_policy"] = json!(true);
        assert_eq!(with(json!([strict]), None).0, Settled);
        for kind in ["required_deployments", "update", "something_new"] {
            let other = json!({ "type": kind, "parameters": {} });
            assert_eq!(with(json!([rule(), other]), None).0, Settled, "{kind}");
        }
        // A review bot's check can be required too.
        let bot = required(&["owner-approval", "CodeRabbit"]);
        assert_eq!(with(json!([bot]), None).0, Ready);

        // The check has to be from the right app.
        let from = |app: i64| {
            json!({ "type": "required_status_checks", "parameters": { "required_status_checks":
                [{ "context": "owner-approval" }, { "context": "test", "integration_id": app }] } })
        };
        let github_actions = "github-actions".len() as i64;
        assert_eq!(with(json!([from(github_actions)]), None).0, Ready);
        assert_eq!(with(json!([from(1)]), None).0, Settled);
        // There may be more rules on another page.
        let many = vec![json!({ "type": "deletion" }); 99];
        let many = |more: &[Value]| json!([&many[..], more].concat());
        assert_eq!(with(many(&[rule()]), None).0, Settled);
        for (more, state) in [(false, Ready), (true, Settled)] {
            let world = World::new();
            world.change(PULL, json!({ "mergeable_state": "blocked" }));
            world.answer(RULES, json!([rule()]));
            world.more_rules.set(more);
            assert_eq!(world.state().0, state);
        }

        // The older branch protection requires checks too.
        for (checks, state) in [
            (json!([{ "context": "test", "app_id": null }]), Ready),
            (json!([{ "context": "test", "app_id": -1 }]), Ready),
            (json!([{ "context": "test", "app_id": 1 }]), Settled),
            (json!([{ "context": "final", "app_id": null }]), Settled),
        ] {
            let world = World::new();
            world.change(PULL, json!({ "mergeable_state": "blocked" }));
            world.answer(RULES, json!([rule()]));
            world.answer(BRANCH, classic(checks));
            assert_eq!(world.state().0, state);
        }

        // An answered thread may still have to be resolved.
        for (threads, state) in [
            (json!([]), Ready),
            (json!([remark(1, None, "me", "")]), Settled),
        ] {
            let world = World::new();
            world.change(PULL, json!({ "mergeable_state": "blocked" }));
            world.answer(THREADS, threads);
            let resolve = json!({ "type": "pull_request",
                "parameters": { "required_review_thread_resolution": true } });
            world.answer(RULES, json!([rule(), resolve]));
            assert_eq!(world.state().0, state);
        }

        // It is approved, and GitHub will merge it.
        let world = World::new();
        let checks = [test_run(Some("success")), approval(Some("success"))];
        world.answer(RUNS, runs(&checks));
        assert_eq!(world.state().0, Ready);
        assert!(world.pulls(5).ready[0].approved);
        // An approval alone isn't a check of the commit.
        world.answer(RUNS, runs(&[approval(Some("success"))]));
        world.run(15).unwrap();
        assert_eq!(world.now(15).0, Working);
    }

    #[test]
    fn what_cant_be_read_is_not_ready() {
        for path in [PULL, RUNS, STATUS, THREADS, REVIEWS, COMMENTS] {
            for broken in [Value::Null, json!({}), json!({ "total_count": 9 })] {
                let world = World::new();
                assert_eq!(world.state().0, Ready);
                // It was ready at the last look.
                world.answer(path, broken);
                assert!(world.run(80).is_err(), "{path}");
                let (state, why) = world.now(80);
                assert_eq!(state, Working);
                assert!(why.contains("guichet couldn't read it"), "{why}");
            }
        }
        let world = World::new();
        let missing = json!({ "total_count": 2, "check_runs": [test_run(Some("success"))] });
        world.answer(RUNS, missing);
        assert_eq!(world.state().0, Working);
    }

    #[test]
    fn closed_ones_and_drafts_leave_the_list() {
        for change in [json!({ "state": "closed" }), json!({ "draft": true })] {
            let world = World::new();
            assert_eq!(world.state().0, Ready);
            world.change(PULL, change);
            world.run(15).unwrap();
            assert!(world.pulls(15).ready.is_empty());
        }
        let world = World::new();
        assert_eq!(world.state().0, Ready);
        // GitHub says that it couldn't find everything.
        world.answer(SEARCH, search(&[]));
        world.change(SEARCH, json!({ "incomplete_results": true }));
        world.run(10).unwrap();
        assert_eq!(
            (world.pulls(10).ready.len(), world.pulls(10).partial),
            (1, true)
        );
        world.answer(SEARCH, search(&[]));
        world.run(15).unwrap();
        assert_eq!(
            (world.pulls(15).ready.len(), world.pulls(15).partial),
            (0, false)
        );
    }

    #[test]
    fn a_quiet_pull_request_costs_little() {
        let world = World::new();
        world.state();
        assert!(world.run(6).unwrap().is_empty());
        // What was written isn't read again.
        world.answer(SEARCH, search(&[(7, -60)]));
        assert_eq!(
            world.run(15).unwrap(),
            ["user", SEARCH, PULL, RUNS, STATUS, PULL]
        );
        // A very long list isn't read to its end.
        let many = vec![remark(1, None, "me", ""); 100];
        for page in 1..=9 {
            world.answer(
                &format!("{}{page}", THREADS.trim_end_matches('1')),
                json!(many),
            );
        }
        world.change(PULL, json!({ "updated_at": time(20) }));
        assert!(world.run(25).is_err());
        assert_eq!(world.requests.borrow().len(), 8);
        // Most of the limit is for others.
        world.left.set(1600);
        assert_eq!(world.run(60).unwrap(), ["user", SEARCH]);
    }

    #[test]
    fn a_failed_search_keeps_the_list_and_is_repeated() {
        let world = World::new();
        assert_eq!(world.state().0, Ready);
        world.answer(SEARCH, Value::Null);
        assert!(world.run(10).is_err());
        assert_eq!(world.now(10).0, Ready);
        // It isn't searched again right away, so the looks get their turn.
        assert!(!world.run(12).unwrap().iter().any(|path| path == SEARCH));
        assert!(world.run(15).is_err());
        assert!(world.pulls(26).partial);
    }
}
