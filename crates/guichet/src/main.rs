mod catch;
mod cli;

#[cfg(test)]
mod tests;

fn main() -> eyre::Result<std::process::ExitCode> {
    cli::run()
}
