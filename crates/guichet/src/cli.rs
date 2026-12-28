use crate::catch::Catcher;
use eyre::{Result, WrapErr, bail};
use guichet_core::{Gap, Kind, Outcome, Status, ago};
use guichet_github::Gh;
use guichet_store::{Store, state_dir, status};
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
    Status(ShowStatus),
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

/// Print the usage spec of this command
#[derive(Debug, usage_rs::Args)]
struct Usage {}

pub fn run() -> Result<ExitCode> {
    match Cli::parse().command {
        Commands::Catch(args) => catch(&args),
        Commands::Status(args) => {
            let now = Timestamp::now();
            let status = status(&Store::open(&state_dir()?)?, now)?;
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

fn catch(args: &Catch) -> Result<ExitCode> {
    let dir = state_dir()?;
    let store = Store::open(&dir)?;
    // Two catchers would do no harm to the data, but would use up GitHub's
    // rate limit twice.
    let lock = std::fs::File::create(dir.join("catch.lock"))?;
    if let Err(std::fs::TryLockError::WouldBlock) = lock.try_lock() {
        bail!("guichet catch is already running");
    }
    let mut catcher = Catcher::new(Gh::new(), store);
    loop {
        let report = catcher
            .check(Timestamp::now)
            .wrap_err("could not record the check")?;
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
