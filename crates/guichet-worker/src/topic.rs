//! Reading a whole issue or discussion with GraphQL.
//!
//! The rules are those of [`crate::copy`]: every page is read, or the read has failed.

use crate::copy::{Found, Gone, PAGE, POST, Page, PostNode, Reader, complete, part, shared};
use guichet_core::{Link, Post, TopicAnswer, TopicComment, TopicCopy, TopicKind, TopicRequest};
use guichet_github::GitHub;
use guichet_store::Store;
use jdx_err::{Result, bail};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::{Value, json};

/// What both kinds have. The repository is the one that it is in now.
const TOPIC: &str = "id number title locked closedAt updatedAt stateReason \
    repository{isPrivate nameWithOwner}";

/// Its comments: the first page, or the one after `$after`.
fn comments(kind: TopicKind, after: &str) -> String {
    let more = match kind {
        TopicKind::Issue => String::new(),
        TopicKind::Discussion => format!("isAnswer deletedAt {}", replies("")),
    };
    format!("comments(first:100{after}){{{PAGE} nodes{{id isMinimized {POST} {more}}}}}")
}

fn replies(after: &str) -> String {
    format!("replies(first:50{after}){{{PAGE} nodes{{id isMinimized isAnswer deletedAt {POST}}}}}")
}

/// GitHub's name for the type.
fn name(kind: TopicKind) -> &'static str {
    match kind {
        TopicKind::Issue => "Issue",
        TopicKind::Discussion => "Discussion",
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    is_private: bool,
    #[serde(default)]
    name_with_owner: String,
}

/// Every answer says again if everyone can see it.
#[derive(Deserialize)]
struct Place {
    repository: Repository,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TopicNode {
    id: String,
    number: u64,
    title: String,
    /// Only issues have one. Discussions have `closed`.
    state: Option<String>,
    closed: Option<bool>,
    state_reason: Option<String>,
    closed_at: Option<Timestamp>,
    locked: bool,
    updated_at: Timestamp,
    category: Option<Named>,
    poll: Option<Value>,
    labels: Page<Named>,
    comments: Page<CommentNode>,
    #[serde(flatten)]
    post: PostNode,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentNode {
    id: String,
    is_minimized: bool,
    #[serde(default)]
    is_answer: bool,
    deleted_at: Option<Timestamp>,
    /// Only comments in a discussion have some.
    replies: Option<Page<CommentNode>>,
    #[serde(flatten)]
    post: PostNode,
}

impl CommentNode {
    fn comment(self, replies: Vec<TopicComment>) -> TopicComment {
        TopicComment {
            hidden: self.is_minimized,
            answer: self.is_answer,
            deleted: self.deleted_at.is_some(),
            post: self.post.into(),
            replies,
        }
    }
}

impl<G: GitHub, C: Fn() -> Timestamp> Reader<'_, G, C> {
    /// Look for both kinds at once, because they share their numbers.
    async fn topic(&self) -> Result<Found<(TopicKind, Value)>> {
        let query = format!(
            "query($owner:String!,$name:String!,$number:Int!){{\
             repository(owner:$owner,name:$name){{isPrivate \
             issueOrPullRequest(number:$number){{__typename ...on Issue{{{TOPIC} state \
             labels(first:100){{{PAGE} nodes{{name}}}} {POST} {}}}}} \
             discussion(number:$number){{{TOPIC} closed category{{name}} poll{{question}} \
             labels(first:100){{{PAGE} nodes{{name}}}} {POST} {}}}}}}}",
            comments(TopicKind::Issue, ""),
            comments(TopicKind::Discussion, "")
        );
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Both {
            is_private: bool,
            issue_or_pull_request: Option<Value>,
            discussion: Option<Value>,
        }
        let (owner, name) = self.repo.split_once('/').unwrap_or_default();
        let variables = json!({ "owner": owner, "name": name, "number": self.number });
        let reply = self.send(query, variables).await?;
        // At least one of them is always missing.
        let other = |problem: &&crate::copy::Problem| !problem.is_missing("repository");
        if let Some(problem) = reply.errors.iter().find(other) {
            bail!("GitHub answered: {}", problem.message);
        }
        let Some(mut data) = reply.data else {
            bail!("GitHub's answer is empty");
        };
        let both = data.remove("repository").unwrap_or_default();
        let Some(both) = part::<Option<Both>>(&both)? else {
            return Ok(Found::Gone(Gone::Unknown));
        };
        // The app can see more than the public if it is installed there.
        if both.is_private {
            return Ok(Found::Gone(Gone::Private));
        }
        let issue = both.issue_or_pull_request;
        if issue
            .as_ref()
            .is_some_and(|it| it["__typename"] == "PullRequest")
        {
            return Ok(Found::Pull);
        }
        let issue = issue.map(|issue| (TopicKind::Issue, issue));
        let discussion = both.discussion.map(|it| (TopicKind::Discussion, it));
        let Some((kind, topic)) = issue.or(discussion) else {
            return Ok(Found::Gone(Gone::Unknown));
        };
        // It may have moved to another repository.
        if part::<Place>(&topic)?.repository.is_private {
            return Ok(Found::Gone(Gone::Private));
        }
        Ok(Found::Copy(Box::new((kind, topic))))
    }

    /// Read another page of a list: one of the topic, or with `of` one of that comment.
    async fn page(
        &self,
        (kind, topic): (TopicKind, &str),
        of: Option<&str>,
        after: Option<String>,
    ) -> Result<Page<CommentNode>> {
        const AFTER: &str = ",after:$after";
        let on = name(kind);
        let mut variables = json!({ "id": topic, "after": after.unwrap_or_default() });
        let query = match of {
            None => format!(
                "query($id:ID!,$after:String!){{topic:node(id:$id){{...on {on}{{\
                 repository{{isPrivate}} {}}}}}}}",
                comments(kind, AFTER)
            ),
            Some(comment) => {
                variables["comment"] = comment.into();
                format!(
                    "query($id:ID!,$comment:ID!,$after:String!){{topic:node(id:$id){{\
                     ...on {on}{{repository{{isPrivate}}}}}} \
                     comment:node(id:$comment){{...on DiscussionComment{{{}}}}}}}",
                    replies(AFTER)
                )
            }
        };
        let reply = self.send(query, variables).await?;
        let mut data = reply.data.unwrap_or_default();
        let is_gone = reply
            .errors
            .iter()
            .any(|problem| problem.is_missing("topic"));
        if !is_gone && let Some(problem) = reply.errors.first() {
            bail!("GitHub answered: {}", problem.message);
        }
        let mut topic = data.remove("topic").unwrap_or_default();
        let gone = match is_gone || topic.is_null() {
            true => Some(Gone::Unknown),
            false => (part::<Place>(&topic)?.repository.is_private).then_some(Gone::Private),
        };
        if gone.is_some() {
            self.gone.set(gone);
            bail!("it was removed while guichet read it");
        }
        let mut list = match of {
            None => topic["comments"].take(),
            Some(_) => data.remove("comment").unwrap_or_default()["replies"].take(),
        };
        part(&list.take())
    }

    /// Read a list to its end.
    async fn list(
        &self,
        topic: (TopicKind, &str),
        of: Option<&str>,
        first: Page<CommentNode>,
    ) -> Result<Vec<CommentNode>> {
        let Page {
            total_count,
            mut page_info,
            mut nodes,
        } = first;
        while page_info.has_next_page {
            let more = self.page(topic, of, page_info.end_cursor).await?;
            nodes.extend(more.nodes);
            page_info = more.page_info;
        }
        complete(nodes, total_count)
    }

    async fn all(&self) -> Result<Found<TopicCopy>> {
        let (kind, value) = match self.topic().await? {
            Found::Copy(found) => *found,
            Found::Gone(gone) => return Ok(Found::Gone(gone)),
            Found::Pull => return Ok(Found::Pull),
        };
        let Place { repository } = part(&value)?;
        let node: TopicNode = part(&value)?;
        let state = match (node.state, node.closed) {
            (Some(state), _) => state,
            (None, Some(true)) => "CLOSED".into(),
            (None, Some(false)) => "OPEN".into(),
            (None, None) => bail!("GitHub's answer has an unexpected form"),
        };
        // An issue can't have more than 100, which fit on a page.
        let labels = complete(node.labels.nodes, node.labels.total_count)?;
        let topic = (kind, &*node.id);
        let mut comments = Vec::new();
        for mut comment in self.list(topic, None, node.comments).await? {
            let mut below = Vec::new();
            if let Some(first) = comment.replies.take() {
                for reply in self.list(topic, Some(&comment.id), first).await? {
                    below.push(reply.comment(Vec::new()));
                }
            } else if kind == TopicKind::Discussion {
                bail!("GitHub's answer has an unexpected form");
            }
            comments.push(comment.comment(below));
        }
        let opening: Post = node.post.into();
        Ok(Found::Copy(Box::new(TopicCopy {
            read_at: self.started,
            kind,
            repo: repository.name_with_owner,
            number: node.number,
            title: node.title,
            url: opening.url.clone(),
            state,
            reason: node.state_reason,
            closed_at: node.closed_at,
            locked: node.locked,
            labels: labels.into_iter().map(|label| label.name).collect(),
            category: node.category.map(|category| category.name),
            poll: node.poll.is_some(),
            updated_at: node.updated_at,
            opening,
            comments,
        })))
    }
}

async fn read(
    github: &impl GitHub,
    link: &Link,
    clock: &impl Fn() -> Timestamp,
) -> Result<Found<TopicCopy>> {
    let reader = Reader::new(github, &link.repo, link.number, clock);
    let found = reader.all().await;
    // That isn't a failed read: nothing of it may stay, whoever has read it.
    let gone = reader.gone.take();
    gone.map_or(found, |gone| Ok(Found::Gone(gone)))
}

/// Answer someone who wants to read an issue or a discussion, from the copy if that is new
/// enough. A link of the wrong kind finds it too.
///
/// If guichet can't read all of it, this is an error, even if there is an older copy.
pub async fn answer(
    github: &impl GitHub,
    store: &Store,
    request: &TopicRequest,
    clock: impl Fn() -> Timestamp,
) -> Result<TopicAnswer> {
    let Some(link) = Link::parse(&request.link) else {
        bail!("this isn't a link to an issue or a discussion on GitHub");
    };
    let answers = |copy: &TopicCopy, rung, now| copy.answers(request, rung, now);
    let read = async |_: Option<&TopicCopy>| read(github, &link, &clock).await;
    Ok(match shared(store, &link, &clock, answers, read).await? {
        None => TopicAnswer::Busy,
        Some(Found::Copy(topic)) => TopicAnswer::Read {
            topic: Box::new(topic.cleaned()),
        },
        Some(Found::Pull) => TopicAnswer::Pull,
        Some(Found::Gone(Gone::Private)) => TopicAnswer::Private,
        Some(Found::Gone(Gone::Unknown)) => TopicAnswer::Unknown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy::example::{self, Fake, page, post};
    use guichet_core::PullCopy;
    use guichet_store::ready;

    fn time(second: i64) -> Timestamp {
        Timestamp::from_second(1_800_000_000 + second).unwrap()
    }

    fn with(mut node: Value, more: Value) -> Value {
        let more = more.as_object().unwrap().clone();
        node.as_object_mut().unwrap().extend(more);
        node
    }

    /// The first page of a longer list.
    fn first(nodes: Value, total: usize) -> Value {
        let next = json!({ "hasNextPage": true, "endCursor": "next" });
        with(
            page(nodes),
            json!({ "totalCount": total, "pageInfo": next }),
        )
    }

    fn comment(body: &str) -> Value {
        let more = json!({ "id": format!("ID {body}"), "isMinimized": false });
        with(post("someone", "User", body), more)
    }

    /// The same in a discussion.
    fn talk(body: &str, replies: Value) -> Value {
        let more = json!({ "isAnswer": false, "deletedAt": null, "replies": replies });
        with(comment(body), more)
    }

    fn topic(change: Value) -> Value {
        let topic = json!({
            "id": "TOPIC", "number": 7, "title": "Example", "url": "https://github.com/example/widget/issues/7",
            "locked": false, "closedAt": null, "updatedAt": "2027-01-15T07:00:00Z", "stateReason": null,
            "repository": { "isPrivate": false, "nameWithOwner": "example/widget" },
            "labels": page(json!([{ "name": "bug" }])), "comments": page(json!([])),
        });
        with(with(post("ann", "User", "It fails."), topic), change)
    }

    fn issue(change: Value) -> Value {
        let issue = json!({ "__typename": "Issue", "state": "OPEN" });
        reply(with(topic(issue), change), Value::Null)
    }

    fn discussion(change: Value) -> Value {
        let more = json!({ "closed": false, "category": { "name": "Ideas" }, "poll": null });
        reply(Value::Null, with(topic(more), change))
    }

    /// GitHub reports whatever it doesn't find as an error.
    fn reply(issue: Value, discussion: Value) -> Value {
        let kinds = [("issueOrPullRequest", &issue), ("discussion", &discussion)];
        let missing = kinds.iter().filter(|(_, found)| found.is_null());
        let errors: Vec<_> = missing
            .map(|(name, _)| json!({ "type": "NOT_FOUND", "message": "No", "path": ["repository", name] }))
            .collect();
        json!({ "errors": errors, "data": { "repository": { "isPrivate": false,
            "issueOrPullRequest": issue, "discussion": discussion } } })
    }

    /// Another page of its comments.
    fn more(comments: Value) -> Value {
        json!({ "data": { "topic": { "repository": { "isPrivate": false }, "comments": comments } } })
    }

    /// Another page of the replies to a comment.
    fn more_replies(replies: Value) -> Value {
        json!({ "data": { "topic": { "repository": { "isPrivate": false } },
            "comment": { "replies": replies } } })
    }

    fn ask(fake: &Fake, store: &Store, second: i64, link: &str) -> Result<TopicAnswer> {
        let request = TopicRequest {
            link: link.into(),
            fresh: false,
        };
        ready(answer(fake, store, &request, || time(second)))
    }

    fn asked(replies: impl IntoIterator<Item = Value>) -> (Result<TopicAnswer>, usize) {
        let store = Store::in_memory().unwrap();
        let fake = Fake::new(replies);
        let answer = ask(&fake, &store, 0, "example/widget#7");
        (answer, fake.count())
    }

    fn copy(replies: impl IntoIterator<Item = Value>) -> TopicCopy {
        read(asked(replies).0)
    }

    fn read(answer: Result<TopicAnswer>) -> TopicCopy {
        match answer.unwrap() {
            TopicAnswer::Read { topic } => *topic,
            other => panic!("{other:?}"),
        }
    }

    fn problem(replies: impl IntoIterator<Item = Value>) -> String {
        format!("{:#}", asked(replies).0.unwrap_err())
    }

    fn bodies(comments: &[TopicComment]) -> Vec<&str> {
        comments.iter().map(|c| &*c.post.body).collect()
    }

    #[test]
    fn one_request_reads_an_issue() {
        let hidden = with(comment("Spam"), json!({ "isMinimized": true }));
        let change = json!({ "state": "CLOSED", "stateReason": "NOT_PLANNED", "closedAt": "2027-01-15T07:00:00Z",
            "comments": page(json!([comment("Me too<!-- secret -->"), hidden])) });
        let (answer, count) = asked([issue(change)]);
        let copy = read(answer);
        assert_eq!((copy.kind, count), (TopicKind::Issue, 1));
        assert_eq!(
            (&*copy.state, copy.reason.as_deref()),
            ("CLOSED", Some("NOT_PLANNED"))
        );
        assert_eq!(
            (copy.labels, copy.category),
            (vec!["bug".to_string()], None)
        );
        assert_eq!(
            (copy.opening.who(), &*copy.opening.body),
            ("ann", "It fails.")
        );
        assert_eq!(bodies(&copy.comments), ["Me too", "Spam"]);
        assert_eq!(
            [copy.comments[0].hidden, copy.comments[1].hidden],
            [false, true]
        );
    }

    #[test]
    fn a_discussion_has_replies() {
        let answered = with(
            talk("Two", page(json!([talk("Three", Value::Null)]))),
            json!({ "isAnswer": true }),
        );
        let deleted = with(
            talk("", page(json!([]))),
            json!({ "deletedAt": "2027-01-15T07:00:00Z", "author": null }),
        );
        let change = json!({ "closed": true, "poll": { "question": "Which?" },
            "comments": page(json!([answered, deleted])) });
        // The link is one to an issue.
        let copy = copy([discussion(change)]);
        assert_eq!(copy.kind, TopicKind::Discussion);
        assert_eq!(
            (&*copy.state, copy.category.as_deref()),
            ("CLOSED", Some("Ideas"))
        );
        assert!(copy.poll && copy.comments[0].answer && copy.comments[1].deleted);
        assert_eq!(bodies(&copy.comments[0].replies), ["Three"]);
    }

    #[test]
    fn long_lists_are_read_to_the_end() {
        let copy_of_issue = copy([
            issue(json!({ "comments": first(json!([comment("1")]), 3) })),
            more(first(json!([comment("2")]), 3)),
            more(page(json!([comment("3")]))),
        ]);
        assert_eq!(bodies(&copy_of_issue.comments), ["1", "2", "3"]);

        // Both lists of a discussion go on, and so do the replies on its second page.
        let long =
            |body: &str, reply: &str| talk(body, first(json!([talk(reply, Value::Null)]), 2));
        let answers = || {
            [
                discussion(json!({ "comments": first(json!([long("1", "1a")]), 2) })),
                more(page(json!([long("2", "2a")]))),
                more_replies(page(json!([talk("1b", Value::Null)]))),
                more_replies(page(json!([talk("2b", Value::Null)]))),
            ]
        };
        let store = Store::in_memory().unwrap();
        let fake = Fake::new(answers());
        let copy = read(ask(&fake, &store, 0, "example/widget#7"));
        assert_eq!(bodies(&copy.comments), ["1", "2"]);
        assert_eq!(bodies(&copy.comments[0].replies), ["1a", "1b"]);
        assert_eq!(bodies(&copy.comments[1].replies), ["2a", "2b"]);
        let variables: Vec<_> = (fake.asked.borrow()[1..].iter())
            .map(|asked| asked["variables"].clone())
            .collect();
        assert_eq!(
            variables,
            [
                json!({ "id": "TOPIC", "after": "next" }),
                json!({ "id": "TOPIC", "comment": "ID 1", "after": "next" }),
                json!({ "id": "TOPIC", "comment": "ID 2", "after": "next" }),
            ]
        );

        // Any page of them can be missing.
        for missing in 1..4 {
            let mut answers = answers();
            answers[missing]["data"]["topic"]["comments"] = Value::Null;
            answers[missing]["data"]["comment"] = Value::Null;
            assert!(problem(answers).contains("unexpected form"), "{missing}");
        }
        // It never ends.
        let endless = [
            issue(json!({ "comments": first(json!([comment("1")]), 3) })),
            more(first(json!([comment("2")]), 3)),
        ];
        assert!(problem(endless).contains("it is too long"));
    }

    #[test]
    fn what_isnt_complete_has_failed() {
        let short = with(page(json!([])), json!({ "totalCount": 2 }));
        let only = "guichet couldn't read it on GitHub: GitHub only listed 0 of 2 entries";
        assert_eq!(problem([issue(json!({ "comments": short }))]), only);
        assert_eq!(problem([issue(json!({ "labels": short }))]), only);
        let short_replies = json!({ "comments": page(json!([talk("1", short)])) });
        assert_eq!(problem([discussion(short_replies)]), only);
        for hole in [
            json!({ "comments": page(json!([null])) }),
            json!({ "comments": page(json!([talk("1", Value::Null)])) }),
        ] {
            assert!(problem([discussion(hole)]).contains("unexpected form"));
        }
        // GitHub answers with everything else, and says what is missing.
        let mut partial = issue(json!({}));
        partial["errors"][0]["path"] =
            json!(["repository", "issueOrPullRequest", "comments", "nodes", 0]);
        assert!(problem([partial]).contains("GitHub answered: No"));

        // An older copy isn't an answer then.
        let store = Store::in_memory().unwrap();
        let fake = Fake::new([issue(json!({}))]);
        read(ask(&fake, &store, 0, "example/widget#7"));
        fake.status.set(502);
        for second in [301, 305] {
            let failed = ask(&fake, &store, second, "example/widget#7").unwrap_err();
            assert!(failed.to_string().contains("GitHub answered 502"));
        }
        assert_eq!(fake.count(), 2, "not again right away");
    }

    #[test]
    fn everyone_shares_one_copy_whatever_the_link_says() {
        let store = Store::in_memory().unwrap();
        let fake = Fake::new([discussion(json!({}))]);
        let at = |second, link: &str| {
            read(ask(&fake, &store, second, link)).read_at.as_second() - time(0).as_second()
        };
        assert_eq!(at(0, "https://github.com/example/widget/issues/7"), 0);
        assert_eq!(
            at(200, "https://github.com/example/widget/discussions/7#a"),
            0
        );
        assert_eq!(at(300, "https://github.com/Example/widget/pull/7"), 0);
        assert_eq!(fake.count(), 1);
        assert_eq!(at(301, "example/widget#7"), 301);
        ready(store.begin_read("example/widget", 7, time(700), time(760))).unwrap();
        let busy = ask(&fake, &store, 701, "example/widget#7").unwrap();
        assert_eq!((busy, fake.count()), (TopicAnswer::Busy, 2));
        assert!(ask(&fake, &store, 800, "example/widget").is_err());
    }

    #[test]
    fn an_event_about_its_name_of_today_counts() {
        let store = Store::in_memory().unwrap();
        let moved = json!({ "isPrivate": false, "nameWithOwner": "Example/gadget" });
        let fake = Fake::new([issue(json!({ "number": 9, "repository": moved }))]);
        let ring = |number, second| {
            let event = json!({ "issue": { "number": number },
                "repository": { "id": 1, "full_name": "Example/gadget", "private": false } });
            let event = event.to_string();
            let taken = crate::event::take(&store, "issues", &event, time(second));
            ready(taken).unwrap();
        };
        let read_again = |second| {
            let before = fake.count();
            read(ask(&fake, &store, second, "example/widget#7"));
            fake.count() > before
        };
        assert!(read_again(0));
        ring(7, 20);
        assert!(!read_again(30), "that is another one there");
        ring(9, 30);
        assert!(read_again(40));
    }

    #[test]
    fn a_pull_request_keeps_its_copy() {
        let store = Store::in_memory().unwrap();
        let fake = Fake::new([example::reply(example::pull("abcdef0123456789"))]);
        let request = guichet_core::ReadRequest {
            link: "example/widget#7".into(),
            ..Default::default()
        };
        let settings = crate::pulls::Settings {
            machines: "",
            reviewers: "",
            approval_check: "",
        };
        ready(crate::copy::answer(
            &fake,
            &store,
            &request,
            &settings,
            || time(0),
        ))
        .unwrap();
        fake.set(reply(json!({ "__typename": "PullRequest" }), Value::Null));
        for second in [1, 2] {
            let answer = ask(&fake, &store, second, "example/widget#7").unwrap();
            assert_eq!(answer, TopicAnswer::Pull);
        }
        let known = ready(store.copy::<PullCopy>("example/widget", 7, time(3))).unwrap();
        assert!(known.copy.is_some());
    }

    #[test]
    fn nothing_private_is_stored() {
        let hidden = json!({ "isPrivate": true, "nameWithOwner": "example/secret" });
        let mut private = issue(json!({}));
        private["data"]["repository"]["isPrivate"] = true.into();
        let nothing = json!({ "data": { "repository": null },
            "errors": [{ "type": "NOT_FOUND", "message": "No", "path": ["repository"] }] });
        let gone = json!({ "data": { "topic": null },
            "errors": [{ "type": "NOT_FOUND", "message": "No", "path": ["topic"] }] });
        let long = || issue(json!({ "comments": first(json!([comment("1")]), 2) }));
        let mut hidden_page = more(page(json!([comment("2")])));
        hidden_page["data"]["topic"]["repository"] = hidden.clone();
        for (replies, expected) in [
            (vec![private], TopicAnswer::Private),
            // It has moved to a private repository, before or during the read.
            (
                vec![issue(json!({ "repository": hidden }))],
                TopicAnswer::Private,
            ),
            (vec![long(), hidden_page], TopicAnswer::Private),
            (vec![long(), gone], TopicAnswer::Unknown),
            (vec![nothing], TopicAnswer::Unknown),
            (vec![reply(Value::Null, Value::Null)], TopicAnswer::Unknown),
        ] {
            let store = Store::in_memory().unwrap();
            let fake = Fake::new([issue(json!({}))]);
            read(ask(&fake, &store, 0, "example/widget#7"));
            *fake.replies.borrow_mut() = replies.into();
            let answer = ask(&fake, &store, 301, "example/widget#7").unwrap();
            assert_eq!(answer, expected);
            let known = ready(store.copy::<TopicCopy>("example/widget", 7, time(302))).unwrap();
            assert!(known.copy.is_none() && known.error.is_none());
        }
    }
}
