mod cli;
mod client;
mod config;
mod session;

fn main() -> eyre::Result<std::process::ExitCode> {
    cli::run()
}
