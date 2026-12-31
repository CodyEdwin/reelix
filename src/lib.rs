//! Reelix — high-end screen recording and screenshot studio for Linux.
//!
//! All runtime code is Rust. Python lives only in `scripts/` for build and
//! debugging helpers.

pub mod cli;
pub mod config;
pub mod doctor;
pub mod editor;
pub mod environment;
pub mod geometry;
pub mod gui;
pub mod icon;
pub mod picker;
pub mod record;
pub mod screenshot;
pub mod util;
pub mod video;

/// Application version, sourced from Cargo.toml.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
