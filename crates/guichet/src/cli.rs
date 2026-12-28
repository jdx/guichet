use crate::catch::Catcher;
use crate::config::Config;
use crate::work;
use eyre::Result;
use guichet_core::{Claim, Gap, Kind, Outcome, Start, Status, ago};
use guichet_github::Gh;
use guichet_store::{Store, status};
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
    Catch(Catch),
    List(List),
    Start(StartWork),
    Status(ShowStatus),
    Stop(StopWork),
    /// Generate shell completions
    Completion(usage_rs::completion::Completion),
    #[usage(hide)]
    Usage(Usage),
}

/// Save GitHub notifications until stopped
///
/// Reads the notification list about once a minute with the login of the `gh`
/// command. It only reads: nothing on GitHub is changed.
#[derive(Debug, usage_rs::Args)]
struct Catch {
    /// Check once, then exit
    #[usage(long)]
    once: bool,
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

/// End the claim on an issue, pull request or discussion
#[derive(Debug, usage_rs::Args)]
struct StopWork {
    /// A link to it, or `owner/repository#7`
    link: String,
}

/// Print the usage spec of this command
#[derive(Debug, usage_rs::Args)]
struct Usage {}

pub fn run() -> Result<ExitCode> {
    match Cli::parse().command {
        Commands::Catch(args) => catch(&args),
        Commands::List(_) => list(),
        Commands::Start(args) => start(&args),
        Commands::Stop(args) => stop(&args),
        Commands::Status(args) => {
            let now = Timestamp::now();
            let status = status(&store()?, now)?;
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

fn store() -> Result<Store> {
    let config = Config::load()?;
    Store::open(&config.url, &config.token)
}

// Titles come from strangers and could be written to mislead an agent, so none
// of these commands prints one.

fn list() -> Result<ExitCode> {
    let now = Timestamp::now();
    for (item, claim) in store()?.in_progress()? {
        println!("{}  {}", item.url(), describe(&claim, now));
    }
    Ok(ExitCode::SUCCESS)
}

fn start(args: &StartWork) -> Result<ExitCode> {
    let now = Timestamp::now();
    let link = work::link(&args.link)?;
    let who = work::worker(args.agent.as_deref(), |name| std::env::var(name).ok())?;
    let store = store()?;
    let item = work::item(&Gh::new(), &store, &link, now)?;
    match store.start(item.id, &who, args.take, now)? {
        Start::Started => println!("Started {item}. It is yours: {}", item.url()),
        Start::AlreadyYours => println!("{item} is already yours: {}", item.url()),
        Start::Taken(claim) => {
            println!("{item} is taken: {}", describe(&claim, now));
            println!("Don't work on it too. Use --take only if that work has stopped.");
            return Ok(ExitCode::FAILURE);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn stop(args: &StopWork) -> Result<ExitCode> {
    let now = Timestamp::now();
    let link = work::link(&args.link)?;
    let store = store()?;
    let claim = match store.find(&link)? {
        Some(item) => store.stop(item.id, now)?,
        None => None,
    };
    match claim {
        Some(claim) => println!("Stopped: {}", describe(&claim, now)),
        None => println!("Nobody was working on it."),
    }
    Ok(ExitCode::SUCCESS)
}

fn describe(claim: &Claim, now: Timestamp) -> String {
    let started = ago(claim.since, now);
    match claim.by.session.as_str() {
        "" => format!("{}, started {started}", claim.by.agent),
        session => format!("{} (session {session}), started {started}", claim.by.agent),
    }
}

fn catch(args: &Catch) -> Result<ExitCode> {
    let config = Config::load()?;
    // Two catchers would do no harm to the data, but would use up GitHub's
    // rate limit twice.
    let _lock = config.lock()?;
    let store = Store::open(&config.url, &config.token)?;
    let mut catcher = Catcher::new(Gh::new(), store);
    loop {
        let report = catcher.check(Timestamp::now);
        let kind = match report.kind {
            Kind::Quick => "quick",
            Kind::Full => "full",
        };
        match &report.outcome {
            Outcome::Ok => {
                if let Some(totals) = report.totals {
                    println!(
                        "{kind} check: read {} of {}, {} new",
                        totals.read, totals.counted, report.new_arrivals
                    );
                } else if report.new_arrivals > 0 {
                    println!("{kind} check: {} new", report.new_arrivals);
                }
            }
            Outcome::Uneven => {
                println!("{kind} check: the list moved while it was read; reading it again")
            }
            Outcome::Failed(error) => println!("{kind} check failed: {error}"),
        }
        if let Some(warning) = &report.warning {
            println!("{kind} check: {warning}");
        }
        if args.once {
            return Ok(ExitCode::from(u8::from(report.outcome != Outcome::Ok)));
        }
        let wait = catcher.pause(Timestamp::now());
        std::thread::sleep(wait.unsigned_abs());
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
