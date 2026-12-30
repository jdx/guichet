//! How the program talks to GitHub, as a GitHub App.
//!
//! There is one operation that changes anything: [`GitHub::mark`] adds a check
//! run to a commit. [`GitHub::query`] uses `POST` too, but its token can only read. Every token is limited to one repository and to what it is
//! for, and only `mark` asks for one that can write.

use crate::Clock;
use crate::config::Config;
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use guichet_approval::done::Change;
use jdx_err::{Result, WrapErr, bail, ensure, err};
use jiff::fmt::rfc2822::DateTimeParser;
use jiff::{SignedDuration, Timestamp};
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use rustls_pki_types::PrivateKeyDer;
use rustls_pki_types::pem::PemObject;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a request may take.
const TIMEOUT: Duration = Duration::from_secs(20);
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

/// What the app may be allowed to do. More is reported as a problem.
pub const PERMISSIONS: &[(&str, &str)] = &[
    ("checks", "write"),
    ("metadata", "read"),
    ("pull_requests", "read"),
    ("statuses", "read"),
];
/// What it also needs for "merge when it's done".
pub const ISSUES: (&str, &str) = ("issues", "read");

pub struct GitHub {
    agent: ureq::Agent,
    api: String,
    app_id: u64,
    check_name: String,
    key: RsaKeyPair,
    clock: Clock,
    /// By repository, and whether they can read issues.
    read_tokens: Mutex<HashMap<(String, bool), Token>>,
}

/// Has no `Debug`, so that it can't end up in a message.
#[derive(Clone, Deserialize)]
struct Token {
    token: String,
    expires_at: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conclusion {
    Success,
    Failure,
}

thread_local! {
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Do something whose requests all have to end by then. What is left of them fails.
pub fn until<T>(deadline: Instant, work: impl FnOnce() -> T) -> T {
    /// Also if `work` panics.
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            DEADLINE.set(None);
        }
    }
    DEADLINE.set(Some(deadline));
    let _reset = Reset;
    work()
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
    /// what [`GitHub::below`] is for.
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
}

#[derive(Deserialize)]
struct AppId {
    id: u64,
}

#[derive(Debug, Deserialize)]
pub struct App {
    pub id: u64,
    pub name: String,
    pub permissions: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
pub struct Installation {
    id: u64,
    pub permissions: BTreeMap<String, String>,
}

struct Answer {
    status: u16,
    /// The time on GitHub's clock.
    date: Option<Timestamp>,
    body: Vec<u8>,
}

impl Answer {
    fn parse<T: DeserializeOwned>(&self) -> Result<T> {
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

impl GitHub {
    pub fn new(config: &Config, key_pem: &[u8], clock: Clock) -> Result<Self> {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            // A redirect would mean that a repository was renamed. It has to be
            // changed in the configuration, not followed.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .https_only(config.api.starts_with("https://"))
            .timeout_global(Some(TIMEOUT))
            .user_agent("guichet-approve")
            .build()
            .into();
        Ok(Self {
            agent,
            api: config.api.clone(),
            app_id: config.app_id,
            check_name: config.check_name.clone(),
            key: read_key(key_pem)?,
            clock,
            read_tokens: Mutex::default(),
        })
    }

    pub fn app(&self) -> Result<App> {
        self.send("GET", "/app", &self.app_login()?, None)?.parse()
    }

    pub fn installation(&self, repository: &str) -> Result<Installation> {
        let path = format!("/repos/{repository}/installation");
        self.send("GET", &path, &self.app_login()?, None)?.parse()
    }

    /// The open pull requests, and whether that is all of them.
    pub fn open_pulls(&self, repository: &str) -> Result<(Vec<Pull>, bool)> {
        let path = format!("/repos/{repository}/pulls?state=open&sort=created&direction=desc");
        let (pulls, complete) = self.pages::<Pull>(repository, &path)?;
        let pulls = pulls
            .into_iter()
            .map(|p| p.validate(repository, None))
            .collect::<Result<_>>()?;
        Ok((pulls, complete))
    }

    pub fn pull(&self, repository: &str, number: u64) -> Result<Pull> {
        let token = self.read_token(repository, false)?;
        let path = format!("/repos/{repository}/pulls/{number}");
        let answer = self.send("GET", &path, &token, None)?;
        let mut pull = answer.parse::<Pull>()?.validate(repository, Some(number))?;
        pull.answered_at = answer.date;
        Ok(pull)
    }

    /// The open pull requests that `pull` is on top of, the lowest one first.
    ///
    /// The commit of `pull` contains theirs too. So an approval of it is also one
    /// of everything below, and that has to be exactly what they show. It is an
    /// error if anything about that isn't certain.
    pub fn below(&self, repository: &str, pull: &Pull) -> Result<Vec<Pull>> {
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
        let entries = self.read::<Entries>(repository, &path)?.pull_requests;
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
        let below = (numbers.iter())
            .map(|number| self.pull(repository, *number))
            .collect::<Result<Vec<_>>>()?;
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
            ensure!(
                upper.base.sha == lower.head.sha
                    && self.contains(repository, upper, &lower.head.sha)?,
                "#{} isn't up to date with #{}. Rebase the stack first",
                upper.number,
                lower.number
            );
        }
        Ok(below)
    }

    /// Whether the commit of `pull` was made on top of `commit`.
    fn contains(&self, repository: &str, pull: &Pull, commit: &str) -> Result<bool> {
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
        let (commits, _) = self.pages::<Commit>(repository, &path)?;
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
    fn unchanged(&self, repository: &str, pull: &Pull) -> Result<bool> {
        // GitHub's times have no fractions, so a change in the same second would
        // look like none. Whatever this is about was asked for after `answered_at`,
        // so a change around then has a later time. Both times are from GitHub's
        // clock.
        let quiet = (pull.answered_at).is_some_and(|at| pull.updated_at + SETTLED < at);
        let again = self.pull(repository, pull.number)?;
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
    pub fn files(
        &self,
        repository: &str,
        pull: &Pull,
        below: &[Pull],
    ) -> Result<(Vec<ChangedFile>, bool)> {
        let path = format!("/repos/{repository}/pulls/{}/files", pull.number);
        // Whether there is another page doesn't matter. GitHub's count is right even if
        // it is more than the list can have.
        let (files, _) = self.pages::<ChangedFile>(repository, &path)?;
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
            unchanged = unchanged && self.unchanged(repository, pull)?;
        }
        ensure!(
            unchanged,
            "it changed while it was being read. Load the page again in a few seconds"
        );
        let complete = files.len() as u64 == pull.changed_files;
        Ok((files, complete))
    }

    /// What CI says about a commit.
    pub fn checks(&self, repository: &str, commit: &str) -> Result<Checks> {
        #[derive(Deserialize)]
        struct Page {
            total_count: usize,
            check_runs: Vec<CheckRun>,
        }
        let mut runs: Vec<CheckRun> = Vec::new();
        for page in 1.. {
            let path =
                format!("/repos/{repository}/commits/{commit}/check-runs?per_page=100&page={page}");
            let answer: Page = self.read(repository, &path)?;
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
        let statuses: Combined = self.read(repository, &path)?;

        let mut checks = Checks::default();
        let mut newest = 0;
        for run in runs {
            let conclusion = run.conclusion.as_deref();
            if run.name == self.check_name && run.app.is_some_and(|app| app.id == self.app_id) {
                if run.id > newest {
                    newest = run.id;
                    checks.mark = Some(match conclusion {
                        Some("success") => Conclusion::Success,
                        _ => Conclusion::Failure,
                    });
                }
                continue;
            }
            match conclusion {
                None => checks.running += 1,
                Some("success" | "neutral" | "skipped") => checks.passed += 1,
                Some(_) => checks.failed.push(run.name),
            }
        }
        match (statuses.total_count, statuses.state.as_str()) {
            (0, _) => {}
            (n, "success") => checks.passed += n,
            (n, "pending") => checks.running += n,
            _ => checks.failed.push("commit statuses".into()),
        }
        Ok(checks)
    }

    /// The latest opinion of everyone who reviewed.
    pub fn reviews(&self, repository: &str, number: u64) -> Result<Reviews> {
        #[derive(Deserialize)]
        struct Review {
            user: Option<User>,
            state: String,
        }
        let path = format!("/repos/{repository}/pulls/{number}/reviews");
        let (list, complete) = self.pages::<Review>(repository, &path)?;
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

    /// The name of the mark, and the app that it is from.
    pub fn own_check(&self) -> (&str, u64) {
        (&self.check_name, self.app_id)
    }

    /// Whether a rule refuses to merge into `branch` while a review thread is open.
    pub fn threads_block(&self, repository: &str, branch: &str) -> Result<bool> {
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
        let mut url = url::Url::parse("https://api.github.com")?;
        url.path_segments_mut()
            .map_err(|()| err!("it has no path"))?
            .extend(["rules", "branches", branch]);
        let path = format!("/repos/{repository}{}", url.path());
        let (rules, _) = self.pages::<Rule>(repository, &path)?;
        Ok((rules.into_iter().filter_map(|rule| rule.parameters))
            .any(|parameters| parameters.required_review_thread_resolution))
    }

    /// Ask with GraphQL. Fields named in `optional` can be missing in the answer, if
    /// the app may not read them. Anything else that is missing is an error.
    pub fn query<T: DeserializeOwned>(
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
        // Without the permission, the list of issues could be empty and look complete.
        let token = self.read_token(repository, true)?;
        let body = json!({ "query": query, "variables": variables });
        let reply: Reply = self
            .send("POST", "/graphql", &token, Some(&body))?
            .parse()?;
        let is_optional = |problem: &Problem| {
            (problem.path.iter().filter_map(Value::as_str)).any(|part| optional.contains(&part))
        };
        if let Some(problem) = reply.errors.iter().find(|problem| !is_optional(problem)) {
            bail!("GitHub answered: {}", problem.message);
        }
        let data = reply.data.ok_or_else(|| err!("GitHub's answer is empty"))?;
        serde_json::from_value(data).wrap_err("GitHub's answer has an unexpected form")
    }

    /// Add the check run to a commit. Returns its id.
    pub fn mark(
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
        let body = json!({
            "name": self.check_name,
            "head_sha": commit,
            "status": "completed",
            "conclusion": result,
            "external_id": confirmation,
            "output": { "title": title, "summary": summary },
        });
        let token = self
            .token(repository, &[("checks", "write")])
            .map_err(MarkError::Refused)?;
        let path = format!("/repos/{repository}/check-runs");
        let answer = self
            .send("POST", &path, &token.token, Some(&body))
            .map_err(MarkError::Unconfirmed)?;
        let run: Result<CheckRun> = answer.parse();
        match run {
            Ok(run)
                if run.name == self.check_name
                    && run.head_sha == commit
                    && run.conclusion.as_deref() == Some(result)
                    && run.app.as_ref().is_some_and(|app| app.id == self.app_id) =>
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

    fn read<T: DeserializeOwned>(&self, repository: &str, path: &str) -> Result<T> {
        let token = self.read_token(repository, false)?;
        self.send("GET", path, &token, None)?.parse()
    }

    /// Every entry of a list, and whether there can't be more.
    fn pages<T: DeserializeOwned>(&self, repository: &str, path: &str) -> Result<(Vec<T>, bool)> {
        let separator = if path.contains('?') { '&' } else { '?' };
        let mut all = Vec::new();
        for page in 1..=MAX_PAGES {
            let path = format!("{path}{separator}per_page={PAGE}&page={page}");
            let entries: Vec<T> = self.read(repository, &path)?;
            let last = entries.len() < PAGE;
            all.extend(entries);
            if last {
                return Ok((all, true));
            }
        }
        Ok((all, false))
    }

    fn read_token(&self, repository: &str, issues: bool) -> Result<String> {
        let key = (repository.to_string(), issues);
        let cached = |tokens: &HashMap<(String, bool), Token>| {
            let soon = (self.clock)() + SignedDuration::from_mins(5);
            tokens
                .get(&key)
                .filter(|t| t.expires_at > soon)
                .map(|t| t.token.clone())
        };
        // Held while asking, so that parallel reads share one token.
        let mut tokens = self.read_tokens.lock().unwrap();
        if let Some(token) = cached(&tokens) {
            return Ok(token);
        }
        let mut permissions = vec![
            ("checks", "read"),
            ("pull_requests", "read"),
            ("statuses", "read"),
        ];
        if issues {
            permissions.push(ISSUES);
        }
        let token = self.token(repository, &permissions);
        let token = if issues {
            token.wrap_err(
                "the app needs the permission to read issues for \"merge when it's done\"",
            )?
        } else {
            token?
        };
        tokens.insert(key, token.clone());
        Ok(token.token)
    }

    fn token(&self, repository: &str, permissions: &[(&str, &str)]) -> Result<Token> {
        let id = self.installation(repository)?.id;
        let name = repository
            .split_once('/')
            .map_or(repository, |(_, name)| name);
        let body = json!({
            "repositories": [name],
            "permissions": permissions.iter().copied().collect::<BTreeMap<_, _>>(),
        });
        let path = format!("/app/installations/{id}/access_tokens");
        self.send("POST", &path, &self.app_login()?, Some(&body))?
            .parse()
            .wrap_err("could not get a token")
    }

    /// A short-lived proof that this is the app, made with its private key.
    fn app_login(&self) -> Result<String> {
        #[derive(Serialize)]
        struct Claims {
            iat: i64,
            exp: i64,
            iss: String,
        }
        let now = (self.clock)().as_second();
        // GitHub takes at most ten minutes. Its clock may be behind this one.
        let claims = Claims {
            iat: now - 60,
            exp: now + 9 * 60,
            iss: self.app_id.to_string(),
        };
        let text = format!(
            "{}.{}",
            BASE64_URL_SAFE_NO_PAD.encode(r#"{"alg":"RS256","typ":"JWT"}"#),
            BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims)?)
        );
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                text.as_bytes(),
                &mut signature,
            )
            .map_err(|_| err!("could not sign with the app's key"))?;
        Ok(format!(
            "{text}.{}",
            BASE64_URL_SAFE_NO_PAD.encode(signature)
        ))
    }

    /// Send a request. An `Err` means that no whole answer arrived.
    fn send(&self, method: &str, path: &str, login: &str, body: Option<&Value>) -> Result<Answer> {
        let left = DEADLINE.get().map_or(TIMEOUT, |deadline| {
            deadline.saturating_duration_since(Instant::now())
        });
        ensure!(!left.is_zero(), "there is no time left to ask GitHub");
        let limit = Some(left.min(TIMEOUT));
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.api))
            .header("accept", "application/vnd.github+json")
            .header("authorization", format!("Bearer {login}"))
            .header("x-github-api-version", "2022-11-28");
        let answer = match body {
            Some(body) => {
                let request = request
                    .header("content-type", "application/json")
                    .body(serde_json::to_vec(body)?)?;
                let request = self.agent.configure_request(request);
                self.agent.run(request.timeout_global(limit).build())
            }
            None => {
                let request = self.agent.configure_request(request.body(())?);
                self.agent.run(request.timeout_global(limit).build())
            }
        };
        let mut answer =
            (answer.wrap_err("GitHub can't be reached")).map_err(|e| e.code(UNAVAILABLE))?;
        let body = answer
            .body_mut()
            .with_config()
            .limit(64 << 20)
            .read_to_vec()
            .wrap_err("GitHub's answer broke off")
            .map_err(|e| e.code(UNAVAILABLE))?;
        let date = (answer.headers().get("date"))
            .and_then(|date| DateTimeParser::new().parse_timestamp(date.as_bytes()).ok());
        Ok(Answer {
            status: answer.status().as_u16(),
            date,
            body,
        })
    }
}

pub fn read_key(pem: &[u8]) -> Result<RsaKeyPair> {
    let key = PrivateKeyDer::from_pem_slice(pem)
        .map_err(|_| err!("the app's key isn't a private key in PEM form"))?;
    let key = match &key {
        PrivateKeyDer::Pkcs1(key) => RsaKeyPair::from_der(key.secret_pkcs1_der()),
        PrivateKeyDer::Pkcs8(key) => RsaKeyPair::from_pkcs8(key.secret_pkcs8_der()),
        _ => bail!("the app's key isn't an RSA key"),
    };
    // Its error only says what is wrong with the key, never what is in it.
    key.map_err(|e| err!("the app's key can't be used: {e}"))
}
