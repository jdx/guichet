//! The pages. `maud` escapes everything that is put into them.

use crate::Url;
use crate::desk::{MAX_TARGETS, Target};
use crate::github::{Behind, ChangedFile, Conclusion, Pull};
use crate::list::Opened;
use crate::risk::Risk;
use crate::text::plain;
use crate::view::{
    Approvals, Approved, Asked, Asks, Changes, Choice, Details, Going, Listing, Merged, Refused,
    State, Stopped,
};
pub use maud::Html as Markup;
use maud::{DOCTYPE, html};
use std::collections::BTreeSet;

pub const SCRIPT: &str = include_str!("page.js");
pub const CHOICE: &str = include_str!("choice.js");
pub const STYLE: &str = include_str!("page.css");

/// What the pages say about the program itself.
pub struct Site {
    /// Who can reach it, for the top of every page.
    pub reach: &'static str,
    /// The address of guichet's own page, to go back to. It is only a link.
    pub guichet: Option<Url>,
    /// The repositories that it is for.
    pub repositories: Vec<String>,
}

/// Longer titles and names are cut off.
const MAX: usize = 200;
/// Paths can be long, and the end of one matters.
const MAX_PATH: usize = 1000;
/// Folders, and files that deserve a closer look, that are named without opening
/// anything.
const MAX_NAMED: usize = 10;

/// Where the content of a page goes.
const HERE: &str = "THE-CONTENT-GOES-HERE";

/// What comes before and after the content of a page. The first part can be sent
/// before the content is known, and `reading` says what it waits for. The style
/// hides that once there is more, and the script adds the heading to the title.
pub fn around(reading: &str, site: &Site) -> (String, String) {
    shell("guichet approvals", Some(reading), site)
}

/// A whole page that doesn't have to wait for anything.
fn whole(title: &str, content: Markup, site: &Site) -> String {
    let (before, after) = shell(&format!("{title} · guichet approvals"), None, site);
    before + &main(title, content).into_string() + &after
}

fn shell(title: &str, reading: Option<&str>, site: &Site) -> (String, String) {
    let whole = html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (title) }
                link rel="stylesheet" href="/page.css";
                script src="/page.js" type="module" {}
            }
            body {
                div.wrap {
                    header.top {
                        strong { a href="/" { "guichet approvals" } }
                        span { (site.reach) }
                    }
                    @if let Some(reading) = reading {
                        div.reading role="status" {
                            h1 { "Reading " (reading) " from GitHub…" }
                            p { "This page only trusts what it reads itself, so it takes a few seconds." }
                        }
                    }
                    (HERE)
                }
                // What comes after the result of an approval.
                template #after { (back(site)) }
            }
        }
    }
    .into_string();
    let (before, after) = whole.split_once(HERE).unwrap_or((&whole, ""));
    (before.into(), after.into())
}

/// Names a page whose content the program remembers. The script sends it back with what
/// was chosen there.
pub fn remembered(id: &str) -> Markup {
    html! { span hidden data-page=(id) {} }
}

/// The content of a page.
fn main(title: &str, content: Markup) -> Markup {
    html! { main { h1 tabindex="-1" { (title) } (content) } }
}

pub fn failed(site: &Site) -> Markup {
    let text = "Nothing was approved or changed by that.";
    main("This page failed", html! { p { (text) } (back(site)) })
}

pub fn too_many(site: &Site) -> String {
    let text = format!("At most {MAX_TARGETS} pull requests fit in one confirmation.");
    whole("Too many", html! { p { (text) } (back(site)) }, site)
}

pub fn nothing(site: &Site) -> String {
    whole("Nothing is selected", back(site), site)
}

fn back(site: &Site) -> Markup {
    html! {
        p.buttons {
            @if let Some(guichet) = &site.guichet { a.button.main href=(guichet) { "Back to guichet" } }
            a.button href="/" { "Back to the list" }
        }
    }
}

fn try_again() -> Markup {
    // An empty address is the page itself.
    html! { a href="" { "Try again" } }
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// What is open, until the list is there. Whoever is in a hurry can look at one already.
pub fn opened(opened: &Opened) -> Markup {
    let pulls: Vec<_> = (opened.repositories.iter())
        .filter_map(|(repository, result)| Some((repository, &result.as_ref().ok()?.0)))
        .flat_map(|(repository, pulls)| pulls.iter().map(move |pull| (repository, pull)))
        .filter(|(_, pull)| pull.problem().is_none())
        .collect();
    html! {
        @if !pulls.is_empty() {
            div.reading {
                div role="status" {
                    h1 { (count(pulls.len(), "open pull request")) }
                    p.under { "Reading their files, CI and reviews from GitHub. That takes a few seconds…" }
                }
                ul {
                    @for (repository, pull) in pulls {
                        @let link = link(repository, pull.number);
                        li.result {
                            span { a.what href=(format!("/confirm?pr={link}")) { (repository) " #" (pull.number) } }
                            span.meta { "Its title says: " bdi { (plain(&pull.title, MAX)) } }
                        }
                    }
                }
            }
        }
    }
}

/// What still has to be set up, each with what is wrong with it. `None` is done.
#[derive(Default, serde::Deserialize)]
pub struct Setup {
    pub app: Option<String>,
    pub repositories: Option<String>,
    pub installed: Option<String>,
    pub passkey: Option<String>,
    /// This is optional, so it is only a step if something is wrong.
    pub when_done: Option<String>,
}

const GUIDE: &str = "https://guichet.jdx.dev/approvals/cloudflare#install";

pub fn setup(setup: &Setup) -> Markup {
    let settings = "In Cloudflare, open this Worker's settings and look for Variables and Secrets.";
    let steps = [
        (
            "The GitHub App's key",
            &setup.app,
            html! { (settings) " Set " code { "APP_ID" } " and " code { "APP_KEY" } "." },
        ),
        (
            "The repositories that this page is for",
            &setup.repositories,
            html! { (settings) " Set " code { "REPOSITORIES" } " to their names and ids." },
        ),
        (
            "The GitHub App in these repositories",
            &setup.installed,
            html! { "On GitHub, open the app's settings, choose Install App and select these repositories." },
        ),
        (
            "Your passkey",
            &setup.passkey,
            html! { a href="/enroll" { "The enrollment page" } " shows how to create one. Save what the command prints as " code { "PASSKEY" } "." },
        ),
    ];
    let when_done = (
        "Merge when it's done",
        &setup.when_done,
        html! { (settings) " Correct " code { "WHEN_DONE" } ", or remove it." },
    );
    let optional = setup.when_done.is_some().then_some(when_done);
    let steps: Vec<_> = steps.into_iter().chain(optional).collect();
    let open = steps.iter().filter(|(_, problem, _)| problem.is_some());
    let title = match open.count() {
        1 => "One step is left before you can approve",
        // Some of them can't be checked before the others are done.
        _ => "This page isn't set up yet",
    };
    // Only the first one that is open leads on.
    let next = steps.iter().position(|(_, problem, _)| problem.is_some());
    main(
        title,
        html! {
            ol.steps {
                @for (i, (name, problem, how)) in steps.iter().enumerate() {
                    li.result {
                        @match problem {
                            None => span.meta { "✓ " (name) },
                            Some(problem) => {
                                span.what { (name) }
                                span.careful { (plain(problem, MAX_PATH)) }
                                span { (how) }
                                @if Some(i) == next {
                                    span.buttons {
                                        @if i == 3 { a.button.main href="/enroll" { "Enroll your passkey" } }
                                        a.button href=(GUIDE) target="_blank" rel="noreferrer" { "Open the guide" }
                                        a.button href="" { "Check again" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            p.why { "A changed setting can take up to five minutes to arrive here." }
        },
    )
}

/// A page for [`setup`] by itself.
pub fn setup_page(problems: &Setup, site: &Site) -> String {
    let (before, after) = shell("Setup · guichet approvals", None, site);
    before + &setup(problems).into_string() + &after
}

/// What comes after the list of the hosted Worker.
pub fn by_link() -> Markup {
    html! {
        form.by-link action="/confirm" {
            label for="url" { "Or open one by its link" }
            div {
                input #url type="url" name="pr" required placeholder="https://github.com/example/widget/pull/42";
                button type="submit" { "Look at it" }
            }
            p.meta { a href="/enroll" { "Replace your passkey" } }
        }
    }
}

/// Everything that is open.
pub fn list(listing: &Listing, site: &Site) -> Markup {
    let (slipped, fine): (Vec<_>, Vec<_>) =
        (listing.merged.iter()).partition(|one| one.slipped.is_some());
    // Shown even if GitHub can't be read.
    let from_log = html! {
        @if let Some(problem) = &listing.log_problem {
            div.doubt role="status" {
                strong { "Some approvals may not be shown" }
                p { "Earlier commits can have approvals that aren't known here: " (plain(problem, MAX_PATH)) }
            }
        }
        @if !listing.stopped.is_empty() {
            section {
                h2 { "These need you" }
                p.why { "Your go-ahead for them ended. This page couldn't read everything about them." }
                ul { @for one in &listing.stopped { (stopped(one)) } }
            }
        }
        @if !slipped.is_empty() {
            section {
                h2 { "Look at these again" }
                p.why { "They were merged with your go-ahead, but something came too late to stop that." }
                ul { @for one in &slipped { (merged(one)) } }
            }
        }
    };
    if listing.down {
        return down(&listing.incomplete, from_log);
    }
    let (ready, later): (Vec<_>, Vec<_>) = listing.choices.iter().partition(|c| c.ready);
    let (behind, refused) = behind(&listing.refused);
    let doubts = !listing.incomplete.is_empty() || !refused.is_empty();
    let sure = !doubts && listing.unread.is_empty();
    let title = match ready.len() {
        0 if sure && later.is_empty() && behind.is_empty() => {
            "Nothing waits for your approval".into()
        }
        0 if sure => "Nothing is ready for your approval".into(),
        0 => "It isn't certain what waits for your approval".into(),
        n => format!(
            "{}{} {} for your approval",
            if sure { "" } else { "At least " },
            count(n, "pull request"),
            if n == 1 { "waits" } else { "wait" }
        ),
    };
    let (asking, unread): (Vec<_>, Vec<_>) =
        (listing.unread.iter()).partition(|one| one.asks.is_some());
    let nothing = sure
        && listing.choices.is_empty()
        && behind.is_empty()
        && listing.approved.is_empty()
        && listing.going.is_empty()
        && listing.merged.is_empty()
        && listing.elsewhere.is_empty();
    main(
        &title,
        html! {
            (from_log)
            @if doubts {
                (doubt("This isn't everything", listing.incomplete.iter().chain(refused)))
            }
            @if nothing {
                p { "No pull request is open in the repositories that this page is for." }
                @if let Some(guichet) = &site.guichet {
                    p.buttons { a.button href=(guichet) { "Back to guichet" } }
                }
            }
            @if !asking.is_empty() {
                section {
                    h2 { "These need you" }
                    p.why { "They are on top of others that this page didn't read. Their own page has all of them." }
                    ul { @for one in asking { (unread_row(one)) } }
                }
            }
            (summary(&ready))
            (sections(&ready, true))
            @if !listing.approved.is_empty() {
                section {
                    h2 { "Approved, not merged yet" }
                    ul { @for one in &listing.approved { (approved(one)) } }
                }
            }
            @if !listing.going.is_empty() {
                section {
                    h2 { "Merge when they're done" }
                    p.why { "You gave your go-ahead. If something needs you, they come back up." }
                    ul { @for one in &listing.going { (going(one)) } }
                }
            }
            @if !fine.is_empty() {
                details.fold {
                    summary { (fine.len()) " merged when done, in the last week" }
                    ul { @for one in &fine { (merged(one)) } }
                }
            }
            @if !later.is_empty() {
                details.fold open[ready.is_empty()] {
                    summary { (later.len()) " that " (are(later.len())) "n't ready" }
                    p.why { "You can approve them already. They merge only if CI passes." }
                    ul { @for choice in &later { (entry(choice, Pick::No, true, false)) } }
                }
            }
            @if !behind.is_empty() {
                details.fold open[ready.is_empty()] {
                    summary { (behind.len()) " that " (are(behind.len())) "n't up to date yet" }
                    (waiting(&behind))
                }
            }
            @if !unread.is_empty() {
                (fold(
                    &format!("{} that this page didn't read", unread.len()),
                    "It reads the files of the newest ones in each repository. Older ones and what is on top of them can be approved on their own page.",
                    html! { @for one in unread { (unread_row(one)) } },
                ))
            }
            @if !listing.elsewhere.is_empty() {
                (fold(
                    &format!("{} that can't be approved here", listing.elsewhere.len()),
                    "An approval is only for what goes into the default branch.",
                    html! {
                        @for one in &listing.elsewhere {
                            li.result {
                                span.what { (what(one)) }
                                span.meta { (plain(&one.reason, MAX_PATH)) }
                                @if one.standing.is_some() { span.careful { (standing(one)) } }
                            }
                        }
                    },
                ))
            }
            details.fold {
                summary { "Which repositories" }
                ul { @for repository in &site.repositories { li.result { (repository) } } }
            }
            @if !listing.choices.is_empty() { (dock(ticked(&ready))) }
        },
    )
}

/// Only what was asked for, and what that is on top of. `single` is whether that
/// was exactly one, so that there is nothing to choose.
pub fn confirm(asked: &Asked, single: bool, site: &Site) -> Markup {
    let Asked {
        choices,
        approved,
        refused,
    } = asked;
    if choices.is_empty() && !refused.is_empty() && refused.iter().all(|r| r.unavailable) {
        return down(refused, html! {});
    }
    let shown: Vec<_> = choices.iter().collect();
    let all = refused.len();
    let (behind, refused) = behind(refused);
    let title = match (choices.len(), approved.len(), all) {
        (0, _, 0) => "Already approved",
        (0, ..) if refused.is_empty() => "Not ready for your approval yet",
        (0, ..) => "Nothing can be approved here",
        (1, ..) => "Approve this pull request?",
        _ => "Approve these pull requests?",
    };
    let total = choices.len() + approved.len() + all;
    let left = match (refused.len(), total) {
        (1, 1) => "It isn't included".to_string(),
        (n, _) => format!("{n} of these {total} {}n't included", are(n)),
    };
    let targets: Vec<_> = choices.iter().map(|c| c.details.target.clone()).collect();
    main(
        title,
        html! {
            @if !refused.is_empty() { (doubt(&left, refused.into_iter())) }
            @if !behind.is_empty() { section { (waiting(&behind)) } }
            @if !approved.is_empty() {
                p.under {
                    "Already approved, so nothing is left to do: "
                    @for (i, one) in approved.iter().enumerate() {
                        @if i > 0 { ", " }
                        (name(one)) " (" (withdraw_link(&link(&one.repository, one.number))) ")"
                    }
                    "."
                }
            }
            (summary(&shown))
            @if choices.is_empty() {
                (back(site))
            } @else if single {
                section {
                    ul { @for choice in choices { (entry(choice, Pick::No, false, true)) } }
                    (from_others())
                }
                (dock(html! {
                    @if choices[0].details.can_wait && targets.len() == 1 {
                        (when_done(&targets, ""))
                    }
                    (button("approve", &targets, "Approve"))
                }))
            } @else {
                (sections(&shown, false))
                (dock(ticked(&shown)))
            }
        },
    )
}

/// `known` is what can be said without GitHub.
fn down(refused: &[Refused], known: Markup) -> Markup {
    main(
        "GitHub can't be read now",
        html! {
            p {
                "So this page can't show what you would approve, and nothing can be approved now. "
                "What you already approved still counts."
            }
            p.buttons { a.button.main href="" { "Try again" } }
            (known)
            // If GitHub did answer, trying again doesn't help.
            details.fold open[refused.iter().any(|one| !one.unavailable)] {
                summary { "What exactly failed" }
                ul { @for one in refused { (reason(one)) } }
            }
        },
    )
}

fn are(n: usize) -> &'static str {
    if n == 1 { "is" } else { "are" }
}

fn doubt<'a>(title: &str, refused: impl Iterator<Item = &'a Refused>) -> Markup {
    html! {
        div.doubt role="status" {
            strong { (title) }
            @for one in refused {
                p data-left=(plain(&one.what, MAX)) data-why="It couldn't be included" {
                    (what(one)) ": " (plain(&one.reason, MAX_PATH)) ". " (standing(one))
                }
            }
            p { (try_again()) }
        }
    }
}

/// Those that only wait for an update after a push below, and the others.
fn behind(refused: &[Refused]) -> (Vec<(&Refused, &Behind)>, Vec<&Refused>) {
    let others = refused.iter().filter(|one| one.behind.is_none()).collect();
    let behind = (refused.iter())
        .filter_map(|one| Some((one, one.behind.as_ref()?)))
        .collect();
    (behind, others)
}

fn waiting(all: &[(&Refused, &Behind)]) -> Markup {
    // The one that is behind says why, if it is here too.
    let is_here = |one: &Refused, number: u64| {
        let repository = |other: &Refused| other.pull.as_ref().map(|(name, _)| name.clone());
        (all.iter()).any(|(other, b)| {
            b.number == number && b.upper == number && repository(other) == repository(one)
        })
    };
    html! {
        p.why { "They can be approved once they contain the newest commits of what they are on top of." }
        ul {
            @for (one, behind) in all {
                li.result data-left=(one.what) data-why="It wasn't up to date yet" {
                    span.what { (one.what) }
                    span.meta { "Its title says: " bdi { (plain(&behind.title, MAX)) } }
                    span.meta {
                        @if behind.number == behind.upper { "Not ready: " (behind) "." }
                        @else if is_here(one, behind.upper) { "Waits for #" (behind.upper) "." }
                        @else { (behind) "." }
                    }
                    @if one.standing.is_some() { span.careful { (standing(one)) } }
                    @if let Some((repository, number)) = &one.pull {
                        span { a href=(link(repository, *number)) target="_blank" rel="noreferrer" { "Open on GitHub" } }
                    }
                }
            }
        }
    }
}

fn reason(one: &Refused) -> Markup {
    html! { li.result { span.what { (what(one)) } span.meta { (plain(&one.reason, MAX_PATH)) } } }
}

fn what(one: &Refused) -> Markup {
    html! {
        @match &one.pull {
            Some((repository, number)) => a href=(link(repository, *number)) target="_blank" rel="noreferrer" { (one.what) },
            None => bdi { (plain(&one.what, MAX)) },
        }
    }
}

fn standing(one: &Refused) -> Markup {
    html! {
        @if let (Some(standing), Some((repository, number))) = (one.standing, &one.pull) {
            (standing) ". " (withdraw_link(&link(repository, *number)))
        }
    }
}

/// Others that are behind a line.
fn fold(title: &str, why: &str, rows: Markup) -> Markup {
    html! {
        details.fold {
            summary { (title) }
            p.why { (why) }
            ul { (rows) }
        }
    }
}

/// One that has to be approved on its own page.
fn unread_row(one: &Refused) -> Markup {
    html! {
        li.result data-left=(one.what) data-why="This page didn't read it" {
            span.what { (what(one)) }
            @if let Some((target, asks)) = &one.asks { (needs_you(asks, target)) }
            @if one.standing.is_some() { span.careful { (standing(one)) } }
            @if let Some((repository, number)) = &one.pull {
                span { a href=(format!("/confirm?pr={}", link(repository, *number))) { "Look at it and approve" } }
            }
        }
    }
}

/// What is true for all of them. What isn't is said where it matters.
fn summary(choices: &[&Choice]) -> Markup {
    let n = choices.len();
    let states = || choices.iter().map(|c| &c.details.state);
    let passed = states().filter(|s| passed(s)).count();
    let quiet =
        states().all(|s| (s.reviews.as_ref()).is_ok_and(|r| r.changes_requested.is_empty()));
    let ci = match n {
        1 => "CI has passed".to_string(),
        n if n == passed => format!("CI has passed on all {n}"),
        n if states().any(|s| s.checks.as_ref().map_or(true, |c| c.unread.is_some())) => {
            format!(
                "CI isn't known to have passed on {} of these {n}",
                n - passed
            )
        }
        n => format!("CI hasn't passed on {} of these {n}", n - passed),
    };
    html! {
        @if n > 0 {
            p.under {
                @match (n > 1 || passed == 1, quiet) {
                    (true, true) => { (ci) ", and nobody has asked for changes. " }
                    (true, false) => { (ci) ". " }
                    (false, true) => "Nobody has asked for changes. ",
                    (false, false) => {}
                }
                "Read from GitHub just now."
            }
        }
    }
}

fn passed(state: &State) -> bool {
    (state.checks.as_ref())
        .is_ok_and(|c| c.passed > 0 && c.failed.is_empty() && c.running == 0 && c.unread.is_none())
}

/// What deserves a closer look is apart and not ticked. `alone` is whether each
/// one can also be approved by itself.
fn sections(choices: &[&Choice], alone: bool) -> Markup {
    let (careful, ordinary): (Vec<&Choice>, Vec<_>) = choices.iter().partition(|c| c.careful);
    html! {
        @if !careful.is_empty() {
            section {
                h2 { "Look closely" }
                p.why { "Not included until you tick them." }
                ul { @for choice in &careful { (entry(choice, Pick::Yes { ticked: false }, alone, false)) } }
                @if ordinary.is_empty() { (from_others()) }
            }
        }
        @if !ordinary.is_empty() {
            section {
                h2 { "Ordinary files" }
                @if ordinary.len() > MAX_TARGETS {
                    p.why { "Only the first " (MAX_TARGETS) " are ticked, because more don't fit in one confirmation." }
                }
                ul {
                    // What is below comes first, so this can't tear a stack apart.
                    @for (i, choice) in ordinary.iter().enumerate() {
                        (entry(choice, Pick::Yes { ticked: i < MAX_TARGETS }, alone, false))
                    }
                }
                (from_others())
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Pick {
    No,
    Yes { ticked: bool },
}

/// `open` is whether everything is shown at once.
fn entry(choice: &Choice, pick: Pick, alone: bool, open: bool) -> Markup {
    let Choice { details, with, .. } = choice;
    let Details {
        target,
        pull,
        below,
        changes,
        state,
        approved_before,
        can_wait,
        asks,
    } = details;
    let link = link(&target.repository, target.number);
    let id = id(target);
    let fixed = matches!(pick, Pick::No);
    let risks = changes.risks();
    let careful = changes.files.iter().filter(|(_, r)| !r.is_empty()).count();
    // The files that deserve a closer look are first.
    let (named, rest) = (changes.files).split_at(if open {
        careful
    } else {
        careful.min(MAX_NAMED)
    });
    let what = if named.is_empty() {
        "file"
    } else {
        "other file"
    };
    let head = html! {
        span.what { (name(target)) } " "
        span.meta { "+" (pull.additions) " −" (pull.deletions) }
        br;
        span.path { (folders(changes)) }
    };
    html! {
        // The page names what wasn't included afterwards. Boxes say that themselves.
        li.pull.pick[!fixed] data-left=[fixed.then(|| name(target))] data-why=[fixed.then_some("It isn't ready")] {
            @if let Pick::Yes { ticked } = pick {
                input type="checkbox" id=(id) autocomplete="off" checked[ticked]
                    data-target=(json(target))
                    data-with=(with.iter().map(self::id).collect::<Vec<_>>().join(" "))
                    data-name=(name(target))
                    data-risks=(labels(&risks));
            }
            div {
                @match pick {
                    Pick::Yes { .. } => label for=(id) { (head) },
                    Pick::No => div { (head) },
                }
                @if !risks.is_empty() {
                    p.careful { "Changes " strong { (labels(&risks)) } }
                    ul.files { @for (file, _) in named { (self::file(file)) } }
                    @if careful > named.len() {
                        p.careful { "and " (careful - named.len()) " more like these" }
                    }
                }
                p.meta { "Its title says: " bdi { (plain(&pull.title, MAX)) } }
                @if let Some(asks) = asks { (needs_you(asks, target)) }
                (on_top(below, with))
                @if choice.careful && risks.is_empty() && asks.is_none() {
                    p.careful { "What it is on top of deserves a closer look too" }
                }
                (facts(pull, state))
                @if let Some(standing) = state.standing(*approved_before) {
                    p.careful { (standing) ". " (withdraw_link(&link)) }
                }
                div.links {
                    details open[open] {
                        summary {
                            @if !rest.is_empty() { (count(rest.len(), what)) ", " }
                            "commit " (short(&target.commit))
                        }
                        (more(details))
                        ul.files { @for (file, _) in rest { (self::file(file)) } }
                    }
                    (changes_on_github(&link))
                    @if alone {
                        @let targets = choice.targets();
                        button.only type="button" data-action="approve" data-targets=(json(&targets)) {
                            @if targets.len() == 1 { "Approve just this one" }
                            @else { "Approve just these " (targets.len()) }
                        }
                        @if *can_wait { (when_done(std::slice::from_ref(target), "only")) }
                    }
                }
            }
        }
    }
}

/// What is worth knowing, but doesn't have to be seen every time.
fn more(details: &Details) -> Markup {
    let Details {
        target,
        pull,
        state,
        ..
    } = details;
    html! {
        p.meta { "Commit " span.path { (target.commit) } }
        p.meta {
            (count(pull.commits as usize, "commit")) " by "
            bdi { (plain(pull.author(), MAX)) } ", from "
            bdi.path { (plain(&pull.head.branch, MAX)) } " into "
            bdi.path { (plain(&pull.base.branch, MAX)) }
        }
        @if let Ok(reviews) = &state.reviews {
            @if !reviews.approved.is_empty() {
                p.meta { "Approved in a review by " bdi { (plain(&reviews.approved.join(", "), MAX)) } }
            }
            @if !reviews.commented.is_empty() {
                p.meta { "Comments by " bdi { (plain(&reviews.commented.join(", "), MAX)) } }
            }
        }
    }
}

/// One that has a go-ahead, and what it waits for.
fn going(one: &Going) -> Markup {
    let Going {
        one:
            Approved {
                target,
                pull,
                state,
                ended: _,
                stuck,
            },
        since,
        waits,
        marked,
        standing,
    } = one;
    let link = link(&target.repository, target.number);
    html! {
        li.pull {
            div {
                span.what { (name(target)) } " "
                span.meta { "commit " (short(&target.commit)) }
                p.meta { "Its title says: " bdi { (plain(&pull.title, MAX)) } }
                @if *stuck {
                    p.bad {
                        "Nothing has looked at it for more than 10 minutes"
                        @if *marked {
                            ". It may still count as approved, so it can merge. Withdraw it to stop that"
                        }
                    }
                }
                @if let Some(standing) = standing { p.careful { (standing) } }
                @if !waits.is_empty() {
                    p.meta { "Waits for: " bdi { (plain(&waits.join(", "), MAX_PATH)) } }
                }
                (facts(pull, state))
                div.links {
                    a href=(format!("/confirm?pr={link}")) { "Approve it right away" }
                    (withdraw_link(&link))
                    (changes_on_github(&link))
                    (since_then(target, since))
                }
            }
        }
    }
}

/// One whose go-ahead ended, without anything from GitHub.
fn stopped(one: &Stopped) -> Markup {
    let link = link(&one.repository, one.number);
    html! {
        li.pull {
            div {
                span.what { (one.repository) " #" (one.number) }
                p.careful { bdi { (plain(&one.why, MAX_PATH)) } }
                @if one.marked {
                    p.bad {
                        "It may still count as approved, so GitHub can merge it. "
                        "Turn off auto-merge on GitHub to stop that"
                    }
                }
                div.links {
                    a href=(format!("/confirm?pr={link}")) { "Look at it" }
                    (changes_on_github(&link))
                }
            }
        }
    }
}

/// One that was merged because of a go-ahead.
fn merged(one: &Merged) -> Markup {
    let Merged {
        target,
        at,
        since,
        slipped,
    } = one;
    html! {
        li.pull {
            div {
                span.what { (name(target)) } " "
                span.meta { "commit " (short(&target.commit)) ", " (at.strftime("%Y-%m-%d %H:%M UTC")) }
                @if let Some(slipped) = slipped { p.careful { (plain(slipped, MAX_PATH)) } }
                div.links {
                    (changes_on_github(&link(&target.repository, target.number)))
                    @if let Some(since) = since { (since_then(target, since)) }
                }
            }
        }
    }
}

/// A link to the changes after the go-ahead, if there are any.
fn since_then(target: &Target, since: &str) -> Markup {
    let commit = &target.commit;
    html! {
        @if since != commit {
            a href=(format!("https://github.com/{}/compare/{since}..{commit}", target.repository))
                target="_blank" rel="noreferrer" { "What changed since" }
        }
    }
}

fn approved(one: &Approved) -> Markup {
    let Approved {
        target,
        pull,
        state,
        ended,
        stuck,
    } = one;
    let link = link(&target.repository, target.number);
    html! {
        li.pull {
            div {
                span.what { (name(target)) } " "
                span.meta { "commit " (short(&target.commit)) }
                p.meta { "Its title says: " bdi { (plain(&pull.title, MAX)) } }
                @if let Some(why) = ended {
                    p.bad {
                        "Your go-ahead ended: " bdi { (plain(why, MAX_PATH)) }
                        ". It still counts as approved, so it can merge. Withdraw it to stop that"
                    }
                }
                @if *stuck {
                    p.bad {
                        "Nothing has looked at it for more than 10 minutes, but it can still merge. "
                        "Withdraw it to stop that"
                    }
                }
                @if passed(state) { p.meta { "CI has passed" } }
                (facts(pull, state))
                div.links { (withdraw_link(&link)) (changes_on_github(&link)) }
            }
        }
    }
}

/// The folders it changes. The files say that, not whoever wrote the title.
fn folders(changes: &Changes) -> String {
    let mut folders: Vec<&str> = Vec::new();
    for (file, _) in &changes.files {
        for path in [Some(&file.filename), file.previous_filename.as_ref()] {
            let folder = path.map(|path| match path.rfind('/') {
                Some(end) => &path[..=end],
                None => path,
            });
            folders.extend(folder.filter(|folder| !folders.contains(folder)));
        }
    }
    let named: Vec<_> = (folders.iter().take(MAX_NAMED))
        .map(|folder| plain(folder, MAX_PATH))
        .collect();
    let mut text = named.join(", ");
    if folders.len() > MAX_NAMED {
        text += &format!(" and {} more", folders.len() - MAX_NAMED);
    }
    text
}

fn labels(risks: &BTreeSet<Risk>) -> String {
    let labels: Vec<_> = risks.iter().map(|risk| risk.label()).collect();
    labels.join(", ")
}

/// Its size and its files are without what is below.
fn on_top(below: &[Pull], with: &[Target]) -> Markup {
    let numbers = |all: &mut dyn Iterator<Item = u64>| {
        let all: Vec<_> = all.map(|number| format!("#{number}")).collect();
        all.join(", ")
    };
    let together = match with.len() {
        0 if below.len() == 1 => ", which is approved already".to_string(),
        0 => ", which are approved already".into(),
        1 if below.len() == 1 => ", so both go together".into(),
        n if n == below.len() => format!(", so all {} go together", n + 1),
        _ => format!(
            ", so it goes together with {}",
            numbers(&mut with.iter().map(|t| t.number))
        ),
    };
    html! {
        @if !below.is_empty() {
            p.meta { "On top of " (numbers(&mut below.iter().map(|p| p.number))) (together) }
        }
    }
}

/// CI, reviews and whatever else is out of the ordinary.
fn facts(pull: &Pull, state: &State) -> Markup {
    html! {
        @match &state.checks {
            Err(e) => p.bad { "What CI says isn't known: " (plain(e, MAX)) },
            Ok(c) => {
                @if !c.failed.is_empty() {
                    p.bad { "CI failed: " bdi { (plain(&c.failed.join(", "), MAX)) } }
                } @else if c.running > 0 {
                    p.careful { "CI is still running, " (c.running) " left" }
                } @else if c.passed == 0 && c.unread.is_none() {
                    p.careful { "CI has no results" }
                }
                @if let Some(why) = &c.unread {
                    p.careful { "This page can't tell whether CI has passed, because commit statuses can't be read: " (plain(why, MAX)) }
                }
                @if c.mark == Some(Conclusion::Failure) { p.careful { "Its approval was withdrawn" } }
            }
        }
        @match &state.reviews {
            Err(e) => p.bad { "Reviews aren't known: " (plain(e, MAX)) },
            Ok(r) => @if !r.changes_requested.is_empty() {
                p.bad { "Changes requested by " bdi { (plain(&r.changes_requested.join(", "), MAX)) } }
            },
        }
        @if let Some(fork) = pull.fork() {
            p.careful { "From another repository, " bdi { (plain(fork, MAX)) } ", by " bdi { (plain(pull.author(), MAX)) } }
        }
        @if pull.draft { p.careful { "It is a draft" } }
        @if !pull.auto_merge() { p.meta { "Auto-merge is off, so someone has to merge it" } }
    }
}

fn file(file: &ChangedFile) -> Markup {
    html! {
        li {
            span {
                bdi.path { (plain(&file.filename, MAX_PATH)) }
                @if let Some(old) = &file.previous_filename {
                    " (was " bdi.path { (plain(old, MAX_PATH)) } ")"
                }
            }
            span.meta {
                @if file.status != "modified" { (plain(&file.status, MAX)) " " }
                "+" (file.additions) " −" (file.deletions)
            }
        }
    }
}

fn from_others() -> Markup {
    html! {
        p.why {
            "Warnings go by file names alone, so other files can still do harm. Titles, branches "
            "and file names come from whoever opened the pull request."
        }
    }
}

/// The bar at the bottom. It also says what happens after any button.
fn dock(button: Markup) -> Markup {
    html! {
        div.dock { span #said.meta role="status" {} (button) }
    }
}

/// Approves whatever is ticked. The script counts that and turns the button on.
fn ticked(choices: &[&Choice]) -> Markup {
    html! {
        @if !choices.is_empty() {
            button.main type="button" data-action="approve" data-max=(MAX_TARGETS) disabled { "Approve" }
        }
    }
}

/// The second button next to Approve.
fn when_done(targets: &[Target], class: &str) -> Markup {
    html! {
        button class=(class) type="button" data-action="when-done" data-targets=(json(targets)) {
            "Merge when it's done"
        }
    }
}

/// Why an earlier go-ahead is over.
fn needs_you(asks: &Asks, target: &Target) -> Markup {
    html! {
        p.careful {
            strong { "Your go-ahead doesn't cover it anymore: " }
            bdi { (plain(&asks.why.join(", "), MAX_PATH)) }
            ". " (since_then(target, &asks.commit))
        }
    }
}

/// Asks for the passkey for exactly these. More than one is counted.
fn button(action: &str, targets: &[Target], text: &str) -> Markup {
    html! {
        button.main type="button" data-action=(action) data-targets=(json(targets)) {
            (text) @if targets.len() > 1 { " " (targets.len()) }
        }
    }
}

/// `left` is how many approvals didn't fit.
pub fn withdraw(found: &[Approvals], left: usize, refused: &[Refused], site: &Site) -> Markup {
    let targets: Vec<_> = (found.iter()).flat_map(|a| a.targets.clone()).collect();
    if targets.is_empty() && !refused.is_empty() && refused.iter().all(|r| r.unavailable) {
        return down(refused, html! {});
    }
    let title = match targets.len() {
        0 => "There is nothing to withdraw",
        1 => "Withdraw this approval?",
        _ => "Withdraw these approvals?",
    };
    main(
        title,
        html! {
            @if !refused.is_empty() { (doubt("Not everything is included", refused.iter())) }
            @if targets.is_empty() {
                (back(site))
            } @else {
                p.under {
                    @if targets.len() == 1 { "It can't merge after that until you approve it again." }
                    @else { "They can't merge after that until you approve them again." }
                }
                @if left > 0 {
                    p.bad data-more {
                        (left) " more didn't fit. After these, "
                        a href="" { "load this page again" } " to withdraw them too."
                    }
                }
                section {
                    h2 { "Approvals" }
                    @for Approvals { pull, targets, on } in found {
                        @for target in targets {
                            div.result {
                                span.what { (name(target)) }
                                span.meta {
                                    "commit " (short(&target.commit))
                                    @if target.commit == pull.head.sha { ", the newest" }
                                    @else { ", an earlier one, which counts again if it comes back" }
                                }
                                @if !on.is_empty() {
                                    span.meta {
                                        "Included because it is on top of "
                                        (on.iter().map(|n| format!("#{n}")).collect::<Vec<_>>().join(", "))
                                        " and contains its changes"
                                    }
                                }
                                span.meta { "Its title says: " bdi { (plain(&pull.title, MAX)) } }
                            }
                        }
                    }
                }
                (dock(button("withdraw", &targets, "Withdraw")))
            }
        },
    )
}

pub fn new_passkey(site: &Site) -> String {
    whole(
        "Add a passkey",
        html! {
            p {
                "On the machine that runs this page, run " code { "guichet-approve add-passkey NAME" }
                ". It prints a code that works once."
            }
            form #add {
                label for="code" { "Code" }
                input #code type="text" name="code" autocomplete="off" autocapitalize="characters" spellcheck="false" required;
                div.buttons {
                    button.main type="submit" { "Add a passkey" }
                    span #said.meta role="status" {}
                }
            }
        },
        site,
    )
}

fn withdraw_link(link: &str) -> Markup {
    html! { a href=(format!("/confirm?action=withdraw&pr={link}")) { "Withdraw" } }
}

fn changes_on_github(link: &str) -> Markup {
    html! { a href=(format!("{link}/files")) target="_blank" rel="noreferrer" { "Changes on GitHub" } }
}

fn json<T: serde::Serialize + ?Sized>(value: &T) -> String {
    // Can't fail: it is only text and numbers.
    serde_json::to_string(value).unwrap_or_default()
}

fn name(target: &Target) -> String {
    format!("{} #{}", target.repository, target.number)
}

/// Repositories are from the configuration, so it has no spaces.
fn id(target: &Target) -> String {
    format!("{}#{}", target.repository, target.number)
}

fn link(repository: &str, number: u64) -> String {
    format!("https://github.com/{repository}/pull/{number}")
}

fn short(commit: &str) -> &str {
    commit.get(..10).unwrap_or(commit)
}
