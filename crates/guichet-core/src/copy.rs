//! A pull request as it was on GitHub at one moment, which everyone who asks for it shares.
//!
//! A copy can be out of date. If it says that something is still going on, that only costs
//! time. If it says that everything is finished, someone may act on it. So a copy that looks
//! finished is only used again if GitHub would have said that something changed, and none for more
//! than a few minutes.

use crate::{Blocker, COMMIT_SETTLES, Findings, Links, Need};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

/// A copy is used for this long while something is going on in it, or if GitHub sends events.
pub(crate) const LASTS: SignedDuration = SignedDuration::from_mins(5);
/// The same for whoever wants a fresh one.
pub const LASTS_IF_FRESH: SignedDuration = SignedDuration::from_mins(1);
/// Nobody makes guichet read a pull request again before this, whatever they ask for.
pub const READ_PAUSE: SignedDuration = SignedDuration::from_secs(10);
/// GitHub may not show a change yet when it sends the event.
pub(crate) const CHANGE_SETTLES: SignedDuration = SignedDuration::from_secs(10);
/// A repository without any event for this long may not send them anymore.
const EVENTS_LAST: SignedDuration = SignedDuration::from_hours(1);

/// When GitHub last sent events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rung {
    /// About the issue, pull request or discussion, or the commit of the copy.
    pub pull: Option<Timestamp>,
    /// About anything in its repository.
    pub repo: Option<Timestamp>,
}
/// A shorter part of a commit's name could mean another commit.
const SHORTEST_COMMIT: usize = 7;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullCopy {
    /// When guichet began to read it. Everything in here is from then or later.
    pub read_at: Timestamp,
    pub repo: String,
    /// GitHub's number for the repository. A copy from an older guichet has none.
    #[serde(default)]
    pub repo_id: i64,
    pub number: u64,
    pub title: String,
    pub url: String,
    /// `OPEN`, `CLOSED` or `MERGED`, like all names in capitals as GitHub writes them.
    pub state: String,
    pub draft: bool,
    pub mergeable: String,
    pub merge_state: String,
    /// `None` if no review is required.
    pub review: Option<String>,
    pub branch: String,
    pub onto: String,
    /// The newest commit, and a time at which it was there already.
    pub head: String,
    pub head_at: Timestamp,
    pub updated_at: Timestamp,
    /// The commit that it became, if it is merged. A copy from an older guichet has none.
    #[serde(default)]
    pub merge_commit: Option<String>,
    /// GitHub merges it by itself once nothing that it requires is left. `None` if the copy is from
    /// a guichet that didn't ask.
    #[serde(default)]
    pub auto_merge: Option<bool>,
    /// Whether it goes into the default branch, so that it isn't on top of another one.
    #[serde(default)]
    pub into_default: bool,
    /// What it links. `None` if guichet can't tell, or if the copy is from one that didn't ask.
    #[serde(default)]
    pub links: Option<Links>,
    /// Active workflows with no unfinished job in the check rollup.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_workflows: Vec<String>,
    pub checks: Vec<Check>,
    pub threads: Vec<Thread>,
    pub reviews: Vec<Review>,
    pub comments: Vec<Comment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// With the workflow's name, if it has one.
    pub name: String,
    /// Its result, or how far it is.
    pub state: String,
    pub ended: bool,
    #[serde(default)]
    pub started_at: Option<Timestamp>,
    /// When it ended. For a commit status, when it was set. A copy from an older guichet has none.
    #[serde(default)]
    pub ended_at: Option<Timestamp>,
    pub required: bool,
    pub url: Option<String>,
    /// The GitHub App that reports it.
    #[serde(default)]
    pub app: Option<String>,
    /// That app reviews. An older guichet doesn't say it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub reviewer: bool,
    /// It has ended without a review, and why, such as because the bot was at its limit. GitHub can
    /// count it as passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreviewed: Option<String>,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl Check {
    pub fn passed(&self) -> bool {
        self.ended && matches!(self.state.as_str(), "SUCCESS" | "NEUTRAL" | "SKIPPED")
    }

    pub fn failed(&self) -> bool {
        self.ended && !self.passed()
    }

    /// That the review didn't happen, in the same words as on the page.
    pub fn missing_review(&self) -> Option<Blocker> {
        let why = self.unreviewed.clone()?;
        let who = self.app.as_ref().unwrap_or(&self.name);
        Some(Blocker::Unreviewed(who.clone(), why))
    }
}

/// A review thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub resolved: bool,
    pub outdated: bool,
    pub path: String,
    pub line: Option<u64>,
    /// It is resolved, and someone else wrote in it after the user's last answer. Never in a stored
    /// copy, because it depends on who asks. An older Worker doesn't say it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unanswered: bool,
    pub posts: Vec<Post>,
}

/// What someone wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Post {
    pub id: Option<u64>,
    /// `None` if the account was deleted.
    pub by: Option<Author>,
    pub at: Timestamp,
    pub edited_at: Option<Timestamp>,
    pub url: String,
    pub body: String,
}

impl Post {
    pub fn changed_at(&self) -> Timestamp {
        self.edited_at.map_or(self.at, |edited| edited.max(self.at))
    }

    pub fn who(&self) -> &str {
        self.by.as_ref().map_or("ghost", |by| &by.name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Author {
    pub name: String,
    /// `User`, `Bot` or something else.
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub state: String,
    /// The commit that it is about.
    pub commit: Option<String>,
    #[serde(flatten)]
    pub post: Post,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    /// GitHub only shows it after a click.
    pub hidden: bool,
    #[serde(flatten)]
    pub post: Post,
}

/// Someone wants to read a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadRequest {
    pub link: String,
    /// Only if this is its newest commit. The beginning of its name is enough.
    #[serde(default)]
    pub commit: Option<String>,
    /// Not from a copy that is older than a minute.
    #[serde(default)]
    pub fresh: bool,
    /// Asked again and again until nothing is going on anymore. The answer says what is.
    #[serde(default)]
    pub wait: bool,
    /// Asked again and again, maybe for days, until someone has to act. The answer says what that
    /// could be.
    #[serde(default)]
    pub needs: bool,
    /// Not from a copy that is older than some seconds.
    #[serde(default)]
    pub latest: bool,
}

/// The answer to a [`ReadRequest`].
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum ReadAnswer {
    Read {
        pull: Box<PullCopy>,
        /// What isn't finished yet, for a request that waits. A Worker that doesn't know such
        /// requests leaves it out, which doesn't mean that all is finished.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waiting_for: Option<Vec<String>>,
        /// The checks that have failed, for a request that waits. Left out by an older Worker too,
        /// which doesn't mean that none has.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failed: Option<Vec<Need>>,
        /// What review bots have found, for a request that waits. Left out by an older Worker too.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        findings: Option<Findings>,
        /// What it may need from someone, for a request that asks for it. Left out by an older
        /// Worker too, which doesn't mean that it needs nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        needs: Option<Vec<Need>>,
    },
    /// Its newest commit is another one than the one asked for.
    OtherCommit { newest: String, read_at: Timestamp },
    /// Someone else has just asked, and guichet is still reading.
    Busy,
    /// guichet only reads what is public.
    Private,
    /// GitHub shows guichet no such pull request. It can be private too.
    Unknown,
}

/// Whether this can be the beginning of a commit's name.
pub fn is_commit(text: &str) -> bool {
    (SHORTEST_COMMIT..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

impl PullCopy {
    /// The same totals for the Ship list and an open diff.
    pub fn check_counts(&self) -> crate::CheckCounts {
        crate::CheckCounts {
            total: self.checks.len(),
            running: self.checks.iter().filter(|check| !check.ended).count(),
            failed: self.checks.iter().filter(|check| check.failed()).count(),
        }
    }

    pub fn is_at(&self, commit: &str) -> bool {
        is_commit(commit) && self.head.starts_with(&commit.to_ascii_lowercase())
    }

    pub fn is_open(&self) -> bool {
        self.state == "OPEN"
    }

    /// Checks and reviews of the newest commit may not have shown up yet.
    pub fn is_commit_new(&self) -> bool {
        self.is_open() && self.read_at < self.head_at + COMMIT_SETTLES
    }

    /// What was written before this was about an older commit. `head_at` can be much later, if
    /// nobody read the pull request right after the push.
    pub fn commit_began(&self) -> Timestamp {
        let checks = self.checks.iter().filter_map(|check| check.started_at);
        // A commit status only says when it was set last, but a review names its commit.
        let reviews = self.reviews.iter();
        let reviews = reviews.filter(|review| review.commit.as_ref() == Some(&self.head));
        let reviews = reviews.map(|review| review.post.at);
        checks.chain(reviews).fold(self.head_at, Timestamp::min)
    }

    /// Something is still going on, and nobody would take it for finished.
    pub fn is_unfinished(&self) -> bool {
        self.is_open()
            && (!self.pending_workflows.is_empty() || self.checks.iter().any(|check| !check.ended))
    }

    /// What isn't finished yet. `reviewers` are the apps that usually review there, and
    /// `ignored` is a check that waits for the user.
    pub fn waiting_for(&self, reviewers: &[String], ignored: &str, now: Timestamp) -> Vec<String> {
        if !self.is_open() {
            return Vec::new();
        }
        let checks = self.checks.iter();
        let checks = checks.filter(|check| !check.ended && check.name != ignored);
        let checks = checks.map(|check| check.name.clone());
        let workflows = self
            .pending_workflows
            .iter()
            .map(|name| format!("jobs for {name}"));
        checks
            .chain(workflows)
            .chain(self.may_start(reviewers, now))
            .collect()
    }

    /// The part of [`Self::waiting_for`] that can still bring findings of `reviewers`.
    pub fn reviewing(&self, reviewers: &[String], now: Timestamp) -> Vec<String> {
        if !self.is_open() {
            return Vec::new();
        }
        let is_reviewer = |app: &String| reviewers.iter().any(|r| r.eq_ignore_ascii_case(app));
        let checks = self.checks.iter().filter(|check| !check.ended);
        let checks = checks.filter(|check| check.app.as_ref().is_some_and(is_reviewer));
        let checks = checks.map(|check| check.name.clone());
        checks.chain(self.may_start(reviewers, now)).collect()
    }

    /// What has no check yet.
    fn may_start(&self, reviewers: &[String], now: Timestamp) -> Vec<String> {
        let mut waiting = Vec::new();
        // Nobody reviews a draft without being asked.
        for reviewer in reviewers.iter().filter(|_| !self.draft) {
            let is_from = |app: &String| app.eq_ignore_ascii_case(reviewer);
            if !(self.checks.iter()).any(|check| check.app.as_ref().is_some_and(is_from)) {
                waiting.push(format!("a review by {reviewer}"));
            }
        }
        if self.is_commit_new() || now < self.head_at + COMMIT_SETTLES {
            waiting.push("checks that start late, because the commit is new".into());
        }
        waiting
    }

    /// Whether only the user's approval is missing, as far as the checks and threads say.
    /// `approval` is the check for it, which isn't there before the first approval.
    pub fn lacks_only_approval(&self, approval: &str) -> bool {
        matches!(self.merge_state.as_str(), "BLOCKED" | "UNSTABLE")
            && !self.checks.iter().any(|c| c.name == approval && c.passed())
            && self.approval_checks_settled(approval)
    }

    /// A clean top can still have a required approval below it.
    pub fn can_approve_below(&self, approval: &str) -> bool {
        !self.into_default && self.merge_state == "CLEAN" && self.approval_checks_settled(approval)
    }

    fn approval_checks_settled(&self, approval: &str) -> bool {
        let others: Vec<_> = self.checks.iter().filter(|c| c.name != approval).collect();
        self.is_open()
            && !self.draft
            && !self.is_commit_new()
            && self.mergeable == "MERGEABLE"
            && !matches!(
                self.review.as_deref(),
                Some("CHANGES_REQUESTED" | "REVIEW_REQUIRED")
            )
            && self.pending_workflows.is_empty()
            && !others.is_empty()
            && others.iter().all(|check| check.passed())
            && self.threads.iter().all(|thread| thread.resolved)
    }

    /// Whether something is different in the other one, which is newer. While GitHub is still
    /// working out whether it can be merged, that is no change, but a conflict that it finds is.
    pub fn differs(&self, other: &Self) -> bool {
        let mut other = other.clone();
        other.read_at = self.read_at;
        other.updated_at = self.updated_at;
        // Whoever waits doesn't have to know of a better description.
        other.links.clone_from(&self.links);
        if self.head == other.head {
            other.head_at = self.head_at;
        }
        // Only one of them says it.
        if self.auto_merge.is_none() || other.auto_merge.is_none() {
            other.auto_merge = self.auto_merge;
        }
        let found_out = self.mergeable == "UNKNOWN" && other.mergeable != "CONFLICTING";
        if other.mergeable == "UNKNOWN" || found_out {
            other.mergeable.clone_from(&self.mergeable);
            other.merge_state.clone_from(&self.merge_state);
        }
        *self != other
    }

    /// Whether this copy answers the request. If not, guichet has to read again.
    ///
    /// Events come in bursts, so a copy that is only some seconds old answers in any case.
    pub fn answers(&self, request: &ReadRequest, rung: Rung, now: Timestamp) -> bool {
        // A copy from the future is as wrong as an old one.
        let age = now.duration_since(self.read_at).abs();
        if age < READ_PAUSE {
            return true;
        }
        if request.latest
            || (rung.pull).is_some_and(|rung_at| rung_at + CHANGE_SETTLES > self.read_at)
        {
            return false;
        }
        let commit = request.commit.as_deref();
        let lasts = match request.fresh {
            true => LASTS_IF_FRESH,
            false => LASTS,
        };
        let sends = (rung.repo).is_some_and(|at| now.duration_since(at) <= EVENTS_LAST);
        if request.needs {
            // There is no event for a conflict, so this is how late one can be noticed.
            let unknown = self.is_open() && self.mergeable == "UNKNOWN";
            let lasts = match request.fresh || unknown {
                true => LASTS_IF_FRESH,
                false => LASTS,
            };
            return age <= lasts && commit.is_none_or(|commit| self.is_at(commit));
        }
        if request.wait {
            // Before the end, there is another read anyway.
            let lasts = if sends { LASTS } else { LASTS_IF_FRESH };
            let settled = self.is_commit_new() && now >= self.head_at + COMMIT_SETTLES;
            return age <= lasts && !settled && commit.is_none_or(|commit| self.is_at(commit));
        }
        // There is no event for whether it can be merged.
        let is_settled = !self.is_commit_new() && !(self.is_open() && self.mergeable == "UNKNOWN");
        (self.is_unfinished() || sends && is_settled)
            && age <= lasts
            && commit.is_none_or(|commit| self.is_at(commit))
    }

    /// The same for someone who reads it: without anything that people don't see on GitHub.
    pub fn cleaned(mut self) -> Self {
        let lines = [&mut self.title, &mut self.branch, &mut self.onto];
        let checks = self.checks.iter_mut();
        let checks = checks.flat_map(|check| {
            let why = check.unreviewed.as_mut();
            [Some(&mut check.name), check.url.as_mut(), why]
        });
        let paths = self.threads.iter_mut().map(|thread| &mut thread.path);
        let lines = lines
            .into_iter()
            .chain(&mut self.pending_workflows)
            .chain(checks.flatten())
            .chain(paths);
        for line in lines {
            *line = visible_line(line);
        }
        let threads = self.threads.iter_mut().flat_map(|t| &mut t.posts);
        let reviews = self.reviews.iter_mut().map(|review| &mut review.post);
        let comments = self.comments.iter_mut().map(|comment| &mut comment.post);
        for post in threads.chain(reviews).chain(comments) {
            post.body = visible_text(&post.body);
        }
        self
    }
}

/// It controls the terminal, changes the direction of the text around it, or is invisible and
/// could hide something from people that an agent reads.
pub fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0e}' | '\u{feff}' | '\u{ffa0}'
            | '\u{e0000}'..='\u{e0fff}')
}

/// Whether the end of a text looks like code in Markdown. It goes on where it was, because a
/// text can have thousands of comments.
#[derive(Default)]
struct Code {
    seen: usize,
    line: usize,
    in_block: bool,
    in_line: bool,
}

impl Code {
    fn is_at_end(&mut self, text: &str) -> bool {
        for (at, c) in text[self.seen..].match_indices(['\n', '`']) {
            let at = self.seen + at;
            if c == "`" {
                self.in_line = !self.in_line;
                continue;
            }
            self.in_block ^= is_fence(&text[self.line..at]);
            self.in_line = false;
            self.line = at + 1;
        }
        self.seen = text.len();
        self.in_block || self.in_line || is_fence(&text[self.line..])
    }
}

/// Whether a block of code begins or ends with this line. Only its beginning is looked at.
fn is_fence(line: &str) -> bool {
    let line = line.as_bytes();
    let spaces = line.iter().take(64).take_while(|c| c.is_ascii_whitespace());
    let line = &line[spaces.count()..];
    line.starts_with(b"```") || line.starts_with(b"~~~")
}

/// A text without comments in HTML, which GitHub doesn't show. Bots keep their own data there.
///
/// GitHub does show them in code. What they say is left out there too, because hidden text could
/// be made to look like code, but a mark stays.
pub(crate) fn visible_text(text: &str) -> String {
    let mut left = text;
    let mut out = String::with_capacity(text.len());
    let mut code = Code::default();
    while let Some((before, after)) = left.split_once("<!--") {
        // `<!-->` and `<!--->` are whole comments.
        let short = after.strip_prefix('>').or_else(|| after.strip_prefix("->"));
        let end = || after.split_once("-->").map(|(_, after)| after);
        let Some(after) = short.or_else(end) else {
            break;
        };
        out.push_str(before);
        if code.is_at_end(&out) {
            out.push_str("<!-- … -->");
        }
        left = after;
    }
    out.push_str(left);
    out.retain(|c| matches!(c, '\n' | '\t') || !is_hidden(c));
    let mut lines: Vec<&str> = Vec::new();
    for line in out.lines().map(str::trim_end) {
        if !line.is_empty() || lines.last().is_some_and(|last| !last.is_empty()) {
            lines.push(line);
        }
    }
    lines.join("\n").trim_end().into()
}

/// Where a line begins a comment in HTML that has no end. GitHub hides everything from there on,
/// but not in code.
pub(crate) fn open_comment(text: &str) -> Option<usize> {
    let mut at = 0;
    let mut in_block = false;
    for line in text.split_inclusive('\n') {
        let start = line.trim_start_matches(' ');
        let is_code = in_block || line.len() - start.len() > 3;
        if !is_code && start.starts_with("<!--") && !text[at..].contains("-->") {
            return Some(at);
        }
        in_block ^= is_fence(line);
        at += line.len();
    }
    None
}

/// So much of a text is shown where there is only room for its beginning.
const BEGINNING: usize = 280;

/// How a text begins, on one line. Quotes of what someone else wrote are left out, unless there
/// is nothing else. `None` if nothing in it can be seen.
pub fn beginning(text: &str) -> Option<String> {
    let text = visible_text(text);
    let text = &text[..open_comment(&text).unwrap_or(text.len())];
    let words = |with_quotes: bool| {
        let lines = text.lines().map(str::trim_start);
        let lines = lines.filter(|line| (with_quotes || !line.starts_with('>')) && !is_fence(line));
        lines
            .flat_map(str::split_whitespace)
            .collect::<Vec<_>>()
            .join(" ")
    };
    let line = Some(words(false))
        .filter(|line| !line.is_empty())
        .unwrap_or_else(|| words(true));
    if line.chars().count() <= BEGINNING {
        return Some(line).filter(|line| !line.is_empty());
    }
    let cut: String = line.chars().take(BEGINNING - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

pub fn visible_line(text: &str) -> String {
    let text = text.replace(['\n', '\r', '\t'], " ");
    text.chars().filter(|c| !is_hidden(*c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_beginning_of_a_text_is_one_line_without_quotes() {
        for (text, seen) in [
            ("Thanks,\r\n\r\nit  works!", Some("Thanks, it works!")),
            ("> Does it work?\n\nIt does.", Some("It does.")),
            ("> Only a quote", Some("> Only a quote")),
            ("Fails:\n```sh\nwidget run\n```", Some("Fails: widget run")),
            ("<!-- a form -->\nHello\u{202e}\u{1b}[2J", Some("Hello[2J")),
            ("<!-- a form -->\n \n", None),
            ("Thanks!\n<!-- metadata\nhidden", Some("Thanks!")),
            ("<!-- metadata\nhidden", None),
            ("```\n<!-- a\n```\nIt fails.", Some("<!-- a It fails.")),
            (
                "Like:\n\n    <!-- a\n\nIt fails.",
                Some("Like: <!-- a It fails."),
            ),
            ("```\na\n```\n  <!-- metadata\nhidden", Some("a")),
            ("Is `<!--` or <!-- right?", Some("Is `<!--` or <!-- right?")),
            ("", None),
        ] {
            assert_eq!(beginning(text).as_deref(), seen, "{text:?}");
        }
        assert_eq!(beginning(&"é".repeat(280)), Some("é".repeat(280)));
        let long = format!("{} {}", "é".repeat(278), "é".repeat(9));
        assert_eq!(beginning(&long), Some(format!("{}…", "é".repeat(278))));
    }

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    const READ: i64 = 100_000;

    fn check(state: &str, ended: bool) -> Check {
        Check {
            name: "test".into(),
            state: state.into(),
            ended,
            started_at: None,
            ended_at: None,
            required: false,
            url: None,
            app: None,
            reviewer: false,
            unreviewed: None,
        }
    }

    fn copy(checks: Vec<Check>) -> PullCopy {
        PullCopy {
            read_at: at(READ),
            repo: "example/widget".into(),
            repo_id: 1,
            number: 7,
            title: "Example".into(),
            url: "https://github.com/example/widget/pull/7".into(),
            state: "OPEN".into(),
            draft: false,
            mergeable: "MERGEABLE".into(),
            merge_state: "CLEAN".into(),
            review: None,
            branch: "topic".into(),
            onto: "main".into(),
            head: "abcdef0123456789".into(),
            head_at: at(0),
            updated_at: at(0),
            merge_commit: None,
            auto_merge: Some(false),
            into_default: true,
            links: None,
            pending_workflows: Vec::new(),
            checks,
            threads: Vec::new(),
            reviews: Vec::new(),
            comments: Vec::new(),
        }
    }

    #[test]
    fn a_finished_copy_lasts_longer_where_events_arrive() {
        let finished = copy(vec![check("SUCCESS", true)]);
        let answers = |copy: &PullCopy, repo: Option<i64>, fresh, age| {
            let commit = Some("abcdef0".into());
            let request = ReadRequest {
                link: String::new(),
                commit,
                fresh,
                ..ReadRequest::default()
            };
            let rung = Rung {
                pull: None,
                repo: repo.map(|repo| at(READ + repo)),
            };
            copy.answers(&request, rung, at(READ + age))
        };
        for (repo, fresh, age, expected) in [
            (None, false, 10, false),
            (Some(-100), false, 300, true),
            (Some(-100), false, 301, false),
            (Some(-100), true, 60, true),
            (Some(-100), true, 61, false),
            // The last event of the repository is an hour old.
            (Some(-3500), false, 100, true),
            (Some(-3500), false, 101, false),
        ] {
            assert_eq!(
                answers(&finished, repo, fresh, age),
                expected,
                "{repo:?} {fresh} {age}"
            );
        }
        // Checks may still be missing, or GitHub doesn't know yet if it can be merged.
        let mut new = finished.clone();
        new.head_at = at(READ - 60);
        let mut unknown = finished;
        unknown.mergeable = "UNKNOWN".into();
        for mut copy in [new, unknown] {
            assert!(!answers(&copy, Some(0), false, 10));
            copy.state = "MERGED".into();
            assert!(answers(&copy, Some(0), false, 10));
        }
    }

    #[test]
    fn whoever_waits_hears_what_is_going_on() {
        let from = |app: &str, mut check: Check| {
            check.app = Some(app.into());
            check
        };
        let mut pull = copy(vec![
            check("IN_PROGRESS", false),
            from("Reviewer", check("NEUTRAL", true)),
        ]);
        let reviewers = ["reviewer".into(), "other".into()];
        let waiting =
            |pull: &PullCopy, ignored, age| pull.waiting_for(&reviewers, ignored, at(READ + age));
        let review = "a review by other";
        assert_eq!(waiting(&pull, "", 0), ["test", review]);
        assert_eq!(waiting(&pull, "test", 0), [review]);
        pull.draft = true;
        assert_eq!(waiting(&pull, "", 0), ["test"]);
        pull.head_at = at(READ);
        assert_eq!(waiting(&pull, "test", 0).len(), 1);
        assert_eq!(
            waiting(&pull, "test", 1000).len(),
            1,
            "it was read too early"
        );
        pull.state = "MERGED".into();
        assert_eq!(waiting(&pull, "", 0), [""; 0]);
    }

    #[test]
    fn a_review_is_over_before_the_other_checks() {
        let bot = |state, ended| Check {
            name: "Review".into(),
            app: Some("Reviewer".into()),
            ..check(state, ended)
        };
        let reviewers = ["reviewer".to_string(), "other".into()];
        let running = check("IN_PROGRESS", false);
        let mut pull = copy(vec![running.clone(), bot("IN_PROGRESS", false)]);
        let reviewing =
            |pull: &PullCopy, known: usize| pull.reviewing(&reviewers[..known], at(READ));
        assert_eq!(reviewing(&pull, 2), ["Review", "a review by other"]);
        assert_eq!(reviewing(&pull, 0), [""; 0]);
        pull.checks = vec![running, bot("NEUTRAL", true)];
        assert_eq!(reviewing(&pull, 1), [""; 0]);
        pull.head_at = at(READ);
        assert_eq!(reviewing(&pull, 1).len(), 1, "a bot may start late");
        pull.state = "MERGED".into();
        assert_eq!(reviewing(&pull, 2), [""; 0]);
    }

    #[test]
    fn a_commit_is_as_old_as_its_first_check() {
        let mut pull = copy(vec![check("SUCCESS", true), check("SUCCESS", true)]);
        pull.head_at = at(500);
        assert_eq!(pull.commit_began(), at(500));
        pull.checks[0].started_at = Some(at(300));
        pull.checks[1].started_at = Some(at(400));
        assert_eq!(pull.commit_began(), at(300));
        let review = |commit: &str, second| Review {
            state: "COMMENTED".into(),
            commit: Some(commit.into()),
            post: Post {
                id: None,
                by: None,
                at: at(second),
                edited_at: None,
                url: String::new(),
                body: String::new(),
            },
        };
        pull.reviews = vec![review("0123456", 100), review(&pull.head, 200)];
        assert_eq!(pull.commit_began(), at(200));
    }

    #[test]
    fn a_wait_doesnt_read_all_the_time() {
        let mut pull = copy(vec![check("SUCCESS", true)]);
        let request = ReadRequest {
            wait: true,
            ..ReadRequest::default()
        };
        let lasts = |pull: &PullCopy, request: &ReadRequest, repo| {
            let rung = Rung { pull: None, repo };
            let answers = |age: &i64| pull.answers(request, rung, at(READ + age));
            (0..1000).take_while(answers).count()
        };
        assert_eq!(lasts(&pull, &request, None), 61);
        assert_eq!(lasts(&pull, &request, Some(at(READ))), 301);
        // Once the commit isn't new anymore, it takes another read to know that.
        pull.head_at = at(READ - 200);
        assert_eq!(lasts(&pull, &request, Some(at(READ))), 100);
        let latest = ReadRequest {
            latest: true,
            ..request
        };
        assert_eq!(lasts(&pull, &latest, Some(at(READ))), 10);
    }

    #[test]
    fn only_the_approval_is_missing() {
        let mut ready = copy(vec![check("SUCCESS", true)]);
        ready.head_at = at(READ - 3600);
        ready.merge_state = "BLOCKED".into();
        assert!(ready.lacks_only_approval("approval"));
        let approval = |state, ended| Check {
            name: "approval".into(),
            ..check(state, ended)
        };
        // Someone took it back, or it is for the commit before.
        for (state, ended) in [("QUEUED", false), ("FAILURE", true)] {
            let mut pull = ready.clone();
            pull.checks.push(approval(state, ended));
            assert!(pull.lacks_only_approval("approval"));
        }
        type Change = fn(&mut PullCopy);
        let changes: [Change; 11] = [
            |pull| pull.state = "MERGED".into(),
            |pull| pull.draft = true,
            |pull| pull.head_at = at(READ),
            |pull| pull.mergeable = "UNKNOWN".into(),
            |pull| pull.merge_state = "BEHIND".into(),
            |pull| pull.review = Some("CHANGES_REQUESTED".into()),
            |pull| pull.review = Some("REVIEW_REQUIRED".into()),
            |pull| pull.checks.clear(),
            |pull| pull.checks.push(check("FAILURE", true)),
            |pull| pull.checks.push(check("QUEUED", false)),
            |pull| {
                pull.threads.push(Thread {
                    id: String::new(),
                    resolved: false,
                    outdated: false,
                    unanswered: false,
                    path: String::new(),
                    line: None,
                    posts: Vec::new(),
                });
            },
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut pull = ready.clone();
            change(&mut pull);
            assert!(!pull.lacks_only_approval("approval"), "{i}");
        }
        ready.checks.push(approval("SUCCESS", true));
        assert!(!ready.lacks_only_approval("approval"));
    }

    #[test]
    fn whoever_waits_for_days_asks_github_every_five_minutes() {
        let mut pull = copy(vec![check("SUCCESS", true)]);
        pull.head_at = at(READ - 200);
        let request = |commit: Option<&str>| ReadRequest {
            needs: true,
            commit: commit.map(Into::into),
            ..ReadRequest::default()
        };
        let lasts = |pull: &PullCopy, request: &ReadRequest, rung| {
            let answers = |age: &i64| pull.answers(request, rung, at(READ + age));
            (0..1000).take_while(answers).count()
        };
        // With events or without.
        let quiet = Rung::default();
        assert_eq!(lasts(&pull, &request(None), quiet), 301);
        let mut rung = Rung {
            pull: None,
            repo: Some(at(READ)),
        };
        assert_eq!(lasts(&pull, &request(None), rung), 301);
        // An event about it ends that early.
        rung.pull = Some(at(READ));
        assert_eq!(lasts(&pull, &request(None), rung), 10);
        assert_eq!(lasts(&pull, &request(Some("1234567")), quiet), 10);
        let fresh = ReadRequest {
            fresh: true,
            ..request(None)
        };
        assert_eq!(lasts(&pull, &fresh, quiet), 61);
        // GitHub was still working out whether there is a conflict.
        pull.mergeable = "UNKNOWN".into();
        assert_eq!(lasts(&pull, &request(None), quiet), 61);
    }

    #[test]
    fn a_change_is_more_than_another_read() {
        let one = copy(vec![check("SUCCESS", true)]);
        let mut other = one.clone();
        other.read_at = at(READ + 60);
        other.updated_at = at(READ + 30);
        other.mergeable = "UNKNOWN".into();
        other.merge_state = "UNKNOWN".into();
        assert!(!one.differs(&other));
        other.checks[0].state = "FAILURE".into();
        assert!(one.differs(&other));
        let mut other = one.clone();
        other.merge_state = "DIRTY".into();
        assert!(one.differs(&other));
        let mut unknown = one.clone();
        unknown.mergeable = "UNKNOWN".into();
        unknown.merge_state = "UNKNOWN".into();
        assert!(!unknown.differs(&one));
        other.mergeable = "CONFLICTING".into();
        assert!(unknown.differs(&other));

        let mut automatic = one.clone();
        automatic.auto_merge = Some(true);
        assert!(one.differs(&automatic) && automatic.differs(&one));
        // A copy from an older guichet doesn't say it.
        automatic.auto_merge = None;
        assert!(!one.differs(&automatic) && !automatic.differs(&one));

        let mut linked = one.clone();
        linked.links = Some(Links::default());
        assert!(!one.differs(&linked) && !linked.differs(&one));
    }

    /// For how many seconds the copy answers such a request.
    fn lasts(copy: &PullCopy, commit: Option<&str>, fresh: bool) -> i64 {
        let request = ReadRequest {
            link: String::new(),
            commit: commit.map(Into::into),
            fresh,
            ..ReadRequest::default()
        };
        let answers = |age: &i64| copy.answers(&request, Rung::default(), at(READ + age));
        (0..1000).take_while(answers).count() as i64
    }

    #[test]
    fn a_copy_that_looks_finished_is_read_again() {
        let running = copy(vec![check("SUCCESS", true), check("IN_PROGRESS", false)]);
        assert_eq!(lasts(&running, None, false), 301);
        assert_eq!(lasts(&running, None, true), 61);
        let request = ReadRequest::default();
        assert!(!running.answers(&request, Rung::default(), at(READ - 301)));
        // Something has changed since, or so shortly before that GitHub may not have shown it.
        for (pull, age, answers) in [
            (0, 9, true),
            (0, 10, false),
            (5, 20, false),
            (-9, 20, false),
            (-10, 20, true),
        ] {
            let rung = Rung {
                pull: Some(at(READ + pull)),
                repo: None,
            };
            assert_eq!(
                running.answers(&request, rung, at(READ + age)),
                answers,
                "{pull} {age}"
            );
        }
        for checks in [
            vec![],
            vec![check("SUCCESS", true)],
            vec![check("SUCCESS", true), check("FAILURE", true)],
        ] {
            assert_eq!(lasts(&copy(checks), None, false), 10);
        }
        // Nothing holds up a merge that has already happened.
        let mut merged = running;
        merged.state = "MERGED".into();
        assert_eq!(lasts(&merged, None, false), 10);
    }

    #[test]
    fn a_copy_from_before_a_push_isnt_used() {
        let running = copy(vec![check("QUEUED", false)]);
        assert_eq!(lasts(&running, Some("ABCDEF0"), false), 301);
        assert_eq!(lasts(&running, Some("abcdef1"), false), 10);
        assert!(running.is_at("abcdef0") && running.is_at(&running.head));
        for other in ["", "abcdef", "abcdefg", "abcdef01234567890"] {
            assert!(!running.is_at(other), "{other}");
        }
    }

    #[test]
    fn a_new_commit_may_have_more_checks_soon() {
        let mut copy = copy(Vec::new());
        assert!(!copy.is_commit_new());
        copy.head_at = at(READ - 299);
        assert!(copy.is_commit_new());
        copy.head_at = at(READ - 300);
        assert!(!copy.is_commit_new());
    }

    #[test]
    fn what_people_dont_see_is_left_out() {
        let text =
            "One<!-- secret\n -->\r\n\r\n\r\n\n  two\u{200b}\u{202e}\u{e0041}\u{1b}[2J\n<!-- open";
        assert_eq!(visible_text(text), "One\n\n  two[2J\n<!-- open");
        assert_eq!(visible_text("<!-- a --><!-- b -->"), "");
        for (text, seen) in [
            ("One<!--> two<!-- a -->", "One two"),
            ("<!--->\nOne\n<!-- a -->", "One"),
            ("Use `<!-- a -->` here<!-- b -->.", "Use `<!-- … -->` here."),
            (
                "```html\n<!-- a -->\n```\n<!-- b -->",
                "```html\n<!-- … -->\n```",
            ),
        ] {
            assert_eq!(visible_text(text), seen);
        }
        for fence in ["~~~", "  ~~~", "```"] {
            let seen = visible_text(&format!("{fence}<!-- a -->\nbody\n{fence}\n<!-- b -->"));
            assert_eq!(seen, format!("{fence}<!-- … -->\nbody\n{fence}"));
        }
        let many = format!(
            "`{}`\n~~~\n<!---->\n~~~\n<!---->`<!---->`",
            "<!---->".repeat(100_000)
        );
        assert_eq!(visible_text(&many).matches("<!-- … -->").count(), 100_002);
        // Emoji and other scripts stay as they are.
        assert_eq!(visible_text("é👩‍💻❤️\tن‌ک"), "é👩‍💻❤️\tن‌ک");
        let mut copy = copy(vec![check("SUCCESS", true)]);
        copy.title = "a\nCHECKS: all\u{200b}".into();
        copy.checks[0].name = "b\r\nc".into();
        copy.pending_workflows.push("CI\nnext\u{200b}".into());
        let copy = copy.cleaned();
        assert_eq!(copy.title, "a CHECKS: all");
        assert_eq!(copy.checks[0].name, "b  c");
        assert_eq!(copy.pending_workflows, ["CI next"]);
    }
}
