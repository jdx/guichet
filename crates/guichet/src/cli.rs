use crate::client::Client;
use crate::config::Config;
use crate::session;
use eyre::{Result, bail};
use guichet_core::{
    Claim, Comparison, Gap, InProgress, Link, StartRequest, Started, Status, StopRequest, Stopped,
    Worker, ago,
};
use jiff::Timestamp;
use std::process::ExitCode;

/// Collects work from any source, sorts it and shows only what needs you
#[derive(Debug, usage_rs::Cli)]
#[usage(
    name = "guichet",
    version = env!("CARGO_PKG_VERSION"),
    completion,
    unknown_flags = "error",
    arg_required_else_help
)]
pub struct Cli {
    #[usage(subcommand)]
    command: Commands,
}

#[derive(Debug, usage_rs::Subcommands)]
enum Commands {
    List(List),
    Start(StartWork),
    Status(ShowStatus),
    Stop(StopWork),
    /// Generate shell completions
    Completion(usage_rs::completion::Completion),
    #[usage(hide)]
    Usage(Usage),
}

/// Show the totals, and whether anything can be missing
///
/// Exits with 1 when guichet can't be sure that it caught everything.
#[derive(Debug, usage_rs::Args)]
struct ShowStatus {
    /// Output in JSON format
    #[usage(long)]
    json: bool,
}

/// Show what is being worked on, and by whom
#[derive(Debug, usage_rs::Args)]
struct List {}

/// Claim an issue, pull request or discussion before working on it
///
/// Exits with 1 if someone else has it. Nothing on GitHub is changed.
#[derive(Debug, usage_rs::Args)]
struct StartWork {
    /// A link to it, or `owner/repository#7`
    link: String,
    /// Who is asking. Claude Code and Codex are recognized
    #[usage(long, value_name = "NAME")]
    agent: Option<String>,
    /// Take it over from whoever has it
    #[usage(long)]
    take: bool,
}

/// End your claim on an issue, pull request or discussion
///
/// Exits with 1 if someone else has it.
#[derive(Debug, usage_rs::Args)]
struct StopWork {
    /// A link to it, or `owner/repository#7`
    link: String,
    /// Who is asking. Claude Code and Codex are recognized
    #[usage(long, value_name = "NAME")]
    agent: Option<String>,
    /// End it whoever has it
    #[usage(long)]
    force: bool,
}

/// Print the usage spec of this command
#[derive(Debug, usage_rs::Args)]
struct Usage {}

pub fn run() -> Result<ExitCode> {
    match Cli::parse().command {
        Commands::List(_) => list(),
        Commands::Start(args) => start(args),
        Commands::Stop(args) => stop(args),
        Commands::Status(args) => {
            let now = Timestamp::now();
            let status: Status = client()?.get("status")?;
            if args.json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                print_status(&status, now);
            }
            Ok(ExitCode::from(u8::from(!status.sure)))
        }
        Commands::Completion(args) => {
            args.run("guichet", &mut std::io::stdout())?;
            Ok(ExitCode::SUCCESS)
        }
        Commands::Usage(_) => {
            print!("// @generated from usage-rs metadata\n{}", Cli::to_kdl());
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn client() -> Result<Client> {
    Client::new(&Config::load()?)
}

// Titles come from strangers and could be written to mislead an agent, so none
// of these commands prints one.

fn list() -> Result<ExitCode> {
    let now = Timestamp::now();
    for InProgress { item, claim } in client()?.get::<Vec<InProgress>>("list")? {
        println!("{}  {}", item.url(), describe(&claim, now));
    }
    Ok(ExitCode::SUCCESS)
}

fn start(args: StartWork) -> Result<ExitCode> {
    let request = StartRequest {
        link: link(args.link)?,
        by: worker(args.agent)?,
        take: args.take,
    };
    match client()?.post("start", &request)? {
        Started::Started { item } => println!("Started {item}. It is yours: {}", item.url()),
        Started::AlreadyYours { item } => println!("{item} is already yours: {}", item.url()),
        Started::Taken { item, claim } => {
            println!("{item} is taken: {}", describe(&claim, Timestamp::now()));
            println!("Don't work on it too. Use --take only if that work has stopped.");
            return Ok(ExitCode::FAILURE);
        }
        Started::Unknown => bail!(
            "GitHub doesn't show {:?} to guichet, so it can't be claimed. That is normal in a \
             private repository that never sent a notification",
            request.link
        ),
    }
    Ok(ExitCode::SUCCESS)
}

fn stop(args: StopWork) -> Result<ExitCode> {
    let request = StopRequest {
        link: link(args.link)?,
        by: match args.force {
            true => None,
            false => Some(worker(args.agent)?),
        },
    };
    match client()?.post("stop", &request)? {
        Stopped::Stopped { claim } => {
            println!("Stopped: {}", describe(&claim, Timestamp::now()));
        }
        Stopped::NotYours { claim } => {
            let known = request.by.is_some_and(|by| !by.session.is_empty());
            let problem = match known {
                true => "It isn't yours",
                false => "guichet can't tell if it is yours",
            };
            println!("{problem}: {}", describe(&claim, Timestamp::now()));
            println!("Use --force only if that work has stopped.");
            return Ok(ExitCode::FAILURE);
        }
        Stopped::Nobody => println!("Nobody was working on it."),
    }
    Ok(ExitCode::SUCCESS)
}

fn worker(agent: Option<String>) -> Result<Worker> {
    session::worker(agent.as_deref(), |name| std::env::var(name).ok())
}

/// The Worker would refuse it too, but only after a round trip.
fn link(text: String) -> Result<String> {
    if Link::parse(&text).is_none() {
        bail!("this isn't a link to an issue, pull request or discussion on GitHub: {text:?}");
    }
    Ok(text)
}

fn describe(claim: &Claim, now: Timestamp) -> String {
    let started = ago(claim.since, now);
    match claim.by.session.as_str() {
        "" => format!("{}, started {started}", claim.by.agent),
        session => format!("{} (session {session}), started {started}", claim.by.agent),
    }
}

fn print_status(status: &Status, now: Timestamp) {
    match &status.list {
        Some(list) => {
            println!(
                "GitHub lists    {} threads ({})",
                list.counted,
                ago(list.at, now)
            );
            println!("Saved           {} of them", list.saved);
            println!("Missing         {}", list.counted - list.saved);
        }
        None => println!("GitHub lists    unknown"),
    }
    println!();
    if let Some(first) = status.first_check {
        println!("Since {first}");
    }
    println!("  Arrivals      {}", status.saved.arrivals);
    println!("  Threads       {}", status.saved.threads);
    println!("  Work items    {}", status.saved.items);
    println!("  Unrecognized  {}", status.saved.unrecognized);
    println!(
        "  Not listed    {} (done, unsubscribed, deleted or too old)",
        status.saved.unlisted
    );
    println!("  Gaps          {}", status.gaps.len());
    for gap in &status.gaps {
        let note = match gap {
            Gap { covered: false, .. } => "NOT covered",
            Gap { removed: 0, .. } => "covered; a thread marked done in it may not show",
            _ => "threads left the list in it",
        };
        println!("    {} to {}: {note}", gap.from, gap.to);
    }
    if let Some(found) = &status.comparison {
        let Comparison {
            missing,
            late,
            unread,
            ..
        } = found;
        println!(
            "  Compared      {missing} missing, {late} late, {unread} not checked ({}{})",
            ago(found.at, now),
            if found.is_overdue(now) {
                ", OVERDUE"
            } else {
                ""
            }
        );
    }
    println!();
    if let Some(error) = &status.error {
        println!("The latest check failed: {error}\n");
    }
    if status.sure {
        println!("Sure: yes");
    } else {
        println!("Sure: NO");
        for doubt in &status.doubts {
            println!("  {doubt}");
        }
    }
}
