//! RusSSH: an SSH client with a vault of hosts and keys, built on GPUI Kit.
//!
//! The `russsh` binary runs it as its own window ([`app::run`]). Other GPUI Kit apps can embed the
//! vault and its sessions instead: see [`ui::RusSsh::embedded`].

pub mod app;
pub mod ssh;
pub mod store;
pub mod terminal;
pub mod ui;

pub const APP_NAME: &str = "RusSSH";
pub const APP_ID: &str = "russsh";
