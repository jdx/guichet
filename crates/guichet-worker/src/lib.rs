//! The part of guichet that runs on Cloudflare. `worker/src/index.js` starts it,
//! and lends it the database and the way to GitHub.

pub mod catch;
pub mod look;
#[cfg(target_arch = "wasm32")]
mod wasm;
pub mod work;

#[cfg(test)]
mod tests;
