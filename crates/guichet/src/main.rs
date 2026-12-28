mod cli;
mod client;
mod config;

fn main() -> eyre::Result<std::process::ExitCode> {
    cli::run()
}
