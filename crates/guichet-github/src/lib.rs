//! How guichet reads from GitHub.
//!
//! This crate only reads GitHub. `worker/src/host.js` sends the requests. It
//! has the user's token, and only sends `GET` with it. It gets a metadata-only app token from
//! `worker/src/app.js`. [`GitHub::query`] is only for that one. [`GitHub::get_private`] has another
//! one, which can read one private repository.

use jdx_err::{Result, bail};
use serde::Deserialize;
use std::time::Duration;

/// The active public feed and the repositories to leave out of work lists.
#[derive(Deserialize)]
pub struct Repositories {
    pub active: Vec<(String, u64)>,
    pub archived: Vec<(String, u64)>,
    /// Active but outside the public feed. Only IDs are needed to clear archives.
    pub nonpublic: Vec<u64>,
}

#[allow(async_fn_in_trait)] // nothing here moves between threads
pub trait GitHub {
    /// Read `path`. With an `etag`, GitHub may answer 304 and no body. It can also be a
    /// `Last-Modified` from an earlier answer.
    ///
    /// An `Err` means no answer arrived. A refusal is a [`Response`].
    async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response>;

    /// Ask GitHub's GraphQL API, which takes only `POST`. `body` is the whole request as JSON.
    /// Only the app may.
    async fn query(&self, _body: &str) -> Result<Response> {
        bail!("only guichet's GitHub App may ask this")
    }

    /// Fixed metadata projection for the owner's open private issues.
    async fn private_issues(&self, _owner: &str, _turn: u32) -> Result<String> {
        bail!("private inventory requires the app")
    }

    /// All public active repositories and archived repositories selected across the app's active installations,
    /// most recently active first for the initial backfill.
    async fn repositories(&self) -> Result<Repositories> {
        bail!("listing repositories requires the app")
    }

    /// Why the app can't read things of this kind, such as `Issue`, in a private repository.
    /// `None` if it can.
    async fn no_access(&self, _repo_id: i64, _kind: &str) -> Result<Option<String>> {
        Ok(Some(
            "private repositories need guichet's GitHub App".into(),
        ))
    }

    /// [`GitHub::get`] for an issue, pull request or discussion in a private repository. Only
    /// the look at who had the last word may ask this. Nothing private in the answer may be
    /// saved, logged or shown.
    async fn get_private(
        &self,
        _repo_id: i64,
        _path: &str,
        _etag: Option<&str>,
    ) -> Result<Response> {
        bail!("only guichet's GitHub App may ask this")
    }

    /// Give GitHub time to work something out.
    async fn pause(&self, _time: Duration) -> Result<()> {
        Ok(())
    }
}

impl<T: GitHub + ?Sized> GitHub for std::rc::Rc<T> {
    async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        (**self).get(path, etag).await
    }

    async fn query(&self, body: &str) -> Result<Response> {
        (**self).query(body).await
    }

    async fn private_issues(&self, owner: &str, turn: u32) -> Result<String> {
        (**self).private_issues(owner, turn).await
    }

    async fn repositories(&self) -> Result<Repositories> {
        (**self).repositories().await
    }

    async fn no_access(&self, repo_id: i64, kind: &str) -> Result<Option<String>> {
        (**self).no_access(repo_id, kind).await
    }

    async fn get_private(&self, repo_id: i64, path: &str, etag: Option<&str>) -> Result<Response> {
        (**self).get_private(repo_id, path, etag).await
    }

    async fn pause(&self, time: Duration) -> Result<()> {
        (**self).pause(time).await
    }
}

impl<T: GitHub + ?Sized> GitHub for &T {
    async fn get(&self, path: &str, etag: Option<&str>) -> Result<Response> {
        (**self).get(path, etag).await
    }

    async fn query(&self, body: &str) -> Result<Response> {
        (**self).query(body).await
    }

    async fn private_issues(&self, owner: &str, turn: u32) -> Result<String> {
        (**self).private_issues(owner, turn).await
    }

    async fn repositories(&self) -> Result<Repositories> {
        (**self).repositories().await
    }

    async fn no_access(&self, repo_id: i64, kind: &str) -> Result<Option<String>> {
        (**self).no_access(repo_id, kind).await
    }

    async fn get_private(&self, repo_id: i64, path: &str, etag: Option<&str>) -> Result<Response> {
        (**self).get_private(repo_id, path, etag).await
    }

    async fn pause(&self, time: Duration) -> Result<()> {
        (**self).pause(time).await
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Response {
    pub status: u16,
    headers: Vec<(String, String)>,
    pub body: String,
}

impl Response {
    /// An answer that didn't come from GitHub, for tests.
    pub fn new(status: u16, headers: &[(&str, String)], body: String) -> Self {
        let headers = headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        Self {
            status,
            headers,
            body,
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn number(&self, name: &str) -> Option<i64> {
        self.header(name)?.parse().ok()
    }

    /// The page number of the `rel="last"` link.
    pub fn last_page(&self) -> Option<i64> {
        let last = self
            .header("link")?
            .split(',')
            .find(|link| link.contains("rel=\"last\""))?;
        let url = last.split_once('<')?.1.split_once('>')?.0;
        url.split(['?', '&'])
            .find_map(|part| part.strip_prefix("page="))?
            .parse()
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_answer() {
        let res: Response = serde_json::from_str(
            r#"{"status":200,"body":"[]","headers":[["etag","W/\"abc\""],["x-poll-interval","60"],
            ["link","<https://api.github.com/notifications?all=true&per_page=1&page=2>; rel=\"next\", <https://api.github.com/notifications?all=true&per_page=1&page=37>; rel=\"last\""]]}"#,
        )
        .unwrap();
        assert_eq!((res.status, res.body.as_str()), (200, "[]"));
        assert_eq!(res.header("ETag"), Some("W/\"abc\""));
        assert_eq!(res.number("x-poll-interval"), Some(60));
        assert_eq!(res.last_page(), Some(37));
    }
}
