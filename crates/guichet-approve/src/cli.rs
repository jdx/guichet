use crate::config::{Config, KEY_FILE};
use crate::desk::Desk;
use crate::github::{ISSUES, PERMISSIONS};
use crate::journal;
use crate::look::look;
use crate::passkeys::{INVITATION_TIME, Passkeys, grouped};
use crate::view::Cache;
use crate::web::{self, App};
use crate::{Clock, files};
use guichet_approval::done::{GoAhead, Verdict, judge};
use guichet_approval::text::plain;
use jdx_err::{Result, WrapErr, bail, bail_exit, err};
use jiff::Timestamp;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// Marks commits as approved on GitHub after a passkey confirms them
#[derive(Debug, usage_rs::Cli)]
#[usage(
    name = "guichet-approve",
    version = env!("CARGO_PKG_VERSION"),
    unknown_flags = "error",
    arg_required_else_help
)]
pub struct Cli {
    #[usage(subcommand)]
    command: Commands,
}

#[derive(Debug, usage_rs::Subcommands)]
enum Commands {
    Serve(Serve),
    EnrollWorker(EnrollWorker),
    Check(Check),
    Look(LookAt),
    AddPasskey(AddPasskey),
    RemovePasskey(RemovePasskey),
    Passkeys(ListPasskeys),
    Log(ShowLog),
}

/// Enroll a passkey for a self-hosted approval Worker
#[derive(Debug, usage_rs::Args)]
struct EnrollWorker {
    /// The exact HTTPS origin of your Worker
    origin: String,
}

/// Serve the approval page
#[derive(Debug, usage_rs::Args)]
struct Serve {}

/// Check the configuration, and that the app can do what it needs and no more
///
/// Exits with 1 if something is wrong.
#[derive(Debug, usage_rs::Args)]
struct Check {}

/// Show what "merge it when it's done" would wait for
///
/// It only reads. What it shows is for a go-ahead that is given now.
#[derive(Debug, usage_rs::Args)]
struct LookAt {
    /// The link to the pull request
    link: String,
}

/// Allow one passkey to be added on the page
///
/// Prints a code for the page and waits until it was used.
#[derive(Debug, usage_rs::Args)]
struct AddPasskey {
    /// What to call it, such as the device it is on
    name: String,
}

/// Remove a passkey, so that it can't approve anything anymore
#[derive(Debug, usage_rs::Args)]
struct RemovePasskey {
    name: String,
}

/// List the passkeys
#[derive(Debug, usage_rs::Args)]
struct ListPasskeys {}

/// Show what was approved, when and with which passkey
#[derive(Debug, usage_rs::Args)]
struct ShowLog {}

pub fn run() -> Result<()> {
    let command = Cli::parse().command;
    if let Commands::EnrollWorker(args) = &command {
        return enroll_worker(&args.origin);
    }
    let config = Config::load()?;
    let clock: Clock = Arc::new(Timestamp::now);
    let passkeys = Passkeys::new(&config.dir, clock.clone());
    match command {
        Commands::EnrollWorker(_) => unreachable!(),
        Commands::Serve(_) => serve(desk(config, &clock)?, clock)?,
        Commands::Check(_) => return check(&desk(config, &clock)?),
        Commands::Look(args) => look_at(&desk(config, &clock)?, &args.link, clock())?,
        Commands::AddPasskey(args) => add_passkey(&config, &passkeys, &args.name)?,
        Commands::RemovePasskey(args) => {
            passkeys.remove(&args.name)?;
            println!("Removed {}", args.name);
        }
        Commands::Passkeys(_) => {
            for named in passkeys.load()?.passkeys {
                println!("{}  added {}  {}", named.name, named.added, named.id());
            }
        }
        Commands::Log(_) => show_log(&config)?,
    }
    Ok(())
}

fn desk(config: Config, clock: &Clock) -> Result<Desk> {
    let path = config.dir.join(KEY_FILE);
    files::require_private(&path)?;
    let key =
        std::fs::read(&path).wrap_err_with(|| format!("could not read {}", path.display()))?;
    Desk::new(config, &key, clock.clone())
}

fn serve(desk: Desk, clock: Clock) -> Result<()> {
    let listen = desk.config.listen;
    let url = desk.config.origin();
    let app = Arc::new(App {
        desk,
        clock,
        listing: Cache::default(),
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(listen)
            .await
            .wrap_err_with(|| format!("could not listen on {listen}"))?;
        // After that, because only one server can listen, and only one may look.
        let looking = app.clone();
        std::thread::Builder::new()
            .name("when-done".into())
            .spawn(move || looking.desk.keep_looking(|| looking.listing.clear()))?;
        println!("Serving {url} on {listen}");
        axum::serve(listener, web::router(app)).await?;
        Ok(())
    })
}

fn check(desk: &Desk) -> Result<()> {
    let mut good = true;
    let mut report = |what: &str, problems: Vec<String>| {
        if problems.is_empty() {
            println!("ok       {what}");
        }
        for problem in problems {
            good = false;
            println!("PROBLEM  {what}: {}", plain(&problem, 1000));
        }
    };
    let failed = |e: jdx_err::Report| vec![format!("{e:#}")];
    let issues = desk.config.when_done.is_some();
    match desk.github.app() {
        Ok(app) if app.id == desk.config.app_id => {
            report(
                &format!("app {:?}", app.name),
                permissions(&app.permissions, issues),
            );
        }
        Ok(app) => report("app", vec![format!("GitHub says its id is {}", app.id)]),
        Err(e) => report("app", failed(e)),
    }
    for repository in &desk.config.repositories {
        let problems = desk
            .github
            .installation(repository)
            .and_then(|installation| {
                desk.github.open_pulls(repository)?;
                // Another repository of the same installation can need it.
                let actual = &installation.permissions;
                let needed = desk.config.rules(repository).is_some();
                let issues = issues && (needed || actual.contains_key(ISSUES.0));
                Ok(permissions(actual, issues))
            });
        report(repository, problems.unwrap_or_else(failed));
    }
    match desk.passkeys.load()?.passkeys.len() {
        0 => report("passkeys", vec!["none was added yet".into()]),
        n => report(&format!("passkeys: {n}"), vec![]),
    }
    if !good {
        bail_exit!(1);
    }
    Ok(())
}

fn look_at(desk: &Desk, link: &str, now: Timestamp) -> Result<()> {
    let (repository, number) = (desk.config.pull(link))
        .ok_or_else(|| err!("this isn't a link to a pull request of a configured repository"))?;
    let rules = (desk.config.rules(&repository))
        .ok_or_else(|| err!("when_done isn't set for {repository}"))?;
    let mut look = look(&desk.github, &repository, number, &rules.owner, None, now)?;
    // Nobody looked before, but the commit can't be newer than the last change.
    look.seen.commit_since = look.seen.updated_at;
    let seen = &look.seen;
    println!(
        "{repository}#{number} at {}: {} files, {} checks, {} comments and reviews, {} threads",
        &seen.commit[..10],
        seen.changes.len(),
        seen.checks.len(),
        seen.posts.len(),
        seen.threads.len()
    );
    if seen.for_others {
        println!("It is someone else's work or for their issue, or that isn't known");
    }
    let (what, reasons) = match judge(&GoAhead::new(seen), seen, &rules) {
        Verdict::Mark => ("It would be approved", vec![]),
        Verdict::Wait(reasons) => ("It would wait", reasons),
        Verdict::Ask(reasons) => ("It would ask you again", reasons),
    };
    println!("{what}");
    for reason in reasons {
        println!("- {}", plain(&reason, 1000));
    }
    Ok(())
}

/// How what the app may do differs from [`PERMISSIONS`], with [`ISSUES`] if they are read.
fn permissions(actual: &BTreeMap<String, String>, issues: bool) -> Vec<String> {
    let issues = issues.then_some(ISSUES);
    let expected: BTreeMap<_, _> = PERMISSIONS.iter().copied().chain(issues).collect();
    let mut problems = Vec::new();
    for (name, level) in actual {
        match expected.get(name.as_str()) {
            Some(expected) if expected == level => {}
            _ => problems.push(format!("it may do more than it needs: {name}: {level}")),
        }
    }
    for (name, level) in expected {
        // GitHub always gives this one and doesn't always say so.
        if !actual.contains_key(name) && name != "metadata" {
            problems.push(format!("it lacks a permission: {name}: {level}"));
        }
    }
    problems
}

fn add_passkey(config: &Config, passkeys: &Passkeys, name: &str) -> Result<()> {
    let code = passkeys.invite(name)?;
    println!("Open {}/passkeys/new on the device", config.origin());
    println!("and enter this code: {}", grouped(&code));
    println!("It works once, for {} minutes.", INVITATION_TIME.as_mins());
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if let Some(named) = (passkeys.load()?.passkeys).iter().find(|p| p.name == name) {
            println!("Added {name} ({})", named.id());
            return Ok(());
        }
        if passkeys.invitation(&code).is_err() {
            // It may have been used between the two looks.
            if passkeys.load()?.passkeys.iter().any(|p| p.name == name) {
                continue;
            }
            bail!("the code expired, was replaced or its passkey couldn't be saved");
        }
    }
}

fn show_log(config: &Config) -> Result<()> {
    for line in journal::read(&config.dir)? {
        match line {
            Ok(e) => {
                let mut text = format!("{}  {:?}  {}", e.at, e.event, e.passkey);
                if let (Some(repository), Some(number)) = (&e.repository, e.number) {
                    text += &format!("  {repository}#{number}");
                }
                for part in [&e.commit, &e.detail].into_iter().flatten() {
                    text += &format!("  {part}");
                }
                println!("{}", plain(&text, 2000));
            }
            Err(line) => println!("DAMAGED  {}", plain(&line, 2000)),
        }
    }
    Ok(())
}

/// Registration happens on the operator's computer. The Worker never accepts
/// enrollment or replacement of a credential through an HTTP request.
fn enroll_worker(origin: &str) -> Result<()> {
    use guichet_approval::{Url, Uuid, register, relying_party};
    let url = Url::parse(origin)?;
    if url.origin().ascii_serialization() != origin
        || !(url.scheme() == "https"
            || (url.scheme() == "http" && url.host_str() == Some("localhost")))
    {
        bail!("supply an HTTPS origin without a path");
    }
    let party = relying_party(&url)?;
    let account = format!("Guichet Approvals ({})", url.host_str().unwrap_or_default());
    let (options, state) =
        party.start_passkey_registration(Uuid::new_v4(), &account, "Guichet Approvals", None)?;
    let start = std::time::Instant::now();
    // Keep registration state in this process. The fragment never goes in
    // the HTTP request to the Worker.
    let fragment = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("options", &serde_json::to_string(&options)?)
        .finish();
    eprintln!("Open this private link on your device within two minutes:");
    eprintln!("{origin}/enroll#{fragment}");
    let stdin = std::io::stdin();
    let clipboard = cfg!(target_os = "macos") && std::io::IsTerminal::is_terminal(&stdin);
    if clipboard {
        eprintln!(
            "Click Copy response on this Mac, then press Enter here to read the clipboard. Do not paste."
        );
    } else {
        eprintln!("Paste the response from that page here and press Enter.");
    }
    let expired = || start.elapsed().as_secs() >= guichet_approval::CHALLENGE_SECONDS;
    let line = enrollment_response(stdin.lock(), clipboard, || {
        if expired() {
            bail!("enrollment expired");
        }
        let output = std::process::Command::new("/usr/bin/pbpaste").output()?;
        if !output.status.success() || output.stdout.is_empty() {
            bail!("could not read the response from the clipboard");
        }
        Ok(String::from_utf8(output.stdout)?)
    })?;
    if expired() {
        bail!("enrollment expired");
    }
    // A parse error can quote arbitrary clipboard contents.
    let credential = serde_json::from_str(&line)
        .map_err(|_| jdx_err::err!("expected the response from Create passkey. Start again"))?;
    let key = register(&party, &credential, &state)?;
    let credential = serde_json::to_string(&key)?;
    eprintln!("Passkey verified locally for {origin}.");
    if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        eprintln!("One step left. This command has not updated Cloudflare.");
        eprintln!("1. Copy the entire JSON line below, including the outer braces.");
        eprintln!("2. In Cloudflare, open guichet-approve → Settings → Variables and Secrets.");
        eprintln!("3. Save it as a Secret named PASSKEY and select Deploy.");
        eprintln!("Replacing PASSKEY disables the previous passkey for this Worker.\n");
    }
    println!("{credential}");
    Ok(())
}

// A macOS terminal can discard the newline of a paste over 1023 bytes.
// Only an explicit blank line at the interactive prompt requests clipboard
// access. Never consult it on EOF or when reading from a pipe.
fn enrollment_response(
    mut input: impl std::io::BufRead,
    clipboard: bool,
    read_clipboard: impl FnOnce() -> Result<String>,
) -> Result<String> {
    let mut line = String::new();
    input.read_line(&mut line)?;
    if clipboard && matches!(line.as_str(), "\n" | "\r\n") {
        return read_clipboard();
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_long_clipboard_response_only_on_interactive_enter() {
        let long = "x".repeat(4096);
        let read = |s: &str, interactive| {
            enrollment_response(s.as_bytes(), interactive, || Ok(long.clone())).unwrap()
        };
        assert_eq!(read("\n", true), long);
        assert_eq!(read("", true), "");
        assert_eq!(read("\n", false), "\n");
        assert_eq!(read("response\n", true), "response\n");
        assert_eq!(read(&long, false), long);
    }

    #[test]
    fn reports_every_difference_in_permissions() {
        let map = |list: &[(&str, &str)]| {
            list.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        assert!(permissions(&map(PERMISSIONS), false).is_empty());
        let lacks = ["it lacks a permission: issues: read"];
        assert_eq!(permissions(&map(PERMISSIONS), true), lacks);
        let all: Vec<_> = PERMISSIONS.iter().copied().chain([ISSUES]).collect();
        assert!(permissions(&map(&all), true).is_empty());
        let more = ["it may do more than it needs: issues: read"];
        assert_eq!(permissions(&map(&all), false), more);
        let actual = map(&[
            ("checks", "write"),
            ("contents", "write"),
            ("pull_requests", "write"),
        ]);
        assert_eq!(
            permissions(&actual, false),
            [
                "it may do more than it needs: contents: write",
                "it may do more than it needs: pull_requests: write",
                "it lacks a permission: statuses: read",
            ]
        );
    }
}
