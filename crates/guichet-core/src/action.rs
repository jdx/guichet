//! A specific public Actions run, independent of any pull request.
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub link: String,
    pub release: Option<String>,
}

pub fn valid_repository(repo: &str) -> bool {
    repo.split_once('/')
        .is_some_and(|(owner, name)| crate::work::is_name(owner) && crate::work::is_name(name))
}

impl Request {
    pub fn target(&self) -> Option<(String, u64)> {
        if let Some(tag) = &self.release
            && (matches!(tag.as_str(), "" | "." | "..")
                || tag.len() > 255
                || tag.chars().any(char::is_control))
        {
            return None;
        }
        let path = self
            .link
            .strip_prefix("https://github.com/")?
            .split(['?', '#'])
            .next()?;
        let (repo, id) = path
            .strip_suffix('/')
            .unwrap_or(path)
            .split_once("/actions/runs/")?;
        if !valid_repository(repo) || !id.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let id = id.parse().ok()?;
        (1..=9_007_199_254_740_991)
            .contains(&id)
            .then(|| (repo.to_owned(), id))
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Run {
    pub repository: String,
    pub read_at: Timestamp,
    pub attempt: u64,
    pub status: String,
    pub conclusion: Option<String>,
    pub approval: Option<String>,
    pub approval_unknown: bool,
}

impl Run {
    pub fn finished(&self) -> bool {
        self.status == "completed"
    }

    pub fn stop(&self, minimum: u64) -> bool {
        self.attempt >= minimum
            && (self.finished() || matches!(self.status.as_str(), "waiting" | "action_required"))
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Answer {
    pub link: String,
    pub release: Option<String>,
    pub run: Run,
    /// Only for the requested tag. No claim about which run published it.
    pub published_at: Option<Timestamp>,
    pub release_unavailable: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_run_links() {
        let target = |link: &str| {
            Request {
                link: link.into(),
                release: None,
            }
            .target()
        };
        let link = "https://github.com/example/widget/actions/runs/42";
        assert_eq!(
            target(&format!("{link}/?x#job")),
            Some(("example/widget".into(), 42))
        );
        for bad in [
            link.replace("github.com", "github.com.example.org"),
            link.replace("widget", ".."),
            format!("{link}/job/7"),
            link.replace("42", "0"),
            link.replace("42", "9007199254740992"),
        ] {
            assert!(target(&bad).is_none());
        }
    }
}
