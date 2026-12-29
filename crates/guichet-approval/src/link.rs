//! Links to a confirmation. Everything in them comes from outside.

use crate::Url;
use crate::desk::Action;
use crate::view::Refused;

/// What a link asks for, before anything is read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub withdraw: bool,
    /// Each one once, in their order.
    pub links: Vec<String>,
}

impl Wanted {
    /// Takes `pr`, a link that can be there many times, and `action`. `None` if there is
    /// anything else.
    pub fn from_query(query: &str) -> Option<Self> {
        let mut wanted = Self::default();
        let mut url = Url::parse("https://example.org").ok()?;
        url.set_query(Some(query));
        for (name, value) in url.query_pairs() {
            match (&*name, &*value) {
                ("pr", "") => {}
                ("pr", link) if !wanted.links.iter().any(|l| l == link) => {
                    wanted.links.push(link.to_string());
                }
                ("action", "withdraw") => wanted.withdraw = true,
                ("action", "approve") | ("pr", _) => {}
                _ => return None,
            }
        }
        Some(wanted)
    }

    pub fn action(&self) -> Action {
        if self.withdraw {
            Action::Withdraw
        } else {
            Action::Approve
        }
    }

    /// What the page says it is reading.
    pub fn reading(&self) -> String {
        match self.links.len() {
            1 => "this pull request".to_string(),
            n => format!("{n} pull requests"),
        }
    }

    /// The pull requests in `repositories`, and the links that aren't one.
    pub fn pulls(&self, repositories: &[String]) -> (Vec<(String, u64)>, Vec<Refused>) {
        let mut pulls: Vec<_> = Vec::new();
        let mut refused = Vec::new();
        for link in &self.links {
            match pull(repositories, link) {
                Some(pull) if pulls.contains(&pull) => {}
                Some(pull) => pulls.push(pull),
                None => refused.push(Refused {
                    what: link.clone(),
                    reason: "This isn't a pull request in a configured repository".into(),
                    ..Default::default()
                }),
            }
        }
        (pulls, refused)
    }
}

/// The name of a repository as it is configured, if it is.
pub fn repository<'a>(repositories: &'a [String], name: &str) -> Option<&'a str> {
    repositories
        .iter()
        .find(|r| r.eq_ignore_ascii_case(name))
        .map(String::as_str)
}

/// The pull request that a link is about. Only the one spelling that GitHub uses is
/// taken, and only configured repositories.
pub fn pull(repositories: &[String], link: &str) -> Option<(String, u64)> {
    let path = link.strip_prefix("https://github.com/")?;
    let (name, number) = path.split_once("/pull/")?;
    if number.starts_with('0') || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((
        repository(repositories, name)?.to_string(),
        number.parse().ok()?,
    ))
}
