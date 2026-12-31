//! Saved-view rules operate on one returned page. The server cursor always
//! refers to the original order, regardless of local ranking or muted rows.
use crate::client::Client;
use guichet_core::{
    InProgress, StartRequest, Started, Worker,
    feed::{Entry, EntryKind, Feed, Filters},
};
use jdx_err::{Result, bail};
use serde::Deserialize;

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Action {
    Priority,
    Mute,
    MarkRead,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    action: Action,
    kind: Option<EntryKind>,
    repository: Option<String>,
    author: Option<String>,
    label: Option<String>,
    assignee: Option<String>,
    bot: Option<String>,
}

impl Rule {
    fn compile(self) -> Result<(Option<EntryKind>, Filters, Action)> {
        let filters = Filters {
            repository: self.repository,
            author: self.author,
            label: self.label,
            assignee: self.assignee,
            bot: self.bot,
        };
        if let Some(name) = &filters.repository {
            let repo = name.strip_prefix('!').unwrap_or(name);
            if guichet_core::Link::parse(&format!("{repo}#1")).is_none_or(|link| link.repo != repo)
            {
                bail!("a repository condition needs owner/repository or !owner/repository")
            }
        }
        if (filters == Filters::default() && self.kind.is_none())
            || !matches!(filters.bot.as_deref(), None | Some("only" | "exclude"))
            || [
                &filters.repository,
                &filters.author,
                &filters.label,
                &filters.assignee,
            ]
            .into_iter()
            .flatten()
            .any(|v| {
                v.trim_start_matches('!').trim().is_empty() || v.trim() != v || v.starts_with("!!")
            })
        {
            bail!("each triage rule needs a nonempty condition and bot must be only or exclude")
        }
        Ok((self.kind, filters, self.action))
    }
}

#[derive(Default)]
pub struct Sorted {
    pub marked: Vec<Entry>,
    pub muted: usize,
    pub priority: usize,
    pub unknown: usize,
}

pub fn sort(feed: &mut Feed, rules: Vec<Rule>, claiming: bool) -> Result<Sorted> {
    let rules = rules
        .into_iter()
        .map(Rule::compile)
        .collect::<Result<Vec<_>>>()?;
    let mut result = Sorted::default();
    let mut normal = Vec::new();
    'items: for entry in std::mem::take(&mut feed.entries) {
        let mut matched = None;
        for (kind, filters, action) in &rules {
            if kind.is_some_and(|k| k != entry.kind) {
                continue;
            }
            match filters.matches(&entry.repo, entry.metadata.as_ref()) {
                Some(false) => continue,
                Some(true) => matched = Some(*action),
                None => {
                    result.unknown += 1;
                    if !claiming {
                        normal.push(entry);
                    }
                    continue 'items;
                }
            }
            break;
        }
        match matched {
            Some(Action::Priority) => feed.entries.push(entry),
            Some(Action::Mute) => result.muted += 1,
            Some(Action::MarkRead) => result.marked.push(entry),
            None => normal.push(entry),
        }
    }
    result.priority = feed.entries.len();
    feed.entries.extend(normal);
    Ok(result)
}

fn candidate(entries: &[Entry], active: &[InProgress]) -> Option<(usize, String)> {
    entries.iter().enumerate().find_map(|(index, e)| {
        if e.closed
            || e.receipt.as_ref().is_none_or(|r| r.read)
            || active
                .iter()
                .any(|a| a.item.repo.eq_ignore_ascii_case(&e.repo) && a.item.number == e.number)
        {
            return None;
        }
        let path = match e.kind {
            EntryKind::Issue => "issues",
            EntryKind::Discussion => "discussions",
            EntryKind::PullRequest => "pull",
            EntryKind::Workflow => return None,
        };
        Some((
            index,
            format!("https://github.com/{}/{path}/{}", e.repo, e.number),
        ))
    })
}

/// The list avoids needless attempts. The ordinary start transaction decides
/// ownership if two sessions select the same candidate.
pub fn claim(client: &Client, by: Worker, feed: &Feed, mark: bool, json: bool) -> Result<()> {
    if feed.scanning || feed.missing_metadata.unwrap_or_default() > 0 {
        eprintln!("Some entries may be missing or awaiting refresh.");
    }
    let active = client.get::<Vec<InProgress>>("list")?;
    let Some((index, link)) = candidate(&feed.entries, &active) else {
        if json {
            println!(
                "{}",
                serde_json::json!({"claimed":null,"next":feed.next,"scanning":feed.scanning,
                "missing_metadata":feed.missing_metadata,"coverage":feed.coverage})
            );
        } else {
            println!("No available open unread item on this page.");
            if let Some(next) = &feed.next {
                println!("Continue with --after {next}");
            }
        }
        return Ok(());
    };
    let result: Started = client.post(
        "start",
        &StartRequest {
            link,
            by,
            take: false,
        },
    )?;
    let item = match result {
        Started::Taken { item, claim } => bail!(
            "{item} is taken by {} since {}",
            claim.by.agent,
            claim.since
        ),
        Started::Unknown => bail!("GitHub did not show the selected item"),
        Started::Started { item } | Started::AlreadyYours { item } => item,
    };
    let url = item.url();
    if json {
        println!(
            "{}",
            serde_json::json!({"claimed":url,"scanning":feed.scanning,
            "missing_metadata":feed.missing_metadata,"coverage":feed.coverage})
        );
    } else {
        println!("Claimed {url}. Finish with guichet stop {url}");
    }
    if mark {
        let receipt = feed.entries[index].receipt.as_ref().unwrap();
        let n: usize = client.post("feed-read", &[receipt])?;
        if n == 0 {
            eprintln!("The claim succeeded but the displayed update was stale or already read.");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page() -> Feed {
        let entries: Vec<_> = (1..=5).map(|n| json!({
            "repo":"example/app","kind":"issue","number":n,"closed":false,"title":"Untrusted",
            "updated":"2026-01-01T00:00:00Z",
            "receipt":{"repo":"example/app","kind":"issue","number":n,"id":1,"updated":1,"read":false},
            "metadata":{"author":format!("person{n}"),"bot":n==2}
        })).collect();
        serde_json::from_value(json!({"entries":entries,"scanning":false,"next":"next"})).unwrap()
    }

    #[test]
    fn rules_keep_order_and_unknowns_cannot_trigger_a_later_action() {
        let mut feed = page();
        feed.entries[0].metadata = None;
        let rules = || {
            serde_json::from_value(json!([
                {"bot":"only","action":"mute"},
                {"author":"person4","action":"priority"},
                {"author":"person5","action":"priority"},
                {"repository":"example/app","action":"mark-read"}
            ]))
            .unwrap()
        };
        let sorted = sort(&mut feed, rules(), false).unwrap();
        assert_eq!((sorted.muted, sorted.priority, sorted.unknown), (1, 2, 1));
        assert_eq!(sorted.marked.len(), 1);
        assert_eq!(sorted.marked[0].number, 3);
        assert_eq!(
            feed.entries.iter().map(|e| e.number).collect::<Vec<_>>(),
            [4, 5, 1]
        );
        assert_eq!(feed.next.as_deref(), Some("next"));
        sort(&mut feed, rules(), true).unwrap();
        assert_eq!(feed.entries.len(), 2);
    }

    #[test]
    fn no_implicit_catch_all_or_unknown_fields() {
        for rule in [
            json!({"action":"mark-read"}),
            json!({"action":"mute","repository":"!oops"}),
            json!({"action":"priority","bot":"all"}),
        ] {
            assert!(
                serde_json::from_value::<Rule>(rule)
                    .unwrap()
                    .compile()
                    .is_err()
            );
        }
        assert!(
            serde_json::from_value::<Rule>(json!({"action":"mark-read","lable":"test"})).is_err()
        );
    }

    #[test]
    fn candidate_skips_taken_closed_read_and_workflows() {
        let mut feed = page();
        feed.entries[1].closed = true;
        feed.entries[2].receipt.as_mut().unwrap().read = true;
        feed.entries[3].kind = EntryKind::Workflow;
        feed.entries[4].kind = EntryKind::Discussion;
        let active = serde_json::from_value(json!({
            "item":{"id":7,"kind":"Issue","repo":"Example/App","number":1},
            "claim":{"since":"2026-01-01T00:00:00Z","by":{"agent":"test","session":"s"}}
        }))
        .unwrap();
        assert_eq!(
            candidate(&feed.entries, &[active]),
            Some((4, "https://github.com/example/app/discussions/5".to_owned()))
        );
    }
}
