//! The pages. `maud` escapes everything that is put into them.

use crate::desk::Target;
use crate::github::{ChangedFile, Conclusion, Pull};
use crate::risk::Risk;
use crate::text::plain;
use crate::view::{Approvals, Changes, Details, Files, Listing, Row, Section, State};
use maud::{DOCTYPE, Html as Markup, html};

/// Longer titles and names are cut off.
const MAX: usize = 200;
/// Paths can be long, and the end of one matters.
const MAX_PATH: usize = 1000;
/// Files that the list names for each pull request.
const MAX_NAMED: usize = 5;

fn layout(title: &str, content: Markup) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (title) " · guichet approvals" }
                link rel="stylesheet" href="/page.css";
                script src="/page.js" defer {}
            }
            body {
                header { a href="/" { "guichet approvals" } }
                main { h1 { (title) } (content) }
            }
        }
    }
}

pub fn message(title: &str, text: &str) -> Markup {
    layout(
        title,
        html! { p { (text) } p { a href="/" { "Back to the list" } } },
    )
}

fn count(n: u64, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

pub fn list(listing: &Listing) -> Markup {
    let sections = || listing.repositories.iter().map(|(_, s)| s.as_ref());
    let none = sections().all(|s| s.is_ok_and(|s| s.rows.is_empty() && s.complete));
    let rows = || sections().flatten().flat_map(|s| &s.rows);
    let several = rows().filter(|row| row.waiting()).count() > 1;
    layout(
        "Waiting for approval",
        html! {
            @if let Some(problem) = &listing.log_problem {
                p.bad {
                    "Earlier commits can have approvals that aren't shown here: "
                    (plain(problem, MAX_PATH))
                }
            }
            @if none { p { "No pull request is open." } }
            form action="/confirm" method="get" {
                @for (repository, section) in &listing.repositories {
                    @match section {
                        Ok(section) if section.rows.is_empty() => {}
                        Ok(section) => (self::section(repository, section, several)),
                        Err(e) => {
                            h2 { (repository) }
                            p.bad { "Could not read this repository: " (plain(e, MAX_PATH)) }
                        }
                    }
                }
                @if several { button type="submit" { "Review the selected ones together" } }
            }
            @if rows().any(Row::waiting) { (from_others()) }
        },
    )
}

/// `several` is whether more than one can be selected.
fn section(repository: &str, section: &Section, several: bool) -> Markup {
    // A stack stays together, even if some of it is approved.
    let stack = |row: &Row| row.pull.stack.as_ref().map(|s| s.number);
    let waiting: Vec<_> = (section.rows.iter())
        .filter(|row| row.waiting())
        .filter_map(stack)
        .collect();
    let (first, rest): (Vec<_>, Vec<_>) = (section.rows.iter())
        .partition(|row| row.waiting() || stack(row).is_some_and(|s| waiting.contains(&s)));
    html! {
        h2 { (repository) }
        @if !section.complete { p.bad { "There are more open pull requests than this list shows." } }
        ul.pulls {
            @for row in first.into_iter().chain(rest) {
                @let link = link(repository, row.pull.number);
                li {
                    @if row.approved() {
                        span.good { "approved" } " "
                        (withdraw_link(&link))
                    } @else if row.approved_before {
                        span.warn { "an earlier commit is still approved" } " "
                        (withdraw_link(&link))
                    } @else if row.state.checks.is_err() {
                        span.warn { "it may already be approved" } " "
                        (withdraw_link(&link))
                    }
                    @if let Some(problem) = row.pull.problem() {
                        p.quiet { "Can't be approved: " (problem) }
                    }
                    label {
                        @if several && row.waiting() {
                            input type="checkbox" name="pr" value=(link);
                        }
                        strong { "#" (row.pull.number) } " "
                        code { (short(&row.pull.head.sha)) } " "
                        bdi { (plain(&row.pull.title, MAX)) }
                    }
                    (facts(&row.pull, &row.state))
                    @if row.waiting() { (approve_here(row, &link)) }
                }
            }
        }
    }
}

/// What it changes, and the button that approves it right away, together with
/// what is below.
fn approve_here(row: &Row, link: &str) -> Markup {
    let offered = !row.offer.is_empty();
    let text = match row.offer.as_slice() {
        [several @ .., last] if !several.is_empty() => {
            let several: Vec<_> = several.iter().map(|t| format!("#{}", t.number)).collect();
            format!(
                "Approve {} and #{} together",
                several.join(", "),
                last.number
            )
        }
        _ => "Approve".into(),
    };
    html! {
        @match &row.files {
            Files::Read(changes) => {
                p { (size(&row.pull)) }
                (on_top(&row.below))
                (incomplete(&row.pull, changes))
                (risky(changes, MAX_NAMED))
            }
            Files::Failed(e) => p.bad { "Its files aren't known: " (plain(e, MAX_PATH)) },
            Files::NotRead => p.quiet { "Its files weren't read for this list." },
        }
        @if offered { (button("approve", &row.offer, &text)) }
        p.links {
            a href=(format!("/confirm?pr={link}")) {
                @if offered { "All files" } @else { "Look at it and approve" }
            }
            " "
            a href=(link) target="_blank" rel="noreferrer" { "Open on GitHub" }
        }
    }
}

/// Asks for the passkey and shows what happened below.
fn button(action: &str, targets: &[Target], text: &str) -> Markup {
    // Can't fail: it is only text and numbers.
    let json = serde_json::to_string(targets).unwrap_or_default();
    html! {
        div.act {
            button type="button" data-action=(action) data-targets=(json) { (text) }
            p.status role="status" {}
            ul.outcomes {}
        }
    }
}

fn from_others() -> Markup {
    html! {
        p.quiet {
            "Everything here was read from GitHub. Titles, branches and file names were "
            "written by whoever opened the pull request."
        }
    }
}

fn withdraw_link(link: &str) -> Markup {
    html! { a href=(format!("/confirm?action=withdraw&pr={link}")) { "Withdraw" } }
}

fn mark(state: &State) -> Option<Conclusion> {
    state.checks.as_ref().ok()?.mark
}

/// Who wrote it, CI and reviews.
fn facts(pull: &Pull, state: &State) -> Markup {
    html! {
        div.facts {
            span { "by " bdi { (plain(pull.author(), MAX)) } }
            @if let Some(fork) = pull.fork() { span.warn { "from " bdi { (plain(fork, MAX)) } } }
            @if pull.draft { span.warn { "draft" } }
            @match &state.checks {
                Err(e) => span.bad { "CI unknown: " (plain(e, MAX)) },
                Ok(c) if !c.failed.is_empty() => span.bad {
                    "CI failed: " bdi { (plain(&c.failed.join(", "), MAX)) }
                },
                Ok(c) if c.running > 0 => span.warn { "CI running (" (c.running) " left)" },
                Ok(c) if c.passed > 0 => span.good { "CI passed (" (c.passed) ")" },
                Ok(_) => span.warn { "no CI results" },
            }
            @if mark(state) == Some(Conclusion::Failure) { span.warn { "approval was withdrawn" } }
            @match &state.reviews {
                Err(e) => span.bad { "Reviews unknown: " (plain(e, MAX)) },
                Ok(r) => {
                    @if !r.changes_requested.is_empty() {
                        span.bad { "changes requested by " bdi { (plain(&r.changes_requested.join(", "), MAX)) } }
                    }
                    @if !r.approved.is_empty() {
                        span.good { "review approved by " bdi { (plain(&r.approved.join(", "), MAX)) } }
                    }
                    @if !r.commented.is_empty() {
                        span { "comments by " bdi { (plain(&r.commented.join(", "), MAX)) } }
                    }
                }
            }
            @if pull.auto_merge() { span { "merges by itself once everything passes" } }
        }
    }
}

pub fn confirm(found: &[Details], refused: &[(String, String)]) -> Markup {
    let targets: Vec<_> = found.iter().map(|d| d.target.clone()).collect();
    let content = html! {
        @for details in found { (self::details(details)) }
        @if !found.is_empty() { (from_others()) }
    };
    let button = format!("Approve {}", count(found.len() as u64, "pull request"));
    confirmation(
        "Confirm the approval",
        "approve",
        &targets,
        &button,
        content,
        refused,
    )
}

/// `left` is how many approvals didn't fit, and `above` whether there are some
/// that nobody asked for, because they are on top of the others.
pub fn withdraw(
    found: &[Approvals],
    left: usize,
    above: bool,
    refused: &[(String, String)],
) -> Markup {
    let targets: Vec<_> = (found.iter()).flat_map(|a| a.targets.clone()).collect();
    let content = html! {
        @if left > 0 {
            p.bad { (left) " more didn't fit. Load this page again afterwards to withdraw them too." }
        }
        @if above {
            p {
                "Approvals of pull requests on top are included, because they cover the "
                "changes below them too."
            }
        }
        @for Approvals { pull, targets } in found.iter().filter(|a| !a.targets.is_empty()) {
            section.pull {
                @for (i, target) in targets.iter().enumerate() {
                    @if i == 0 { h2 { (target.repository) " #" (target.number) } }
                    p {
                        code.commit { (target.commit) }
                        @if target.commit == pull.head.sha { " the newest commit" }
                        @else { " an earlier commit, which counts again if it comes back" }
                    }
                }
                p.quiet { bdi { (plain(&pull.title, MAX)) } }
            }
        }
    };
    let button = format!("Withdraw {}", count(targets.len() as u64, "approval"));
    confirmation(
        "Withdraw the approval",
        "withdraw",
        &targets,
        &button,
        content,
        refused,
    )
}

/// What both pages share: what isn't included, and the button for the rest.
fn confirmation(
    title: &str,
    action: &str,
    targets: &[Target],
    text: &str,
    content: Markup,
    refused: &[(String, String)],
) -> Markup {
    layout(
        title,
        html! {
            @if targets.is_empty() && refused.is_empty() { p { "Nothing is selected." } }
            @if !refused.is_empty() {
                section.refused {
                    h2 { "Not included" }
                    ul { @for (what, reason) in refused {
                        li { bdi { (plain(what, MAX)) } ": " (plain(reason, MAX_PATH)) }
                    } }
                }
            }
            (content)
            @if !targets.is_empty() { (button(action, targets, text)) }
            p { a href="/" { "Back to the list" } }
        },
    )
}

fn details(details: &Details) -> Markup {
    let Details {
        target,
        pull,
        below,
        changes,
        state,
    } = details;
    let other: Vec<_> = (changes.files.iter())
        .filter(|(_, risks)| risks.is_empty())
        .collect();
    let what = if other.len() < changes.files.len() {
        "other file"
    } else {
        "file"
    };
    html! {
        section.pull {
            h2 { (target.repository) " #" (target.number) }
            p { a href=(link(&target.repository, target.number)) target="_blank" rel="noreferrer" { "Open on GitHub" } }
            dl {
                dt { "Commit" } dd { code.commit { (target.commit) } }
                dt { "Into" } dd { bdi { (plain(&pull.base.branch, MAX)) } }
                dt { "Size" } dd { (size(pull)) }
                dt { "Title" } dd { bdi { (plain(&pull.title, MAX)) } }
                dt { "Branch" } dd { bdi { (plain(&pull.head.branch, MAX)) } }
            }
            (facts(pull, state))
            (on_top(below))
            (incomplete(pull, changes))
            (risky(changes, usize::MAX))
            @if !other.is_empty() {
                details open[other.len() <= 20] {
                    summary { (count(other.len() as u64, what)) }
                    ul.files { @for (file, risks) in other { (self::file(file, risks)) } }
                }
            }
        }
    }
}

fn size(pull: &Pull) -> Markup {
    html! {
        "+" (pull.additions) " −" (pull.deletions) " in " (count(pull.changed_files, "file"))
        ", " (count(pull.commits, "commit"))
    }
}

/// The size and the files are without what is below.
fn on_top(below: &[Pull]) -> Markup {
    let numbers: Vec<_> = below.iter().map(|p| format!("#{}", p.number)).collect();
    html! {
        @if !below.is_empty() { p { "On top of " (numbers.join(", ")) "." } }
    }
}

fn incomplete(pull: &Pull, changes: &Changes) -> Markup {
    html! {
        @if !changes.complete {
            p.bad {
                "GitHub says that " (count(pull.changed_files, "file")) " changed, but lists "
                (changes.files.len()) ". What is missing can be anything, including workflows."
            }
        }
    }
}

/// The files that deserve a closer look. At most `max` are named.
fn risky(changes: &Changes, max: usize) -> Markup {
    let risks = changes.risks();
    let files: Vec<_> = (changes.files.iter())
        .filter(|(_, risks)| !risks.is_empty())
        .collect();
    html! {
        @if !risks.is_empty() {
            p.warn {
                "Changes "
                @for (i, risk) in risks.iter().enumerate() {
                    @if i > 0 { ", " } strong { (risk.label()) }
                }
            }
            ul.files {
                @for (file, risks) in files.iter().take(max) { (self::file(file, risks)) }
                @if files.len() > max { li { "and " (files.len() - max) " more like these" } }
            }
        }
    }
}

fn file(file: &ChangedFile, risks: &[Risk]) -> Markup {
    html! {
        li {
            bdi { code { (plain(&file.filename, MAX_PATH)) } }
            @if let Some(old) = &file.previous_filename {
                " (was " bdi { code { (plain(old, MAX_PATH)) } } ")"
            }
            " "
            span.quiet { (plain(&file.status, MAX)) " +" (file.additions) " −" (file.deletions) }
            @for risk in risks { " " span.warn { (risk.label()) } }
        }
    }
}

pub fn new_passkey() -> Markup {
    layout(
        "Add a passkey",
        html! {
            p { "Run " code { "guichet-approve add-passkey NAME" } " on the machine itself. It prints a code." }
            form #add {
                label { "Code " input #code name="code" autocomplete="off" autocapitalize="characters" spellcheck="false" required; }
                button type="submit" { "Add a passkey" }
                p.status role="status" {}
            }
        },
    )
}

fn link(repository: &str, number: u64) -> String {
    format!("https://github.com/{repository}/pull/{number}")
}

fn short(commit: &str) -> &str {
    commit.get(..10).unwrap_or(commit)
}
