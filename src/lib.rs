//! lookingglass: a tailnet-only, read-only web front door for a small always-on box.
//!
//! This is the start of the Rust command line and service that `design/rust.md` plans. It has `version`, `config
//! check`, `status`, `logs`, `doctor`, the loaders for the config and the features, and the HTTP server
//! (`web`), which replaced Caddy; the rest is still the shell code beside this crate.
//!
//! The library holds the logic and the binary in `main.rs` only gathers what the process was given (arguments,
//! whether the streams are terminals, `NO_COLOR`), so tests call the library directly.

pub mod build;
pub mod cli;
pub mod clock;
pub mod color;
pub mod config;
pub mod control;
pub mod doctor;
pub mod feature;
pub mod handler;
pub mod install;
pub mod logfile;
pub mod probe;
pub mod process;
pub mod releases;
pub mod render;
pub mod serve;
pub mod service;
// The build stamp's rules belong to `build.rs`, which includes the file by path. Here they are only tested.
#[cfg(test)]
mod stamp;
pub mod status;
pub mod tailscale;
pub mod update;
pub mod updater;
pub mod version;
pub mod watcher;
pub mod web;
