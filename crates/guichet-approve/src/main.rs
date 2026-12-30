//! Marks commits as approved on GitHub after a passkey confirms them.
//!
//! This program is separate from guichet, and changes to it matter more than
//! most: whatever it marks, GitHub merges. It can add a check run to a commit
//! and read pull requests, and nothing else. See
//! `docs/approvals/README.md`.

mod cli;
mod config;
mod desk;
mod files;
mod github;
mod journal;
mod later;
mod look;
mod page;
mod passkeys;
mod pending;
mod text;
mod view;
mod web;

#[cfg(test)]
mod tests;

fn main() -> std::process::ExitCode {
    jdx_err::PanicHook::new()
        .app("guichet-approve", env!("CARGO_PKG_VERSION"))
        .issues_url("https://github.com/jdx/guichet/issues")
        .install();

    jdx_err::Renderer::new().handle_exit(cli::run())
}

/// Where the time comes from, so that tests can move it.
type Clock = std::sync::Arc<dyn Fn() -> jiff::Timestamp + Send + Sync>;

/// Run `f` for every item, a few at a time, and keep the order.
fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let mut results = Vec::with_capacity(items.len());
    for chunk in items.chunks(8) {
        std::thread::scope(|scope| {
            let running: Vec<_> = chunk.iter().map(|item| scope.spawn(|| f(item))).collect();
            for thread in running {
                results.push(
                    thread
                        .join()
                        .unwrap_or_else(|e| std::panic::resume_unwind(e)),
                );
            }
        });
    }
    results
}
