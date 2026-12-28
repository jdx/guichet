use crate::client::Client;
use crate::config::Config;
use eyre::Result;
use guichet_core::{Gap, Status, ago};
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
    Status(ShowStatus),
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

/// Print the usage spec of this command
#[derive(Debug, usage_rs::Args)]
struct Usage {}

pub fn run() -> Result<ExitCode> {
    match Cli::parse().command {
        Commands::Status(args) => {
            let now = Timestamp::now();
            let status: Status = Client::new(&Config::load()?)?.get("status")?;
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
