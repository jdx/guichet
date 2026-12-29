use crate::config::{Config, KEY_FILE};
use crate::desk::Desk;
use crate::github::PERMISSIONS;
use crate::journal;
use crate::passkeys::{INVITATION_TIME, Passkeys, grouped};
use crate::text::plain;
use crate::view::Cache;
use crate::web::{self, App};
use crate::{Clock, files};
use eyre::{Result, WrapErr, bail};
use jiff::Timestamp;
use std::collections::BTreeMap;
use std::process::ExitCode;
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
    Check(Check),
    AddPasskey(AddPasskey),
    RemovePasskey(RemovePasskey),
    Passkeys(ListPasskeys),
    Log(ShowLog),
}

/// Serve the approval page
#[derive(Debug, usage_rs::Args)]
struct Serve {}

/// Check the configuration, and that the app can do what it needs and no more
///
/// Exits with 1 if something is wrong.
#[derive(Debug, usage_rs::Args)]
struct Check {}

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

pub fn run() -> Result<ExitCode> {
    let command = Cli::parse().command;
    let config = Config::load()?;
    let clock: Clock = Arc::new(Timestamp::now);
    let passkeys = Passkeys::new(&config.dir, clock.clone());
    match command {
        Commands::Serve(_) => serve(desk(config, &clock)?, clock)?,
        Commands::Check(_) => return check(&desk(config, &clock)?),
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
    Ok(ExitCode::SUCCESS)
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
        println!("Serving {url} on {listen}");
        axum::serve(listener, web::router(app)).await?;
        Ok(())
    })
}

fn check(desk: &Desk) -> Result<ExitCode> {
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
    let failed = |e: eyre::Report| vec![format!("{e:#}")];
    match desk.github.app() {
        Ok(app) if app.id == desk.config.app_id => {
            report(
                &format!("app {:?}", app.name),
                permissions(&app.permissions),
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
                Ok(permissions(&installation.permissions))
            });
        report(repository, problems.unwrap_or_else(failed));
    }
    match desk.passkeys.load()?.passkeys.len() {
        0 => report("passkeys", vec!["none was added yet".into()]),
        n => report(&format!("passkeys: {n}"), vec![]),
    }
    Ok(ExitCode::from(u8::from(!good)))
}

/// How what the app may do differs from [`PERMISSIONS`].
fn permissions(actual: &BTreeMap<String, String>) -> Vec<String> {
    let expected: BTreeMap<_, _> = PERMISSIONS.iter().copied().collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_every_difference_in_permissions() {
        let map = |list: &[(&str, &str)]| {
            list.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        assert!(permissions(&map(PERMISSIONS)).is_empty());
        let actual = map(&[
            ("checks", "write"),
            ("contents", "write"),
            ("pull_requests", "write"),
        ]);
        assert_eq!(
            permissions(&actual),
            [
                "it may do more than it needs: contents: write",
                "it may do more than it needs: pull_requests: write",
                "it lacks a permission: statuses: read",
            ]
        );
    }
}
