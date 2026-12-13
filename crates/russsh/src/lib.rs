//! Relay's SSH section: a vault of hosts and keys, SSH sessions and a GPU-drawn terminal, built
//! on GPUI Kit. Relay shows it through [`ui::RusSsh::embedded`].

pub mod ssh;
pub mod store;
pub mod terminal;
pub mod ui;
