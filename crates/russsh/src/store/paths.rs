//! Where the SSH section keeps its files. Relay chooses the folders ([`init`]); see Relay's
//! `store::paths::ssh_dirs`.

use std::path::PathBuf;
use std::sync::OnceLock;

/// The SSH section's folders.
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

/// Puts the vault in `dirs`. Call it once, before loading any store. Later calls are ignored.
pub fn init(dirs: Dirs) {
    if DIRS.set(dirs).is_err() {
        tracing::warn!("vault directories were already set; keeping the first ones");
    }
}

/// The folders from [`init`], or a temporary folder when there are none (in tests, or when
/// Relay can't find a home folder).
fn dirs() -> &'static Dirs {
    DIRS.get_or_init(|| {
        let base = std::env::temp_dir().join("relay-ssh");
        Dirs {
            config: base.join("config"),
            data: base.join("data"),
            logs: base.join("logs"),
        }
    })
}

/// Hosts, keychain metadata and settings.
pub fn config_dir() -> PathBuf {
    dirs().config.clone()
}

/// Private keys and known hosts.
pub fn data_dir() -> PathBuf {
    dirs().data.clone()
}

/// One OpenSSH private key file per keychain entry.
pub fn keys_dir() -> PathBuf {
    data_dir().join("keys")
}

/// Log files.
pub fn log_dir() -> PathBuf {
    dirs().logs.clone()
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
