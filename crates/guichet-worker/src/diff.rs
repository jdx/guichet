//! One page of GitHub's pull request files, read only when Ship asks for it.

use guichet_core::Link;
use guichet_github::GitHub;
use jdx_err::{Result, bail, err};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

const PER_PAGE: u32 = 30;
// GitHub stops listing files here even if the pull request has more.
const LIMIT: u32 = 3000;

#[derive(Deserialize)]
pub struct Request {
    pull: String,
    page: u32,
}

#[derive(Deserialize, PartialEq)]
struct Revision {
    head: Commit,
    base: Commit,
    changed_files: u32,
}

#[derive(Deserialize, PartialEq)]
struct Commit {
    sha: String,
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

pub async fn answer(app: &impl GitHub, request: Request) -> Result<Page> {
    let link = Link::parse(&request.pull).ok_or_else(|| err!("invalid pull request"))?;
    if link.discussion || !(1..=LIMIT / PER_PAGE).contains(&request.page) {
        bail!("invalid diff request");
    }
    let path = format!("repos/{}/pulls/{}", link.repo, link.number);
    let before: Revision = read(app, &path).await?;
    let available = before.changed_files.min(LIMIT);
    let offset = (request.page - 1) * PER_PAGE;
    if offset > 0 && offset >= available {
        bail!("this page no longer exists");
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
