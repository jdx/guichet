//! Reading everything that decides whether a pull request is done.
//!
//! [`crate::done`] judges what this finds. If something was read only partly,
//! it says so in [`Seen::unread`]. An error means that nothing is known, and is never a
//! reason to merge.

use crate::done::{Account, Change, Check, Post, Seen, Thread};
use crate::github::{Api, Host, Pull};
use guichet_core::RunCheck;
use jdx_err::{Result, ensure, err};
use jiff::Timestamp;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Pages of 100 to read of each list.
const MAX_PAGES: usize = 5;

/// Everything comes in one answer, so that all of it is about the same moment. It only
/// takes more than one if a list is long.
const QUERY: &str = "
query($owner: String!, $name: String!, $number: Int!,
      $comments: String, $reviews: String, $threads: String, $checks: String) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      headRefOid baseRefName updatedAt isDraft state mergeable body
      autoMergeRequest { enabledAt }
      closingIssuesReferences(first: 50) { totalCount nodes { url author { login } } }
      commits(last: 1) { nodes { commit { oid statusCheckRollup {
        contexts(first: 100, after: $checks) { pageInfo { hasNextPage endCursor } nodes {
          __typename
          ... on CheckRun { name status conclusion title summary completedAt
            checkSuite { databaseId app { databaseId slug } } }
          ... on StatusContext { context state createdAt }
        } }
      } } } }
      comments(first: 100, after: $comments) {
        pageInfo { hasNextPage endCursor }
        nodes { url createdAt lastEditedAt body
          author { __typename login } editor { __typename login } }
      }
      reviews(first: 100, after: $reviews) {
        pageInfo { hasNextPage endCursor }
        nodes { url createdAt lastEditedAt body
          author { __typename login } editor { __typename login } commit { oid } }
      }
      reviewThreads(first: 100, after: $threads) {
        pageInfo { hasNextPage endCursor }
        nodes { id isResolved resolvedBy { login }
          comments(first: 50) { totalCount nodes { url createdAt lastEditedAt body
            author { __typename login } editor { __typename login } originalCommit { oid }
            pullRequestReview { url } } }
        }
      }
    }
  }
}";

/// What one look found.
#[derive(Debug, Clone)]
pub struct Look {
    pub pull: Pull,
    pub seen: Seen,
}

/// What the next look can use again. A program that forgets it only reads more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Before {
    commit: String,
    /// When the commit was first there, as far as the program knows.
    since: Timestamp,
    /// Missing unless all of them are known.
    files: Option<Files>,
}

/// What GitHub shows as changed depends on the branch and its commit too.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Files {
    into: String,
    base: String,
    changes: Vec<Change>,
}

#[derive(Deserialize)]
struct Data {
    repository: Option<RepositoryData>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepositoryData {
    pull_request: Option<PullData>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullData {
    head_ref_oid: String,
    base_ref_name: String,
    updated_at: Timestamp,
    is_draft: bool,
    state: String,
    mergeable: String,
    body: String,
    auto_merge_request: Option<Value>,
    /// `None` if the app may not read them.
    closing_issues_references: Option<Issues>,
    commits: Nodes<CommitEntry>,
    comments: List<PostData>,
    reviews: List<PostData>,
    review_threads: List<ThreadData>,
}

#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", bound = "T: DeserializeOwned")]
struct List<T> {
    page_info: PageInfo,
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Issues {
    total_count: usize,
    nodes: Vec<Option<Issue>>,
}

#[derive(Deserialize)]
struct Issue {
    url: String,
    author: Option<Login>,
}

#[derive(Deserialize)]
struct CommitEntry {
    commit: CommitData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommitData {
    oid: String,
    /// `None` without any check.
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct Rollup {
    contexts: List<Context>,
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
        completed_at: Option<Timestamp>,
        check_suite: Suite,
    },
    #[serde(rename_all = "camelCase")]
    StatusContext {
        context: String,
        state: String,
        created_at: Timestamp,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Suite {
    database_id: Option<u64>,
    app: Option<AppData>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppData {
    database_id: Option<u64>,
    slug: String,
}

#[derive(Deserialize)]
struct Login {
    login: String,
}

#[derive(Deserialize)]
struct Actor {
    #[serde(rename = "__typename")]
    kind: String,
    login: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PostData {
    url: String,
    created_at: Timestamp,
    last_edited_at: Option<Timestamp>,
    body: String,
    author: Option<Actor>,
    editor: Option<Actor>,
    /// Only a review has one.
    #[serde(default)]
    commit: Option<Oid>,
    /// Only a comment on the code has one.
    #[serde(default)]
    original_commit: Option<Oid>,
    /// The review that such a comment came with.
    #[serde(default)]
    pull_request_review: Option<Url>,
}

#[derive(Deserialize)]
struct Url {
    url: String,
}

#[derive(Deserialize)]
struct Oid {
    oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadData {
    id: String,
    is_resolved: bool,
    resolved_by: Option<Login>,
    comments: Remarks,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Remarks {
    total_count: usize,
    nodes: Vec<PostData>,
}

/// Look at an open pull request.
///
/// `before` is from an earlier look. The files are only read again if they can be different.
pub async fn look<H: Host>(
    api: Api<'_, H>,
    repository: &str,
    number: u64,
    owner: &str,
    before: Option<&Before>,
    now: Timestamp,
) -> Result<Look> {
    let pull = api.pull(repository, number).await?;
    ensure!(
        pull.state == "open" && pull.merged_at.is_none(),
        "it is already merged or closed"
    );
    look_at(api, repository, pull, owner, before, now).await
}

/// Like [`look`], for a pull request that was just read. It can also be merged.
pub async fn look_at<H: Host>(
    api: Api<'_, H>,
    repository: &str,
    pull: Pull,
    owner: &str,
    before: Option<&Before>,
    now: Timestamp,
) -> Result<Look> {
    let number = pull.number;
    let state = match pull.merged_at {
        Some(_) => "MERGED",
        None => "OPEN",
    };
    let before = before.filter(|before| before.commit == pull.head.sha);
    let default = pull.base.repo.as_ref().map(|r| r.default_branch.as_str());
    let into_default = default == Some(&pull.base.branch) && pull.stack.is_none();
    let mut unread = Vec::new();

    let known = (before.and_then(|before| before.files.as_ref())).filter(|files| {
        into_default && files.into == pull.base.branch && files.base == pull.base.sha
    });
    let changes = match known {
        Some(files) => files.changes.clone(),
        None if into_default => {
            let (files, complete) = api.files(repository, &pull, &[], true).await?;
            if !complete {
                unread.push(FILES.into());
            }
            let changes: Vec<_> = files.into_iter().map(Change::from).collect();
            // A later version of it would look the same.
            if changes.iter().any(|change| change.blob.is_empty()) {
                unread.push(CONTENT.into());
            }
            changes
        }
        // It can't go on anyway.
        None => Vec::new(),
    };
    let threads_block = api.threads_block(repository, &pull.base.branch).await?;

    let mut answer = read(api, repository, number, &mut unread).await?;
    // Otherwise the files and the rest would be about different commits.
    ensure!(
        answer.head_ref_oid == pull.head.sha
            && answer.base_ref_name == pull.base.branch
            && answer.updated_at == pull.updated_at()
            && answer.state == state,
        "it changed while it was being read"
    );
    let mut checks = Vec::new();
    for CommitEntry { commit } in std::mem::take(&mut answer.commits.nodes) {
        ensure!(
            commit.oid == pull.head.sha,
            "GitHub answered with another commit"
        );
        let contexts = (commit.status_check_rollup).map_or(Vec::new(), |r| r.contexts.nodes);
        let known: Vec<_> = contexts.iter().map(run_check).collect();
        let replaced = api.replaced(repository, &commit.oid, &known).await;
        checks.extend(
            (contexts.into_iter().zip(replaced))
                .filter(|(_, replaced)| !replaced)
                .filter_map(|(context, _)| check(context, api.0.own_check())),
        );
    }
    let threads = (answer.review_threads.nodes.into_iter())
        .map(|thread| {
            if thread.comments.nodes.len() < thread.comments.total_count {
                unread.push("a long review thread".into());
            }
            Thread {
                id: thread.id,
                resolved: thread.is_resolved,
                resolved_by: thread.resolved_by.map(|by| account_named(&by.login)),
                posts: (thread.comments.nodes.into_iter())
                    .map(|remark| post(remark, false))
                    .collect(),
            }
        })
        .collect();
    let comments = answer.comments.nodes.into_iter().map(|c| post(c, false));
    let reviews = answer.reviews.nodes.into_iter().map(|r| post(r, true));
    let for_others = !pull.author().eq_ignore_ascii_case(owner)
        || pull.fork().is_some()
        || !answer
            .closing_issues_references
            .is_some_and(|issues| are_own(&issues, &answer.body, owner));
    let seen = Seen {
        now,
        unread,
        commit: pull.head.sha.clone(),
        commit_since: before.map_or(now, |before| before.since),
        updated_at: answer.updated_at,
        draft: answer.is_draft,
        auto_merge: answer.auto_merge_request.is_some(),
        mergeable: match answer.mergeable.as_str() {
            "MERGEABLE" => Some(true),
            "CONFLICTING" => Some(false),
            _ => None,
        },
        into_default,
        threads_block,
        for_others,
        changes,
        checks,
        posts: comments.chain(reviews).collect(),
        threads,
    };
    Ok(Look { pull, seen })
}

impl Before {
    /// The same in less space. The next look reads the files again.
    pub fn without_files(self) -> Self {
        Self {
            files: None,
            ..self
        }
    }
}

const FILES: &str = "the list of files";
const CONTENT: &str = "what is in a file";

impl Look {
    /// What to give to the next look.
    pub fn before(&self) -> Before {
        let Self { pull, seen } = self;
        let all = seen.into_default
            && !(seen.unread.iter()).any(|what| [FILES, CONTENT].contains(&&**what));
        Before {
            commit: seen.commit.clone(),
            since: seen.commit_since,
            files: all.then(|| Files {
                into: pull.base.branch.clone(),
                base: pull.base.sha.clone(),
                changes: seen.changes.clone(),
            }),
        }
    }
}

/// Everything about a pull request that GraphQL has.
async fn read<H: Host>(
    api: Api<'_, H>,
    repository: &str,
    number: u64,
    unread: &mut Vec<String>,
) -> Result<PullData> {
    let (owner, name) = (repository.split_once('/'))
        .ok_or_else(|| err!("{repository:?} isn't a repository like owner/name"))?;
    let page = async |cursors: &Cursors| -> Result<PullData> {
        let variables = json!({
            "owner": owner, "name": name, "number": number,
            "comments": cursors.comments, "reviews": cursors.reviews,
            "threads": cursors.threads, "checks": cursors.checks,
        });
        let data: Data =
            (api.query(repository, QUERY, &variables, &["closingIssuesReferences"])).await?;
        (data.repository.and_then(|r| r.pull_request))
            .ok_or_else(|| err!("GitHub doesn't show the pull request"))
    };
    let mut cursors = Cursors::default();
    let mut all = page(&cursors).await?;
    let mut more = cursors.advance(&all);
    let mut pages = 1;
    while more {
        if pages == MAX_PAGES {
            unread.push("everything that was written, or every check".into());
            break;
        }
        pages += 1;
        let next = page(&cursors).await?;
        ensure!(
            next.head_ref_oid == all.head_ref_oid
                && next.updated_at == all.updated_at
                // They can change in the same second.
                && next.state == all.state
                && next.base_ref_name == all.base_ref_name,
            "it changed while it was being read"
        );
        more = cursors.advance(&next);
        all.comments.nodes.extend(next.comments.nodes);
        all.reviews.nodes.extend(next.reviews.nodes);
        all.review_threads.nodes.extend(next.review_threads.nodes);
        let checks = |data: PullData| {
            let commits = data.commits.nodes.into_iter();
            commits.filter_map(|entry| entry.commit.status_check_rollup)
        };
        let mut into =
            (all.commits.nodes.iter_mut()).filter_map(|e| e.commit.status_check_rollup.as_mut());
        // Everything of `next` that is left are its checks.
        let next = PullData {
            comments: List::empty(),
            reviews: List::empty(),
            review_threads: List::empty(),
            ..next
        };
        for rollup in checks(next) {
            match into.next() {
                Some(into) => into.contexts.nodes.extend(rollup.contexts.nodes),
                None => return Err(err!("it changed while it was being read")),
            }
        }
    }
    Ok(all)
}

/// Where the next page of each list begins.
#[derive(Default)]
struct Cursors {
    comments: Option<String>,
    reviews: Option<String>,
    threads: Option<String>,
    checks: Option<String>,
}

impl Cursors {
    /// Go behind what `data` has. Returns whether any list goes on.
    ///
    /// One that has ended gets a cursor too, so that it isn't read twice.
    fn advance(&mut self, data: &PullData) -> bool {
        let rollup =
            (data.commits.nodes.iter()).find_map(|e| e.commit.status_check_rollup.as_ref());
        let lists = [
            (&mut self.comments, Some(&data.comments.page_info)),
            (&mut self.reviews, Some(&data.reviews.page_info)),
            (&mut self.threads, Some(&data.review_threads.page_info)),
            (&mut self.checks, rollup.map(|r| &r.contexts.page_info)),
        ];
        let mut more = false;
        for (cursor, info) in lists {
            let Some(info) = info else { continue };
            more |= info.has_next_page;
            if info.end_cursor.is_some() {
                cursor.clone_from(&info.end_cursor);
            }
        }
        more
    }
}

impl<T> List<T> {
    fn empty() -> Self {
        Self {
            page_info: PageInfo {
                has_next_page: false,
                end_cursor: None,
            },
            nodes: Vec::new(),
        }
    }
}

/// What tells whether a newer check took its place.
fn run_check(context: &Context) -> RunCheck<'_> {
    match context {
        Context::CheckRun {
            name,
            conclusion,
            check_suite,
            ..
        } => RunCheck {
            name,
            suite: check_suite.database_id,
            cancelled: conclusion.as_deref() == Some("CANCELLED"),
        },
        Context::StatusContext { context, .. } => RunCheck {
            name: context,
            suite: None,
            cancelled: false,
        },
    }
}

/// `None` for the mark of this program, which has the name and the app in `own`. GitHub
/// doesn't always say which app a check is from. Then the name has to do.
fn check(context: Context, own: (&str, u64)) -> Option<Check> {
    Some(match context {
        Context::CheckRun {
            name, check_suite, ..
        } if name == own.0
            && (check_suite.app.as_ref().and_then(|app| app.database_id))
                .is_none_or(|app| app == own.1) =>
        {
            return None;
        }
        Context::CheckRun {
            name,
            status,
            conclusion,
            title,
            summary,
            completed_at,
            check_suite,
        } => {
            let finished = status == "COMPLETED";
            Check {
                app: check_suite.app.map(|app| app.slug),
                name,
                // One that has finished without a result isn't still running.
                conclusion: finished.then(|| conclusion.unwrap_or_default().to_lowercase()),
                title: title.unwrap_or_default(),
                summary: summary.unwrap_or_default(),
                finished_at: completed_at,
            }
        }
        Context::StatusContext {
            context,
            state,
            created_at,
        } => {
            let running = matches!(state.as_str(), "PENDING" | "EXPECTED");
            Check {
                app: None,
                name: context,
                conclusion: (!running).then(|| state.to_lowercase()),
                title: String::new(),
                summary: String::new(),
                finished_at: (!running).then_some(created_at),
            }
        }
    })
}

/// An account that GitHub only gives a name for. People can't have brackets in theirs.
fn account_named(login: &str) -> Account {
    match login.strip_suffix("[bot]") {
        Some(login) => Account {
            login: login.into(),
            bot: true,
        },
        None => Account {
            login: login.into(),
            bot: false,
        },
    }
}

fn post(data: PostData, review: bool) -> Post {
    let account = |by: Actor| Account {
        bot: by.kind == "Bot",
        login: account_named(&by.login).login,
    };
    let author = data.author.map(account);
    // A person can have the name of a bot.
    let edited_by = data.editor.map(account);
    // The rest of the link changes with the name of the repository.
    let anchor = |url: String| match url.rsplit_once('#') {
        Some((_, end)) => end.into(),
        None => url,
    };
    Post {
        anchor: anchor(data.url),
        // An edit by nobody could be by anybody.
        edited_by_other: data.last_edited_at.is_some()
            && (edited_by.is_none() || edited_by != author),
        author,
        at: data.created_at,
        edited_at: data.last_edited_at,
        body: data.body,
        commit: data.commit.or(data.original_commit).map(|c| c.oid),
        review,
        part_of: data.pull_request_review.map(|review| anchor(review.url)),
    }
}

/// Whether every issue that the pull request is for is by the owner.
///
/// GitHub only knows those that a merge closes. The description can also have links to
/// others, and to discussions. Who wrote those isn't known here, so they count as someone
/// else's. So does `fixes example/widget#7`, unless GitHub knows it: the app may not see
/// that repository. A short `#7` isn't looked at, because it is mostly a pull request.
fn are_own(issues: &Issues, body: &str, owner: &str) -> bool {
    let mut own = Vec::new();
    for issue in &issues.nodes {
        match issue {
            Some(Issue {
                url,
                author: Some(author),
            }) if author.login.eq_ignore_ascii_case(owner) => own.push(url.as_str()),
            _ => return false,
        }
    }
    // Also with `http`, `www` or capital letters, which GitHub makes links of too.
    let lower = body.to_ascii_lowercase();
    let others = lower.split("github.com/").skip(1).any(|link| {
        let end = link.find(|c: char| !(c.is_ascii_alphanumeric() || "-_./".contains(c)));
        let path = &link[..end.unwrap_or(link.len())];
        let parts: Vec<_> = path.split('/').collect();
        let [owner, name, kind @ ("issues" | "discussions"), number, ..] = parts[..] else {
            return false;
        };
        let number = number.trim_end_matches('.');
        let url = format!("https://github.com/{owner}/{name}/{kind}/{number}");
        number.starts_with(|c: char| c.is_ascii_digit())
            && !own.iter().any(|own| own.eq_ignore_ascii_case(&url))
    });
    let words: Vec<_> = body.split_whitespace().collect();
    let closes = words.windows(2).any(|pair| {
        let word = pair[0].trim_end_matches(':').to_lowercase();
        let keywords = [
            "close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved",
        ];
        let Some((name, number)) = pair[1].split_once('#') else {
            return false;
        };
        let end = number.find(|c: char| !c.is_ascii_digit());
        let number = &number[..end.unwrap_or(number.len())];
        let url = format!("https://github.com/{name}/issues/{number}");
        keywords.contains(&&*word)
            && name.contains('/')
            && !number.is_empty()
            && !own.iter().any(|own| own.eq_ignore_ascii_case(&url))
    });
    issues.nodes.len() == issues.total_count && !others && !closes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issues_of_others_are_noticed() {
        let issue = |number: u64, by: Option<&str>| {
            let author = by.map(|by| Login { login: by.into() });
            let url = format!("https://github.com/example/widget/issues/{number}");
            Some(Issue { url, author })
        };
        let own = |nodes: Vec<Option<Issue>>, body: &str| {
            let issues = Issues {
                total_count: nodes.len(),
                nodes,
            };
            are_own(&issues, body, "owner")
        };
        assert!(own(
            vec![],
            "Fixes a typo. See #3 and https://github.com/example/widget/pull/4."
        ));
        assert!(own(
            vec![issue(5, Some("owner"))],
            "Fixes https://github.com/Example/widget/issues/5. Also https://github.com/example/widget/issues/new"
        ));
        assert!(own(vec![issue(5, Some("Owner"))], ""));
        assert!(!own(vec![issue(5, Some("someone"))], ""));
        assert!(!own(vec![issue(5, None)], ""));
        assert!(!own(vec![None], ""));
        for body in [
            "See https://GitHub.com/example/widget/issues/3",
            "See HTTP://www.github.com/example/widget/Discussions/3.",
        ] {
            assert!(!own(vec![], body), "{body}");
        }
        // GitHub says nothing about a repository that the app may not see.
        for body in [
            "Fixes example/other#6",
            "Text.\n\nresolves: example/other#6.",
        ] {
            assert!(!own(vec![], body), "{body}");
        }
        assert!(own(
            vec![issue(5, Some("owner"))],
            "Fixes example/widget#5."
        ));
        assert!(own(vec![], "This fixes what example/other#6 broke."));
        for link in [
            "issues/6",
            "issues/55",
            "discussions/7",
            "discussions/7#discussioncomment-1",
        ] {
            let body = format!("For [this](https://github.com/example/widget/{link}).");
            assert!(!own(vec![issue(5, Some("owner"))], &body), "{link}");
        }
        let cut_off = Issues {
            total_count: 2,
            nodes: vec![issue(5, Some("owner"))],
        };
        assert!(!are_own(&cut_off, "", "owner"));
    }
}
