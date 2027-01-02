//! Ship's pull request details, local agent reports and paginated patches.

use guichet_core::{Link, Submission};
use guichet_github::GitHub;
use guichet_store::Store;
use jdx_err::{Result, bail, err};
use jiff::Timestamp;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

const PER_PAGE: u32 = 30;
// GitHub stops listing files here even if the pull request has more.
const LIMIT: u32 = 3000;

#[derive(Deserialize)]
pub struct Request {
    pull: String,
    page: u32,
}

#[derive(Deserialize, Serialize, PartialEq)]
struct Revision {
    head: Commit,
    base: Base,
    changed_files: u32,
}

#[derive(Deserialize, Serialize, PartialEq)]
struct Commit {
    sha: String,
}

#[derive(Deserialize, Serialize, PartialEq)]
struct Base {
    sha: String,
    #[serde(skip_serializing)]
    repo: Repository,
}

#[derive(Deserialize, PartialEq)]
struct Repository {
    private: bool,
}

#[derive(Serialize, Deserialize)]
struct File {
    filename: String,
    previous_filename: Option<String>,
    status: String,
    additions: u32,
    deletions: u32,
    patch: Option<String>,
    #[serde(skip_serializing)]
    contents_url: Option<String>,
}

#[derive(Serialize)]
pub struct Page {
    head: String,
    base: String,
    total: u32,
    files: Vec<File>,
    more: bool,
}

async fn read<T: DeserializeOwned>(app: &impl GitHub, path: &str) -> Result<T> {
    let response = app.get(path, None).await?;
    if response.status != 200 {
        bail!("GitHub couldn't show this diff (HTTP {})", response.status);
    }
    Ok(serde_json::from_str(&response.body)?)
}

fn pull_link(name: &str) -> Result<Link> {
    Link::parse(name)
        .filter(|link| !link.discussion)
        .ok_or_else(|| err!("invalid pull request"))
}

pub async fn answer(app: &impl GitHub, request: Request) -> Result<Page> {
    let link = pull_link(&request.pull)?;
    if !(1..=LIMIT / PER_PAGE).contains(&request.page) {
        bail!("invalid diff request");
    }
    let path = format!("repos/{}/pulls/{}", link.repo, link.number);
    let before: Revision = read(app, &path).await?;
    if before.base.repo.private {
        bail!("Ship only reads public pull requests");
    }
    let available = before.changed_files.min(LIMIT);
    let offset = (request.page - 1) * PER_PAGE;
    if offset > 0 && offset >= available {
        // A push can shrink the diff between pages. Return the new revision
        // so Ship can mark the previous report outdated instead of retrying.
        return Ok(Page {
            head: before.head.sha,
            base: before.base.sha,
            total: before.changed_files,
            files: Vec::new(),
            more: false,
        });
    }
    let files: Vec<File> = read(
        app,
        &format!("{path}/files?per_page={PER_PAGE}&page={}", request.page),
    )
    .await?;
    // The files endpoint takes a PR number, not a commit.
    // A cached files response can lag behind both metadata reads. Deleted
    // files point to an earlier commit because they no longer exist at head.
    let expected = format!("ref={}", before.head.sha);
    let matches_head = |file: &File| {
        file.status == "removed"
            || file
                .contents_url
                .as_deref()
                .and_then(|url| url.rsplit_once('?'))
                .is_some_and(|(_, query)| query == expected)
    };
    if !files.iter().all(matches_head) || before != read::<Revision>(app, &path).await? {
        bail!("the pull request changed while reading the diff");
    }
    if files.len() != (available - offset).min(PER_PAGE) as usize {
        bail!("GitHub returned an incomplete list of files");
    }
    Ok(Page {
        head: before.head.sha,
        base: before.base.sha,
        total: before.changed_files,
        files,
        more: offset + PER_PAGE < available,
    })
}

#[derive(Deserialize, Serialize)]
struct Pull {
    node_id: String,
    title: String,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    merged: Option<bool>,
    #[serde(default)]
    draft: Option<bool>,
    #[serde(default)]
    updated_at: Option<Timestamp>,
    head: Commit,
    base: Base,
    changed_files: u32,
    additions: u32,
    deletions: u32,
}

#[derive(Serialize)]
pub struct Detail {
    pull: Pull,
    saved: Option<guichet_store::SavedReport>,
    read_at: Timestamp,
}

async fn current(app: &impl GitHub, link: &Link) -> Result<Pull> {
    let path = format!("repos/{}/pulls/{}", link.repo, link.number);
    let pull: Pull = read(app, &path).await?;
    if pull.base.repo.private {
        bail!("Ship only reads public pull requests");
    }
    if pull.node_id.is_empty() {
        bail!("GitHub didn't identify this pull request");
    }
    Ok(pull)
}

pub async fn revision(app: &impl GitHub, name: &str) -> Result<serde_json::Value> {
    let pull = current(app, &pull_link(name)?).await?;
    Ok(serde_json::json!({ "head": pull.head.sha, "base": pull.base.sha }))
}

pub async fn detail(
    app: &impl GitHub,
    store: &Store,
    name: &str,
    clock: impl Fn() -> Timestamp,
) -> Result<Detail> {
    let link = pull_link(name)?;
    let before = store.pull_snapshot(&link.repo, link.number).await?;
    let pull = current(app, &link).await?;
    let now = clock();
    if pull.merged == Some(true) {
        store
            .pulls_merged(&link.repo, &[link.number], true, now)
            .await?;
    } else if pull.state.as_deref().is_some_and(|s| s != "open") || pull.draft == Some(true) {
        let updated = pull.updated_at.unwrap_or(now);
        store
            .pull_closed_confirmed(&link.repo, link.number, updated, before, now)
            .await?;
    }
    let saved = store.change(&pull.node_id).await?;
    Ok(Detail {
        pull,
        saved,
        read_at: now,
    })
}

pub async fn submit(
    app: &impl GitHub,
    store: &Store,
    mut submission: Submission,
    now: Timestamp,
) -> Result<()> {
    let report = &submission.report;
    if [
        &report.overview,
        &report.behavior,
        &report.risks,
        &report.findings,
        &report.tests,
        &report.rollout,
    ]
    .iter()
    .any(|s| s.trim().is_empty())
    {
        bail!("fill in all required report sections");
    }
    for step in &report.walkthrough {
        let end = step.end.unwrap_or(step.line);
        if end < step.line || end.get() - step.line.get() >= 80 {
            bail!("a walkthrough excerpt must cover 1 to 80 lines");
        }
        for note in &step.annotations {
            if note.start < step.line
                || note.end < note.start
                || note.end > end
                || note.body.trim().is_empty()
            {
                bail!("each annotation needs text and a range inside the excerpt");
            }
        }
        if [&step.file, &step.symbol, &step.why, &step.test]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            bail!("fill in every walkthrough step");
        }
    }
    if serde_json::to_vec(&submission)?.len() > 64 * 1024 {
        bail!("the report exceeds 64 KiB");
    }
    let link = pull_link(&submission.pull)?;
    let pull = current(app, &link).await?;
    if submission.head != pull.head.sha || submission.base != pull.base.sha {
        bail!("the head or base differs from the report. Review the current diff first");
    }
    submission.pull = format!("{}#{}", link.repo, link.number);
    store.save_change(&pull.node_id, &submission, now).await
}
