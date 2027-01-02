//! Independent of notifications, installation membership and webhook history.
use guichet_core::{Link, visible_line};
use guichet_github::GitHub;
use guichet_store::Store;
use jdx_err::{OptionExt, Result, bail};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const QUERY: &str = "query($q:String!,$after:String){
 search(query:$q,type:ISSUE,first:100,after:$after){
 issueCount pageInfo{hasNextPage endCursor}
 nodes{__typename
 ... on Issue{number title updatedAt state stateReason
 closedByPullRequestsReferences(first:5,includeClosedPrs:true){
 pageInfo{hasNextPage} nodes{number state mergedAt repository{nameWithOwner visibility isArchived}}}
 author{login} repository{nameWithOwner visibility isArchived}
 labels(first:20){nodes{name}}}
 ... on PullRequest{number title createdAt updatedAt isDraft author{login} repository{nameWithOwner visibility isArchived}
 labels(first:20){nodes{name}} closingIssuesReferences(first:10){nodes{number repository{nameWithOwner visibility isArchived}}}}
 }}}";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    name_with_owner: String,
    visibility: String,
    is_archived: bool,
}
#[derive(Deserialize)]
struct Reference {
    repository: Option<Repository>,
    number: u64,
}
impl Reference {
    fn key(&self, owner: &str) -> Option<String> {
        let repository = self.repository.as_ref()?;
        let repo = repository.name_with_owner.to_ascii_lowercase();
        if repository.visibility != "PUBLIC"
            || repository.is_archived
            || repo.split_once('/')?.0 != owner
        {
            return None;
        }
        let name = format!("{repo}#{}", self.number);
        Link::parse(&name).map(|_| name)
    }
}
#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Closers {
    page_info: PageInfo,
    nodes: Vec<Option<Closer>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Closer {
    #[serde(flatten)]
    reference: Reference,
    state: String,
    merged_at: Option<Timestamp>,
}

#[derive(Deserialize)]
struct Label {
    name: String,
}
#[derive(Deserialize)]
struct Author {
    login: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    #[serde(flatten)]
    reference: Reference,
    #[serde(rename = "__typename")]
    kind: String,
    title: String,
    state: Option<String>,
    state_reason: Option<String>,
    closed_by_pull_requests_references: Option<Closers>,
    /// Only asked for pull requests.
    created_at: Option<Timestamp>,
    updated_at: Timestamp,
    is_draft: Option<bool>,
    author: Option<Author>,
    labels: Nodes<Label>,
    closing_issues_references: Option<Nodes<Option<Reference>>>,
}

impl Item {
    // Only keep one verified closing link. A partial list could hide an open
    // replacement. Later issue activity could be a deliberate reopen.
    fn merged_fix(&self, owner: &str) -> Option<Value> {
        if self.kind != "Issue" || self.state.as_deref()? != "OPEN" || self.state_reason.is_some() {
            return None;
        }
        let links = self.closed_by_pull_requests_references.as_ref()?;
        if links.page_info.has_next_page {
            return None;
        }
        let mut latest = None;
        for node in &links.nodes {
            let pr = node.as_ref()?;
            match pr.state.as_str() {
                "CLOSED" => continue,
                "MERGED" => {
                    let candidate = (pr.merged_at?, pr.reference.key(owner)?);
                    latest = latest.max(Some(candidate));
                }
                _ => return None,
            }
        }
        let (merged, name) = latest?;
        (self.updated_at < merged).then(|| json!({"name":name, "merged_at":merged}))
    }
}

async fn search(
    github: &impl GitHub,
    owner: &str,
    kind: &str,
    typename: &str,
) -> Result<(BTreeMap<String, Value>, bool)> {
    let mut rows = BTreeMap::new();

    let q = format!("user:{owner} is:public archived:false is:open is:{kind} sort:created-asc");
    let mut after = None::<String>;
    let mut expected = None;

    for page in 0..10 {
        let body = json!({"query":QUERY,"variables":{"q":q,"after":after}});
        let response = github.query(&body.to_string()).await?;
        if response.status != 200
            || response
                .number("x-ratelimit-remaining")
                .is_some_and(|n| n < 500)
        {
            bail!("inventory unavailable")
        }
        let result: Value = serde_json::from_str(&response.body)?;
        let search = &result["data"]["search"];
        let total = search["issueCount"].as_u64().wrap_err("missing count")?;
        if !result["errors"].is_null()
            || total > 1000
            || expected.replace(total).is_some_and(|old| old != total)
        {
            bail!("incomplete search")
        }
        let items: Vec<Item> = serde_json::from_value(search["nodes"].clone())?;
        for item in items {
            let name = item
                .reference
                .key(owner)
                .wrap_err("unexpected repository")?;
            if item.kind != typename || rows.contains_key(&name) {
                bail!("unexpected search result")
            }
            let fix = item.merged_fix(owner);
            let linked: Vec<_> = item
                .closing_issues_references
                .into_iter()
                .flat_map(|l| l.nodes)
                .filter_map(|r| r?.key(owner))
                .collect();
            let reminder = item
                .labels
                .nodes
                .into_iter()
                .filter_map(|l| {
                    l.name
                        .strip_prefix("defer:")?
                        .parse::<jiff::civil::Date>()
                        .ok()
                })
                .min()
                .map(|d| d.to_string());
            let mut row = json!({
                "title": visible_line(&item.title),
                "created": item.created_at,
                "updated": item.updated_at,
                "author": item.author.map(|a| a.login),
                "draft": item.is_draft.unwrap_or(false),
                "kind": kind,
                "linked": linked,
                "reminder": reminder
            });
            if let Some(fix) = fix {
                row["merged_fix"] = fix;
            }
            rows.insert(name, row);
        }
        let info = &search["pageInfo"];
        if info["hasNextPage"] == false {
            if rows.len() as u64 != total {
                bail!("search count changed")
            }
            break;
        }
        if page == 9 || info["hasNextPage"] != true {
            bail!("search truncated")
        }
        after = Some(
            info["endCursor"]
                .as_str()
                .wrap_err("missing cursor")?
                .to_owned(),
        );
    }
    Ok((rows, after.is_some()))
}

async fn scan(github: &impl GitHub, owner: &str) -> Result<String> {
    let mut rows = BTreeMap::new();
    for (kind, typename) in [("issue", "Issue"), ("pr", "PullRequest")] {
        let (mut found, paged) = search(github, owner, kind, typename).await?;
        // An opening can offset a closing while paging, preserving the count.
        if paged {
            let (again, _) = search(github, owner, kind, typename).await?;
            if found.keys().ne(again.keys()) {
                bail!("inventory moved during paging")
            }
            found = again;
        }
        for (name, item) in found {
            if rows.insert(name, item).is_some() {
                bail!("duplicate inventory key")
            }
        }
    }
    let snapshot = serde_json::to_string(&rows)?;
    if snapshot.len() > 1_800_000 {
        bail!("inventory too large")
    }
    Ok(snapshot)
}

pub async fn refresh(github: &impl GitHub, store: &Store, now: Timestamp) -> Result<()> {
    if let Some((owner, turn)) = store.begin_inventory(now).await? {
        let snapshot = scan(github, &owner).await.ok();
        let issues = crate::look::private_inventory(github, &owner, turn).await;
        store
            .finish_inventory(&owner, now, snapshot.as_deref(), issues.as_deref())
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use guichet_github::Response;
    use guichet_store::ready;
    use jiff::SignedDuration;
    use std::cell::Cell;

    #[derive(Default)]
    struct App {
        calls: Cell<usize>,
        private: Cell<bool>,
        short: Cell<bool>,
        turns: Cell<u32>,
        moved: Cell<bool>,
    }
    impl GitHub for App {
        async fn private_issues(&self, _: &str, turn: u32) -> Result<String> {
            assert_eq!(turn, self.turns.get());
            self.turns.set(turn + 1);
            if self.short.get() || self.private.get() {
                bail!("access lost")
            }
            Ok(
                json!({"all":true,"checked":1,"failed":0,"title":"must disappear",
                "rows":[["example/hidden#2","2027-01-01T00:00:00Z"]]})
                .to_string(),
            )
        }
        async fn get(&self, _: &str, _: Option<&str>) -> Result<Response> {
            panic!("GraphQL only")
        }
        async fn query(&self, body: &str) -> Result<Response> {
            self.calls.set(self.calls.get() + 1);
            let request: Value = serde_json::from_str(body)?;
            let vars = &request["variables"];
            let q = vars["q"].as_str().unwrap();
            assert!(q.starts_with("user:example is:public archived:false is:open"));
            let pr = q.contains("is:pr");
            let second = vars["after"] == "next";
            let repo = json!({"visibility":if self.private.get(){"PRIVATE"}else{"PUBLIC"},"isArchived":false,"nameWithOwner":"Example/Widget"});
            let mut item = json!({
                "__typename":if pr{"PullRequest"}else{"Issue"},
                "repository":repo,"number":if pr{3}else if second{2}else if self.moved.get() && self.calls.get()>2{4}else{1},
                "title":"An update","updatedAt":"2025-01-02T00:00:00Z",
                "author":{"login":if pr{"visitor"}else{"example"}},
                "labels":{"nodes":[{"name":"defer:2027-02-01"}]}
            });
            if pr {
                item["isDraft"] = json!(true);
                item["createdAt"] = json!("2025-01-01T00:00:00Z");
                item["closingIssuesReferences"] = json!({"nodes":[null,{"repository":null,"number":4},{"repository":repo,"number":1}]});
            } else {
                assert!(
                    request["query"]
                        .as_str()
                        .unwrap()
                        .contains("closedByPullRequestsReferences(first:5,includeClosedPrs:true)")
                );
                item["state"] = json!("OPEN");
                item["stateReason"] = Value::Null;
                item["closedByPullRequestsReferences"] = json!({
                    "pageInfo":{"hasNextPage":false},
                    "nodes":[{"repository":repo,"number":9,"state":"MERGED","mergedAt":"2025-01-03T00:00:00Z"}]
                });
            }
            let facts = json!({"data":{"search":{"nodes":[item],"issueCount":if pr{1}else{2},
                "pageInfo":{"hasNextPage":!pr && !second && !self.short.get(),"endCursor":"next"}}}});
            Ok(Response::new(200, &[], facts.to_string()))
        }
    }

    #[test]
    fn only_complete_public_closing_links_before_any_later_activity() {
        let repo =
            json!({"nameWithOwner":"Example/Widget","visibility":"PUBLIC","isArchived":false});
        let pr = json!({"number":8,"repository":repo,"state":"MERGED","mergedAt":"2025-01-02T00:00:00Z"});
        let issue = json!({
            "__typename":"Issue","number":1,"repository":repo,"title":"Lever sticks",
            "state":"OPEN","stateReason":null,"updatedAt":"2025-01-01T00:00:00Z","labels":{"nodes":[]},
            "closedByPullRequestsReferences":{"pageInfo":{"hasNextPage":false},"nodes":[
                {"number":9,"repository":repo,"state":"MERGED","mergedAt":"2025-01-03T00:00:00Z"},pr
            ]}
        });
        let check = |value| {
            serde_json::from_value::<Item>(value)
                .unwrap()
                .merged_fix("example")
        };
        assert_eq!(check(issue.clone()).unwrap()["name"], "example/widget#9");
        for (path, value) in [
            ("/state", json!("CLOSED")),
            ("/stateReason", json!("REOPENED")),
            ("/updatedAt", json!("2025-01-03T00:00:00Z")),
            (
                "/closedByPullRequestsReferences/pageInfo/hasNextPage",
                json!(true),
            ),
            ("/closedByPullRequestsReferences/nodes", json!([])),
            ("/closedByPullRequestsReferences/nodes/1", Value::Null),
            (
                "/closedByPullRequestsReferences/nodes/1/state",
                json!("OPEN"),
            ),
            (
                "/closedByPullRequestsReferences/nodes/1/mergedAt",
                Value::Null,
            ),
            (
                "/closedByPullRequestsReferences/nodes/1/repository/visibility",
                json!("PRIVATE"),
            ),
            (
                "/closedByPullRequestsReferences/nodes/1/repository/nameWithOwner",
                json!("other/widget"),
            ),
        ] {
            let mut changed = issue.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert_eq!(check(changed), None, "{path}");
        }
    }

    #[test]
    fn unchanged_counts_can_hide_a_shift_between_pages() {
        let app = App::default();
        app.moved.set(true);
        assert!(ready(scan(&app, "example")).is_err());
        assert_eq!(app.calls.get(), 4);
    }

    #[test]
    fn open_work_survives_partial_scans_without_notifications() {
        let store = Store::in_memory().unwrap();
        let app = App::default();
        let at = |s| Timestamp::from_second(s).unwrap();
        let collect = |s| {
            ready(refresh(&app, &store, at(s))).unwrap();
            ready(store.page(SignedDuration::ZERO, at(s))).unwrap()["inventory"].clone()
        };
        assert!(collect(0).is_null());
        ready(store.save_me("Example", at(10))).unwrap();
        let first = collect(10);
        assert_eq!(first["private_issues"]["rows"][0][0], "example/hidden#2");
        assert!(!first.to_string().contains("must disappear"));
        let rows = &first["rows"];
        assert_eq!(rows.as_object().unwrap().len(), 3);
        assert_eq!(rows["example/widget#3"]["draft"], true);
        assert_eq!(
            rows["example/widget#3"]["linked"],
            json!(["example/widget#1"])
        );
        assert_eq!(rows["example/widget#3"]["created"], "2025-01-01T00:00:00Z");
        assert!(rows["example/widget#1"]["created"].is_null());
        assert_eq!(
            rows["example/widget#2"]["merged_fix"],
            json!({"name":"example/widget#9","merged_at":"2025-01-03T00:00:00Z"})
        );
        assert_eq!(rows["example/widget#2"]["reminder"], "2027-02-01");
        assert_eq!(collect(200), first);
        assert_eq!(app.calls.get(), 5);
        app.short.set(true);
        let failed = collect(310);
        assert_eq!(failed["failed"], 1);
        assert!(failed["private_issues"].is_null());
        app.private.set(true);
        app.short.set(false);
        assert_eq!(collect(610)["checked"], 10);
        ready(store.save_me("other", at(620))).unwrap();
        assert!(ready(store.page(SignedDuration::ZERO, at(620))).unwrap()["inventory"].is_null());
    }
}
