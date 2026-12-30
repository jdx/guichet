//! A stand-in for GitHub's API, with one repository.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use jiff::{SignedDuration, Timestamp};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const APP: u64 = 4242;
pub const REPOSITORY: &str = "example/widget";

#[derive(Default)]
pub struct World {
    pub pulls: BTreeMap<u64, Value>,
    pub files: Vec<Value>,
    /// The files of these pull requests, instead of `files`.
    pub files_of: BTreeMap<u64, Vec<Value>>,
    pub check_runs: Vec<Value>,
    /// Runs of workflows. `None` answers with an error.
    pub workflow_runs: Option<Vec<Value>>,
    /// What the newest commit of each pull request was made on top of, if that
    /// isn't what it goes into.
    pub parents: BTreeMap<u64, String>,
    pub reviews: Vec<Value>,
    /// Everything that was sent with `POST`, except for tokens.
    pub posts: Vec<(String, Value)>,
    /// What each token was limited to.
    pub tokens: Vec<Value>,
    /// Answer everything with this status.
    pub broken: Option<u16>,
    /// Don't answer what CI says.
    pub broken_checks: bool,
    /// Answer only new check runs with this status, after taking them.
    pub broken_marks: Option<u16>,
    /// Refuse check runs for this commit.
    pub refused_mark: Option<String>,
    /// Take approvals at once, but answer them late.
    pub slow_approvals: bool,
    /// Take check runs at once, but don't answer them while this is set.
    pub hold_marks: bool,
    /// Check runs that are being answered now, and the most there ever were.
    pub marking: usize,
    pub most_marking: usize,
    /// Don't answer GraphQL while there is an approval.
    pub hold_queries: bool,
    /// Whether an approval was still there after a long time of that.
    pub held_too_long: bool,
    /// Seconds that GitHub's clock is ahead.
    pub ahead: i64,
    /// Don't answer which files this one changes.
    pub broken_files: Option<u64>,
    /// Listing files takes ten seconds.
    pub slow_files: bool,
    /// Don't answer which files there are while this is set.
    pub hold_files: bool,
    /// Whether someone asked for them meanwhile.
    pub holding_files: bool,
    /// Don't say what time it is.
    pub no_date: bool,
    /// Give the pull request this commit once its files were read.
    pub push_after_files: Option<String>,
    /// Give a pull request this commit once the list was read.
    pub push_after_list: Option<(u64, String)>,
    /// Point a pull request at this branch once the list was read.
    pub retarget_after_list: Option<(u64, String)>,
    /// Someone changed the commit or the base of this one and changed it back,
    /// while files were read.
    pub change_and_restore: Option<u64>,
    /// What GraphQL says about every pull request, over what `graphql` says by itself.
    /// Its lists are given out in pages.
    pub talk: BTreeMap<&'static str, Value>,
    /// What GraphQL complains about.
    pub query_errors: Vec<Value>,
    /// Give the pull request this commit once GraphQL has answered.
    pub push_after_query: Option<String>,
    /// Change this about the pull request then, in the same second.
    pub change_after_query: Option<(&'static str, Value)>,
    /// The app may not read issues.
    pub no_issues: bool,
    /// How often GraphQL was asked.
    pub queries: usize,
    /// Merge after this many answers of GraphQL about a pull request that is marked.
    pub merges_after: Option<usize>,
    /// Put this into `talk` as soon as a pull request is marked.
    pub after_mark: Option<(&'static str, Value)>,
    /// Give the pull request this commit as soon as it is marked.
    pub push_after_mark: Option<String>,
    /// Don't require review threads to be resolved.
    pub threads_are_free: bool,
}

/// A page of a list, the way GraphQL gives it.
fn list(all: &Value, after: &Value) -> Value {
    let all = all.as_array().cloned().unwrap_or_default();
    let start = after.as_str().map_or(0, |after| after.parse().unwrap());
    let nodes: Vec<_> = all.iter().skip(start).take(100).cloned().collect();
    let end = start + nodes.len();
    json!({
        "pageInfo": { "hasNextPage": end < all.len(), "endCursor": (end > 0).then(|| end.to_string()) },
        "nodes": nodes,
    })
}

fn merge(world: &mut World) {
    for pull in world.pulls.values_mut() {
        pull["state"] = "closed".into();
        pull["merged_at"] = Timestamp::now().to_string().into();
    }
}

fn graphql(world: &mut World, body: &Value) -> Value {
    // It has the same address and method for changes.
    assert!(body["query"].as_str().unwrap().trim().starts_with("query("));
    world.queries += 1;
    let variables = &body["variables"];
    assert_eq!(
        [&variables["owner"], &variables["name"]],
        ["example", "widget"]
    );
    let pull = &world.pulls[&variables["number"].as_u64().unwrap()];
    let talk = |name| world.talk.get(name).cloned().unwrap_or_default();
    let contexts = list(&talk("checks"), &variables["checks"]);
    let mut answer = json!({
        "headRefOid": pull["head"]["sha"],
        "baseRefName": pull["base"]["ref"],
        "updatedAt": pull["updated_at"],
        "isDraft": pull["draft"],
        "state": if pull["merged_at"].is_null() { "OPEN" } else { "MERGED" },
        "mergeable": "MERGEABLE",
        "body": "",
        "autoMergeRequest": { "enabledAt": "2026-01-01T00:00:00Z" },
        "closingIssuesReferences": { "totalCount": 0, "nodes": [] },
        "commits": { "nodes": [{ "commit": {
            "oid": pull["head"]["sha"],
            "statusCheckRollup": { "contexts": contexts },
        } }] },
        "comments": list(&talk("comments"), &variables["comments"]),
        "reviews": list(&talk("reviews"), &variables["reviews"]),
        "reviewThreads": list(&talk("threads"), &variables["threads"]),
    });
    for name in [
        "body",
        "mergeable",
        "autoMergeRequest",
        "closingIssuesReferences",
    ] {
        if let Some(value) = world.talk.get(name) {
            answer[name] = value.clone();
        }
    }
    if let Some(new) = world.push_after_query.take() {
        for pull in world.pulls.values_mut() {
            pull["head"]["sha"] = new.clone().into();
        }
    }
    if let Some((name, value)) = world.change_after_query.take() {
        for pull in world.pulls.values_mut() {
            pull[name] = value.clone();
        }
    }
    // Only with a mark that still counts.
    let marked = (world.check_runs.last()).is_some_and(|run| run["conclusion"] == "success");
    if marked && let Some(left) = world.merges_after {
        world.merges_after = Some(left.saturating_sub(1));
        if left == 0 {
            merge(world);
        }
    }
    let mut reply = json!({ "data": { "repository": { "pullRequest": answer } } });
    if !world.query_errors.is_empty() {
        reply["errors"] = json!(world.query_errors);
    }
    reply
}

#[derive(Clone, Default)]
pub struct FakeGitHub(Arc<Mutex<World>>);

pub fn commit(digit: char) -> String {
    digit.to_string().repeat(40)
}

impl FakeGitHub {
    pub fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap()
    }

    /// Open a pull request, or give it another commit.
    pub fn push(&self, number: u64, commit: &str) {
        let pull = json!({
            "number": number,
            "title": format!("fix: change {number}"),
            "state": "open",
            "draft": false,
            "merged_at": null,
            "updated_at": "2026-01-01T00:00:00Z",
            "user": { "login": "octo-agent" },
            "head": {
                "ref": format!("fix-{number}"),
                "sha": commit,
                "repo": { "full_name": REPOSITORY, "default_branch": "main" },
            },
            "base": {
                "ref": "main",
                "sha": "f".repeat(40),
                "repo": { "full_name": REPOSITORY, "default_branch": "main" },
            },
            "auto_merge": null,
            "additions": 3,
            "deletions": 1,
            "changed_files": 1,
            "commits": 1,
        });
        self.world().pulls.insert(number, pull);
    }

    /// Say which files a pull request changes.
    pub fn files(&self, number: u64, names: &[&str]) {
        let file = |name: &&str| json!({ "filename": name, "status": "modified", "additions": 2, "deletions": 1 });
        (self.world().files_of).insert(number, names.iter().map(file).collect());
        self.change(number, |pull| pull["changed_files"] = names.len().into());
    }

    /// Put pull requests on top of each other, the lowest one first.
    pub fn stack(&self, numbers: &[u64]) {
        for (i, number) in numbers.iter().enumerate() {
            let below = i
                .checked_sub(1)
                .map(|i| self.world().pulls[&numbers[i]].clone());
            self.change(*number, |pull| {
                pull["stack"] = json!({
                    "number": numbers[0] + 1000,
                    "position": i + 1,
                    "size": numbers.len(),
                    "base": { "ref": "main", "sha": "f".repeat(40) },
                });
                if let Some(below) = &below {
                    pull["base"]["ref"] = below["head"]["ref"].clone();
                    pull["base"]["sha"] = below["head"]["sha"].clone();
                }
            });
        }
    }

    pub fn change(&self, number: u64, change: impl Fn(&mut Value)) {
        change(self.world().pulls.get_mut(&number).unwrap());
    }

    pub fn marks(&self) -> Vec<Value> {
        self.world().posts.iter().map(|(_, b)| b.clone()).collect()
    }

    pub fn router(&self) -> Router {
        Router::new().fallback(answer).with_state(self.clone())
    }
}

/// Check the app's proof the way GitHub does.
fn require_app_login(token: &str) {
    let (signed, signature) = token.rsplit_once('.').unwrap();
    let decode = |text: &str| BASE64_URL_SAFE_NO_PAD.decode(text).unwrap();
    let key = crate::github::read_key(&super::test_key()).unwrap();
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key.public().as_ref())
        .verify(signed.as_bytes(), &decode(signature))
        .unwrap();
    let (header, claims) = signed.split_once('.').unwrap();
    let header: Value = serde_json::from_slice(&decode(header)).unwrap();
    assert_eq!(header, json!({ "alg": "RS256", "typ": "JWT" }));
    let claims: Value = serde_json::from_slice(&decode(claims)).unwrap();
    let time = |name: &str| claims[name].as_i64().unwrap();
    assert_eq!(claims["iss"], APP.to_string());
    assert!(time("exp") - time("iat") <= 600);
}

async fn answer(State(github): State<FakeGitHub>, request: Request) -> Response {
    let method = request.method().to_string();
    let query = request.uri().query().unwrap_or_default().to_string();
    let page: usize = (query.rsplit_once("&page=")).map_or(1, |(_, page)| page.parse().unwrap());
    let path = request.uri().path().to_string();
    let login = request.headers()["authorization"]
        .to_str()
        .unwrap()
        .to_string();
    let body = axum::body::to_bytes(request.into_body(), 1 << 20)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    let newest_first = query.contains("&direction=desc");
    let respond = move || respond(&github, &method, &path, (page, newest_first), &login, body);
    tokio::task::spawn_blocking(respond).await.unwrap()
}

/// Wait while `held` is set. Not forever, or a test that fails before it lets go would
/// never end. Then it is cleared, so that a test can tell.
fn hold(github: &FakeGitHub, held: fn(&mut World) -> &mut bool) {
    let until = Instant::now() + Duration::from_secs(15);
    while *held(&mut github.world()) {
        if Instant::now() >= until {
            *held(&mut github.world()) = false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn respond(
    github: &FakeGitHub,
    method: &str,
    path: &str,
    (page, newest_first): (usize, bool),
    login: &str,
    body: Value,
) -> Response {
    let mut world = github.world();
    if let Some(status) = world.broken {
        return (StatusCode::from_u16(status).unwrap(), "down").into_response();
    }
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let as_app = login.starts_with("Bearer ey");
    if as_app {
        require_app_login(login.trim_start_matches("Bearer "));
    }
    let mut marking = false;
    let found = match (method, parts.as_slice()) {
        ("GET", ["repos", "example", "widget", "installation"]) => {
            assert!(as_app);
            json!({ "id": 7, "permissions": {} })
        }
        ("POST", ["app", "installations", "7", "access_tokens"]) => {
            assert!(as_app);
            let issues = body["permissions"].get("issues").is_some();
            if issues && world.no_issues {
                let e = json!({ "message": "The permissions requested are not granted" });
                return (StatusCode::UNPROCESSABLE_ENTITY, Json(e)).into_response();
            }
            world.tokens.push(body.clone());
            let kind = match issues {
                true => "issues",
                false => body["permissions"]["checks"].as_str().unwrap(),
            };
            json!({ "token": format!("token-{kind}"), "expires_at": "2100-01-01T00:00:00Z" })
        }
        ("GET", ["repos", "example", "widget", "pulls"]) => {
            let mut open: Vec<_> = (world.pulls.values())
                .filter(|p| p["state"] == "open")
                .cloned()
                .collect();
            if newest_first {
                open.reverse();
            }
            if let Some((number, new)) = world.push_after_list.take() {
                world.pulls.get_mut(&number).unwrap()["head"]["sha"] = new.into();
            }
            if let Some((number, branch)) = world.retarget_after_list.take() {
                world.pulls.get_mut(&number).unwrap()["base"]["ref"] = branch.into();
            }
            json!(open)
        }
        ("GET", ["repos", "example", "widget", "pulls", number]) => {
            match world.pulls.get(&number.parse().unwrap()) {
                Some(pull) => pull.clone(),
                None => {
                    let body = Json(json!({ "message": "Not Found" }));
                    return (StatusCode::NOT_FOUND, body).into_response();
                }
            }
        }
        ("POST", ["graphql"]) => {
            assert_eq!(login, "Bearer token-issues");
            graphql(&mut world, &body)
        }
        ("GET", ["repos", "example", "widget", "rules", "branches", "main"]) => json!([
            { "type": "deletion" },
            { "type": "pull_request", "parameters": {
                "required_review_thread_resolution": !world.threads_are_free,
            } },
        ]),
        ("GET", ["repos", "example", "widget", "stacks", number]) => {
            let mut pulls: Vec<_> = (world.pulls.values())
                .filter(|p| p["stack"]["number"].as_u64() == number.parse().ok())
                .collect();
            pulls.sort_by_key(|p| p["stack"]["position"].as_u64());
            json!({ "pull_requests": pulls })
        }
        ("GET", ["repos", "example", "widget", "pulls", number, "commits"]) => {
            let number = number.parse().unwrap();
            let pull = &world.pulls[&number];
            let parent = match world.parents.get(&number) {
                Some(parent) => json!(parent),
                None => pull["base"]["sha"].clone(),
            };
            // Two commits, so that the lower one isn't in the first entry's parents.
            let middle = format!("{number:040}");
            json!([
                { "sha": middle, "parents": [{ "sha": parent }] },
                { "sha": pull["head"]["sha"], "parents": [{ "sha": middle }] },
            ])
        }
        ("GET", ["repos", "example", "widget", "pulls", number, "files"]) => {
            let number = number.parse().unwrap();
            if world.broken_files == Some(number) {
                return (StatusCode::BAD_GATEWAY, "down").into_response();
            }
            let sha = world.pulls[&number]["head"]["sha"].clone();
            let own = world.files_of.get(&number);
            let mut files = own.unwrap_or(&world.files).clone();
            if files.is_empty() {
                let patch = "@@ -1 +1 @@\n-one\n+two";
                files.push(
                    json!({ "filename": "src/lib.rs", "status": "modified", "patch": patch }),
                );
            }
            for file in &mut files {
                if file.get("sha").is_none() {
                    file["sha"] = "d".repeat(40).into();
                }
                if file.get("contents_url").is_none() {
                    let url = format!("https://api.github.com/x?ref={}", sha.as_str().unwrap());
                    file["contents_url"] = url.into();
                }
            }
            if let Some(new) = world.push_after_files.take() {
                world.pulls.get_mut(&number).unwrap()["head"]["sha"] = new.into();
            }
            if world.slow_files {
                world.ahead += 10;
            }
            if let Some(changed) = world.change_and_restore {
                world.pulls.get_mut(&changed).unwrap()["updated_at"] =
                    "2026-01-01T00:00:01Z".into();
            }
            json!(
                files
                    .iter()
                    .skip((page - 1) * 100)
                    .take(100)
                    .collect::<Vec<_>>()
            )
        }
        ("GET", ["repos", "example", "widget", "pulls", _, "reviews"]) => json!(world.reviews),
        ("GET", ["repos", "example", "widget", "commits", sha, "check-runs"]) => {
            if world.broken_checks {
                return (StatusCode::BAD_GATEWAY, "down").into_response();
            }
            let runs: Vec<_> = world
                .check_runs
                .iter()
                .filter(|r| r["head_sha"] == *sha)
                .collect();
            json!({ "total_count": runs.len(), "check_runs": runs })
        }
        ("GET", ["repos", "example", "widget", "actions", "runs"]) => match &world.workflow_runs {
            Some(runs) => json!({ "total_count": runs.len(), "workflow_runs": runs }),
            None => return (StatusCode::FORBIDDEN, "no").into_response(),
        },
        ("GET", ["repos", "example", "widget", "commits", _, "status"]) => {
            json!({ "state": "pending", "total_count": 0 })
        }
        ("POST", ["repos", "example", "widget", "check-runs"]) => {
            assert_eq!(login, "Bearer token-write");
            if world.refused_mark.as_deref() == body["head_sha"].as_str() {
                return (StatusCode::UNPROCESSABLE_ENTITY, "no").into_response();
            }
            let id = 1000 + world.posts.len() as u64;
            let mut run = body.clone();
            run["id"] = id.into();
            run["app"] = json!({ "id": APP });
            world.posts.push((path.to_string(), body));
            world.check_runs.push(run.clone());
            if let Some(status) = world.broken_marks {
                return (StatusCode::from_u16(status).unwrap(), "late").into_response();
            }
            if run["conclusion"] == "success"
                && let Some((name, value)) = world.after_mark.take()
            {
                world.talk.insert(name, value);
            }
            if let Some(new) = world.push_after_mark.take() {
                for pull in world.pulls.values_mut() {
                    pull["head"]["sha"] = new.clone().into();
                }
            }
            marking = true;
            world.marking += 1;
            world.most_marking = world.most_marking.max(world.marking);
            run
        }
        _ => panic!("the program must not send {method} {path}"),
    };
    if method == "GET" && !as_app {
        assert_eq!(login, "Bearer token-read");
    }
    let late = world.slow_approvals && method == "POST" && found["conclusion"] == "success";
    let date = if world.no_date {
        "unknown".to_string()
    } else {
        let now = Timestamp::now() + SignedDuration::from_secs(world.ahead);
        now.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string()
    };
    let hold_query = world.hold_queries && parts.last() == Some(&"graphql");
    drop(world);
    if hold_query {
        let until = Instant::now() + Duration::from_secs(15);
        let approved = |world: &World| {
            (world.check_runs.last()).is_some_and(|run| run["conclusion"] == "success")
        };
        while approved(&github.world()) {
            if Instant::now() >= until {
                github.world().held_too_long = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    if late {
        std::thread::sleep(Duration::from_millis(50));
    }
    if parts.last() == Some(&"files") {
        hold(github, |world| {
            world.holding_files = true;
            &mut world.hold_files
        });
    }
    if marking {
        hold(github, |world| &mut world.hold_marks);
        github.world().marking -= 1;
    }
    ([("date", date)], Json(found)).into_response()
}
