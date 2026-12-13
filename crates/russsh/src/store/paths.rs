use std::path::PathBuf;
use std::sync::OnceLock;

use directories::ProjectDirs;

use crate::APP_ID;

/// Where an app that embeds RusSSH keeps the vault. Without it, RusSSH uses its own XDG
/// directories (or `RUSSSH_HOME`).
#[derive(Clone, Debug)]
pub struct Dirs {
    /// Hosts, keychain metadata and settings.
    pub config: PathBuf,
    /// Private keys and known hosts.
    pub data: PathBuf,
    /// Log files.
    pub logs: PathBuf,
}

static DIRS: OnceLock<Dirs> = OnceLock::new();

/// Puts the vault in `dirs` instead of RusSSH's own directories. Call it once, before loading
/// any store. Later calls are ignored.
pub fn init(dirs: Dirs) {
    if DIRS.set(dirs).is_err() {
        tracing::warn!("vault directories were already set; keeping the first ones");
    }
}

/// Set `RUSSSH_HOME` to keep all config, data and logs under one directory (for development and
/// tests) instead of the XDG locations.
fn override_dir() -> Option<PathBuf> {
    std::env::var_os("RUSSSH_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("", "", APP_ID)
}

fn fallback() -> PathBuf {
    std::env::temp_dir().join(APP_ID)
}

/// `~/.config/russsh`: hosts, keychain metadata and settings.
pub fn config_dir() -> PathBuf {
    if let Some(dirs) = DIRS.get() {
        return dirs.config.clone();
    }
    if let Some(home) = override_dir() {
        return home.join("config");
    }
    project_dirs()
        .map(|d| d.config_dir().to_path_buf())
        .unwrap_or_else(|| fallback().join("config"))
}

/// `~/.local/share/russsh`: private keys and known hosts.
pub fn data_dir() -> PathBuf {
    if let Some(dirs) = DIRS.get() {
        return dirs.data.clone();
    }
    if let Some(home) = override_dir() {
        return home.join("data");
    }
    project_dirs()
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| fallback().join("data"))
}

/// `~/.local/share/russsh/keys`: one OpenSSH private key file per keychain entry.
pub fn keys_dir() -> PathBuf {
    data_dir().join("keys")
}

/// `~/.local/state/russsh/logs`
pub fn log_dir() -> PathBuf {
    if let Some(dirs) = DIRS.get() {
        return dirs.logs.clone();
    }
    if let Some(home) = override_dir() {
        return home.join("logs");
    }
    project_dirs()
        .map(|d| {
            d.state_dir()
                .unwrap_or_else(|| d.data_local_dir())
                .join("logs")
        })
        .unwrap_or_else(|| fallback().join("logs"))
}

/// The user's OpenSSH known_hosts file, consulted read-only so hosts trusted by `ssh` are trusted here.
pub fn openssh_known_hosts() -> Option<PathBuf> {
    std::env::home_dir()
        .map(|home| home.join(".ssh").join("known_hosts"))
        .filter(|path| path.exists())
}

/// `~/.ssh`, where OpenSSH keeps default identities.
pub fn ssh_dir() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join(".ssh"))
}
