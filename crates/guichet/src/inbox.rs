//! What guichet's page shows, for a terminal. The Worker decides what is listed, in which
//! order and why: `view` in `worker/src/page.js`.

use guichet_core::is_hidden;
use jdx_err::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Deserialize)]
struct Inbox {
    headline: String,
    inventory: Option<Inventory>,
    inventory_unavailable: Option<String>,
    state: String,
    doubt: Option<Doubt>,
    problems: Vec<String>,
    /// An older Worker doesn't have it.
    deployments: Option<List>,
    failures: Option<List>,
    handling: Option<List>,
    incidents: Option<List<Incident>>,
    /// An older Worker doesn't have it.
    security: Option<List>,
    waiting: Waiting,
    ready: Ready,
    /// An older Worker doesn't have it, and counts these in `rest`.
    unreviewed: Option<List>,
    /// An older Worker doesn't have it, and counts these in `rest`.
    ci: Option<List>,
    stuck: List,
    unseen: Option<Fold>,
    done: Option<Fold>,
    ignored: Option<Fold>,
    /// An older Worker doesn't have it, and sends `hidden` instead.
    parked: Option<Fold>,
    /// Legacy alias sent by older Workers (and alongside `parked` during transition).
    hidden: Option<Fold>,
    rest: Option<Fold>,
    work: Option<Fold>,
    proof: Proof,
}

#[derive(Deserialize)]
struct Inventory {
    text: String,
    /// Opened after the last scan. An older Worker doesn't say.
    #[serde(default)]
    pending: Vec<String>,
    groups: Vec<Fold>,
}

#[derive(Deserialize)]
struct Doubt {
    title: String,
    reasons: Vec<String>,
}

#[derive(Deserialize)]
struct Waiting {
    reports: Option<Reports>,
    #[serde(flatten)]
    list: List,
}

#[derive(Deserialize)]
struct Ready {
    approve: Option<Button>,
    #[serde(flatten)]
    list: List,
}

#[derive(Deserialize)]
struct Incident {
    title: String,
    meta: String,
}

#[derive(Deserialize)]
struct List<T = Row> {
    rows: Vec<T>,
    more: Option<More>,
}

/// The page shows the rows from `from` on only after a tap.
#[derive(Deserialize)]
struct More {
    from: usize,
    text: String,
}

#[derive(Deserialize)]
struct Row {
    title: String,
    name: String,
    url: String,
    /// The workflow run on GitHub, for a deployment.
    run: Option<String>,
    /// Why it is there. What isn't ready has a list of reasons, which `meta` has too.
    why: Option<Value>,
    meta: Option<String>,
    /// How the last word begins.
    text: Option<String>,
    /// guichet doesn't have that text. An older Worker doesn't say so.
    #[serde(default)]
    private: bool,
    next: Option<Button>,
    /// What runs after a failed workflow and hasn't ended.
    newer: Option<Newer>,
}

#[derive(Deserialize)]
struct Newer {
    text: String,
    url: String,
}

#[derive(Deserialize)]
struct Button {
    label: String,
    url: String,
}

#[derive(Deserialize)]
struct Reports {
    why: String,
    title: String,
    repos: Vec<Repo>,
    meta: String,
}

#[derive(Deserialize)]
struct Repo {
    repo: String,
    url: String,
    count: u64,
}

/// Something that the page shows only after a tap, unless it is `open`.
#[derive(Deserialize)]
struct Fold {
    text: String,
    note: Option<String>,
    #[serde(default)]
    open: bool,
    rows: Vec<Row>,
    approvals: Option<String>,
}

#[derive(Deserialize)]
struct Proof {
    overdue: bool,
    facts: Vec<Fact>,
}

#[derive(Deserialize)]
struct Fact {
    text: String,
}

pub fn approvals(answer: Value) -> Result<String> {
    use std::fmt::Write as _;
    #[derive(Deserialize)]
    struct Queue {
        rows: Vec<Row>,
        truncated: bool,
    }
    #[derive(Deserialize)]
    struct Row {
        provider: String,
        state: String,
        request: Request,
    }
    #[derive(Deserialize)]
    struct Request {
        id: String,
        mode: String,
        risk: String,
        title: String,
        target: String,
        summary: String,
        url: Option<String>,
    }
    let queue: Queue = serde_json::from_value(answer)?;
    let mut out = String::new();
    for row in queue.rows {
        let r = row.request;
        writeln!(
            out,
            "{}/{}  {}  {}  {} risk  {}",
            row.provider, r.id, row.state, r.mode, r.risk, r.title
        )?;
        writeln!(out, "  {}  {}", r.target, r.summary)?;
        if let Some(url) = r.url {
            writeln!(out, "  {url}")?;
        }
    }
    if out.is_empty() {
        out.push_str("No matching approval requests.\n");
    }
    if queue.truncated {
        out.push_str("Only the first 100 requests are shown.\n");
    }
    Ok(visible_lines(&out))
}

pub fn builds(answer: Value) -> Result<String> {
    use std::fmt::Write as _;
    #[derive(Deserialize)]
    struct Recent {
        rows: Vec<Snapshot>,
        truncated: bool,
    }
    #[derive(Deserialize)]
    struct Snapshot {
        provider: String,
        stale: bool,
        build: Build,
    }
    #[derive(Deserialize)]
    struct Build {
        repo: String,
        item: Option<u64>,
        task: String,
        state: String,
        id: String,
        summary: Option<String>,
        url: Option<String>,
        logs: Option<String>,
        #[serde(default)]
        artifacts: Vec<Artifact>,
    }
    #[derive(Deserialize)]
    struct Artifact {
        name: String,
        url: String,
    }
    let recent: Recent = serde_json::from_value(answer)?;
    let mut out = String::new();
    if recent.rows.is_empty() {
        return Ok("No builds reported.\n".into());
    }
    for row in recent.rows {
        let b = row.build;
        let item = b.item.map(|i| format!("#{i}")).unwrap_or_default();
        let stale = if row.stale { " (stale)" } else { "" };
        writeln!(
            out,
            "{}{}  {}  {}{}  {}/{}",
            b.repo, item, b.task, b.state, stale, row.provider, b.id
        )?;
        for text in [b.summary, b.url, b.logs].into_iter().flatten() {
            writeln!(out, "  {text}")?;
        }
        for a in b.artifacts {
            writeln!(out, "  {}  {}", a.name, a.url)?;
        }
    }
    if recent.truncated {
        writeln!(out, "Only the latest 100 builds are shown.")?;
    }
    Ok(visible_lines(&out))
}

pub(crate) fn visible_lines(out: &str) -> String {
    out.chars()
        .map(|c| {
            if c != '\n' && is_hidden(c) {
                '\u{fffd}'
            } else {
                c
            }
        })
        .collect()
}

/// The Worker's answer as JSON. Nothing in it is left out, also if this command doesn't know it.
pub fn json(answer: &impl Serialize) -> Result<String> {
    let text = serde_json::to_string_pretty(answer)?;
    let mut json = String::with_capacity(text.len());
    for c in text.chars() {
        if c != '\n' && is_hidden(c) {
            for unit in c.encode_utf16(&mut [0; 2]) {
                json.push_str(&format!("\\u{unit:04x}"));
            }
        } else {
            json.push(c);
        }
    }
    Ok(json)
}

/// The Worker's answer for people. With `all`, also what the page shows only after a tap.
pub fn text(answer: Value, all: bool) -> Result<String> {
    let inbox: Inbox = serde_json::from_value(answer)?;
    let mut out = Lines::default();
    out.line(0, &inbox.state);
    if let Some(doubt) = &inbox.doubt {
        out.line(0, &format!("{}:", doubt.title));
        out.lines(2, &doubt.reasons);
    }
    if !inbox.problems.is_empty() {
        out.line(0, "A setting is wrong:");
        out.lines(2, &inbox.problems);
    }
    out.blank();
    out.line(0, &inbox.headline);

    if let Some(incidents) = &inbox.incidents {
        if !incidents.rows.is_empty() {
            out.heading("Open incidents");
        }
        out.list(incidents, all, |out, incident| {
            out.line(2, &incident.title);
            out.line(4, &incident.meta);
        });
    }

    if let Some(deployments) = &inbox.deployments {
        if !deployments.rows.is_empty() {
            out.heading("Deployments to approve");
        }
        out.list(deployments, all, |out, row| {
            out.line(2, &row.title);
            out.line(4, row.meta());
            out.line(4, row.run.as_ref().unwrap_or(&row.url));
            if let Some(next) = &row.next {
                out.line(4, &format!("{}: {}", next.label, next.url));
            }
        });
    }

    if let Some(failures) = &inbox.failures {
        if !failures.rows.is_empty() {
            out.heading("Failed workflows on main");
        }
        out.list(failures, all, Lines::failure);
    }

    if all
        && let Some(handling) = &inbox.handling
        && !handling.rows.is_empty()
    {
        out.heading("Workflows being handled");
        out.list(handling, true, Lines::failure);
    }

    if let Some(security) = &inbox.security {
        if !security.rows.is_empty() {
            out.heading("Open security reports");
        }
        out.list(security, all, |out, row| {
            out.line(2, &format!("{}: {}", row.why(), row.title));
            out.line(4, row.meta());
            out.line(4, &row.url);
        });
    }

    let waiting = &inbox.waiting;
    if waiting.reports.is_some() || !waiting.list.rows.is_empty() {
        out.heading("Waiting for you");
    }
    if let Some(reports) = &waiting.reports {
        out.line(2, &format!("{}: {}", reports.why, reports.title));
        for Repo { repo, url, count } in &reports.repos {
            out.line(4, &format!("{repo} ({count}) {url}"));
        }
        out.line(4, &reports.meta);
    }
    out.list(&waiting.list, all, |out, row| {
        out.line(2, &format!("{}: {}", row.why(), row.title));
        out.line(4, row.meta());
        if let Some(text) = &row.text {
            out.line(4, &format!("“{text}”"));
        } else if row.private {
            out.line(4, "The text is private, so it is only on GitHub.");
        }
        out.line(4, &row.url);
    });

    if !inbox.ready.list.rows.is_empty() {
        out.heading("Ready to merge");
    }
    out.list(&inbox.ready.list, all, |out, row| {
        out.line(2, &row.title);
        out.line(4, row.meta());
        out.line(4, &row.url);
        // Merging happens at the address above.
        if let Some(next) = row.next.as_ref().filter(|next| next.url != row.url) {
            out.line(4, &format!("{}: {}", next.label, next.url));
        }
    });
    if let Some(approve) = &inbox.ready.approve {
        out.line(2, &format!("{}: {}", approve.label, approve.url));
    }

    for (heading, list) in [
        ("Only a review is missing", &inbox.unreviewed),
        ("Only CI is left", &inbox.ci),
    ] {
        if let Some(list) = list.as_ref().filter(|list| !list.rows.is_empty()) {
            out.heading(heading);
            out.list(list, all, |out, row| {
                out.line(2, &row.title);
                out.line(4, row.meta());
                out.line(4, &row.url);
            });
        }
    }

    if !inbox.stuck.rows.is_empty() {
        out.heading("Stuck");
    }
    out.list(&inbox.stuck, all, |out, row| {
        out.line(2, &row.title);
        out.line(4, &format!("{} · {}", row.name, row.why()));
        out.line(4, &row.url);
    });

    out.blank();
    let parked = inbox.parked.as_ref().or(inbox.hidden.as_ref());
    if let Some(note) = &inbox.inventory_unavailable {
        out.line(0, note);
    }
    if let Some(open) = &inbox.inventory {
        out.heading(&open.text);
        if !open.pending.is_empty() {
            let names = open.pending.join(", ");
            out.line(2, &format!("Awaiting the next scan · {names}"));
        }
        for group in &open.groups {
            out.line(2, &group.text);
            if all {
                for row in &group.rows {
                    out.line(4, &row.title);
                    out.line(6, row.meta());
                    out.line(6, &row.url);
                }
            } else if !group.rows.is_empty() {
                out.is_folded = true;
            }
        }
    }
    let folds = [
        inbox.done.as_ref(),
        inbox.unseen.as_ref(),
        inbox.rest.as_ref(),
        parked,
        inbox.work.as_ref(),
        inbox.ignored.as_ref(),
    ];
    for fold in folds.into_iter().flatten() {
        out.line(0, &fold.text);
        if !all && !fold.open {
            out.is_folded = true;
            continue;
        }
        if let Some(note) = &fold.note {
            out.line(2, note);
        }
        for row in &fold.rows {
            out.line(2, &row.title);
            out.line(4, row.meta());
            out.line(4, &row.url);
        }
        if let Some(page) = &fold.approvals {
            out.line(2, &format!("Everything on the approval page: {page}"));
        }
    }
    if inbox.work.is_none() {
        out.line(0, "Nothing is being worked on");
    }
    let overdue = match inbox.proof.overdue {
        true => ". One check is overdue",
        false => "",
    };
    out.line(
        0,
        &format!("How guichet checks that nothing is missing{overdue}"),
    );
    if all {
        for fact in &inbox.proof.facts {
            out.line(2, &fact.text);
        }
    } else {
        out.is_folded = true;
    }
    if out.is_folded {
        out.blank();
        out.line(0, "Use --all to show everything.");
    }
    Ok(out.text)
}

impl Row {
    fn why(&self) -> &str {
        self.why
            .as_ref()
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn meta(&self) -> &str {
        self.meta.as_deref().unwrap_or_default()
    }
}

#[derive(Default)]
struct Lines {
    text: String,
    /// Something is left out.
    is_folded: bool,
}

impl Lines {
    /// Strangers write some of it. So it stays on its line, and can't change the terminal.
    fn line(&mut self, indent: usize, text: &str) {
        self.text.push_str(&" ".repeat(indent));
        let visible = |c| if is_hidden(c) { '\u{fffd}' } else { c };
        self.text.extend(text.chars().map(visible));
        self.text.push('\n');
    }

    fn lines(&mut self, indent: usize, texts: &[String]) {
        for text in texts {
            self.line(indent, text);
        }
    }

    fn blank(&mut self) {
        self.text.push('\n');
    }

    fn heading(&mut self, text: &str) {
        self.blank();
        self.line(0, text);
    }

    fn failure(&mut self, row: &Row) {
        self.line(2, &row.title);
        self.line(4, row.meta());
        self.line(4, &row.url);
        if let Some(newer) = &row.newer {
            self.line(4, &format!("{}: {}", newer.text, newer.url));
        }
    }

    fn list<T>(&mut self, list: &List<T>, all: bool, row: impl Fn(&mut Self, &T)) {
        let more = list.more.as_ref().filter(|_| !all);
        let shown = more.map_or(list.rows.len(), |more| more.from.min(list.rows.len()));
        for one in &list.rows[..shown] {
            row(self, one);
        }
        if let Some(more) = more {
            self.line(2, &more.text);
            self.is_folded = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answer() -> Value {
        let row = |n: u64| {
            json!({"id": n, "why": "Never answered", "title": format!("Example {n}"),
                   "name": format!("example/widget#{n}"), "meta": format!("example/widget#{n} · someone, 1 h ago"),
                   "url": format!("https://github.com/example/widget/issues/{n}")})
        };
        json!({
            "headline": "2 waiting for you", "state": "Nothing missed, just now", "doubt": null,
            "problems": [], "new": "from a newer Worker",
            "waiting": {"count": 2, "reports": null, "rows": [row(1), row(2)], "more": {"from": 1, "text": "1 more"}},
            "ready": {"count": 0, "rows": [], "more": null, "approve": null},
            "stuck": {"count": 0, "rows": [], "more": null},
            "unseen": null, "rest": null, "work": null,
            "done": {"text": "1 just taken off the list", "note": "Each is here for 10 minutes.", "rows": [row(3)]},
            "proof": {"overdue": false, "facts": [{"text": "All are saved", "bad": false}]},
        })
    }

    #[test]
    fn standalone_incidents_have_no_github_link() {
        let mut answer = answer();
        answer["incidents"] = json!({"rows": [
            {"title": "Disk full", "meta": "fleet · oak"},
            {"title": "Upgrade available", "meta": "fleet · elm"}
        ], "more": {"from": 1, "text": "1 more"}});
        let short = text(answer.clone(), false).unwrap();
        assert!(short.contains("Open incidents\n  Disk full\n    fleet · oak\n  1 more"));
        assert!(!short.contains("Upgrade available"));
        assert!(text(answer, true).unwrap().contains("Upgrade available"));
    }

    #[test]
    fn open_work_is_counted_and_expandable() {
        let mut input = answer();
        input["inventory"] = json!({
            "text":"1 open · 1 issue · 0 PRs",
            "groups":[{"text":"Unclaimed (1)", "rows":[{
                "name":"example/widget#7", "title":"A quiet issue",
                "url":"https://github.com/example/widget/issues/7",
                "meta":"example/widget#7 · No next action recorded"
            }]}]
        });
        let short = text(input.clone(), false).unwrap();
        assert!(short.contains("Unclaimed (1)"));
        assert!(!short.contains("Awaiting the next scan"));
        input["inventory"]["pending"] = json!(["example/widget#8", "example/widget#9"]);
        let short = text(input.clone(), false).unwrap();
        assert!(short.contains("Awaiting the next scan · example/widget#8, example/widget#9"));
        assert!(!short.contains("A quiet issue"));
        let expanded = text(input, true).unwrap();
        assert!(expanded.contains("A quiet issue"));
        assert!(expanded.contains("No next action recorded"));
    }

    #[test]
    fn expanded_inventory_shows_the_merge_and_issue_to_review() {
        let mut input = answer();
        input["inventory"] = json!({
            "text":"1 open · 1 issue · 0 PRs",
            "groups":[{"text":"Needs you (1)", "rows":[{
                "name":"example/widget#7", "title":"Lever sticks",
                "url":"https://github.com/example/widget/issues/7",
                "meta":"example/widget#7 · Still open after example/widget#9 merged · Check whether to close"
            }]}]
        });
        let short = text(input.clone(), false).unwrap();
        assert!(short.contains("Needs you (1)"));
        assert!(!short.contains("example/widget#9"));
        let expanded = text(input, true).unwrap();
        assert!(expanded.contains("Still open after example/widget#9 merged"));
        assert!(expanded.contains("https://github.com/example/widget/issues/7"));
    }

    #[test]
    fn what_is_left_out_is_counted() {
        let short = text(answer(), false).unwrap();
        assert!(short.contains("Never answered: Example 1\n"), "{short}");
        assert!(short.contains("  1 more\n"), "{short}");
        assert!(short.contains("Use --all"), "{short}");
        assert!(short.contains("\n1 just taken off the list\n"), "{short}");
        for hidden in ["Example 2", "Example 3", "All are saved"] {
            assert!(!short.contains(hidden), "{short}");
        }
        let all = text(answer(), true).unwrap();
        for shown in ["Example 1", "Example 2", "Example 3", "All are saved"] {
            assert!(all.contains(shown), "{all}");
        }
        assert!(!all.contains("--all") && !all.contains("1 more"), "{all}");
    }

    #[test]
    fn what_only_waits_for_ci_has_its_own_list() {
        assert!(!text(answer(), true).unwrap().contains("Only CI is left"));
        let mut answer = answer();
        answer["ci"] = json!({"count": 1, "more": null, "rows": [
            {"title": "Example 5", "name": "example/widget#5", "state": "settled",
             "url": "https://github.com/example/widget/pull/5",
             "why": ["2 checks still running"], "meta": "example/widget#5 · 2 checks still running"}]});
        let shown = text(answer, false).unwrap();
        assert!(
            shown.contains(
                "\nOnly CI is left\n  Example 5\n    example/widget#5 · 2 checks still running\n    \
                 https://github.com/example/widget/pull/5\n"
            ),
            "{shown}"
        );
    }

    #[test]
    fn what_only_lacks_a_review_has_its_own_list() {
        let heading = "Only a review is missing";
        assert!(!text(answer(), true).unwrap().contains(heading));
        let mut answer = answer();
        let meta = "example/widget#5 · CodeRabbit paused, Greptile reviewed this commit";
        answer["unreviewed"] = json!({"count": 1, "more": null, "rows": [
            {"title": "Example 5", "name": "example/widget#5", "meta": meta,
             "url": "https://github.com/example/widget/pull/5"}]});
        let shown = text(answer, false).unwrap();
        let wanted = format!(
            "\n{heading}\n  Example 5\n    {meta}\n    https://github.com/example/widget/pull/5\n"
        );
        assert!(shown.contains(&wanted), "{shown}");
    }

    #[test]
    fn a_deployment_has_the_link_to_approve_it() {
        let mut answer = answer();
        answer["deployments"] = json!({ "count": 1, "more": null, "rows": [{
            "title": "deploy wants to deploy to live", "name": "example/widget", "meta": "example/widget · #7 A lever",
            "url": "https://releases.example.org/release?key=1", "run": "https://github.com/example/widget/actions/runs/1",
            "next": { "label": "Approve", "url": "https://releases.example.org/release?key=1" } }] });
        let shown = text(answer, false).unwrap();
        assert!(
            shown.contains(
                "\nDeployments to approve\n  deploy wants to deploy to live\n    example/widget · #7 A lever\n    \
                 https://github.com/example/widget/actions/runs/1\n    Approve: https://releases.example.org/release?key=1\n"
            ),
            "{shown}"
        );
    }

    #[test]
    fn handling_is_only_in_the_full_listing() {
        let mut answer = answer();
        answer["handling"] = json!({"rows":[{"title":"Build","name":"example/widget","meta":"Retry running","url":"https://github.com/example/widget/actions/runs/1/attempts/1"}]});
        assert!(
            !text(answer.clone(), false)
                .unwrap()
                .contains("Retry running")
        );
        assert!(
            text(answer, true)
                .unwrap()
                .contains("Workflows being handled\n  Build\n    Retry running")
        );
    }

    #[test]
    fn failed_workflow_has_a_link() {
        let mut answer = answer();
        answer["failures"] = json!({"rows":[{"title":"Build","name":"example/widget","meta":"example/widget · main","url":"https://github.com/example/widget/actions/runs/1/attempts/1"}]});
        let shown = text(answer, false).unwrap();
        assert!(shown.contains("Failed workflows on main\n  Build\n    example/widget · main\n    https://github.com/example/widget/actions/runs/1/attempts/1"));
    }

    #[test]
    fn a_failure_has_a_link_to_the_newer_run() {
        let run = |id| format!("https://github.com/example/widget/actions/runs/{id}/attempts/1");
        let mut answer = answer();
        for list in ["failures", "handling"] {
            answer[list] = json!({"rows":[{"title":"Build","name":"example/widget","meta":"main","url":run(1),
                "newer":{"text":"Newer run waiting","url":run(2)}}]});
        }
        let shown = text(answer, true).unwrap();
        let both = format!(
            "  Build\n    main\n    {}\n    Newer run waiting: {}\n",
            run(1),
            run(2)
        );
        assert_eq!(shown.matches(&both).count(), 2, "{shown}");
    }

    #[test]
    fn an_open_security_report_has_a_link() {
        let mut answer = answer();
        let url = "https://github.com/example/widget/security/advisories/GHSA-aaaa-bbbb-cccc";
        answer["security"] = json!({"rows": [{"title": "Security report in example/widget", "name": "example/widget",
            "why": "Severity high, in triage", "meta": "example/widget · open for 2 days", "url": url}]});
        let shown = text(answer, false).unwrap();
        let report = "Open security reports\n  Severity high, in triage: Security report in example/widget\n    example/widget · open for 2 days\n    ";
        assert!(shown.contains(&format!("{report}{url}\n")), "{shown}");
    }

    #[test]
    fn the_last_word_is_quoted() {
        let mut answer = answer();
        answer["waiting"]["rows"][0]["text"] = "It works,\nthanks!".into();
        let shown = text(answer, true).unwrap();
        assert!(
            shown.contains("1 h ago\n    “It works,\u{fffd}thanks!”\n    https://"),
            "{shown}"
        );
    }

    #[test]
    fn a_private_text_isnt_there() {
        let mut answer = answer();
        answer["waiting"]["rows"][0]["private"] = true.into();
        let shown = text(answer, true).unwrap();
        assert_eq!(shown.matches("The text is private").count(), 1);
    }

    #[test]
    fn a_title_cant_change_the_terminal() {
        let mut answer = answer();
        let title = "a\u{1b}[2Jb\nStuck\u{9b}1m\u{202e}c\u{61c}\u{e0041}d";
        answer["waiting"]["rows"][0]["title"] = title.into();
        let shown = text(answer.clone(), true).unwrap();
        assert!(shown.contains(
            "Never answered: a\u{fffd}[2Jb\u{fffd}Stuck\u{fffd}1m\u{fffd}c\u{fffd}\u{fffd}d\n"
        ));
        let json = json(&answer).unwrap();
        assert!(!json.chars().any(|c| c != '\n' && is_hidden(c)), "{json}");
        // It is still the same.
        assert_eq!(serde_json::from_str::<Value>(&json).unwrap(), answer);
    }

    #[test]
    fn parked_and_legacy_hidden_folds_do_not_conflict() {
        let fold = json!({
            "text": "1 pull request of yours parked",
            "note": "They stay parked until another person writes there.",
            "rows": [{
                "title": "Example 7",
                "name": "example/widget#7",
                "meta": "example/widget#7 · it has a conflict · parked just now",
                "url": "https://github.com/example/widget/pull/7",
            }],
        });
        for keys in [&["parked"][..], &["hidden"][..], &["parked", "hidden"][..]] {
            let mut value = answer();
            for key in keys {
                value[*key] = fold.clone();
            }
            let shown = text(value, true).unwrap();
            assert_eq!(
                shown.matches("1 pull request of yours parked").count(),
                1,
                "{keys:?}"
            );
            assert_eq!(shown.matches("Example 7").count(), 1, "{keys:?}");
        }
    }
}
