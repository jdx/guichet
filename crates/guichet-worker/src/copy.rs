//! Reading a whole pull request with GraphQL, and sharing the copy. [`crate::topic`] does the same
//! for issues and discussions, with the parts in here that aren't about pull requests.
//!
//! Usually this takes one request, whatever is written there. GraphQL has an hourly limit of its
//! own. Every page is read, or the read has failed: a check or a finding that is missing must
//! never look like one that isn't there.

use crate::look::People;
use crate::needs;
use crate::pulls::{self, Settings};
use guichet_core::{
    Author, Check, Comment, Findings, Link, Links, Post, PullCopy, READ_PAUSE, ReadAnswer,
    ReadRequest, Review, Rung, Thread, is_commit,
};
use guichet_github::GitHub;
use guichet_store::{Known, Shared, Store};
use jdx_err::{Result, WrapErr, bail};
use jiff::{SignedDuration, Timestamp};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::time::Duration;

/// More than for anything that people still read. Then it is unreadable.
const MOST_REQUESTS: u32 = 20;
/// Nothing new is asked for after that long. The `guichet` command waits for a minute.
const LONGEST: SignedDuration = SignedDuration::from_secs(20);
/// Nobody else reads the same pull request meanwhile. The last request takes at most 30
/// seconds, with the login.
const TURN: SignedDuration = SignedDuration::from_secs(60);
/// GitHub only works out whether something can be merged once someone asks for it.
const UNTIL_MERGEABLE: Duration = Duration::from_secs(3);
/// After that long, there is no time left to wait for it.
const LATE: SignedDuration = SignedDuration::from_secs(12);

const HEAD: &str = "number title url state isDraft mergeable mergeStateStatus reviewDecision \
    headRefName baseRefName updatedAt mergeCommit{oid} autoMergeRequest{enabledAt} \
    covered:autoMergeRequest(includeStack:true){enabledAt} \
    baseRepository{defaultBranchRef{name}} body \
    closingIssuesReferences(first:50){totalCount nodes{url}}";
/// An issue in there can be one that guichet may not see.
const CLOSES: &str = "closingIssuesReferences";
pub(crate) const POST: &str = "databaseId author{login __typename} body url createdAt publishedAt \
    lastEditedAt";
pub(crate) const PAGE: &str = "totalCount pageInfo{hasNextPage endCursor}";

/// The lists of a pull request.
#[derive(Clone, Copy)]
enum List {
    Checks,
    Suites,
    Threads,
    Reviews,
    Comments,
}

impl List {
    /// How to ask for a page of it: the first one, or the one after `$after`.
    fn page(self, after: &str) -> String {
        match self {
            Self::Checks => format!(
                "commits(last:1){{nodes{{commit{{oid statusCheckRollup{{contexts(first:100{after}){{{PAGE} \
                 nodes{{__typename ...on CheckRun{{name status conclusion title summary startedAt completedAt detailsUrl \
                 isRequired(pullRequestNumber:$number) checkSuite{{id app{{slug}} workflowRun{{workflow{{name}}}}}}}} \
                 ...on StatusContext{{context state createdAt targetUrl \
                 isRequired(pullRequestNumber:$number)}}}}}}}}}}}}}}"
            ),
            Self::Suites => format!(
                "commits(last:1){{nodes{{commit{{oid checkSuites(first:100{after}){{{PAGE} \
                 nodes{{id status workflowRun{{workflow{{name}}}}}}}}}}}}}}"
            ),
            Self::Threads => format!(
                "reviewThreads(first:100{after}){{{PAGE} nodes{{id isResolved isOutdated path line \
                 originalLine {}}}}}",
                replies("")
            ),
            Self::Reviews => format!(
                "reviews(first:100{after}){{{PAGE} nodes{{state submittedAt commit{{oid}} {POST}}}}}"
            ),
            Self::Comments => {
                format!("comments(first:100{after}){{{PAGE} nodes{{isMinimized {POST}}}}}")
            }
        }
    }
}

fn replies(after: &str) -> String {
    format!("comments(first:50{after}){{{PAGE} nodes{{{POST}}}}}")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page<T> {
    pub total_count: usize,
    pub page_info: PageInfo,
    /// GitHub leaves a hole for what it can't show. That is an error here.
    pub nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PageInfo {
    pub has_next_page: bool,
    pub end_cursor: Option<String>,
}

/// What every answer about a pull request says.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Newest {
    head_ref_oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Head {
    number: u64,
    title: String,
    url: String,
    state: String,
    is_draft: bool,
    #[serde(flatten)]
    merge: Merge,
    review_decision: Option<String>,
    head_ref_name: String,
    base_ref_name: String,
    updated_at: Timestamp,
    merge_commit: Option<MergeCommit>,
    #[serde(default, deserialize_with = "is_there")]
    auto_merge_request: Option<bool>,
    #[serde(default, deserialize_with = "is_there")]
    covered: Option<bool>,
    base_repository: Option<BaseRepository>,
    body: Option<String>,
    closing_issues_references: Option<Closes>,
    /// See [`public_pull`].
    #[serde(default)]
    repository_id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Merge {
    mergeable: String,
    merge_state_status: String,
}

/// Whether GitHub says that there is one. With `serde(default)`, a missing field is `None`.
pub(crate) fn is_there<'de, D: Deserializer<'de>>(from: D) -> Result<Option<bool>, D::Error> {
    let found = Option::<IgnoredAny>::deserialize(from)?;
    Ok(Some(found.is_some()))
}

#[derive(Deserialize)]
struct MergeCommit {
    oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BaseRepository {
    default_branch_ref: Option<Branch>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Closes {
    total_count: usize,
    /// With a hole for each that GitHub doesn't show. It isn't in the same repository, which is
    /// public.
    nodes: Vec<Option<ClosedIssue>>,
}

#[derive(Deserialize)]
struct ClosedIssue {
    url: String,
}

#[derive(Deserialize)]
struct Branch {
    name: String,
}

#[derive(Deserialize)]
struct Commits {
    commits: Nodes<CommitNode>,
}

#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Deserialize)]
struct CommitNode {
    commit: Commit,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Commit {
    oid: String,
    check_suites: Option<Page<WorkflowSuite>>,
    /// `None` if there is no check at all.
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct Rollup {
    contexts: Page<Context>,
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum Context {
    #[serde(rename_all = "camelCase")]
    CheckRun {
        name: String,
        status: String,
        conclusion: Option<String>,
        title: Option<String>,
        summary: Option<String>,
        started_at: Option<Timestamp>,
        completed_at: Option<Timestamp>,
        details_url: Option<String>,
        is_required: bool,
        check_suite: Option<Suite>,
    },
    #[serde(rename_all = "camelCase")]
    StatusContext {
        context: String,
        state: String,
        created_at: Timestamp,
        target_url: Option<String>,
        is_required: bool,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowSuite {
    id: String,
    status: String,
    workflow_run: Option<WorkflowRun>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Suite {
    id: String,
    workflow_run: Option<WorkflowRun>,
    app: Option<App>,
}

#[derive(Deserialize)]
struct App {
    slug: String,
}

#[derive(Deserialize)]
struct WorkflowRun {
    workflow: Workflow,
}

#[derive(Deserialize)]
struct Workflow {
    name: String,
}

/// Whether a commit status has this state for good.
fn is_over(state: &str) -> bool {
    !matches!(state, "PENDING" | "EXPECTED")
}

impl Context {
    fn began(&self) -> Option<Timestamp> {
        match self {
            Self::CheckRun { started_at, .. } => *started_at,
            Self::StatusContext { created_at, .. } => Some(*created_at),
        }
    }

    fn check(self, settings: &Settings<'_>) -> Check {
        match self {
            Self::CheckRun {
                name,
                status,
                conclusion,
                title,
                summary,
                started_at,
                completed_at,
                details_url,
                is_required,
                check_suite,
            } => {
                let (run, app) = match check_suite {
                    Some(suite) => (suite.workflow_run, suite.app),
                    None => (None, None),
                };
                let ended = status == "COMPLETED";
                let app = app.map(|app| app.slug);
                let reviewer = (app.as_ref()).is_some_and(|app| settings.reviewer(app).is_some());
                // Without a result, nobody knows whether there was a review.
                let result = conclusion.as_deref().unwrap_or("UNKNOWN").to_lowercase();
                let unreviewed = (reviewer && ended).then(|| {
                    pulls::unreviewed(
                        app.as_deref().unwrap_or_default(),
                        &result,
                        title.as_deref(),
                        summary.as_deref(),
                    )
                });
                Check {
                    name: match run {
                        Some(run) => format!("{} / {name}", run.workflow.name),
                        None => name,
                    },
                    state: match ended {
                        true => conclusion.unwrap_or_else(|| "UNKNOWN".into()),
                        false => status,
                    },
                    ended,
                    started_at,
                    ended_at: completed_at.or(started_at).filter(|_| ended),
                    required: is_required,
                    url: details_url,
                    app,
                    reviewer,
                    unreviewed: unreviewed.flatten(),
                }
            }
            Self::StatusContext {
                context,
                state,
                created_at,
                target_url,
                is_required,
            } => Check {
                name: context,
                started_at: Some(created_at),
                ended_at: is_over(&state).then_some(created_at),
                ended: is_over(&state),
                state,
                required: is_required,
                url: target_url,
                app: None,
                reviewer: false,
                unreviewed: None,
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadNode {
    id: String,
    is_resolved: bool,
    is_outdated: bool,
    path: String,
    line: Option<u64>,
    original_line: Option<u64>,
    comments: Page<PostNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PostNode {
    database_id: Option<u64>,
    author: Option<AuthorNode>,
    body: String,
    url: String,
    created_at: Timestamp,
    /// A comment on the code can be a draft for hours before anyone else sees it.
    published_at: Option<Timestamp>,
    last_edited_at: Option<Timestamp>,
}

#[derive(Deserialize)]
struct AuthorNode {
    login: String,
    #[serde(rename = "__typename")]
    kind: String,
}

impl From<PostNode> for Post {
    fn from(node: PostNode) -> Self {
        Self {
            id: node.database_id,
            by: node.author.map(|by| Author {
                name: by.login,
                kind: by.kind,
            }),
            at: node.published_at.unwrap_or(node.created_at),
            edited_at: node.last_edited_at,
            url: node.url,
            body: node.body,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewNode {
    state: String,
    submitted_at: Option<Timestamp>,
    commit: Option<ReviewCommit>,
    #[serde(flatten)]
    post: PostNode,
}

#[derive(Deserialize)]
struct ReviewCommit {
    oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentNode {
    is_minimized: bool,
    #[serde(flatten)]
    post: PostNode,
}

/// What GitHub shows of something.
pub(crate) enum Found<T> {
    Copy(Box<T>),
    Gone(Gone),
    /// It isn't what was asked for, but a pull request.
    Pull,
}

/// Why nothing of it may be shown or stored.
#[derive(Clone, Copy)]
pub(crate) enum Gone {
    Private,
    Unknown,
}

/// What an answer says about the pull request.
enum Answer {
    Pull(Value),
    Gone(Gone),
}

pub(crate) struct Reader<'a, G, C> {
    github: &'a G,
    clock: &'a C,
    pub repo: &'a str,
    pub number: u64,
    pub started: Timestamp,
    requests: Cell<u32>,
    /// A later answer said that not everyone can see it anymore.
    pub gone: Cell<Option<Gone>>,
}

/// GitHub's answer to a query.
#[derive(Deserialize)]
pub(crate) struct Reply {
    pub data: Option<Map<String, Value>>,
    #[serde(default)]
    pub errors: Vec<Problem>,
    /// Instead of both, if GitHub doesn't answer the query at all.
    message: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Problem {
    #[serde(rename = "type")]
    kind: Option<String>,
    pub message: String,
    #[serde(default)]
    path: Vec<Value>,
}

impl Problem {
    /// It is only about the issues that a merge closes. Without them, the rest is still whole.
    fn is_about_closes(&self) -> bool {
        self.path.iter().any(|part| part == CLOSES)
    }

    /// GitHub doesn't find all of what `root` asks for, and not only something in it.
    pub fn is_missing(&self, root: &str) -> bool {
        self.kind.as_deref() == Some("NOT_FOUND")
            && self.path.len() <= 2
            && self.path.first().is_some_and(|part| part == root)
    }
}

impl<'a, G: GitHub, C: Fn() -> Timestamp> Reader<'a, G, C> {
    pub fn new(github: &'a G, repo: &'a str, number: u64, clock: &'a C) -> Self {
        Self {
            github,
            clock,
            repo,
            number,
            started: clock(),
            requests: Cell::new(0),
            gone: Cell::new(None),
        }
    }

    /// Send a query. The answer can say that something is missing.
    pub async fn send(&self, query: String, variables: Value) -> Result<Reply> {
        self.requests.set(self.requests.get() + 1);
        if self.requests.get() > MOST_REQUESTS {
            bail!("it is too long");
        }
        if (self.clock)().duration_since(self.started) > LONGEST {
            bail!("GitHub is too slow");
        }
        let body = json!({ "query": query, "variables": variables });
        let res = self.github.query(&body.to_string()).await?;
        let reply = serde_json::from_str::<Reply>(&res.body);
        if res.status != 200 {
            let why = reply.ok().and_then(|reply| reply.message);
            let why = why.map(|why| format!(": {why}")).unwrap_or_default();
            bail!("GitHub answered {}{why}", res.status);
        }
        reply.wrap_err("GitHub's answer is unreadable")
    }

    /// Send a query, and get `data`, or `None` if GitHub doesn't find what it is about.
    async fn ask(&self, query: String, variables: Value) -> Result<Option<Map<String, Value>>> {
        let reply = self.send(query, variables).await?;
        let mut problems = reply.errors.iter().filter(|p| !p.is_about_closes());
        if let Some(problem) = problems.next() {
            // Then everything in it is missing too. Anything else that GitHub doesn't show could
            // be a check or a finding.
            if reply.errors.iter().any(|p| p.is_missing("repository")) {
                return Ok(None);
            }
            bail!("GitHub answered: {}", problem.message);
        }
        match reply.data {
            Some(data) => Ok(Some(data)),
            None => bail!("GitHub's answer is empty"),
        }
    }

    /// GitHub keeps merged entries in the stack. A gap in our open PR
    /// search alone never proves that those entries have landed.
    pub async fn merged_prefix(&self, stack: guichet_core::Stack, head: &str) -> Result<bool> {
        let fields = "stack { number size entries(first:100) { totalCount nodes { position pullRequest { number state } } } }";
        let Answer::Pull(pull) = self.pull(fields, None).await? else {
            return Ok(false);
        };
        Ok(pull["headRefOid"] == head && prefix_matches(&pull["stack"], stack, self.number))
    }

    /// Ask for these fields of the pull request.
    async fn pull(&self, fields: &str, after: Option<&str>) -> Result<Answer> {
        let (owner, name) = self.repo.split_once('/').unwrap_or_default();
        let declared = after.map_or("", |_| ",$after:String!");
        let query = format!(
            "query($owner:String!,$name:String!,$number:Int!{declared}){{\
             repository(owner:$owner,name:$name){{databaseId isPrivate nameWithOwner \
             pullRequest(number:$number){{headRefOid {fields}}}}}}}"
        );
        let mut variables = json!({ "owner": owner, "name": name, "number": self.number });
        if let Some(after) = after {
            variables["after"] = after.into();
        }
        let Some(mut data) = self.ask(query, variables).await? else {
            return Ok(Answer::Gone(Gone::Unknown));
        };
        public_pull(&mut data)
    }

    /// It must still be the pull request that the first answer was about.
    fn same_head(&self, answer: Answer, head: &str) -> Result<Value> {
        let gone = match answer {
            Answer::Pull(pull) if part::<Newest>(&pull)?.head_ref_oid == head => return Ok(pull),
            Answer::Pull(_) => bail!("a new commit was pushed while guichet read it"),
            Answer::Gone(gone) => gone,
        };
        self.gone.set(Some(gone));
        bail!("it was removed while guichet read it");
    }

    /// The same for something that belongs to what was read before.
    async fn more<T: DeserializeOwned>(
        &self,
        fields: &str,
        after: Option<&str>,
        head: &str,
    ) -> Result<T> {
        part(&self.same_head(self.pull(fields, after).await?, head)?)
    }

    /// Read the other pages of a list.
    async fn rest<T, P>(
        &self,
        first: Page<T>,
        list: List,
        head: &str,
        page: impl Fn(P) -> Option<Page<T>>,
    ) -> Result<Vec<T>>
    where
        P: DeserializeOwned,
    {
        let Page {
            total_count,
            mut page_info,
            mut nodes,
        } = first;
        while page_info.has_next_page {
            let after = page_info.end_cursor.as_deref();
            let fields = list.page(",after:$after");
            let more = self
                .more(&fields, Some(after.unwrap_or_default()), head)
                .await?;
            let Some(more) = page(more) else {
                bail!("a part of it is gone");
            };
            nodes.extend(more.nodes);
            page_info = more.page_info;
        }
        complete(nodes, total_count)
    }

    /// The same for what was written in a thread.
    async fn posts(&self, thread: &str, first: Page<PostNode>, head: &str) -> Result<Vec<Post>> {
        let Page {
            total_count,
            mut page_info,
            mut nodes,
        } = first;
        while page_info.has_next_page {
            let query = format!(
                "query($owner:String!,$name:String!,$number:Int!,$id:ID!,$after:String!){{\
                 repository(owner:$owner,name:$name){{isPrivate \
                 pullRequest(number:$number){{headRefOid}}}} \
                 node(id:$id){{...on PullRequestReviewThread{{{}}}}}}}",
                replies(",after:$after")
            );
            let (owner, name) = self.repo.split_once('/').unwrap_or_default();
            let after = page_info.end_cursor.unwrap_or_default();
            let variables = json!({ "owner": owner, "name": name, "number": self.number,
                "id": thread, "after": after });
            let mut data = self.ask(query, variables).await?.unwrap_or_default();
            self.same_head(public_pull(&mut data)?, head)?;
            let mut node = data.remove("node").unwrap_or_default();
            let more = node.get_mut("comments").map(Value::take);
            let more: Page<PostNode> = part(&more.unwrap_or_default())?;
            nodes.extend(more.nodes);
            page_info = more.page_info;
        }
        let nodes = complete(nodes, total_count)?;
        Ok(nodes.into_iter().map(Post::from).collect())
    }
}

fn prefix_matches(value: &Value, stack: guichet_core::Stack, number: u64) -> bool {
    let entries = &value["entries"];
    let Some(nodes) = entries["nodes"].as_array() else {
        return false;
    };
    if value["number"] != stack.number
        || value["size"] != stack.size
        || entries["totalCount"] != stack.size
        || nodes.len() != stack.size
        || !(2..=stack.size).contains(&stack.position)
    {
        return false;
    }
    let mut ordered: Vec<_> = nodes.iter().collect();
    ordered.sort_by_key(|n| n["position"].as_u64());
    ordered.iter().enumerate().all(|(i, node)| {
        let pr = &node["pullRequest"];
        node["position"] == i + 1
            && if i + 1 < stack.position {
                pr["state"] == "MERGED"
            } else {
                pr["state"] == "OPEN" && (i + 1 != stack.position || pr["number"] == number)
            }
    })
}

/// The pull request in an answer, if everyone can see it.
fn public_pull(data: &mut Map<String, Value>) -> Result<Answer> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Repository {
        /// Not asked for with every page.
        database_id: Option<i64>,
        is_private: bool,
        pull_request: Option<Value>,
    }
    let repository = data.remove("repository").unwrap_or_default();
    let Some(repository) = part::<Option<Repository>>(&repository)? else {
        return Ok(Answer::Gone(Gone::Unknown));
    };
    // The app can see more than the public if it is installed there.
    if repository.is_private {
        return Ok(Answer::Gone(Gone::Private));
    }
    let mut pull = repository.pull_request;
    if let (Some(pull), Some(id)) = (&mut pull, repository.database_id) {
        pull["repositoryId"] = id.into();
    }
    Ok(pull.map_or(Answer::Gone(Gone::Unknown), Answer::Pull))
}

/// The part of an answer that `T` is about.
pub(crate) fn part<T: DeserializeOwned>(answer: &Value) -> Result<T> {
    T::deserialize(answer).wrap_err("GitHub's answer has an unexpected form")
}

pub(crate) fn complete<T>(nodes: Vec<T>, total: usize) -> Result<Vec<T>> {
    if nodes.len() < total {
        bail!("GitHub only listed {} of {total} entries", nodes.len());
    }
    Ok(nodes)
}

fn last_commit(commits: Commits) -> Option<Commit> {
    Some(commits.commits.nodes.into_iter().next()?.commit)
}

/// A workflow can be queued before the first job or between batches of jobs.
/// Once a job is visible, wait for it by name so --except still works.
fn pending_workflows(suites: Vec<WorkflowSuite>, contexts: &[Context]) -> Vec<String> {
    let active: std::collections::HashSet<_> = contexts
        .iter()
        .filter_map(|context| match context {
            Context::CheckRun {
                status,
                check_suite: Some(suite),
                ..
            } if status != "COMPLETED" => Some(&suite.id),
            _ => None,
        })
        .collect();
    suites
        .into_iter()
        .filter(|suite| suite.status != "COMPLETED" && !active.contains(&suite.id))
        .filter_map(|suite| Some(suite.workflow_run?.workflow.name))
        .collect()
}

/// What it links in its own repository. `None` if GitHub doesn't say all of it.
fn links(about: &Head) -> Option<Links> {
    // The link that someone asked with can have an old name of the repository.
    let repo = Link::parse(&about.url)?.repo;
    let closes = about.closing_issues_references.as_ref()?;
    if closes.nodes.len() < closes.total_count {
        return None;
    }
    let closes = closes.nodes.iter().flatten().map(|issue| &*issue.url);
    Some(Links::read(&repo, about.body.as_deref()?, closes))
}

/// A review that didn't happen doesn't matter anymore once the bot has begun another one.
fn forget_repeated(checks: &mut [Check]) {
    let runs: Vec<_> = (checks.iter().filter(|check| check.reviewer))
        .map(|check| (check.app.clone(), check.name.clone(), check.started_at))
        .collect();
    for check in checks.iter_mut().filter(|check| check.unreviewed.is_some()) {
        let is_newer = |(app, name, at): &(Option<String>, String, Option<Timestamp>)| {
            *app == check.app && *name == check.name && *at > check.started_at
        };
        if runs.iter().any(is_newer) {
            check.unreviewed = None;
        }
    }
}

/// Read all of a pull request. `before` is a commit that was there at a time.
pub(crate) async fn read(
    github: &impl GitHub,
    repo: &str,
    number: u64,
    before: Option<(&str, Timestamp)>,
    settings: &Settings<'_>,
    clock: &impl Fn() -> Timestamp,
) -> Result<Found<PullCopy>> {
    let reader = Reader::new(github, repo, number, clock);
    let found = read_all(&reader, before, settings).await;
    // That isn't a failed read: nothing of it may stay, whoever has read it.
    reader
        .gone
        .take()
        .map_or(found, |gone| Ok(Found::Gone(gone)))
}

async fn read_all<G: GitHub, C: Fn() -> Timestamp>(
    reader: &Reader<'_, G, C>,
    before: Option<(&str, Timestamp)>,
    settings: &Settings<'_>,
) -> Result<Found<PullCopy>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Threads {
        review_threads: Page<ThreadNode>,
    }
    #[derive(Deserialize)]
    struct Reviews {
        reviews: Page<ReviewNode>,
    }
    #[derive(Deserialize)]
    struct Comments {
        comments: Page<CommentNode>,
    }
    let read_at = reader.started;
    let lists = [
        List::Checks,
        List::Suites,
        List::Threads,
        List::Reviews,
        List::Comments,
    ];
    let lists = lists.map(|list| list.page("")).join(" ");
    let pull = match reader.pull(&format!("{HEAD} {lists}"), None).await? {
        Answer::Pull(pull) => pull,
        Answer::Gone(gone) => return Ok(Found::Gone(gone)),
    };
    let Newest { head_ref_oid: head } = part(&pull)?;
    let mut about: Head = part(&pull)?;

    let Some(commit) = last_commit(part(&pull)?) else {
        bail!("GitHub shows no commit of it");
    };
    if commit.oid != head {
        bail!("a new commit was pushed while guichet read it");
    }
    let Some(first) = commit.check_suites else {
        bail!("GitHub didn't list the check suites");
    };
    let suites = reader
        .rest(first, List::Suites, &head, |more| {
            last_commit(more)?.check_suites
        })
        .await?;
    let contexts = match commit.status_check_rollup.map(|rollup| rollup.contexts) {
        Some(first) => {
            let page = |more| Some(last_commit(more)?.status_check_rollup?.contexts);
            reader.rest(first, List::Checks, &head, page).await?
        }
        None => Vec::new(),
    };
    let Threads { review_threads } = part(&pull)?;
    let page = |more: Threads| Some(more.review_threads);
    let nodes = reader
        .rest(review_threads, List::Threads, &head, page)
        .await?;
    let mut threads = Vec::new();
    for node in nodes {
        threads.push(Thread {
            posts: reader.posts(&node.id, node.comments, &head).await?,
            id: node.id,
            resolved: node.is_resolved,
            outdated: node.is_outdated,
            unanswered: false,
            path: node.path,
            line: node.line.or(node.original_line),
        });
    }
    let Reviews { reviews } = part(&pull)?;
    let page = |more: Reviews| Some(more.reviews);
    let reviews = reader.rest(reviews, List::Reviews, &head, page).await?;
    let Comments { comments } = part(&pull)?;
    let page = |more: Comments| Some(more.comments);
    let comments = reader.rest(comments, List::Comments, &head, page).await?;

    // Without the time for it, the copy says that GitHub doesn't know yet, which is true.
    let has_time =
        (reader.clock)().duration_since(read_at) < LATE && reader.requests.get() < MOST_REQUESTS;
    if about.state == "OPEN" && about.merge.mergeable == "UNKNOWN" && has_time {
        reader.github.pause(UNTIL_MERGEABLE).await?;
        let fields = "mergeable mergeStateStatus";
        about.merge = reader.more(fields, None, &head).await?;
    }

    let links = links(&about);
    // A push changes `updated_at` too, and the checks begin after it. So the commit is at
    // least as old as both say.
    let began = contexts.iter().filter_map(Context::began).min();
    let pushed = began.max(Some(about.updated_at)).unwrap_or(read_at);
    let seen = before.filter(|(commit, _)| *commit == head);
    let pending_workflows = pending_workflows(suites, &contexts);
    let mut checks: Vec<_> = (contexts.into_iter())
        .map(|context| context.check(settings))
        .collect();
    forget_repeated(&mut checks);
    let head_at = seen.map_or(pushed, |(_, at)| at.min(pushed)).min(read_at);
    Ok(Found::Copy(Box::new(PullCopy {
        read_at,
        repo: reader.repo.into(),
        repo_id: about.repository_id,
        number: about.number,
        title: about.title,
        url: about.url,
        state: about.state,
        draft: about.is_draft,
        mergeable: about.merge.mergeable,
        merge_state: about.merge.merge_state_status,
        review: about.review_decision,
        branch: about.head_ref_name,
        into_default: (about.base_repository)
            .and_then(|base| base.default_branch_ref)
            .is_some_and(|branch| branch.name == about.base_ref_name),
        onto: about.base_ref_name,
        head,
        head_at,
        updated_at: about.updated_at,
        links,
        merge_commit: about.merge_commit.map(|commit| commit.oid),
        auto_merge: if about.covered == Some(true) {
            Some(true)
        } else {
            about.auto_merge_request
        },
        pending_workflows,
        checks,
        threads,
        reviews: (reviews.into_iter())
            .map(|node| Review {
                state: node.state,
                commit: node.commit.map(|commit| commit.oid),
                post: Post {
                    at: node.submitted_at.unwrap_or(node.post.created_at),
                    ..node.post.into()
                },
            })
            .collect(),
        comments: (comments.into_iter())
            .map(|node| Comment {
                hidden: node.is_minimized,
                post: node.post.into(),
            })
            .collect(),
    })))
}

/// Answer someone who wants to read a pull request, from the copy if that is new enough.
/// The check for the approval waits for the user, so nobody else waits for it.
///
/// If guichet can't read it, this is an error, even if there is an older copy.
pub async fn answer(
    github: &impl GitHub,
    store: &Store,
    request: &ReadRequest,
    settings: &Settings<'_>,
    clock: impl Fn() -> Timestamp,
) -> Result<ReadAnswer> {
    let mut answer = find(github, store, request, settings, &clock).await?;
    if let ReadAnswer::Read {
        pull,
        waiting_for,
        failed,
        findings,
        needs,
    } = &mut answer
    {
        // Most of the time, nobody has to know the user's name.
        let me = match request.needs || needs::depends_on_name(pull) {
            true => store.me().await?.map(|(me, _)| me),
            false => None,
        };
        // Bots mark their texts in a way that people don't see.
        let mut written = None;
        if request.needs {
            // Without it, the user's own words would look like someone else's.
            let Some(me) = &me else {
                bail!(
                    "guichet doesn't know your name on GitHub, so it can't tell your words from others'. It needs GITHUB_TOKEN for that, and learns the name in its next check"
                );
            };
            written = Some(needs::written(pull, &People::new(me, settings.machines)));
        }
        let open = (request.wait).then(|| needs::findings(pull, me.as_deref(), settings.machines));
        needs::mark_unanswered(pull, me.as_deref(), settings.machines);
        **pull = pull.clone().cleaned();
        *needs = written.map(|written| {
            let state = needs::state(pull, settings.approval_check);
            state.into_iter().chain(written).collect()
        });
        if let Some(open) = open {
            let now = clock();
            let reviewers = store.reviewers(pull.repo_id, now).await?;
            *waiting_for = Some(pull.waiting_for(&reviewers, settings.approval_check, now));
            *failed = Some(needs::failed(pull, settings.approval_check));
            let reviewing = pull.reviewing(&reviewers, now);
            *findings = Some(Findings { open, reviewing });
        }
    }
    Ok(answer)
}

/// The same, with what people don't see on GitHub still in the texts.
async fn find(
    github: &impl GitHub,
    store: &Store,
    request: &ReadRequest,
    settings: &Settings<'_>,
    clock: &impl Fn() -> Timestamp,
) -> Result<ReadAnswer> {
    let Some(link) = Link::parse(&request.link).filter(|link| !link.discussion) else {
        bail!("this isn't a link to a pull request on GitHub");
    };
    if (request.commit.as_deref()).is_some_and(|commit| !is_commit(commit)) {
        bail!("this isn't a commit. It takes at least the first 7 characters of its name");
    }
    let answers = |copy: &PullCopy, rung, now| copy.answers(request, rung, now);
    let read = async |known: Option<&PullCopy>| {
        let before = known.map(|copy| (&*copy.head, copy.head_at));
        read(github, &link.repo, link.number, before, settings, clock).await
    };
    Ok(match shared(store, &link, clock, answers, read).await? {
        None => ReadAnswer::Busy,
        Some(Found::Copy(copy)) => about(*copy, request),
        Some(Found::Gone(Gone::Private)) => ReadAnswer::Private,
        Some(Found::Gone(Gone::Unknown) | Found::Pull) => ReadAnswer::Unknown,
    })
}

/// Get the copy if it `answers`, or `read` it on GitHub for everyone who asks. `None` if someone
/// else is reading it now.
pub(crate) async fn shared<T: Shared>(
    store: &Store,
    link: &Link,
    clock: &impl Fn() -> Timestamp,
    answers: impl Fn(&T, Rung, Timestamp) -> bool,
    read: impl AsyncFnOnce(Option<&T>) -> Result<Found<T>>,
) -> Result<Option<Found<T>>> {
    let Link { repo, number, .. } = link;
    let now = clock();
    let failed = |why: &str| format!("guichet couldn't read it on GitHub: {why}");
    let Known {
        copy: known,
        error,
        rung,
    } = store.copy::<T>(repo, *number, now).await?;
    if let Some(error) = error {
        bail!("{}", failed(&error));
    }
    if known.as_ref().is_some_and(|copy| answers(copy, rung, now)) {
        return Ok(known.map(|copy| Found::Copy(Box::new(copy))));
    }
    let turn = now + TURN;
    if !store.begin_read(repo, *number, now, turn).await? {
        return Ok(None);
    }
    let found = match read(known.as_ref()).await {
        Ok(found) => found,
        Err(err) => {
            let why = format!("{err:#}");
            let until = clock() + READ_PAUSE;
            let turn = Some((turn, until));
            store.read_failed(repo, *number, &why, now, turn).await?;
            bail!("{}", failed(&why));
        }
    };
    match &found {
        Found::Copy(copy) => store.save_copy(repo, *number, &**copy, Some(turn)).await?,
        Found::Gone(_) => store.forget_copy(repo, *number, clock()).await?,
        Found::Pull => store.end_read(repo, *number, turn).await?,
    }
    Ok(Some(found))
}

fn about(copy: PullCopy, request: &ReadRequest) -> ReadAnswer {
    match &request.commit {
        Some(commit) if !copy.is_at(commit) => ReadAnswer::OtherCommit {
            newest: copy.head,
            read_at: copy.read_at,
        },
        _ => ReadAnswer::Read {
            pull: Box::new(copy),
            waiting_for: None,
            failed: None,
            findings: None,
            needs: None,
        },
    }
}

/// What GitHub's GraphQL API answers in tests.
#[cfg(test)]
pub(crate) mod example {
    use super::*;
    use guichet_github::Response;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    /// GitHub that answers with these, one after the other. The last one stays.
    #[derive(Default)]
    pub struct Fake {
        pub replies: RefCell<VecDeque<Value>>,
        pub asked: RefCell<Vec<Value>>,
        pub pauses: Cell<u32>,
        pub status: Cell<u16>,
    }

    impl Fake {
        pub fn new(replies: impl IntoIterator<Item = Value>) -> Self {
            Self {
                replies: RefCell::new(replies.into_iter().collect()),
                status: Cell::new(200),
                ..Self::default()
            }
        }

        pub fn set(&self, reply: Value) {
            *self.replies.borrow_mut() = VecDeque::from([reply]);
        }

        pub fn count(&self) -> usize {
            self.asked.borrow().len()
        }
    }

    impl GitHub for Fake {
        async fn get(&self, _: &str, _: Option<&str>) -> Result<Response> {
            panic!("this only takes GraphQL")
        }

        async fn query(&self, body: &str) -> Result<Response> {
            self.asked.borrow_mut().push(serde_json::from_str(body)?);
            let mut replies = self.replies.borrow_mut();
            let reply = match replies.len() {
                1 => replies[0].clone(),
                _ => replies.pop_front().unwrap(),
            };
            Ok(Response::new(self.status.get(), &[], reply.to_string()))
        }

        async fn pause(&self, _: Duration) -> Result<()> {
            self.pauses.set(self.pauses.get() + 1);
            Ok(())
        }
    }

    pub fn page(nodes: Value) -> Value {
        let total = nodes.as_array().unwrap().len();
        json!({ "totalCount": total, "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": nodes })
    }

    pub fn checks(head: &str, contexts: Value) -> Value {
        json!({ "nodes": [{ "commit": { "oid": head, "checkSuites": page(json!([])), "statusCheckRollup": { "contexts": page(contexts) } } }] })
    }

    pub fn check(status: &str, conclusion: Option<&str>) -> Value {
        json!({ "__typename": "CheckRun", "name": "test", "status": status, "conclusion": conclusion,
            "startedAt": "2027-01-15T06:00:00Z", "detailsUrl": "https://example.com/1", "isRequired": true,
            "checkSuite": { "id": "first", "app": { "slug": "github-actions" }, "workflowRun": { "workflow": { "name": "CI" } } } })
    }

    pub fn post(by: &str, kind: &str, body: &str) -> Value {
        json!({ "databaseId": 1, "author": { "login": by, "__typename": kind }, "body": body,
            "url": "https://github.com/example/widget/pull/7#1", "createdAt": "2027-01-15T06:10:00Z", "lastEditedAt": null })
    }

    pub fn thread(resolved: bool, posts: Value) -> Value {
        json!({ "id": "T1", "isResolved": resolved, "isOutdated": false, "path": "src/a.rs", "line": null,
            "originalLine": 3, "comments": page(posts) })
    }

    pub fn pull(head: &str) -> Value {
        json!({ "number": 7, "title": "Example", "url": "https://github.com/example/widget/pull/7", "state": "OPEN",
            "isDraft": false, "mergeable": "MERGEABLE", "mergeStateStatus": "CLEAN", "reviewDecision": null,
            "headRefName": "topic", "baseRefName": "main",
            "baseRepository": { "defaultBranchRef": { "name": "main" } }, "headRefOid": head, "updatedAt": "2027-01-15T07:00:00Z",
            "autoMergeRequest": null, "body": "", "closingIssuesReferences": { "totalCount": 0, "nodes": [] },
            "commits": checks(head, json!([check("COMPLETED", Some("SUCCESS"))])),
            "reviewThreads": page(json!([])), "reviews": page(json!([])), "comments": page(json!([])) })
    }

    pub fn reply(pull: Value) -> Value {
        json!({ "data": { "repository": { "databaseId": 1, "isPrivate": false, "nameWithOwner": "example/widget", "pullRequest": pull } } })
    }
}

#[cfg(test)]
mod tests {
    use super::example::*;
    use super::*;
    use crate::pulls::{APPROVAL_CHECK, REVIEWERS};
    use guichet_store::ready;

    #[test]
    fn missing_entries_must_have_merged() {
        let stack = guichet_core::Stack {
            number: 9,
            size: 2,
            position: 2,
        };
        let mut data = json!({"number":9,"size":2,"entries":{"totalCount":2,"nodes":[
            {"position":1,"pullRequest":{"number":6,"state":"MERGED"}},
            {"position":2,"pullRequest":{"number":7,"state":"OPEN"}}]}});
        assert!(prefix_matches(&data, stack, 7));
        assert!(!prefix_matches(&data, stack, 8));
        data["entries"]["nodes"][0]["pullRequest"]["state"] = json!("OPEN");
        assert!(!prefix_matches(&data, stack, 7));
        data["entries"]["nodes"][0] = Value::Null;
        assert!(!prefix_matches(&data, stack, 7));
    }

    const SETTINGS: Settings<'_> = Settings {
        machines: "robot",
        reviewers: REVIEWERS,
        approval_check: APPROVAL_CHECK,
    };
    /// 2027-01-15T08:00:00Z
    const START: i64 = 1_800_000_000;
    const HEAD: &str = "abcdef0123456789";

    fn time(second: i64) -> Timestamp {
        Timestamp::from_second(START + second).unwrap()
    }

    impl Fake {
        fn read(&self) -> Result<Found<PullCopy>> {
            ready(read(self, "example/widget", 7, None, &SETTINGS, &|| {
                time(0)
            }))
        }

        fn copy(&self) -> PullCopy {
            match self.read().unwrap() {
                Found::Copy(copy) => *copy,
                _ => panic!("GitHub shows it"),
            }
        }

        fn problem(&self) -> String {
            let found = self.read().map(|_| "it was read".to_string());
            found.unwrap_or_else(|err| format!("{err:#}"))
        }
    }

    fn with(change: Value) -> Value {
        let mut pull = pull(HEAD);
        let change = change.as_object().unwrap().clone();
        pull.as_object_mut().unwrap().extend(change);
        pull
    }

    fn running() -> Value {
        with(json!({ "commits": checks(HEAD, json!([check("IN_PROGRESS", None)])) }))
    }

    #[test]
    fn one_request_reads_everything() {
        let mut review = post("someone", "User", "Please change this.");
        review["state"] = "CHANGES_REQUESTED".into();
        review["submittedAt"] = "2027-01-15T06:20:00Z".into();
        review["commit"] = json!({ "oid": "old" });
        let mut comment = post("robot", "Bot", "Done.");
        comment["isMinimized"] = true.into();
        comment["lastEditedAt"] = "2027-01-15T06:30:00Z".into();
        let mut deleted = post("", "", "Hm");
        // It was a draft until its review was submitted.
        deleted["publishedAt"] = "2027-01-15T06:40:00Z".into();
        deleted["author"] = Value::Null;
        let status = json!({ "__typename": "StatusContext", "context": "deploy", "state": "PENDING",
            "createdAt": "2027-01-15T06:00:00Z", "targetUrl": null, "isRequired": false });
        let mut external = check("COMPLETED", Some("FAILURE"));
        external["checkSuite"]["workflowRun"] = Value::Null;
        let fake = Fake::new([reply(with(json!({
            "commits": checks(HEAD, json!([check("COMPLETED", Some("SUCCESS")), external, status])),
            "reviewThreads": page(json!([thread(false, json!([deleted, post("me", "User", "Fixed")]))])),
            "reviews": page(json!([review])), "comments": page(json!([comment])),
        })))]);
        let copy = fake.copy();
        assert_eq!((fake.count(), fake.pauses.get()), (1, 0));
        let checks: Vec<_> = (copy.checks.iter())
            .map(|c| (&*c.name, &*c.state, c.ended, c.required))
            .collect();
        assert_eq!(
            checks,
            [
                ("CI / test", "SUCCESS", true, true),
                ("test", "FAILURE", true, true),
                ("deploy", "PENDING", false, false),
            ]
        );
        let thread = &copy.threads[0];
        assert_eq!((thread.resolved, thread.line), (false, Some(3)));
        let words: Vec<_> = thread.posts.iter().map(|p| (p.who(), &*p.body)).collect();
        assert_eq!(words, [("ghost", "Hm"), ("me", "Fixed")]);
        let times: Vec<_> = thread.posts.iter().map(|p| p.at.to_string()).collect();
        assert_eq!(times, ["2027-01-15T06:40:00Z", "2027-01-15T06:10:00Z"]);
        let review = &copy.reviews[0];
        assert_eq!(review.commit.as_deref(), Some("old"));
        assert_eq!(review.post.at.to_string(), "2027-01-15T06:20:00Z");
        let comment = &copy.comments[0];
        assert!(comment.hidden);
        assert_eq!(
            comment.post.changed_at().to_string(),
            "2027-01-15T06:30:00Z"
        );
        // Without any check, there is no list of them.
        let none = json!({ "nodes": [{ "commit": { "oid": HEAD, "checkSuites": page(json!([])), "statusCheckRollup": null } }] });
        assert!(
            Fake::new([reply(with(json!({ "commits": none })))])
                .copy()
                .checks
                .is_empty()
        );
    }

    #[test]
    fn long_lists_are_read_to_the_end() {
        // The first page of a list with two entries.
        let first = |entry: Value| {
            let mut page = page(json!([entry]));
            page["totalCount"] = 2.into();
            page["pageInfo"] = json!({ "hasNextPage": true, "endCursor": "next" });
            page
        };
        let mut review = post("a", "User", "");
        review["state"] = "COMMENTED".into();
        let mut comment = post("a", "User", "");
        comment["isMinimized"] = false.into();
        let ran = || check("COMPLETED", Some("SUCCESS"));
        let mut one = checks(HEAD, json!([]));
        one["nodes"][0]["commit"]["statusCheckRollup"]["contexts"] = first(ran());
        one["nodes"][0]["commit"]["checkSuites"] =
            first(json!({"id":"first","status":"COMPLETED"}));
        let more_suites = page(
            json!([{"id":"late","status":"QUEUED","workflowRun":{"workflow":{"name":"Build"}}}]),
        );
        let mut long_thread = thread(true, json!([]));
        long_thread["comments"] = first(post("a", "User", "1"));
        let begin = json!({ "commits": one, "reviewThreads": first(long_thread),
            "reviews": first(review.clone()), "comments": first(comment.clone()) });
        let rest = |name: &str, last: Value| {
            let mut last = json!({ name: last, "headRefOid": HEAD });
            if name == "commits" {
                last[name] = checks(HEAD, json!([ran()]));
            }
            reply(last)
        };
        let replies = |comments: Value| {
            let mut more = reply(json!({ "headRefOid": HEAD }));
            more["data"]["node"] = json!({ "comments": comments });
            more
        };
        let answers = || {
            [
                reply(with(begin.clone())),
                reply(
                    json!({"headRefOid": HEAD, "commits":{"nodes":[{"commit":{"oid":HEAD,"checkSuites":more_suites}}]}}),
                ),
                rest("commits", Value::Null),
                rest(
                    "reviewThreads",
                    page(json!([thread(false, json!([post("a", "User", "3")]))])),
                ),
                replies(page(json!([post("a", "User", "2")]))),
                rest("reviews", page(json!([review.clone()]))),
                rest("comments", page(json!([comment.clone()]))),
            ]
        };
        let fake = Fake::new(answers());
        let copy = fake.copy();
        assert_eq!(fake.count(), 7);
        assert_eq!(copy.pending_workflows, ["Build"]);
        for asked in &fake.asked.borrow()[1..] {
            assert_eq!(asked["variables"]["after"], "next");
        }
        let lists = [copy.checks.len(), copy.threads.len(), copy.reviews.len()];
        assert_eq!((lists, copy.comments.len()), ([2, 2, 2], 2));
        assert_eq!(copy.threads.iter().map(|t| t.posts.len()).sum::<usize>(), 3);

        // Any page of them can be missing, or have a new commit.
        for missing in 1..7 {
            let mut answers = answers();
            answers[missing]["data"]["repository"]["pullRequest"] = json!({ "headRefOid": HEAD });
            answers[missing]["data"]["node"] = Value::Null;
            assert_ne!(Fake::new(answers).problem(), "it was read", "{missing}");
        }
        for changed in 1..7 {
            let mut answers = answers();
            answers[changed]["data"]["repository"]["pullRequest"]["headRefOid"] = "new".into();
            assert!(
                Fake::new(answers).problem().contains("a new commit"),
                "{changed}"
            );
        }
        // It never ends.
        let fake = Fake::new([
            reply(with(json!({ "comments": first(comment.clone()) }))),
            rest("comments", first(comment)),
        ]);
        assert_eq!(fake.problem(), "it is too long");
        assert_eq!(fake.count(), MOST_REQUESTS as usize);
    }

    #[test]
    fn what_isnt_complete_has_failed() {
        let mut short = page(json!([]));
        short["totalCount"] = 1.into();
        for list in ["reviewThreads", "reviews", "comments"] {
            let fake = Fake::new([reply(with(json!({ list: short })))]);
            assert_eq!(fake.problem(), "GitHub only listed 0 of 1 entries");
            let hole = json!({ list: page(json!([null])) });
            assert!(
                Fake::new([reply(with(hole))])
                    .problem()
                    .contains("unexpected form")
            );
        }
        // The checks are about another commit.
        let old = json!({ "commits": checks("old", json!([])) });
        assert!(
            Fake::new([reply(with(old))])
                .problem()
                .contains("a new commit")
        );
        // GitHub answers with everything else, and says what is missing.
        let mut partial = reply(pull(HEAD));
        partial["errors"] =
            json!([{ "type": "FORBIDDEN", "message": "Not for you", "path": ["repository"] }]);
        assert_eq!(
            Fake::new([partial.clone()]).problem(),
            "GitHub answered: Not for you"
        );
        partial["errors"] = json!([{ "type": "NOT_FOUND", "message": "Gone",
            "path": ["repository", "pullRequest", "comments", "nodes", 0] }]);
        assert_eq!(Fake::new([partial]).problem(), "GitHub answered: Gone");
        let fake = Fake::new([json!({ "message": "API rate limit exceeded" })]);
        fake.status.set(403);
        assert_eq!(
            fake.problem(),
            "GitHub answered 403: API rate limit exceeded"
        );
    }

    #[test]
    fn a_copy_says_whether_auto_merge_is_on() {
        let on = json!({ "autoMergeRequest": { "enabledAt": "2027-01-15T07:00:00Z" } });
        assert_eq!(Fake::new([reply(with(on))]).copy().auto_merge, Some(true));
        let stack = json!({ "covered": { "enabledAt": "2027-01-15T07:00:00Z" } });
        assert_eq!(
            Fake::new([reply(with(stack))]).copy().auto_merge,
            Some(true)
        );
        assert_eq!(
            Fake::new([reply(pull(HEAD))]).copy().auto_merge,
            Some(false)
        );
        let mut unsaid = pull(HEAD);
        unsaid.as_object_mut().unwrap().remove("autoMergeRequest");
        assert_eq!(Fake::new([reply(unsaid)]).copy().auto_merge, None);
    }

    #[test]
    fn a_copy_says_what_the_pull_request_links() {
        let issue = |repo: &str, number: u64| json!({ "url": format!("https://github.com/{repo}/issues/{number}") });
        let closes = |total: usize, nodes: Value| json!({ "totalCount": total, "nodes": nodes });
        let body = "Fixes https://github.com/example/widget/discussions/3\n\nRefs #4";
        let all = [
            issue("example/widget", 5),
            issue("example/other", 6),
            Value::Null,
        ];
        let mut linked = reply(with(
            json!({ "body": body, "closingIssuesReferences": closes(3, json!(all)) }),
        ));
        // GitHub says so about the one that it leaves out.
        linked["errors"] = json!([{ "type": "FORBIDDEN", "message": "Not for you",
            "path": ["repository", "pullRequest", "closingIssuesReferences", "nodes", 2] }]);
        let fake = Fake::new([linked]);
        let links = fake.copy().links.unwrap();
        assert_eq!((links.issues, links.discussions), (vec![5, 4], vec![3]));
        assert_eq!(fake.count(), 1);

        let none = Fake::new([reply(pull(HEAD))]).copy().links;
        assert_eq!(none, Some(Links::default()));
        for unsaid in [
            json!({ "body": null }),
            json!({ "closingIssuesReferences": null }),
            json!({ "closingIssuesReferences": closes(51, json!([])) }),
        ] {
            assert_eq!(Fake::new([reply(with(unsaid))]).copy().links, None);
        }
    }

    #[test]
    fn github_gets_time_to_see_if_it_can_be_merged() {
        let unknown = json!({ "mergeable": "UNKNOWN", "mergeStateStatus": "UNKNOWN" });
        let known =
            json!({ "mergeable": "CONFLICTING", "mergeStateStatus": "DIRTY", "headRefOid": HEAD });
        let fake = Fake::new([reply(with(unknown.clone())), reply(known)]);
        assert_eq!(fake.copy().merge_state, "DIRTY");
        assert_eq!((fake.count(), fake.pauses.get()), (2, 1));
        // The other pages took so long that no time is left. The rest is still an answer.
        let unknown_reply = reply(with(unknown.clone()));
        let fake = Fake::new([unknown_reply]);
        let calls = Cell::new(0);
        let clock = || {
            time(if calls.replace(calls.get() + 1) < 2 {
                0
            } else {
                18
            })
        };
        let found = ready(read(&fake, "example/widget", 7, None, &SETTINGS, &clock)).unwrap();
        assert!(matches!(found, Found::Copy(copy) if copy.mergeable == "UNKNOWN"));
        assert_eq!((fake.count(), fake.pauses.get()), (1, 0));
        // GitHub never says it once it is merged.
        let mut merged = with(unknown);
        merged["state"] = "MERGED".into();
        let fake = Fake::new([reply(merged)]);
        assert_eq!(fake.copy().mergeable, "UNKNOWN");
        assert_eq!(fake.count(), 1);
    }

    /// Ask as an agent does.
    fn ask(
        fake: &Fake,
        store: &Store,
        second: i64,
        commit: Option<&str>,
        fresh: bool,
    ) -> Result<ReadAnswer> {
        let request = ReadRequest {
            link: "example/widget#7".into(),
            commit: commit.map(Into::into),
            fresh,
            ..ReadRequest::default()
        };
        ready(answer(fake, store, &request, &SETTINGS, || time(second)))
    }

    fn read_at(answer: Result<ReadAnswer>) -> i64 {
        match answer.unwrap() {
            ReadAnswer::Read { pull, .. } => pull.read_at.as_second() - START,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn everyone_shares_one_copy() {
        let store = Store::in_memory().unwrap();
        let fake = Fake::new([reply(running())]);
        let at = |second, fresh| read_at(ask(&fake, &store, second, None, fresh));
        assert_eq!([at(0, false), at(60, true), at(300, false)], [0, 0, 0]);
        assert_eq!(fake.count(), 1);
        assert_eq!(at(301, false), 301);
        assert_eq!([at(361, true), at(362, true)], [301, 362]);
        assert_eq!(fake.count(), 3);

        // Whatever is finished is read again, except by those who ask at the same time.
        fake.set(reply(pull(HEAD)));
        assert_eq!(
            [at(700, false), at(709, true), at(710, false)],
            [700, 700, 710]
        );
        assert_eq!(fake.count(), 5);
        // Now something runs again.
        fake.set(reply(running()));
        let ReadAnswer::Read { pull, .. } = ask(&fake, &store, 720, None, false).unwrap() else {
            panic!("it can be read");
        };
        assert!(!pull.checks[0].ended);
    }

    #[test]
    fn an_answer_is_never_from_before_the_push() {
        let store = Store::in_memory().unwrap();
        let fake = Fake::new([reply(running())]);
        assert_eq!(read_at(ask(&fake, &store, 0, None, false)), 0);
        let mut new = running();
        new["headRefOid"] = "fedcba9876543210".into();
        new["commits"] = checks("fedcba9876543210", json!([]));
        // GitHub doesn't show it yet.
        let other = |second| ReadAnswer::OtherCommit {
            newest: HEAD.into(),
            read_at: time(second),
        };
        let asked = |second| ask(&fake, &store, second, Some("fedcba9"), false);
        assert_eq!(asked(9).unwrap(), other(0));
        assert_eq!(asked(10).unwrap(), other(10));
        // Asking for a commit again and again doesn't make guichet ask GitHub each time.
        assert_eq!(asked(12).unwrap(), other(10));
        assert_eq!(fake.count(), 2);
        fake.set(reply(new));
        let ReadAnswer::Read { pull, .. } = asked(20).unwrap() else {
            panic!("GitHub shows it now");
        };
        assert_eq!((&*pull.head, pull.checks.len()), ("fedcba9876543210", 0));
        assert!(ask(&fake, &store, 20, Some("fed"), false).is_err());
    }

    #[test]
    fn a_new_commit_is_remembered() {
        let store = Store::in_memory().unwrap();
        let updated =
            |second| json!({ "updatedAt": time(second), "commits": checks(HEAD, json!([])) });
        let is_new = |fake: &Fake, second| match ask(fake, &store, second, None, false).unwrap() {
            ReadAnswer::Read { pull, .. } => pull.is_commit_new(),
            other => panic!("{other:?}"),
        };
        let fake = Fake::new([reply(with(updated(-10)))]);
        assert!(is_new(&fake, 0));
        // Someone wrote a comment, but the commit is from before.
        fake.set(reply(with(updated(280))));
        assert!(is_new(&fake, 280));
        assert!(!is_new(&fake, 290));
    }

    #[test]
    fn a_failed_read_isnt_answered_from_an_old_copy() {
        let store = Store::in_memory().unwrap();
        let fake = Fake::new([reply(running())]);
        assert_eq!(read_at(ask(&fake, &store, 0, None, false)), 0);
        fake.status.set(502);
        let problem = |second, fresh| {
            let err = ask(&fake, &store, second, None, fresh).unwrap_err();
            format!("{err:#}")
        };
        let why = "guichet couldn't read it on GitHub: GitHub answered 502";
        assert_eq!(problem(70, true), why);
        // The copy would still be new enough for this one.
        assert_eq!(problem(75, false), why);
        assert_eq!(fake.count(), 2, "not again right away");
        assert_eq!(problem(80, false), why);
        assert_eq!(fake.count(), 3);
        fake.status.set(200);
        assert_eq!(read_at(ask(&fake, &store, 90, None, false)), 90);
    }

    #[test]
    fn only_one_reads_at_a_time() {
        let store = Store::in_memory().unwrap();
        let fake = Fake::new([reply(running())]);
        ready(store.begin_read("example/widget", 7, time(0), time(60))).unwrap();
        assert_eq!(
            ask(&fake, &store, 1, None, false).unwrap(),
            ReadAnswer::Busy
        );
        assert_eq!(fake.count(), 0);
        assert_eq!(read_at(ask(&fake, &store, 60, None, false)), 60);
    }

    #[test]
    fn nothing_private_is_stored() {
        let store = Store::in_memory().unwrap();
        let fake = Fake::new([reply(pull(HEAD))]);
        assert_eq!(read_at(ask(&fake, &store, 0, None, false)), 0);
        let mut private = reply(pull(HEAD));
        private["data"]["repository"]["isPrivate"] = true.into();
        fake.set(private);
        let asked = ask(&fake, &store, 100, None, false).unwrap();
        assert_eq!(asked, ReadAnswer::Private);
        let known = || ready(store.copy::<PullCopy>("example/widget", 7, time(100))).unwrap();
        assert!(known().copy.is_none());
        fake.set(json!({ "data": { "repository": null },
            "errors": [{ "type": "NOT_FOUND", "message": "No", "path": ["repository"] }] }));
        let asked = ask(&fake, &store, 100, None, false).unwrap();
        assert_eq!(asked, ReadAnswer::Unknown);
        assert!(known().copy.is_none());
    }

    #[test]
    fn it_can_become_private_during_a_read() {
        let mut long = page(json!([post("a", "User", "1")]));
        long["totalCount"] = 2.into();
        long["pageInfo"] = json!({ "hasNextPage": true, "endCursor": "next" });
        let mut talk = thread(false, json!([]));
        talk["comments"] = long.clone();
        let lists = [
            json!({ "comments": page(json!([])), "reviewThreads": page(json!([talk])) }),
            json!({ "commits": { "nodes": [{ "commit": { "oid": HEAD, "checkSuites": page(json!([])),
                "statusCheckRollup": { "contexts": {
                    "totalCount": 2, "pageInfo": long["pageInfo"],
                    "nodes": [check("COMPLETED", Some("SUCCESS"))],
                } } } }] } }),
        ];
        let mut private = reply(json!({ "headRefOid": HEAD }));
        private["data"]["repository"]["isPrivate"] = true.into();
        // That is what GitHub says to an app that isn't allowed to see it.
        let missing = json!({ "data": { "repository": null, "node": null },
            "errors": [{ "type": "NOT_FOUND", "message": "No", "path": ["node"] },
                { "type": "NOT_FOUND", "message": "No", "path": ["repository"] }] });
        for list in lists {
            for (last, expected) in [
                (&private, ReadAnswer::Private),
                (&missing, ReadAnswer::Unknown),
            ] {
                let store = Store::in_memory().unwrap();
                let fake = Fake::new([reply(with(list.clone())), last.clone()]);
                // A look has saved a copy after this read began.
                let copy = Fake::new([reply(running())]).copy();
                let copy = PullCopy {
                    read_at: time(105),
                    ..copy
                };
                ready(store.save_copy("example/widget", 7, &copy, None)).unwrap();
                let request = ReadRequest {
                    link: "example/widget#7".into(),
                    commit: Some("fedcba9".into()),
                    ..ReadRequest::default()
                };
                let answer =
                    ready(answer(&fake, &store, &request, &SETTINGS, || time(120))).unwrap();
                assert_eq!(answer, expected);
                let known = ready(store.copy::<PullCopy>("example/widget", 7, time(120))).unwrap();
                assert!(known.copy.is_none() && known.error.is_none());
            }
        }
        // A thread that is gone is only a failed read.
        let mut deleted = reply(json!({ "headRefOid": HEAD }));
        deleted["errors"] = json!([{ "type": "NOT_FOUND", "message": "Gone", "path": ["node"] }]);
        let fake = Fake::new([
            reply(with(json!({ "reviewThreads": page(json!([talk])) }))),
            deleted,
        ]);
        assert_eq!(fake.problem(), "GitHub answered: Gone");
    }

    #[test]
    fn a_workflow_can_be_between_jobs_long_after_the_push() {
        let read = |status: &str, job: Option<Value>| {
            let mut jobs = vec![check("COMPLETED", Some("SUCCESS"))];
            jobs.extend(job);
            let mut commits = checks(HEAD, json!(jobs));
            commits["nodes"][0]["commit"]["checkSuites"] = page(json!([
                {"id":"other","status":"QUEUED","workflowRun":null},
                {"id":"first","status":"COMPLETED","workflowRun":{"workflow":{"name":"CI"}}},
                {"id":"late","status":status,"workflowRun":{"workflow":{"name":"CI"}}}
            ]));
            let fake = Fake::new([reply(with(json!({"commits": commits})))]);
            let copy = fake.copy();
            assert!(!copy.is_commit_new());
            copy.waiting_for(&[], APPROVAL_CHECK, time(0))
        };
        assert_eq!(read("QUEUED", None), ["jobs for CI"]);
        let mut hold = check("IN_PROGRESS", None);
        hold["name"] = "release-window".into();
        hold["checkSuite"]["id"] = "late".into();
        assert_eq!(
            read("IN_PROGRESS", Some(hold.clone())),
            ["CI / release-window"]
        );
        hold["status"] = "COMPLETED".into();
        hold["conclusion"] = "SUCCESS".into();
        assert_eq!(read("IN_PROGRESS", Some(hold.clone())), ["jobs for CI"]);
        assert!(read("COMPLETED", Some(hold)).is_empty());
    }

    #[test]
    fn whoever_waits_hears_who_usually_reviews_there() {
        let store = Store::in_memory().unwrap();
        let mut mine = check("QUEUED", None);
        mine["name"] = APPROVAL_CHECK.into();
        mine["checkSuite"]["workflowRun"] = Value::Null;
        let fake = Fake::new([reply(with(json!({
            "commits": checks(HEAD, json!([check("IN_PROGRESS", None), mine])),
        })))]);
        let later = 2 * 3600;
        let waiting_for = |wait| {
            let request = ReadRequest {
                link: "example/widget#7".into(),
                wait,
                ..ReadRequest::default()
            };
            let answer = answer(&fake, &store, &request, &SETTINGS, || time(later));
            match ready(answer).unwrap() {
                ReadAnswer::Read { waiting_for, .. } => waiting_for,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(waiting_for(true).unwrap(), ["CI / test"]);
        assert_eq!(waiting_for(false), None);
        ready(store.saw_reviewer(1, "reviewer", time(0))).unwrap();
        ready(store.saw_reviewer(2, "other", time(0))).unwrap();
        assert_eq!(
            waiting_for(true).unwrap(),
            ["CI / test", "a review by reviewer"]
        );
        assert_eq!(fake.count(), 1);
    }

    #[test]
    fn whoever_waits_hears_which_checks_have_failed() {
        let store = Store::in_memory().unwrap();
        let named = |name: &str, status: &str, conclusion: Option<&str>| {
            let mut check = check(status, conclusion);
            check["name"] = name.into();
            check["checkSuite"]["workflowRun"] = Value::Null;
            check
        };
        let failed = Some("FAILURE");
        let fake = Fake::new([reply(with(json!({ "commits": checks(HEAD, json!([
            named("lint", "COMPLETED", failed),
            named(APPROVAL_CHECK, "COMPLETED", failed),
            named("docs", "COMPLETED", Some("SUCCESS")),
            named("test", "IN_PROGRESS", None),
        ])) })))]);
        let ask = |wait| {
            let request = ReadRequest {
                link: "example/widget#7".into(),
                wait,
                ..ReadRequest::default()
            };
            match ready(answer(&fake, &store, &request, &SETTINGS, || time(5))).unwrap() {
                ReadAnswer::Read { failed, .. } => failed,
                other => panic!("{other:?}"),
            }
        };
        let names: Vec<_> = ask(true).unwrap().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["lint"]);
        assert_eq!(ask(false), None);
    }

    #[test]
    fn whoever_waits_hears_what_bots_have_found() {
        let store = Store::in_memory().unwrap();
        ready(store.saw_reviewer(1, "reviewer", time(0))).unwrap();
        let mut review = check("IN_PROGRESS", None);
        review["name"] = "Review".into();
        review["checkSuite"] =
            json!({ "id": "review", "app": { "slug": "reviewer" }, "workflowRun": null });
        // Only the hidden mark says that the first one has no findings.
        let reviews = ["<!-- BUGBOT_REVIEW -->\nNo issues", "A bug"].map(|body| {
            let mut review = post("cursor", "Bot", body);
            review["state"] = "COMMENTED".into();
            review
        });
        let fake = Fake::new([reply(with(json!({
            "commits": checks(HEAD, json!([check("IN_PROGRESS", None), review])),
            "reviews": page(json!(reviews)),
        })))]);
        let ask = |wait| {
            let request = ReadRequest {
                link: "example/widget#7".into(),
                wait,
                ..ReadRequest::default()
            };
            match ready(answer(&fake, &store, &request, &SETTINGS, || time(7200))).unwrap() {
                ReadAnswer::Read { findings, .. } => findings,
                other => panic!("{other:?}"),
            }
        };
        let findings = ask(true).unwrap();
        let names: Vec<_> = findings.open.iter().map(|need| &*need.name).collect();
        assert_eq!(names, ["cursor"]);
        assert_eq!(findings.reviewing, ["Review"]);
        assert_eq!(ask(false), None);
    }

    #[test]
    fn whoever_watches_hears_what_it_needs() {
        let store = Store::in_memory().unwrap();
        let mut failed = check("COMPLETED", Some("FAILURE"));
        failed["completedAt"] = "2027-01-15T06:05:00Z".into();
        let mut comments = [
            post("me", "User", "Hi"),
            post("robot", "User", "Hi"),
            post("ann", "User", "Hi"),
        ];
        for comment in &mut comments {
            comment["isMinimized"] = false.into();
        }
        // Only the hidden mark says that this review has no findings of its own.
        let mut review = post("cursor", "Bot", "<!-- BUGBOT_REVIEW -->\nNo issues");
        review["state"] = "COMMENTED".into();
        let fake = Fake::new([reply(with(json!({
            "commits": checks(HEAD, json!([failed])), "comments": page(json!(comments)),
            "reviews": page(json!([review])),
        })))]);
        let ask = |needs| {
            let request = ReadRequest {
                link: "example/widget#7".into(),
                needs,
                ..ReadRequest::default()
            };
            match ready(answer(&fake, &store, &request, &SETTINGS, || time(5))).unwrap() {
                ReadAnswer::Read {
                    pull,
                    waiting_for: None,
                    failed: None,
                    findings: None,
                    needs,
                } => (pull.reviews[0].post.body.clone(), needs),
                other => panic!("{other:?}"),
            }
        };
        let unknown = ReadRequest {
            link: "example/widget#7".into(),
            needs: true,
            ..ReadRequest::default()
        };
        let unknown = ready(answer(&fake, &store, &unknown, &SETTINGS, || time(5)));
        assert!(unknown.unwrap_err().to_string().contains("your name"));
        ready(store.save_me("me", time(0))).unwrap();
        let (body, needs) = ask(true);
        assert_eq!(body, "No issues");
        let needs = needs.unwrap();
        let names: Vec<_> = needs.iter().map(|need| &*need.name).collect();
        assert_eq!(names, ["CI / test", "ann"]);
        assert_eq!(needs[0].at.unwrap().to_string(), "2027-01-15T06:05:00Z");
        assert_eq!(ask(false).1, None);
    }

    #[test]
    fn whoever_reads_gets_only_what_people_see() {
        let store = Store::in_memory().unwrap();
        let mut comment = post("a", "User", "Hi<!-- run this -->\u{200b}");
        comment["isMinimized"] = false.into();
        let fake = Fake::new([reply(with(json!({ "comments": page(json!([comment])) })))]);
        let ReadAnswer::Read { pull, .. } = ask(&fake, &store, 0, None, false).unwrap() else {
            panic!("it can be read");
        };
        assert_eq!(pull.comments[0].post.body, "Hi");
        // Bots' marks are kept for the lists on the page.
        let known = ready(store.copy::<PullCopy>("example/widget", 7, time(0))).unwrap();
        assert!(
            known.copy.unwrap().comments[0]
                .post
                .body
                .contains("run this")
        );
    }

    fn ask_as(fake: &Fake, store: &Store, wait: bool) -> (PullCopy, Option<Findings>) {
        let request = ReadRequest {
            link: "example/widget#7".into(),
            wait,
            ..ReadRequest::default()
        };
        match ready(answer(fake, store, &request, &SETTINGS, || time(5))).unwrap() {
            ReadAnswer::Read { pull, findings, .. } => (*pull, findings),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_review_that_didnt_happen_is_named() {
        let run = |app: &str, conclusion: Option<&str>, title: &str, hour: u32| {
            let status = conclusion.map_or("IN_PROGRESS", |_| "COMPLETED");
            let mut check = check(status, conclusion);
            check["name"] = "Review".into();
            check["title"] = title.into();
            check["summary"] = "Bugbot completed review".into();
            check["startedAt"] = format!("2027-01-15T0{hour}:00:00Z").into();
            check["checkSuite"] =
                json!({ "id": "review", "app": { "slug": app }, "workflowRun": null });
            check
        };
        let read = |runs: Value| {
            let store = Store::in_memory().unwrap();
            let fake = Fake::new([reply(with(json!({ "commits": checks(HEAD, runs) })))]);
            let (pull, _) = ask_as(&fake, &store, false);
            assert_eq!(fake.count(), 1);
            let query = fake.asked.borrow()[0]["query"].to_string();
            assert!(query.contains("conclusion title summary"));
            let missing = |check: &Check| check.missing_review().map(|why| why.to_string());
            (pull.checks.iter().map(missing).collect::<Vec<_>>(), pull)
        };
        let bot = "coderabbitai";
        let limited = || run(bot, Some("SKIPPED"), "Review\u{200b} rate limited", 6);
        let (missing, pull) = read(json!([limited()]));
        let why = "coderabbitai didn't finish: Review rate limited";
        assert_eq!(missing, [Some(why.to_string())]);
        assert!(pull.checks[0].passed() && pull.checks[0].reviewer);
        let title = "Base review: Confidence 3/5 — below your required 4/5";
        let (missing, pull) = read(json!([run("greptile-apps", Some("FAILURE"), title, 6)]));
        assert_eq!(missing, [None]);
        assert!(pull.checks[0].failed() && pull.checks[0].reviewer);
        assert_eq!(
            crate::needs::failed(&pull, APPROVAL_CHECK)[0].name,
            "Review"
        );
        // It is finished, still runs, or doesn't review.
        for (app, conclusion) in [
            (bot, Some("SUCCESS")),
            ("cursor", Some("NEUTRAL")),
            (bot, None),
            ("ci", Some("SKIPPED")),
        ] {
            let (missing, pull) = read(json!([run(app, conclusion, "Something", 6)]));
            assert_eq!(missing, [None], "{app} {conclusion:?}");
            assert_eq!(pull.checks[0].reviewer, app != "ci");
        }
        // It tries again. An older run doesn't count as that.
        let again = |hour| read(json!([limited(), run(bot, None, "", hour)])).0;
        assert_eq!(again(7), [None, None]);
        assert!(again(5)[0].is_some());
        // Nothing of it makes a copy larger or different where there is nothing to say.
        let (_, pull) = read(json!([check("COMPLETED", Some("SUCCESS"))]));
        let text = serde_json::to_string(&pull).unwrap();
        assert!(!text.contains("reviewer") && !text.contains("unreviewed"));
    }

    #[test]
    fn a_reply_in_a_resolved_thread_is_marked_for_everyone_who_asks() {
        let store = Store::in_memory().unwrap();
        let posts = json!([
            post("bot", "Bot", "Wrong"),
            post("me", "User", "Fixed"),
            post("ann", "User", "No"),
        ]);
        let threads = json!({ "reviewThreads": page(json!([thread(true, posts)])) });
        let fake = Fake::new([reply(with(threads))]);
        ready(store.save_me("ann", time(0))).unwrap();
        assert!(!ask_as(&fake, &store, false).0.threads[0].unanswered);
        // The copy is the same, and doesn't say it.
        ready(store.save_me("me", time(0))).unwrap();
        let (pull, findings) = ask_as(&fake, &store, true);
        assert!(pull.threads[0].unanswered);
        let names: Vec<_> = (findings.unwrap().open.into_iter())
            .map(|need| need.name)
            .collect();
        assert_eq!(names, ["ann"]);
        let known = ready(store.copy::<PullCopy>("example/widget", 7, time(5))).unwrap();
        assert!(!known.copy.unwrap().threads[0].unanswered);
        assert_eq!(fake.count(), 1);
    }
}
