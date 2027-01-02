//! The app reads summaries for selected repositories. Webhooks only wake the reader.
use guichet_core::{
    Link, TopicKind,
    feed::{Entry, Feed, FeedRequest, Metadata},
    visible_line,
};
use guichet_github::GitHub;
use guichet_store::{Store, feed::Scan};
use jdx_err::{OptionExt, Result, bail};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::{Value, json};

pub async fn answer(store: &Store, mut request: FeedRequest, now: Timestamp) -> Result<Feed> {
    let f = &request.filters;
    if request.repo.is_some() && f.repository.is_some() {
        bail!("choose a repository argument or a repository filter");
    }
    if let Some(repo) = &f.repository {
        let repo = repo.strip_prefix('!').unwrap_or(repo).to_ascii_lowercase();
        if Link::parse(&format!("{repo}#1")).is_none_or(|link| link.repo != repo) {
            bail!("use owner/repository or !owner/repository");
        }
    }
    for filter in [&f.author, &f.label, &f.assignee].into_iter().flatten() {
        if filter.trim_start_matches('!').trim().is_empty() || filter.len() > 512 {
            bail!("a filter needs a name and must fit in 512 bytes");
        }
    }
    if !matches!(f.bot.as_deref(), None | Some("all" | "only" | "exclude")) {
        bail!("use bot all, only or exclude");
    }
    if let Some(kind) = &request.kind
        && (request.repo.is_some()
            || !matches!(
                kind.as_str(),
                "all" | "issue" | "discussion" | "pull_request" | "workflow"
            ))
    {
        bail!("use kind all, issue, discussion, pull_request or workflow without a repository");
    }
    if let Some(repo) = &mut request.repo {
        repo.make_ascii_lowercase();
        if Link::parse(&format!("{repo}#1")).is_none_or(|link| link.repo != *repo) {
            bail!("name an owner/repository");
        }
        if request.owner.is_some() {
            bail!("choose a repository or an owner");
        }
    }
    if let Some(owner) = &mut request.owner {
        owner.make_ascii_lowercase();
        if owner.is_empty()
            || !owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            bail!("name a GitHub owner");
        }
    }
    if request
        .search
        .as_ref()
        .is_some_and(|q| q.trim().is_empty() || q.len() > 512)
    {
        bail!("search needs 1 to 512 bytes of title text");
    }
    store.feed(&request, now).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    total_count: usize,
    nodes: Vec<Node>,
    page_info: Info,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    has_next_page: bool,
    end_cursor: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    number: u64,
    updated_at: Timestamp,
    title: String,
    closed: bool,
    comments: Comments,
    #[serde(flatten)]
    fields: Fields,
}

#[derive(Deserialize)]
struct Fields {
    author: Option<Author>,
    labels: Option<Names>,
    assignees: Option<Names>,
}

#[derive(Deserialize)]
struct Author {
    login: String,
    #[serde(rename = "__typename")]
    kind: String,
}

#[derive(Deserialize)]
struct Names {
    nodes: Vec<Option<Name>>,
    #[serde(rename = "totalCount")]
    count: usize,
}

#[derive(Deserialize)]
struct Name {
    name: String,
}

impl Names {
    fn complete(self) -> Option<Vec<String>> {
        if self.nodes.len() != self.count {
            return None;
        }
        self.nodes.into_iter().map(|n| n.map(|n| n.name)).collect()
    }
}

#[derive(Deserialize)]
struct Comments {
    #[serde(rename = "totalCount")]
    count: u64,
}

enum Read {
    Disabled,
    Inaccessible,
    InvalidCursor,
    Found(Page, Vec<Node>),
}

// A fresh budget on each scheduled invocation. No probe or second login:
// the responses we already needed carry the app's GraphQL allowance.
struct Budget {
    spare: bool,
    exhausted: bool,
}

impl Budget {
    async fn query(&mut self, github: &impl GitHub, body: Value) -> Result<Value> {
        let response = github.query(&body.to_string()).await?;
        let left = response.number("x-ratelimit-remaining");
        self.exhausted |=
            response.status == 429 || response.header("retry-after").is_some() || left == Some(0);
        // Leave half for interactive lookups and webhook deliveries, plus
        // an hour of normal checks at a conservative six points per page.
        const RESERVE: i64 = 4 * 60 * 6;
        self.spare &= left
            .zip(response.number("x-ratelimit-limit"))
            .is_some_and(|(left, limit)| left <= limit && left > RESERVE + limit / 2);
        if response.status != 200 {
            bail!("GitHub refused the feed request")
        }
        let result: Value = serde_json::from_str(&response.body)?;
        self.spare &= result["errors"].is_null();
        if result["errors"]
            .as_array()
            .is_some_and(|errors| errors.iter().any(|e| e["type"] == "RATE_LIMITED"))
        {
            self.exhausted = true;
            bail!("GitHub rate limited the feed request")
        }
        Ok(result)
    }
}

async fn read(github: &impl GitHub, scan: &Scan, budget: &mut Budget) -> Result<Read> {
    let (owner, name) = scan.repo.split_once('/').wrap_err("invalid repository")?;
    let (field, enabled) = match scan.kind {
        TopicKind::Issue => ("issues", "hasIssuesEnabled"),
        TopicKind::Discussion => ("discussions", "hasDiscussionsEnabled"),
    };
    let mut fields = "number updatedAt title closed comments(first:1){totalCount} author{login __typename} labels(first:20){totalCount nodes{name}}".to_string();
    if matches!(scan.kind, TopicKind::Issue) {
        fields.push_str(" assignees(first:20){totalCount nodes{name:login}}");
    }
    // While paging through older items, refresh the front too.
    let latest = if scan.cursor.is_some() {
        format!(
            "latest:{field}(first:100,orderBy:{{field:UPDATED_AT,direction:DESC}}){{nodes{{{fields}}}}}"
        )
    } else {
        String::new()
    };
    let query = format!(
        "query($owner:String!,$name:String!,$after:String){{
        repository(owner:$owner,name:$name){{isPrivate nameWithOwner enabled:{enabled}
        page:{field}(first:100,after:$after,orderBy:{{field:UPDATED_AT,direction:DESC}}){{
        totalCount pageInfo{{hasNextPage endCursor}} nodes{{{fields}}}}}
        {latest}}}}}"
    );
    let body = json!({"query":query,"variables":{"owner":owner,"name":name,"after":scan.cursor}});
    let mut result = budget.query(github, body).await?;
    if scan.cursor.is_some()
        && result["errors"].as_array().is_some_and(|errors| {
            errors.iter().any(|error| {
                error["type"] == "INVALID_CURSOR_ARGUMENTS"
                    || error["message"]
                        .as_str()
                        .is_some_and(|message| message.to_ascii_lowercase().contains("cursor"))
            })
        })
    {
        return Ok(Read::InvalidCursor);
    }
    // An error on a non-null connection can null out the repository too. Ask
    // just for its settings before deciding whether that list is disabled.
    if result["data"]["repository"].is_null() && !result["errors"].is_null() {
        let query = format!(
            "query($owner:String!,$name:String!){{
            repository(owner:$owner,name:$name){{isPrivate nameWithOwner enabled:{enabled}}}}}"
        );
        let body = json!({"query":query,"variables":{"owner":owner,"name":name}});
        if budget.exhausted {
            bail!("no GitHub budget for the repository settings request")
        }
        result = budget.query(github, body).await?;
    }
    let repo = &result["data"]["repository"];
    if repo["isPrivate"] == true
        || (repo.is_null()
            && result["errors"]
                .as_array()
                .is_some_and(|errors| errors.iter().any(|e| e["type"] == "NOT_FOUND")))
    {
        return Ok(Read::Inaccessible);
    }
    if repo["isPrivate"] != false {
        bail!("GitHub didn't return a public repository");
    }
    if !repo["nameWithOwner"]
        .as_str()
        .is_some_and(|name| name.eq_ignore_ascii_case(&scan.repo))
    {
        return Ok(Read::Inaccessible);
    }
    if repo["enabled"] == false {
        return Ok(Read::Disabled);
    }
    if !result["errors"].is_null() || repo["enabled"] != true {
        bail!("GitHub didn't return a complete feed page");
    }
    let page = serde_json::from_value(repo["page"].clone())?;
    let latest = if scan.cursor.is_some() {
        serde_json::from_value(repo["latest"]["nodes"].clone())?
    } else {
        vec![]
    };
    Ok(Read::Found(page, latest))
}

async fn update(
    github: &impl GitHub,
    store: &Store,
    scan: &Scan,
    budget: &mut Budget,
) -> Result<()> {
    let (page, latest) = match read(github, scan, budget).await? {
        Read::Disabled => {
            return store
                .save_feed(scan, &[], 0, Some(scan.attempted), None)
                .await;
        }
        Read::Inaccessible => {
            budget.spare = false;
            return store.restart_feed(scan, true).await;
        }
        Read::InvalidCursor => return store.restart_feed(scan, false).await,
        Read::Found(page, latest) => (page, latest),
    };
    let full = scan.started.is_some()
        || scan.total != Some(page.total_count)
        || scan
            .reconciled
            .is_none_or(|last| scan.attempted - last >= 6 * 3_600_000)
        || !page.page_info.has_next_page;
    let started = full.then_some(scan.started.unwrap_or(scan.attempted));
    let cursor = if full && page.page_info.has_next_page {
        let cursor = page.page_info.end_cursor.as_deref().unwrap_or_default();
        if page.nodes.is_empty() || cursor.is_empty() || Some(cursor) == scan.cursor.as_deref() {
            return store.restart_feed(scan, false).await;
        }
        Some(cursor)
    } else {
        None
    };
    let entries = page
        .nodes
        .into_iter()
        .chain(latest)
        .map(|node| Entry {
            receipt: None,
            metadata: Some(node.fields.into()),
            repo: scan.repo.clone(),
            comments: Some(node.comments.count),
            kind: scan.kind.into(),
            number: node.number,
            title: visible_line(&node.title),
            updated: node.updated_at,
            closed: node.closed,
        })
        .collect::<Vec<_>>();
    store
        .save_feed(scan, &entries, page.total_count, started, cursor)
        .await
}

impl From<Fields> for Metadata {
    fn from(fields: Fields) -> Self {
        Self {
            bot: fields.author.as_ref().map(|a| a.kind == "Bot"),
            author: fields.author.map(|a| a.login),
            labels: fields.labels.and_then(Names::complete),
            assignees: fields.assignees.and_then(Names::complete),
        }
    }
}

// Unlike issues, cached pull requests are not reconciled with a full list.
// Comments can advance updatedAt without another pull request delivery.
// Save one consistent snapshot if the original row is still current.
async fn repair(
    github: &impl GitHub,
    store: &Store,
    job: guichet_store::feed::PullRepair,
    budget: &mut Budget,
) -> Result<()> {
    let (owner, name) = job.repo.split_once('/').wrap_err("invalid repository")?;
    let query = "query($owner:String!,$name:String!,$number:Int!){
        repository(owner:$owner,name:$name){isPrivate databaseId nameWithOwner
        pullRequest(number:$number){number title closed updatedAt author{login __typename}
        labels(first:20){totalCount nodes{name}} assignees(first:20){totalCount nodes{name:login}}}}}";
    let response = budget
        .query(
            github,
            json!({"query":query,
        "variables":{"owner":owner,"name":name,"number":job.number}}),
        )
        .await?;
    let repo = &response["data"]["repository"];
    let pull = &repo["pullRequest"];
    if response["errors"].is_null()
        && repo["isPrivate"] == false
        && repo["databaseId"] == job.id
        && repo["nameWithOwner"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(&job.repo))
        && pull["number"] == job.number
        && let Some(title) = pull["title"].as_str()
        && let Some(closed) = pull["closed"].as_bool()
    {
        let fields: Fields = serde_json::from_value(pull.clone())?;
        let updated = serde_json::from_value(pull["updatedAt"].clone())?;
        store
            .repair_pull(&job, updated, &visible_line(title), closed, &fields.into())
            .await?;
    }
    Ok(())
}

pub async fn sync(github: &impl GitHub, store: &Store, now: Timestamp) -> Result<()> {
    drain(github, store, now, false).await.map(drop)
}

/// Whether a queue delivery left something that was due, such as a list that
/// another run is reading. That run can have read GitHub before the change, so
/// the delivery has to be repeated.
pub async fn drain(
    github: &impl GitHub,
    store: &Store,
    now: Timestamp,
    urgent: bool,
) -> Result<bool> {
    let mut result = Ok(());
    if !urgent && store.needs_catalog(now).await? {
        match github.repositories().await {
            Ok(repos) => {
                store
                    .update_catalog(&repos.active, &repos.archived, &repos.nonpublic, now)
                    .await?
            }
            // Keep working from the last complete listing while it's still fresh.
            Err(error) => result = Err(error),
        }
    }
    let scans = store.due_feeds(now, urgent).await?;
    let mut budget = Budget {
        spare: !urgent && result.is_ok() && (1..=2).contains(&scans.len()),
        exhausted: false,
    };
    let count = scans.len();
    for scan in scans {
        if let Err(error) = update(github, store, &scan, &mut budget).await {
            store.retry_feed(&scan).await?;
            result = Err(error);
            budget.spare = false;
        }
        if budget.exhausted {
            return result.map(|()| false);
        }
    }
    if urgent {
        result?;
        return store.has_due_wake(now).await;
    }
    if result.is_ok()
        && (count == 0 || budget.spare)
        && let Some(job) = store.missing_pull(now).await?
    {
        repair(github, store, job, &mut budget).await?;
        return Ok(false);
    }
    if budget.spare {
        for scan in store.spare_feed(now).await? {
            if let Err(error) = update(github, store, &scan, &mut budget).await {
                store.retry_feed(&scan).await?;
                return Err(error);
            }
            if !budget.spare || budget.exhausted {
                break;
            }
        }
    }
    result.map(|()| false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use guichet_github::Response;
    use guichet_store::ready;
    use std::cell::Cell;

    const REPO: &str = "example/widget";
    struct App {
        count: Cell<usize>,
        private: Cell<bool>,
        discussions_off: Cell<bool>,
        timeout: Cell<bool>,
        listing_down: Cell<bool>,
        calls: Cell<usize>,
    }
    impl GitHub for App {
        async fn repositories(&self) -> Result<guichet_github::Repositories> {
            if self.listing_down.get() {
                bail!("listing failed")
            }
            Ok(guichet_github::Repositories {
                active: vec![(REPO.to_owned(), 1)],
                archived: vec![],
                nonpublic: vec![],
            })
        }
        async fn get(&self, _: &str, _: Option<&str>) -> Result<Response> {
            panic!("only GraphQL")
        }
        async fn query(&self, body: &str) -> Result<Response> {
            if self.timeout.get() {
                bail!("request timed out")
            }
            self.calls.set(self.calls.get() + 1);
            let request: Value = serde_json::from_str(body)?;
            let query = request["query"].as_str().unwrap();
            assert!(query.starts_with("query("));
            assert_eq!(request["variables"]["owner"], "example");
            let second = request["variables"]["after"] == "next";
            let issues = query.contains("page:issues(");
            if self.discussions_off.get() && query.contains("page:discussions(") {
                return Ok(Response::new(
                    200,
                    &[],
                    json!({"data":{"repository":null},"errors":[{"type":"NOT_FOUND"}]}).to_string(),
                ));
            }
            let count = if issues { self.count.get() } else { 1 };
            let nodes = (1..=count)
                .rev()
                .map(|n| {
                    json!({
                        "number":if issues {n}else{500},"updatedAt":"2026-01-01T00:00:00Z",
                        "title":"one\nline","comments":{"totalCount":0},"closed":!issues,
                    })
                })
                .collect::<Vec<_>>();
            let (first, last) = nodes.split_at(count.min(100));
            let repository = json!({
                "enabled":issues || !self.discussions_off.get(),"isPrivate":self.private.get(),"nameWithOwner":"Example/Widget",
                "page":{"totalCount":count,"nodes":if second {last}else{first},
                        "pageInfo":{"hasNextPage":!second && !last.is_empty(),"endCursor":"next"}},
                "latest":{"nodes":first}
            });
            Ok(Response::new(
                200,
                &[],
                json!({"data":{"repository":repository}}).to_string(),
            ))
        }
    }

    struct Down;
    impl GitHub for Down {
        async fn get(&self, _: &str, _: Option<&str>) -> Result<Response> {
            panic!("only GraphQL")
        }
        async fn query(&self, _: &str) -> Result<Response> {
            bail!("request timed out")
        }
    }

    struct Metered {
        calls: Cell<usize>,
        remaining: &'static [i64],
    }

    impl GitHub for Metered {
        async fn get(&self, _: &str, _: Option<&str>) -> Result<Response> {
            panic!("only GraphQL")
        }

        async fn query(&self, body: &str) -> Result<Response> {
            let call = self.calls.get();
            self.calls.set(call + 1);
            let request: Value = serde_json::from_str(body)?;
            let repo = request["variables"]["name"].as_str().unwrap();
            let headers = self.remaining.get(call).map(|left| {
                [
                    ("x-ratelimit-limit", "5000".into()),
                    ("x-ratelimit-remaining", left.to_string()),
                ]
            });
            Ok(Response::new(
                200,
                headers.as_ref().map_or(&[], |h| &h[..]),
                json!({"data":{"repository":{
                    "enabled":false,"isPrivate":false,"nameWithOwner":format!("example/{repo}")
                }}})
                .to_string(),
            ))
        }
    }

    #[test]
    fn only_idle_cron_with_headroom_starts_a_second_repository() {
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let minute = jiff::SignedDuration::from_mins(1);
        let tick = |remaining, expected| {
            let store = Store::in_memory().unwrap();
            let repos = [("example/a".into(), 1), ("example/b".into(), 2)];
            ready(store.catalog(&repos, now)).unwrap();
            let app = Metered {
                calls: Cell::new(0),
                remaining,
            };
            ready(sync(&app, &store, now + minute)).unwrap();
            assert_eq!(app.calls.get(), expected);
            // A partial second pair resumes without repeating the first page.
            ready(sync(&app, &store, now + minute * 2)).unwrap();
            assert_eq!(app.calls.get(), 4);
            assert_eq!(
                ready(store.feed(&FeedRequest::default(), now + minute * 2))
                    .unwrap()
                    .coverage
                    .unwrap()
                    .included,
                2
            );
        };
        tick(&[4000; 4], 4);
        tick(&[], 2);
        tick(&[4000, 3940], 2);
        tick(&[4000, 4000, 100], 3);
        tick(&[0], 1);
    }

    #[test]
    fn a_throttled_page_ends_the_batch_without_retrying_settings() {
        struct Throttled(Cell<usize>);
        impl GitHub for Throttled {
            async fn get(&self, _: &str, _: Option<&str>) -> Result<Response> {
                panic!("only GraphQL")
            }
            async fn query(&self, _: &str) -> Result<Response> {
                self.0.set(self.0.get() + 1);
                Ok(Response::new(
                    200,
                    &[],
                    r#"{"data":{"repository":null},"errors":[{"type":"RATE_LIMITED"}]}"#.into(),
                ))
            }
        }
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let store = Store::in_memory().unwrap();
        ready(store.catalog(&[(REPO.into(), 1)], now)).unwrap();
        let app = Throttled(Cell::new(0));
        assert!(ready(sync(&app, &store, now + jiff::SignedDuration::from_mins(1))).is_err());
        assert_eq!(app.0.get(), 1);
    }

    #[test]
    fn queued_work_never_borrows_the_spare_slots() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let minute = jiff::SignedDuration::from_mins(1);
        let repos = [("example/a".into(), 1), ("example/b".into(), 2)];
        ready(store.catalog(&repos, now)).unwrap();
        let app = Metered {
            calls: Cell::new(0),
            remaining: &[4000; 4],
        };
        ready(store.feed(
            &FeedRequest {
                repo: Some("example/a".into()),
                ..Default::default()
            },
            now,
        ))
        .unwrap();
        ready(drain(&app, &store, now + minute, true)).unwrap();
        assert_eq!(app.calls.get(), 2);
    }

    #[test]
    fn a_delivery_during_a_scan_is_repeated_until_the_list_is_free() {
        struct Busy<'a> {
            store: &'a Store,
            at: Timestamp,
        }
        impl GitHub for Busy<'_> {
            async fn get(&self, _: &str, _: Option<&str>) -> Result<Response> {
                panic!("only GraphQL")
            }
            // The edit and its delivery come while GitHub's answer is on its way.
            async fn query(&self, body: &str) -> Result<Response> {
                let app = Metered {
                    calls: Cell::new(0),
                    remaining: &[],
                };
                if body.contains("page:issues(") {
                    let event = r#"{"repository":{"id":1,"full_name":"example/widget","private":false},"issue":{"number":1}}"#;
                    let second = jiff::SignedDuration::from_secs(1);
                    assert!(
                        crate::event::take(self.store, "issues", event, self.at + second).await?
                    );
                    assert!(drain(&app, self.store, self.at + second * 12, true).await?);
                    assert_eq!(app.calls.get(), 0);
                }
                app.query(body).await
            }
        }
        // The same holds while a list that failed before is retried.
        for failed in [false, true] {
            let store = Store::in_memory().unwrap();
            let now = Timestamp::from_second(1_800_000_000).unwrap();
            ready(store.catalog(&[(REPO.into(), 1)], now)).unwrap();
            let mut at = now + jiff::SignedDuration::from_mins(1);
            if failed {
                assert!(ready(sync(&Down, &store, at)).is_err());
                assert_eq!(ready(store.feed_status(at, true)).unwrap().failed, 1);
                at += jiff::SignedDuration::from_mins(1);
            }
            ready(sync(&Busy { store: &store, at }, &store, at)).unwrap();
            let pending = |now| ready(store.feed_status(now, true)).unwrap().pending;
            let later = at + jiff::SignedDuration::from_secs(23);
            assert_eq!(pending(later), 1);
            let app = Metered {
                calls: Cell::new(0),
                remaining: &[],
            };
            // Only the edited list is read again, and then nothing is left.
            assert!(!ready(drain(&app, &store, later, true)).unwrap());
            assert_eq!(app.calls.get(), 1);
            assert_eq!(pending(later), 0);
        }
    }

    #[test]
    fn repeats_end_when_the_list_cannot_be_read() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let second = jiff::SignedDuration::from_secs(1);
        ready(store.catalog(&[(REPO.into(), 1)], now)).unwrap();
        let event = r#"{"repository":{"id":1,"full_name":"example/widget","private":false},"issue":{"number":1}}"#;
        ready(crate::event::take(&store, "issues", event, now)).unwrap();
        let app = App {
            count: Cell::new(1),
            private: Cell::new(true),
            discussions_off: Cell::new(false),
            timeout: Cell::new(false),
            listing_down: Cell::new(false),
            calls: Cell::new(0),
        };
        // Another run found it private. A delivery can't tell that from a retry.
        ready(sync(&app, &store, now + second * 11)).unwrap();
        let calls = app.calls.get();
        let deliver = |after| ready(drain(&app, &store, now + second * after, true)).unwrap();
        assert!(deliver(12));
        assert!(deliver(50));
        assert_eq!(app.calls.get(), calls);
        // It tries once itself, and then leaves the rest to the scheduled runs.
        assert!(!deliver(61));
        assert!(app.calls.get() > calls);
    }

    #[test]
    fn failed_lists_that_one_delivery_cannot_take_are_repeated() {
        let store = Store::in_memory().unwrap();
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let second = jiff::SignedDuration::from_secs(1);
        let repos = ["a", "b", "c"].map(|name| format!("example/{name}"));
        let list = [1, 2, 3].map(|id| (repos[id as usize - 1].clone(), id));
        ready(store.catalog(&list, now)).unwrap();
        for (repo, id) in &list {
            let event = json!({"repository":{"id":id,"full_name":repo,"private":false},"issue":{"number":1}});
            ready(crate::event::take(
                &store,
                "issues",
                &event.to_string(),
                now,
            ))
            .unwrap();
        }
        // Six lists, and a run takes four.
        for after in [11, 12] {
            assert!(ready(drain(&Down, &store, now + second * after, true)).is_err());
        }
        let app = Metered {
            calls: Cell::new(0),
            remaining: &[],
        };
        assert!(ready(drain(&app, &store, now + second * 80, true)).unwrap());
        assert_eq!(app.calls.get(), 4);
        assert!(!ready(drain(&app, &store, now + second * 81, true)).unwrap());
        assert_eq!(app.calls.get(), 6);
    }

    #[test]
    fn backfill_refresh_and_retire() {
        let store = Store::in_memory().unwrap();
        let app = App {
            count: Cell::new(101),
            private: Cell::new(false),
            discussions_off: Cell::new(false),
            timeout: Cell::new(false),
            listing_down: Cell::new(false),
            calls: Cell::new(0),
        };
        let at = |minute: i64| Timestamp::from_second(1_800_000_000 + 60 * minute).unwrap();
        let run = |minute| ready(sync(&app, &store, at(minute))).unwrap();
        let get = |minute, open, after| {
            ready(answer(
                &store,
                FeedRequest {
                    repo: Some(REPO.to_uppercase()),
                    open,
                    after,
                    ..Default::default()
                },
                at(minute),
            ))
        };
        run(0);
        assert_eq!(app.calls.get(), 0);
        assert!(get(0, false, None).unwrap().checked.is_none());
        run(0);
        assert!(get(0, false, None).unwrap().scanning);
        app.timeout.set(true);
        assert!(ready(sync(&app, &store, at(1))).is_err());
        assert!(get(1, false, None).is_err());
        app.timeout.set(false);
        run(2);
        let first = get(2, false, None).unwrap();
        assert!(!first.scanning);
        assert_eq!(first.entries.len(), 100);
        assert_eq!(first.entries[0].kind, TopicKind::Discussion.into());
        assert_eq!(first.entries[0].title, "one line");
        let last = get(2, false, first.next).unwrap();
        assert_eq!(last.entries.len(), 2);
        assert_eq!(last.entries[1].number, 1);
        assert!(last.next.is_none());
        assert_eq!(get(2, true, None).unwrap().entries[0].number, 101);
        run(2);
        assert_eq!(app.calls.get(), 3);
        let event = r#"{"repository":{"id":1,"full_name":"Example/Widget","private":false},"issue":{"number":101}}"#;
        ready(crate::event::take(&store, "issues", event, at(2))).unwrap();
        app.count.set(1);
        run(3);
        assert_eq!(app.calls.get(), 4);
        assert_eq!(get(3, true, None).unwrap().entries.len(), 1);
        assert!(get(8, false, None).unwrap().scanning);
        app.discussions_off.set(true);
        run(9);
        let issues = get(9, false, None).unwrap();
        assert_eq!(issues.entries.len(), 1);
        assert_eq!(issues.entries[0].kind, TopicKind::Issue.into());
        app.listing_down.set(true);
        assert!(get(14, false, None).unwrap().scanning);
        assert!(ready(sync(&app, &store, at(15))).is_err());
        assert_eq!(get(15, false, None).unwrap().checked, Some(at(15)));
        assert!(get(20, false, None).unwrap().scanning);
        let calls = app.calls.get();
        assert!(ready(sync(&app, &store, at(21))).is_err());
        assert_eq!(app.calls.get(), calls);
        assert!(get(21, false, None).is_err());
        app.listing_down.set(false);
        app.private.set(true);
        run(22);
        assert!(get(22, false, None).is_err());
        ready(store.catalog(&[], at(23))).unwrap();
        assert!(get(23, false, None).is_err());
    }
}
