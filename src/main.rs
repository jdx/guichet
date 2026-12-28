mod catch;
mod cli;
mod github;
mod status;
mod store;

#[cfg(test)]
mod tests;

fn main() -> eyre::Result<std::process::ExitCode> {
    cli::run()
}
