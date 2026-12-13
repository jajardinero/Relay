//! Relay's SSH section (formerly the standalone RusSSH app): a vault of hosts and keys, SSH
//! sessions and a GPU-drawn terminal, built on GPUI Kit. Relay embeds it through
//! [`ui::RusSsh::embedded`].

pub mod ssh;
pub mod store;
pub mod terminal;
pub mod ui;

pub const APP_NAME: &str = "RusSSH";
pub const APP_ID: &str = "russsh";
