mod cli;
mod client;
mod config;
mod session;

use std::process::ExitCode;

fn main() -> ExitCode {
    cli::run().unwrap_or_else(|err| {
        eprintln!("Error: {err:#}");
        ExitCode::FAILURE
    })
}
