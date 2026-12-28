mod catch;
mod cli;
mod config;

#[cfg(test)]
mod tests;

fn main() -> eyre::Result<std::process::ExitCode> {
    cli::run()
}
