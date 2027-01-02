mod cli;
mod client;
mod config;
mod inbox;
mod jobs;
mod pr;
mod queues;
mod remind;
mod routes;
mod session;
#[cfg(unix)]
mod socket;
mod topic;
mod triage;
mod wait;
mod watch;

use jdx_err::{PanicHook, Renderer};
use std::process::ExitCode;

fn main() -> ExitCode {
    PanicHook::new()
        .app("guichet", env!("CARGO_PKG_VERSION"))
        .issues_url("https://github.com/jdx/guichet/issues")
        .install();

    Renderer::new().handle_exit(cli::run())
}
