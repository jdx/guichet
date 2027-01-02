//! The part of guichet that runs on Cloudflare. `worker/src/index.js` starts it,
//! and lends it the database and the way to GitHub.

pub mod action;
pub mod approval;
pub mod budget;
pub mod catch;
pub mod copy;
pub mod deploys;
pub mod diff;
pub mod event;
pub mod feed;
pub mod inventory;
pub mod look;
mod needs;
mod over;
pub mod pulls;
pub mod queues;
pub mod topic;
#[cfg(target_arch = "wasm32")]
mod wasm;
pub mod work;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod load;
