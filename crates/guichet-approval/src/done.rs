//! Whether a pull request may merge with a go-ahead that was given earlier.
//!
//! The owner confirms "merge it when it's done" once. Commits that come later are only
//! covered if [`judge`] says so. Nothing in here asks GitHub, so every rule can be tested
//! by itself. What isn't certain is never a reason to merge: it means waiting, or asking
//! the owner.

use crate::risk::risks;
use guichet_core::reviews::{announced, has_findings, in_thread};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// Nothing may have changed for this long. GitHub and the bots need some time to show
/// everything about a change.
pub const QUIET: SignedDuration = SignedDuration::from_mins(2);

/// What the owner decides for a repository.
#[derive(Debug, Clone)]
pub struct Rules {
    /// The owner's login. Their agents use it too, so its word can't prove who wrote.
    pub owner: String,
    /// Checks that have to be there and pass, as `app:name`. Without this, the program
    /// couldn't tell CI that has finished from CI that hasn't begun.
    pub ci: Vec<String>,
    /// The review bots' apps. Each has to finish on the newest commit.
    pub reviewers: Vec<String>,
    /// Other bots, whose comments never matter.
    pub quiet_bots: Vec<String>,
    /// Paths that always need the owner. Everything that starts like this counts.
    pub careful: Vec<String>,
    /// How long a go-ahead lasts.
    pub lasts: SignedDuration,
    /// How long to wait for a review bot, or for an agent's word, before asking.
    pub patience: SignedDuration,
}

impl Rules {
    /// Whether this is the owner's account. A bot can have the same name.
    fn is_owner(&self, by: &Account) -> bool {
        // GitHub doesn't care about capital letters in a login.
        !by.bot && by.login.eq_ignore_ascii_case(&self.owner)
    }
}

/// What the owner confirmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoAhead {
    pub at: Timestamp,
    pub commit: String,
    pub changes: Vec<Change>,
    /// Everything that was written by then, from [`Post::key`].
    pub posts: BTreeSet<String>,
    /// The review threads that were resolved by then.
    pub resolved: BTreeSet<String>,
    /// [`Seen::for_others`] by then. What it says about that can be edited later.
    pub for_others: bool,
}

impl GoAhead {
    /// One for exactly what was just seen.
    pub fn new(seen: &Seen) -> Self {
        let threads = || seen.threads.iter();
        let remarks = threads().flat_map(|thread| &thread.posts);
        Self {
            at: seen.now,
            commit: seen.commit.clone(),
            changes: seen.changes.clone(),
            posts: seen.posts.iter().chain(remarks).map(Post::key).collect(),
            resolved: (threads().filter(|t| t.resolved))
                .map(|thread| thread.id.clone())
                .collect(),
            for_others: seen.for_others,
        }
    }
}

/// What a pull request does to one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    /// The old name of a renamed file.
    pub previous: Option<String>,
    pub status: String,
    /// The id of the file's content.
    pub blob: String,
    /// `None` if GitHub doesn't show it, as for binary and very large files.
    pub patch: Option<String>,
}

/// Who did something on GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// Without `[bot]`.
    pub login: String,
    /// Only a GitHub App is one. Anyone can choose a name that looks like it.
    pub bot: bool,
}

/// A comment or a review.
#[derive(Debug, Clone)]
pub struct Post {
    /// The end of its link, such as `issuecomment-5` or `pullrequestreview-7`.
    pub anchor: String,
    /// `None` for a deleted account.
    pub author: Option<Account>,
    pub at: Timestamp,
    pub edited_at: Option<Timestamp>,
    /// Someone else changed the text.
    pub edited_by_other: bool,
    pub body: String,
    /// The commit that a review or a comment on the code was written for.
    pub commit: Option<String>,
    pub review: bool,
    /// The [`Post::anchor`] of the review that a comment on the code came with.
    pub part_of: Option<String>,
}

impl Post {
    /// Another one after an edit, because that can say something new. The time alone isn't
    /// enough, because there can be two edits in the same second.
    pub fn key(&self) -> String {
        let digest = Sha256::digest(self.body.as_bytes());
        let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        match self.edited_at {
            Some(at) => format!("{}@{at}#{digest}", self.anchor),
            None => format!("{}#{digest}", self.anchor),
        }
    }

    /// When it got the text that it has now.
    pub fn written(&self) -> Timestamp {
        self.edited_at.unwrap_or(self.at).max(self.at)
    }

    fn by_bot(&self, names: &[String]) -> bool {
        (self.author.as_ref()).is_some_and(|by| by.bot && names.contains(&by.login))
    }
}

/// A discussion of a place in the code.
#[derive(Debug, Clone)]
pub struct Thread {
    pub id: String,
    pub resolved: bool,
    pub resolved_by: Option<Account>,
    /// The oldest one first.
    pub posts: Vec<Post>,
}

/// A check run, or a commit status, which has no app.
#[derive(Debug, Clone)]
pub struct Check {
    pub app: Option<String>,
    pub name: String,
    /// `None` until it has finished.
    pub conclusion: Option<String>,
    pub title: String,
    pub summary: String,
    pub finished_at: Option<Timestamp>,
}

/// Everything that one look at an open pull request found.
#[derive(Debug, Clone)]
pub struct Seen {
    pub now: Timestamp,
    /// What couldn't be read completely.
    pub unread: Vec<String>,
    pub commit: String,
    /// When the newest commit was first there, as far as the program knows.
    pub commit_since: Timestamp,
    /// When GitHub says that something changed last.
    pub updated_at: Timestamp,
    pub draft: bool,
    pub auto_merge: bool,
    /// `None` while GitHub doesn't know.
    pub mergeable: Option<bool>,
    /// It goes straight into the default branch, and isn't in a stack.
    pub into_default: bool,
    /// GitHub refuses to merge while a review thread is open. Only that stops a comment
    /// on the code that arrives after the mark.
    pub threads_block: bool,
    /// It comes from someone else, or is for an issue of someone else, or the program
    /// can't tell.
    pub for_others: bool,
    pub changes: Vec<Change>,
    /// Without the program's own mark.
    pub checks: Vec<Check>,
    pub posts: Vec<Post>,
    pub threads: Vec<Thread>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Not yet, for these reasons. It can get there without the owner.
    Wait(Vec<String>),
    /// The go-ahead is over, for these reasons. The caller has to remember that, because
    /// a reason can disappear, such as a comment that someone deletes.
    Ask(Vec<String>),
    /// Nothing stands in the way of marking [`Seen::commit`].
    Mark,
}

/// What an agent says about the commits after the go-ahead, in a comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Word {
    Covered,
    NeedsOwner,
}

/// Decide what the go-ahead means for what is there now.
pub fn judge(go: &GoAhead, seen: &Seen, rules: &Rules) -> Verdict {
    let mut ask: Vec<String> = Vec::new();
    let mut wait: Vec<String> = Vec::new();
    // Either becomes a question if it takes too long.
    let mut late: Vec<String> = Vec::new();

    for what in &seen.unread {
        ask.push(format!("GitHub didn't show everything: {what}"));
    }
    if seen.now < go.at || seen.now >= go.at + rules.lasts {
        ask.push("the go-ahead has expired".into());
    }
    if !seen.into_default {
        ask.push("it doesn't go straight into the default branch".into());
    }
    if !seen.threads_block {
        ask.push("no active ruleset requires review threads to be resolved".into());
    }

    words(go, seen, rules, &mut ask);
    let changed = changes(go, seen, rules, &mut ask);
    if changed {
        if go.for_others || seen.for_others {
            ask.push("it is someone else's work or for their issue, and it has changed".into());
        }
        match word(go, seen, rules) {
            Some(Word::Covered) => {}
            Some(Word::NeedsOwner) => ask.push("an agent says that it needs you".into()),
            None => late.push("no agent has said that the later changes are covered".into()),
        }
    } else if word(go, seen, rules) == Some(Word::NeedsOwner) {
        ask.push("an agent says that it needs you".into());
    }
    let open = seen.threads.iter().filter(|t| !t.resolved).count();
    if open > 0 {
        wait.push(format!("review threads that aren't resolved: {open}"));
    }
    closed_threads(go, seen, rules, &mut ask);
    unthreaded(go, seen, rules, &mut ask, &mut wait);
    checks(seen, rules, &mut wait, &mut late);

    if seen.draft {
        wait.push("it is a draft".into());
    }
    if !seen.auto_merge {
        wait.push("auto-merge is off".into());
    }
    match seen.mergeable {
        Some(true) => {}
        Some(false) => wait.push("it has a conflict".into()),
        None => wait.push("GitHub doesn't know yet if it can be merged".into()),
    }
    if seen.now < quiet_since(seen) + QUIET {
        wait.push("it has just changed".into());
    }

    // Before the go-ahead, nobody waited.
    if seen.now >= seen.commit_since.max(go.at) + rules.patience {
        ask.append(&mut late);
    } else {
        wait.append(&mut late);
    }
    if !ask.is_empty() {
        Verdict::Ask(ask)
    } else if !wait.is_empty() {
        Verdict::Wait(wait)
    } else {
        Verdict::Mark
    }
}

/// What a go-ahead for what is there now would excuse. Afterwards, the same things would
/// be a reason to ask the owner, so they have to be told.
pub fn excused(seen: &Seen, rules: &Rules) -> Vec<String> {
    let nothing = GoAhead {
        posts: BTreeSet::new(),
        resolved: BTreeSet::new(),
        ..GoAhead::new(seen)
    };
    let mut found = Vec::new();
    let mut open = Vec::new();
    words(&nothing, seen, rules, &mut found);
    if word(&nothing, seen, rules) == Some(Word::NeedsOwner) {
        found.push("an agent says that it needs you".into());
    }
    // Threads that are open still have to be resolved.
    closed_threads(&nothing, seen, rules, &mut found);
    unthreaded(&nothing, seen, rules, &mut found, &mut open);
    found.append(&mut open);
    let mut counted: Vec<(String, usize)> = Vec::new();
    for what in found {
        match counted.iter_mut().find(|(known, _)| *known == what) {
            Some((_, n)) => *n += 1,
            None => counted.push((what, 1)),
        }
    }
    let line = |(what, n)| {
        if n == 1 {
            what
        } else {
            format!("{what} ({n} times)")
        }
    };
    counted.into_iter().map(line).collect()
}

/// The last time that anything is known to have changed.
fn quiet_since(seen: &Seen) -> Timestamp {
    let threads = seen.threads.iter().flat_map(|thread| &thread.posts);
    let posts = seen.posts.iter().chain(threads);
    let posts = posts.map(Post::written);
    let checks = seen.checks.iter().filter_map(|check| check.finished_at);
    (posts.chain(checks))
        .chain([seen.commit_since, seen.updated_at])
        .max()
        .expect("there are two")
}

/// Look for what someone other than the owner and the review bots wrote.
fn words(go: &GoAhead, seen: &Seen, rules: &Rules, ask: &mut Vec<String>) {
    let threads = seen.threads.iter().flat_map(|thread| &thread.posts);
    for post in seen.posts.iter().chain(threads) {
        if go.posts.contains(&post.key()) {
            continue;
        }
        let Some(author) = &post.author else {
            ask.push("someone whose account is gone wrote something".into());
            continue;
        };
        if post.edited_by_other {
            ask.push(format!("someone changed what {} wrote", author.login));
        }
        if author.bot {
            if !post.by_bot(&rules.reviewers) && !post.by_bot(&rules.quiet_bots) {
                ask.push(format!("{}, an unknown bot, wrote something", author.login));
            }
        } else if !rules.is_owner(author) {
            ask.push(format!("{} wrote something", author.login));
        }
    }
}

/// Compare with what the owner confirmed. Returns whether anything is different.
fn changes(go: &GoAhead, seen: &Seen, rules: &Rules, ask: &mut Vec<String>) -> bool {
    let later = later_changes(&go.changes, &seen.changes);
    for change in &later {
        let path = &change.path;
        let names = [Some(path), change.previous.as_ref()];
        let mut names = names.into_iter().flatten();
        if names.clone().any(|name| needs_owner(name, rules)) || is_submodule(change) {
            ask.push(format!("a later change touches {path}"));
        } else if change.patch.is_none() {
            ask.push(format!("GitHub doesn't show the later change to {path}"));
        } else if names.any(|name| !go.changes.iter().any(|c| c.path == *name) && !is_minor(name)) {
            ask.push(format!("{path} wasn't changed before"));
        }
    }
    !later.is_empty()
}

/// What is different from `before`. A file that isn't changed anymore is there with its
/// old change.
pub fn later_changes<'a>(before: &'a [Change], now: &'a [Change]) -> Vec<&'a Change> {
    let gone = (before.iter()).filter(|old| !now.iter().any(|new| new.path == old.path));
    let new = now.iter().filter(|new| {
        let old = before.iter().find(|old| old.path == new.path);
        !old.is_some_and(|old| is_same(old, new))
    });
    new.chain(gone).collect()
}

/// Whether two changes of a file do the same. A rebase moves them to other lines, so
/// line numbers don't count, but the lines around them do.
fn is_same(old: &Change, new: &Change) -> bool {
    let lines = |patch: &str| -> Vec<String> {
        // In a patch, every line of the file has one more character in front.
        let line = |line: &str| if line.starts_with("@@") { "@@" } else { line }.to_string();
        patch.split('\n').map(line).collect()
    };
    let content = match (&old.patch, &new.patch) {
        (Some(old), Some(new)) => lines(old) == lines(new),
        (None, None) => old.blob == new.blob,
        _ => false,
    };
    content && old.status == new.status && old.previous == new.previous
}

fn is_submodule(change: &Change) -> bool {
    let mut lines = change.patch.iter().flat_map(|patch| patch.lines());
    lines.any(|line| {
        line.get(1..)
            .is_some_and(|l| l.starts_with("Subproject commit "))
    })
}

/// Directories and files that decide how agents and review bots work, or what is allowed.
const SETTINGS_DIRS: &[&str] = &[
    ".agents",
    ".claude",
    ".codex",
    ".cursor",
    ".devcontainer",
    ".entire",
    ".gemini",
    ".githooks",
    ".husky",
    ".vscode",
];
const SETTINGS_FILES: &[&str] = &[
    ".gitattributes",
    ".greptile.json",
    ".pre-commit-config.yaml",
    "agents.md",
    "bugbot.md",
    "claude.md",
    "gemini.md",
    "greptile.json",
    "hk.pkl",
    "skill.md",
    "socket.yml",
];
const SETTINGS_WORDS: &[&str] = &[
    ".coderabbit",
    "allowlist",
    "deny.toml",
    "lefthook",
    "permission",
    "renovate",
    "sandbox",
    "secret",
    "security",
];

/// Whether a later change of this file always needs the owner. It goes by the name only,
/// like [`risks`].
fn needs_owner(path: &str, rules: &Rules) -> bool {
    let lower = path.to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or_default();
    !risks(path).is_empty()
        || lower.split('/').any(|part| SETTINGS_DIRS.contains(&part))
        || SETTINGS_FILES.contains(&name)
        || SETTINGS_WORDS.iter().any(|word| lower.contains(word))
        || (rules.careful.iter()).any(|start| lower.starts_with(&start.to_lowercase()))
}

/// Tests and text, which a fix may add. Only by names that can't be much else.
fn is_minor(path: &str) -> bool {
    let lower = path.to_lowercase();
    let (dirs, name) = lower.rsplit_once('/').unwrap_or(("", &lower));
    let is_text = [".md", ".mdx", ".rst", ".adoc"]
        .iter()
        .any(|end| name.ends_with(end));
    let in_tests = dirs
        .split('/')
        .any(|dir| ["test", "tests", "__tests__", "testdata", "fixtures", "e2e"].contains(&dir));
    let stem = name.split('.').next().unwrap_or_default();
    let is_test = stem == "tests"
        || stem.ends_with("_test")
        || stem.starts_with("test_")
        || name.contains(".test.")
        || name.contains(".spec.");
    is_text || in_tests || is_test
}

/// The newest word of an agent since the go-ahead. It has to be about the newest commit,
/// except that one which asks for the owner always counts.
///
/// The first line is `guichet: COMMIT is covered by the go-ahead` or
/// `guichet: COMMIT needs a new go-ahead`. The rest says why.
fn word(go: &GoAhead, seen: &Seen, rules: &Rules) -> Option<Word> {
    let mut found = None;
    for post in seen.posts.iter().filter(|post| !post.review) {
        let by_owner = (post.author.as_ref()).is_some_and(|by| rules.is_owner(by));
        if !by_owner || go.posts.contains(&post.key()) {
            continue;
        }
        let (first, why) = post
            .body
            .trim()
            .split_once('\n')
            .unwrap_or((&post.body, ""));
        let Some((commit, says)) =
            (first.trim().strip_prefix("guichet: ")).and_then(|rest| rest.split_once(' '))
        else {
            continue;
        };
        match says {
            "needs a new go-ahead" => return Some(Word::NeedsOwner),
            "is covered by the go-ahead" if commit == seen.commit && !why.trim().is_empty() => {
                found = Some(Word::Covered);
            }
            _ => {}
        }
    }
    found
}

/// Whether the owner's account says that a finding is fixed, and not that it won't be.
fn says_fixed(body: &str) -> bool {
    let start = body.trim_start().to_lowercase();
    let first: String = start.chars().take_while(|c| c.is_alphanumeric()).collect();
    first == "fixed"
}

/// The posts that were written last. GitHub's times have no fractions, so there can be
/// several, and any of them could be the last word.
fn newest<'a>(posts: impl Iterator<Item = &'a Post> + Clone) -> Vec<&'a Post> {
    let last = posts.clone().map(Post::written).max();
    posts.filter(|post| Some(post.written()) == last).collect()
}

/// Look for threads that were resolved without a reason that counts.
fn closed_threads(go: &GoAhead, seen: &Seen, rules: &Rules, ask: &mut Vec<String>) {
    for thread in seen.threads.iter().filter(|thread| thread.resolved) {
        let known = (thread.posts.iter()).all(|post| go.posts.contains(&post.key()));
        if !(known && go.resolved.contains(&thread.id)) && !is_settled(thread, seen, rules) {
            ask.push("a review thread was closed without a fix or the reviewer's agreement".into());
        }
    }
}

/// Look for findings that have no thread. The answer has to link to where they are.
fn unthreaded(
    go: &GoAhead,
    seen: &Seen,
    rules: &Rules,
    ask: &mut Vec<String>,
    wait: &mut Vec<String>,
) {
    let by_owner = |post: &Post| (post.author.as_ref()).is_some_and(|by| rules.is_owner(by));
    for post in (seen.posts.iter()).filter(|post| post.by_bot(&rules.reviewers)) {
        if go.posts.contains(&post.key())
            || (!has_findings(&post.body, post.review)
                && (!post.review || has_its_threads(post, seen)))
        {
            continue;
        }
        let name = post.author.as_ref().map_or("", |by| &by.login);
        // A link to what wasn't changed is always later, also in the same second.
        let is_after = |answer: &Post| {
            answer.written() > post.written()
                || (post.edited_at.is_none() && answer.written() == post.written())
        };
        let answers = (seen.posts.iter())
            .filter(|answer| by_owner(answer) && is_after(answer))
            .filter(|answer| links_to(&answer.body, &post.anchor));
        let answers = newest(answers);
        if answers.is_empty() {
            wait.push(format!("{name} wrote findings without a thread"));
            continue;
        }
        let newer = post
            .commit
            .as_ref()
            .is_some_and(|commit| *commit != seen.commit);
        if !newer || !answers.iter().all(|answer| says_fixed(&answer.body)) {
            ask.push(format!("findings of {name} without a thread weren't fixed"));
        }
    }
}

/// Whether every finding that CodeRabbit announces in `post` is in a thread that began with
/// it, open or resolved. If the numbers differ, one may be without a thread.
fn has_its_threads(post: &Post, seen: &Seen) -> bool {
    let first = seen
        .threads
        .iter()
        .filter_map(|thread| thread.posts.first());
    let own = first.filter(|first| {
        first.author == post.author && first.part_of.as_ref() == Some(&post.anchor)
    });
    let announced = announced(&post.body);
    announced == 0 || own.map(|first| in_thread(&first.body)).sum::<usize>() == announced
}

/// `anchor` is the whole end of a link in `text`, and not only the start of a longer one.
fn links_to(text: &str, anchor: &str) -> bool {
    (text.match_indices(anchor)).any(|(at, _)| {
        let next = text[at + anchor.len()..].chars().next();
        !next.is_some_and(|c| c.is_ascii_digit())
    })
}

/// Whether a resolved thread is done without the owner. An agent can resolve any of them.
fn is_settled(thread: &Thread, seen: &Seen, rules: &Rules) -> bool {
    let is_owner = |by: &Account| rules.is_owner(by);
    let others = |post: &&Post| !post.author.as_ref().is_some_and(is_owner);
    // Whoever began it, and any review bot, because one can write a finding into the thread
    // of someone else or of the owner. Words of others there are looked for in `words`.
    let began = thread.posts.iter().take(1).filter(others);
    let bots = (thread.posts.iter().skip(1)).filter(|post| post.by_bot(&rules.reviewers));
    !thread.posts.is_empty()
        && (began.chain(bots)).all(|post| {
            (post.author.as_ref()).is_some_and(|author| is_settled_for(author, thread, seen, rules))
        })
}

/// Whether nothing is left of what `author` wrote in a resolved thread.
fn is_settled_for(author: &Account, thread: &Thread, seen: &Seen, rules: &Rules) -> bool {
    if thread.resolved_by.as_ref() == Some(author) {
        return true;
    }
    if !(author.bot && rules.reviewers.contains(&author.login)) {
        return false;
    }
    let is_owner = |by: &Account| rules.is_owner(by);
    let by_author = || (thread.posts.iter()).filter(|post| post.author.as_ref() == Some(author));
    // CodeRabbit writes these into its own comments. What it said last counts, because it
    // can change its mind.
    let agreed = newest(by_author()).iter().all(|post| {
        !post.edited_by_other
            && ["<review_comment_addressed>", "<review_comment_withdrawn>"]
                .iter()
                .any(|mark| post.body.contains(mark))
    });
    // The bot looks at the fix again, because it reviews the newer commit.
    // An edit can say something new, so the last word isn't always the last comment.
    let answered = (newest(thread.posts.iter()).iter())
        .all(|last| last.author.as_ref().is_some_and(is_owner) && says_fixed(&last.body));
    // The answer can't be about something that the bot found in the newest commit.
    let fixed = answered
        && by_author().all(|post| {
            post.commit
                .as_ref()
                .is_some_and(|commit| *commit != seen.commit)
        });
    agreed || fixed
}

fn checks(seen: &Seen, rules: &Rules, wait: &mut Vec<String>, late: &mut Vec<String>) {
    let app = |check: &Check| check.app.clone().unwrap_or_default();
    for name in &rules.reviewers {
        let mut runs = seen.checks.iter().filter(|c| c.app.as_ref() == Some(name));
        if !runs.clone().any(|_| true) {
            late.push(format!("{name} hasn't reviewed the newest commit"));
        } else if !runs.all(is_reviewed) {
            late.push(format!("{name} hasn't finished its review"));
        }
    }
    // One that is required has to pass, also if it is from a review bot.
    let required = |c: &Check| rules.ci.contains(&format!("{}:{}", app(c), c.name));
    // A completed review below the confidence threshold still blocks approval.
    let others = || {
        seen.checks
            .iter()
            .filter(|c| !rules.reviewers.contains(&app(c)) || required(c) || failed_score(c))
    };
    for wanted in &rules.ci {
        if !others().any(|c| c.app.is_some() && format!("{}:{}", app(c), c.name) == *wanted) {
            wait.push(format!("the check {wanted} hasn't begun"));
        }
    }
    for check in others() {
        match check.conclusion.as_deref() {
            Some("success") => {}
            // What has to pass can't be left out.
            Some("neutral" | "skipped")
                if !rules.ci.contains(&format!("{}:{}", app(check), check.name)) => {}
            None => wait.push(format!("{} is still running", check.name)),
            Some(_) => wait.push(format!("{} hasn't passed", check.name)),
        }
    }
}

fn failed_score(check: &Check) -> bool {
    check.conclusion.as_deref() == Some("failure")
        && guichet_core::reviews::below_threshold(
            check.app.as_deref().unwrap_or_default(),
            &check.title,
        )
}

/// Whether the check of a review bot means that it has reviewed the commit.
///
/// The conclusion doesn't tell. CodeRabbit is `neutral` when it is rate-limited, and
/// Bugbot when it has findings. So only what is known to mean a review is one.
fn is_reviewed(check: &Check) -> bool {
    match check.conclusion.as_deref() {
        Some("success") => true,
        Some("failure") => failed_score(check),
        // Bugbot. Its findings have threads.
        Some("neutral") => ["completed review", "no file changed since the last review"]
            .iter()
            .any(|result| check.summary.contains(result)),
        // CodeRabbit, if there is nothing that it reviews.
        Some("skipped") => check.title == "No files to review",
        _ => false,
    }
}

#[cfg(test)]
mod tests;
