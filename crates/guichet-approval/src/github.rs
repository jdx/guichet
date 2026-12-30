//! What GitHub says about pull requests, and whether that is enough to approve them.
//!
//! Both programs read GitHub with this, so that neither can be less careful than the
//! other. It has no key and opens no connection: a [`Host`] does that.

use crate::done::Change;
use guichet_core::{RunCheck, WorkflowRuns, workflow_runs_of};
use jdx_err::{Report, Result, WrapErr, bail, ensure, err};
use jiff::fmt::rfc2822::DateTimeParser;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

/// Entries on a page of a list.
const PAGE: usize = 100;
/// Pages to read before giving up on a complete list.
const MAX_PAGES: usize = 30;
/// GitHub gives times in whole seconds, so a change right after another one
/// can't be told from it.
const SETTLED: SignedDuration = SignedDuration::from_secs(5);

/// Open pull requests that one can be on top of. Each is read from GitHub.
const MAX_BELOW: usize = 10;

/// The code of errors that say nothing about what was asked for, only that GitHub
/// has a problem or can't be reached.
pub const UNAVAILABLE: &str = "guichet_approve::unavailable";

/// How a program reaches GitHub. It holds the app's key, limits every token to one
/// repository and to what it is for, and never follows a redirect.
pub trait Host {
    /// Read a path with a token that can only read. An `Err` means that no whole answer
    /// arrived.
    fn read(&self, repository: &str, path: &str) -> impl Future<Output = Result<Answer>>;

    /// Send a query to GraphQL, with a token that can only read, but issues too. An `Err`
    /// means that no whole answer arrived, or that the app may not read issues.
    fn query(&self, repository: &str, body: &Value) -> impl Future<Output = Result<Answer>>;

    /// Send a new check run, with a token that can only write those. It is
    /// [`MarkError::Refused`] only if it certainly wasn't sent.
    fn send_mark(
        &self,
        repository: &str,
        body: &Value,
    ) -> impl Future<Output = Result<Answer, MarkError>>;

    /// The name of the mark, and the app that it is from.
    fn own_check(&self) -> (&str, u64);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conclusion {
    Success,
    Failure,
}

/// What a check run is because of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The owner confirmed this commit.
    Passkey,
    /// The owner said "merge it when it's done" earlier.
    GoAhead,
}

/// Why a check run may not be there.
#[derive(Debug)]
pub enum MarkError {
    /// GitHub didn't take it.
    Refused(jdx_err::Report),
    /// No clear answer arrived, so it may be there.
    Unconfirmed(jdx_err::Report),
}

#[derive(Debug, Clone, Deserialize)]
pub struct Pull {
    pub number: u64,
    pub title: String,
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    pub merged_at: Option<Timestamp>,
    /// Every push and every change of the base changes it, even one that brings
    /// the old state back.
    updated_at: Timestamp,
    /// When GitHub answered, by its own clock. Without it, nothing counts as
    /// settled.
    #[serde(skip)]
    answered_at: Option<Timestamp>,
    pub user: Option<User>,
    pub head: Side,
    pub base: Side,
    pub stack: Option<Stack>,
    #[serde(default)]
    auto_merge: Option<Value>,
    // Only when it is read by itself, not in a list.
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
    #[serde(default)]
    pub changed_files: u64,
    #[serde(default)]
    pub commits: u64,
}

/// Why a pull request can't be approved yet: it, or one that it is on top of, was made
/// before the newest commits of the one below. That is normal after a push to a stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Behind {
    pub number: u64,
    pub title: String,
    /// The one that is behind `lower`.
    pub upper: u64,
    pub lower: u64,
}

impl std::error::Error for Behind {}

impl std::fmt::Display for Behind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            number,
            upper,
            lower,
            ..
        } = self;
        if number != upper {
            write!(f, "#{number} waits for #{upper}, which")?;
        } else {
            write!(f, "#{number}")?;
        }
        write!(f, " doesn't have the newest commits of #{lower} yet")
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct User {
    pub login: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Side {
    #[serde(rename = "ref")]
    pub branch: String,
    pub sha: String,
    /// Missing when a fork was deleted.
    pub repo: Option<Repository>,
}

/// Pull requests on top of each other, which GitHub merges together.
#[derive(Debug, Clone, Deserialize)]
pub struct Stack {
    pub number: u64,
    /// Counted from the lowest one.
    pub position: u64,
    base: Base,
}

#[derive(Debug, Clone, Deserialize)]
struct Base {
    #[serde(rename = "ref")]
    branch: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Repository {
    pub full_name: String,
    pub default_branch: String,
}

impl Pull {
    pub fn auto_merge(&self) -> bool {
        self.auto_merge.is_some()
    }

    pub fn author(&self) -> &str {
        self.user.as_ref().map_or("unknown", |u| &u.login)
    }

    /// The fork that the commits come from, if it is one.
    pub fn fork(&self) -> Option<&str> {
        let name = |side: &Side| side.repo.as_ref().map(|r| r.full_name.clone());
        match &self.head.repo {
            None => Some("a deleted fork"),
            Some(head) if Some(&head.full_name) != name(&self.base).as_ref() => {
                Some(&head.full_name)
            }
            Some(_) => None,
        }
    }

    pub fn updated_at(&self) -> Timestamp {
        self.updated_at
    }

    /// Whether it goes into the branch of another pull request, and with that one
    /// into the default branch.
    fn on_top(&self) -> bool {
        let default = self.base.repo.as_ref().map(|r| r.default_branch.as_str());
        let stack = self.stack.as_ref().map(|s| s.base.branch.as_str());
        default.is_some() && default != Some(&self.base.branch) && default == stack
    }

    /// Why it can't be marked, whatever its commit is.
    ///
    /// A check run belongs to a commit and counts for every pull request with
    /// that commit. One into another branch could look harmless there, and the
    /// same commit could then go into the default branch. In a stack, that is
    /// what [`Api::below`] is for.
    pub fn problem(&self) -> Option<String> {
        let default = self.base.repo.as_ref().map(|r| r.default_branch.as_str());
        if self.merged_at.is_some() {
            Some("it is already merged".into())
        } else if self.state != "open" {
            Some("it is closed".into())
        } else if default != Some(&self.base.branch) && !self.on_top() {
            Some("it doesn't go into the default branch, and isn't in a stack that does".into())
        } else {
            None
        }
    }

    fn validate(self, repository: &str, number: Option<u64>) -> Result<Self> {
        ensure!(
            number.is_none_or(|n| n == self.number)
                && (self.base.repo.as_ref())
                    .is_some_and(|r| r.full_name.eq_ignore_ascii_case(repository)),
            "GitHub answered with another pull request"
        );
        ensure!(is_commit(&self.head.sha), "GitHub named an invalid commit");
        Ok(self)
    }
}

/// A full commit id, in the one spelling GitHub uses.
pub fn is_commit(text: &str) -> bool {
    matches!(text.len(), 40 | 64)
        && (text.bytes()).all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChangedFile {
    pub filename: String,
    pub previous_filename: Option<String>,
    pub status: String,
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
    contents_url: Option<String>,
    /// The id of its content.
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    patch: Option<String>,
}

impl From<ChangedFile> for Change {
    fn from(file: ChangedFile) -> Self {
        Self {
            path: file.filename,
            previous: file.previous_filename,
            status: file.status,
            blob: file.sha.unwrap_or_default(),
            patch: file.patch,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checks {
    pub passed: usize,
    pub running: usize,
    pub failed: Vec<String>,
    /// Why the results of services that report without check runs aren't known. The app
    /// needs another permission for those.
    pub unread: Option<String>,
    /// The latest check run of this app, if there is one.
    pub mark: Option<Conclusion>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reviews {
    pub approved: Vec<String>,
    pub changes_requested: Vec<String>,
    pub commented: Vec<String>,
}

#[derive(Deserialize)]
struct CheckRun {
    id: u64,
    name: String,
    head_sha: String,
    conclusion: Option<String>,
    app: Option<AppId>,
    check_suite: Option<SuiteId>,
}

#[derive(Deserialize)]
struct SuiteId {
    id: u64,
}

#[derive(Deserialize)]
struct AppId {
    id: u64,
}

pub struct Answer {
    status: u16,
    /// The time on GitHub's clock.
    date: Option<Timestamp>,
    body: Vec<u8>,
}

impl Answer {
    /// `date` is the header with that name.
    pub fn new(status: u16, date: Option<&[u8]>, body: Vec<u8>) -> Self {
        Self {
            status,
            date: date.and_then(|date| DateTimeParser::new().parse_timestamp(date).ok()),
            body,
        }
    }

    pub fn parse<T: DeserializeOwned>(&self) -> Result<T> {
        if !(200..300).contains(&self.status) {
            #[derive(Deserialize)]
            struct Problem {
                message: String,
            }
            let error = match serde_json::from_slice::<Problem>(&self.body) {
                Ok(p) => err!("GitHub answered {}: {}", self.status, p.message),
                Err(_) => err!("GitHub answered {}", self.status),
            };
            return Err(if self.status >= 500 {
                error.code(UNAVAILABLE)
            } else {
                error
            });
        }
        serde_json::from_slice(&self.body).wrap_err("GitHub's answer has an unexpected form")
    }
}

/// Reads GitHub through a [`Host`].
pub struct Api<'a, H>(pub &'a H);

impl<H> Clone for Api<'_, H> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<H> Copy for Api<'_, H> {}

impl<H: Host> Api<'_, H> {
    /// The open pull requests, and whether that is all of them.
    pub async fn open_pulls(&self, repository: &str) -> Result<(Vec<Pull>, bool)> {
        let path = format!("/repos/{repository}/pulls?state=open&sort=created&direction=desc");
        let (pulls, complete) = self.pages::<Pull>(repository, &path).await?;
        let pulls = pulls
            .into_iter()
            .map(|p| p.validate(repository, None))
            .collect::<Result<_>>()?;
        Ok((pulls, complete))
    }

    pub async fn pull(&self, repository: &str, number: u64) -> Result<Pull> {
        let path = format!("/repos/{repository}/pulls/{number}");
        let answer = self.0.read(repository, &path).await?;
        let mut pull = answer.parse::<Pull>()?.validate(repository, Some(number))?;
        pull.answered_at = answer.date;
        Ok(pull)
    }

    /// The open pull requests that `pull` is on top of, the lowest one first.
    ///
    /// The commit of `pull` contains theirs too. So an approval of it is also one
    /// of everything below, and that has to be exactly what they show. It is an
    /// error if anything about that isn't certain.
    pub async fn below(&self, repository: &str, pull: &Pull) -> Result<Vec<Pull>> {
        #[derive(Deserialize)]
        struct Entry {
            number: u64,
            state: String,
        }
        #[derive(Deserialize)]
        struct Entries {
            pull_requests: Vec<Entry>,
        }
        let Some(stack) = pull.stack.as_ref().filter(|_| pull.on_top()) else {
            return Ok(Vec::new());
        };
        let path = format!("/repos/{repository}/stacks/{}", stack.number);
        let entries = self.read::<Entries>(repository, &path).await?.pull_requests;
        let numbers: Vec<_> = (entries.iter())
            .take_while(|entry| entry.number != pull.number)
            .filter(|entry| entry.state == "open")
            .map(|entry| entry.number)
            .collect();
        ensure!(
            numbers.len() <= MAX_BELOW,
            "it is on top of {} pull requests, and at most {MAX_BELOW} can be read",
            numbers.len()
        );
        let mut below = Vec::new();
        for number in numbers {
            below.push(self.pull(repository, number).await?);
        }
        let changed = "its stack changed while it was being read. Load the page again";
        ensure!(below.first().is_some_and(|p| !p.on_top()), changed);
        for lower in &below {
            if let Some(problem) = lower.problem() {
                bail!("it is on top of #{}, but {problem}", lower.number);
            }
        }
        for (lower, upper) in below.iter().zip(below.iter().skip(1).chain([pull])) {
            ensure!(
                lower.fork().is_none() && upper.base.branch == lower.head.branch,
                changed
            );
            // GitHub compares it with `base.sha`, which can be older than what is in
            // the branch by now. What only that one has would be shown nowhere.
            let up_to_date = upper.base.sha == lower.head.sha
                && self.contains(repository, upper, &lower.head.sha).await?;
            if !up_to_date {
                return Err(Report::new(Behind {
                    number: pull.number,
                    title: pull.title.clone(),
                    upper: upper.number,
                    lower: lower.number,
                }));
            }
        }
        Ok(below)
    }

    /// Whether the commit of `pull` was made on top of `commit`.
    async fn contains(&self, repository: &str, pull: &Pull, commit: &str) -> Result<bool> {
        #[derive(Deserialize)]
        struct Id {
            sha: String,
        }
        #[derive(Deserialize)]
        struct Commit {
            sha: String,
            parents: Vec<Id>,
        }
        let path = format!("/repos/{repository}/pulls/{}/commits", pull.number);
        let (commits, _) = self.pages::<Commit>(repository, &path).await?;
        let listed = commits.len() as u64;
        let mut parents: HashMap<_, _> = (commits.into_iter())
            .map(|commit| (commit.sha, commit.parents))
            .collect();
        // From the commit itself, because the list can be about a newer one.
        let mut next = vec![pull.head.sha.clone()];
        while let Some(sha) = next.pop() {
            if sha == commit {
                return Ok(true);
            }
            next.extend((parents.remove(&sha).into_iter().flatten()).map(|id| id.sha));
        }
        // GitHub lists at most 250. A rebase wouldn't help then.
        ensure!(
            listed >= pull.commits,
            "GitHub lists only {listed} of the {} commits of #{}, so what it is on top of isn't \
             certain",
            pull.commits,
            pull.number
        );
        Ok(false)
    }

    /// Whether nobody changed `pull` since shortly before it was read.
    async fn unchanged(&self, repository: &str, pull: &Pull) -> Result<bool> {
        // GitHub's times have no fractions, so a change in the same second would
        // look like none. Whatever this is about was asked for after `answered_at`,
        // so a change around then has a later time. Both times are from GitHub's
        // clock.
        let quiet = (pull.answered_at).is_some_and(|at| pull.updated_at + SETTLED < at);
        let again = self.pull(repository, pull.number).await?;
        Ok(quiet
            && again.updated_at == pull.updated_at
            && again.head.sha == pull.head.sha
            && again.base.branch == pull.base.branch
            && again.base.sha == pull.base.sha)
    }

    /// The files that `pull` changes, and whether that is all of them.
    ///
    /// GitHub lists them for the newest commit and the base branch, whichever they
    /// are by now. So a push or another base at the right moment could show other
    /// files, and the list only counts if the pull request didn't change at all
    /// around the time. Most entries name their commit too, which is checked as
    /// well. A push to the branch below doesn't change it, so the last one in
    /// `below` has to stay the same too.
    ///
    /// `patches` is whether to keep what changed in each. That can be a lot.
    pub async fn files(
        &self,
        repository: &str,
        pull: &Pull,
        below: &[Pull],
        patches: bool,
    ) -> Result<(Vec<ChangedFile>, bool)> {
        let path = format!("/repos/{repository}/pulls/{}/files", pull.number);
        // Whether there is another page doesn't matter. GitHub's count is right even if
        // it is more than the list can have.
        let keep = |mut file: ChangedFile| {
            file.patch = file.patch.filter(|_| patches);
            file
        };
        let (files, _) = self.pages_of(repository, &path, keep).await?;
        let commit = format!("ref={}", pull.head.sha);
        let same = |f: &ChangedFile| {
            // A deleted file is only in the commit before.
            f.status == "removed"
                || (f.contents_url.as_deref())
                    .and_then(|url| url.rsplit_once('?'))
                    .is_some_and(|(_, query)| query == commit)
        };
        let mut unchanged = files.iter().all(same);
        for pull in below.last().into_iter().chain([pull]) {
            unchanged = unchanged && self.unchanged(repository, pull).await?;
        }
        ensure!(
            unchanged,
            "it changed while it was being read. Load the page again in a few seconds"
        );
        let complete = files.len() as u64 == pull.changed_files;
        Ok((files, complete))
    }

    /// What CI says about a commit.
    pub async fn checks(&self, repository: &str, commit: &str) -> Result<Checks> {
        #[derive(Deserialize)]
        struct Page {
            total_count: usize,
            check_runs: Vec<CheckRun>,
        }
        let mut runs: Vec<CheckRun> = Vec::new();
        for page in 1.. {
            let path =
                format!("/repos/{repository}/commits/{commit}/check-runs?per_page=100&page={page}");
            let answer: Page = self.read(repository, &path).await?;
            let last = answer.check_runs.is_empty();
            runs.extend(answer.check_runs);
            if runs.len() >= answer.total_count {
                break;
            }
            ensure!(!last && page < MAX_PAGES, "GitHub didn't list every check");
        }
        ensure!(
            runs.iter().all(|run| run.head_sha == commit),
            "GitHub answered with another commit"
        );

        #[derive(Deserialize)]
        struct Combined {
            state: String,
            total_count: usize,
        }
        let path = format!("/repos/{repository}/commits/{commit}/status");
        let statuses = self.read::<Combined>(repository, &path).await;

        let known: Vec<_> = (runs.iter())
            .map(|run| RunCheck {
                name: &run.name,
                suite: run.check_suite.as_ref().map(|suite| suite.id),
                cancelled: run.conclusion.as_deref() == Some("cancelled"),
            })
            .collect();
        let replaced = self.replaced(repository, commit, &known).await;
        let (check_name, app_id) = self.0.own_check();
        let mut checks = Checks::default();
        let mut newest = 0;
        for (run, replaced) in runs.into_iter().zip(replaced) {
            let conclusion = run.conclusion.as_deref();
            if run.name == check_name && run.app.is_some_and(|app| app.id == app_id) {
                if run.id > newest {
                    newest = run.id;
                    checks.mark = Some(match conclusion {
                        Some("success") => Conclusion::Success,
                        _ => Conclusion::Failure,
                    });
                }
                continue;
            }
            if replaced {
                continue;
            }
            match conclusion {
                None => checks.running += 1,
                Some("success" | "neutral" | "skipped") => checks.passed += 1,
                Some(_) => checks.failed.push(run.name),
            }
        }
        match statuses {
            // The mark is a check run, so it is known all the same.
            Err(e) => checks.unread = Some(format!("{e:#}")),
            Ok(statuses) => match (statuses.total_count, statuses.state.as_str()) {
                (0, _) => {}
                (n, "success") => checks.passed += n,
                (n, "pending") => checks.running += n,
                _ => checks.failed.push("commit statuses".into()),
            },
        }
        Ok(checks)
    }

    /// Which of the `checks` of `commit` don't count, because a newer run of their
    /// workflow took their place. GitHub is only asked if one was cancelled. If it
    /// doesn't say, all of them count.
    pub async fn replaced(
        &self,
        repository: &str,
        commit: &str,
        checks: &[RunCheck<'_>],
    ) -> Vec<bool> {
        let mut runs = WorkflowRuns::default();
        if checks.iter().any(|check| check.cancelled) {
            let path = format!("/{}", workflow_runs_of(repository, commit));
            runs = self.read(repository, &path).await.unwrap_or_default();
        }
        guichet_core::replaced(checks, &runs.workflow_runs)
    }

    /// The latest opinion of everyone who reviewed.
    pub async fn reviews(&self, repository: &str, number: u64) -> Result<Reviews> {
        #[derive(Deserialize)]
        struct Review {
            user: Option<User>,
            state: String,
        }
        let path = format!("/repos/{repository}/pulls/{number}/reviews");
        let (list, complete) = self.pages::<Review>(repository, &path).await?;
        ensure!(complete, "GitHub didn't list every review");
        let mut latest: BTreeMap<String, String> = BTreeMap::new();
        for Review { user, state } in list {
            let login = user.map_or("unknown".into(), |u| u.login);
            // A comment doesn't take back an approval or a request for changes.
            if state != "COMMENTED" || !latest.contains_key(&login) {
                latest.insert(login, state);
            }
        }
        let mut reviews = Reviews::default();
        for (login, state) in latest {
            match state.as_str() {
                "APPROVED" => reviews.approved.push(login),
                "CHANGES_REQUESTED" => reviews.changes_requested.push(login),
                "COMMENTED" => reviews.commented.push(login),
                _ => {}
            }
        }
        Ok(reviews)
    }

    /// Whether a rule refuses to merge into `branch` while a review thread is open.
    pub async fn threads_block(&self, repository: &str, branch: &str) -> Result<bool> {
        #[derive(Deserialize)]
        struct Rule {
            #[serde(default)]
            parameters: Option<Parameters>,
        }
        #[derive(Deserialize)]
        struct Parameters {
            #[serde(default)]
            required_review_thread_resolution: bool,
        }
        let mut url = crate::Url::parse("https://api.github.com")?;
        url.path_segments_mut()
            .map_err(|()| err!("it has no path"))?
            .extend(["rules", "branches", branch]);
        let path = format!("/repos/{repository}{}", url.path());
        let (rules, _) = self.pages::<Rule>(repository, &path).await?;
        Ok((rules.into_iter().filter_map(|rule| rule.parameters))
            .any(|parameters| parameters.required_review_thread_resolution))
    }

    /// Ask with GraphQL. Fields named in `optional` can be missing in the answer, if
    /// the app may not read them. Anything else that is missing is an error.
    pub async fn query<T: DeserializeOwned>(
        &self,
        repository: &str,
        query: &str,
        variables: &Value,
        optional: &[&str],
    ) -> Result<T> {
        #[derive(Deserialize)]
        struct Reply {
            data: Option<Value>,
            #[serde(default)]
            errors: Vec<Problem>,
        }
        #[derive(Deserialize)]
        struct Problem {
            message: String,
            #[serde(default)]
            path: Vec<Value>,
        }
        let body = json!({ "query": query, "variables": variables });
        let reply: Reply = self.0.query(repository, &body).await?.parse()?;
        let is_optional = |problem: &Problem| {
            (problem.path.iter().filter_map(Value::as_str)).any(|part| optional.contains(&part))
        };
        if let Some(problem) = reply.errors.iter().find(|problem| !is_optional(problem)) {
            bail!("GitHub answered: {}", problem.message);
        }
        let data = reply.data.ok_or_else(|| err!("GitHub's answer is empty"))?;
        serde_json::from_value(data).wrap_err("GitHub's answer has an unexpected form")
    }

    /// Every entry of a list, and whether there can't be more.
    async fn pages<T: DeserializeOwned>(
        &self,
        repository: &str,
        path: &str,
    ) -> Result<(Vec<T>, bool)> {
        self.pages_of(repository, path, |entry| entry).await
    }

    /// The same, with only what `keep` leaves of each entry.
    async fn pages_of<T: DeserializeOwned>(
        &self,
        repository: &str,
        path: &str,
        keep: impl Fn(T) -> T,
    ) -> Result<(Vec<T>, bool)> {
        let separator = if path.contains('?') { '&' } else { '?' };
        let mut all = Vec::new();
        for page in 1..=MAX_PAGES {
            let path = format!("{path}{separator}per_page={PAGE}&page={page}");
            let entries: Vec<T> = self.read(repository, &path).await?;
            let last = entries.len() < PAGE;
            all.extend(entries.into_iter().map(&keep));
            if last {
                return Ok((all, true));
            }
        }
        Ok((all, false))
    }

    /// Add the check run to a commit. Returns its id.
    pub async fn mark(
        &self,
        repository: &str,
        commit: &str,
        conclusion: Conclusion,
        why: Why,
        confirmation: &str,
    ) -> Result<u64, MarkError> {
        let (result, title, summary) = match (conclusion, why) {
            (Conclusion::Success, Why::GoAhead) => (
                "success",
                "Approved",
                "The owner said \"merge it when it's done\" with a passkey, and everything is done.",
            ),
            (Conclusion::Failure, Why::GoAhead) => (
                "failure",
                "Not approved anymore",
                "Something came up before it was merged, or the owner withdrew the approval.",
            ),
            (Conclusion::Success, Why::Passkey) => (
                "success",
                "Approved",
                "The owner confirmed exactly this commit with a passkey. A new commit needs a new approval.",
            ),
            (Conclusion::Failure, Why::Passkey) => (
                "failure",
                "Approval withdrawn",
                "The owner took back the approval of this commit.",
            ),
        };
        let (check_name, app_id) = self.0.own_check();
        let body = json!({
            "name": check_name,
            "head_sha": commit,
            "status": "completed",
            "conclusion": result,
            "external_id": confirmation,
            "output": { "title": title, "summary": summary },
        });
        let answer = self.0.send_mark(repository, &body).await?;
        let run: Result<CheckRun> = answer.parse();
        match run {
            Ok(run)
                if run.name == check_name
                    && run.head_sha == commit
                    && run.conclusion.as_deref() == Some(result)
                    && run.app.as_ref().is_some_and(|app| app.id == app_id) =>
            {
                Ok(run.id)
            }
            Ok(_) => Err(MarkError::Unconfirmed(err!(
                "GitHub answered with another check run"
            ))),
            Err(e) if (400..500).contains(&answer.status) => Err(MarkError::Refused(e)),
            Err(e) => Err(MarkError::Unconfirmed(e)),
        }
    }

    async fn read<T: DeserializeOwned>(&self, repository: &str, path: &str) -> Result<T> {
        self.0.read(repository, path).await?.parse()
    }
}
