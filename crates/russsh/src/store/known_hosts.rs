//! Host keys the user has accepted (`~/.local/share/russsh/known_hosts.toml`).
//!
//! Keys are pinned per `host:port` and key type, like OpenSSH. Entries in `~/.ssh/known_hosts`
//! are trusted too (read-only), so hosts already known to `ssh` don't prompt again.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use russh::keys::{HashAlg, PublicKey};
use serde::{Deserialize, Serialize};

use super::{load_toml, paths, save_toml};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KnownHost {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
    /// The key in OpenSSH `type base64` form.
    pub public_key: String,
    pub added: DateTime<Utc>,
}

impl KnownHost {
    pub fn new(host: &str, port: u16, key: &PublicKey) -> Self {
        Self {
            host: host.to_string(),
            port,
            key_type: key.algorithm().as_str().to_string(),
            fingerprint: fingerprint(key),
            public_key: openssh_line(key),
            added: Utc::now(),
        }
    }

    pub fn endpoint(&self) -> String {
        endpoint(&self.host, self.port)
    }

    fn key(&self) -> Option<PublicKey> {
        PublicKey::from_openssh(&self.public_key).ok()
    }
}

pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

/// `type base64` without the comment.
pub fn openssh_line(key: &PublicKey) -> String {
    let mut key = key.clone();
    key.set_comment("");
    key.to_openssh().unwrap_or_default().trim().to_string()
}

pub fn endpoint(host: &str, port: u16) -> String {
    match (host.contains(':'), port) {
        (false, 22) => host.to_string(),
        (true, 22) => format!("[{host}]"),
        (false, port) => format!("{host}:{port}"),
        (true, port) => format!("[{host}]:{port}"),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Trusted,
    Unknown,
    /// A different key of the same type was accepted before: possibly a man-in-the-middle.
    Changed {
        previous: String,
    },
}

/// Pure check used by the SSH session (which holds a snapshot of the entries).
pub fn verify(
    entries: &[KnownHost],
    openssh_file: Option<&Path>,
    host: &str,
    port: u16,
    key: &PublicKey,
) -> Verdict {
    let mut previous = None;
    for entry in entries.iter().filter(|e| e.host == host && e.port == port) {
        match entry.key() {
            Some(known) if known.key_data() == key.key_data() => return Verdict::Trusted,
            Some(known) if known.algorithm() == key.algorithm() => {
                previous = Some(entry.fingerprint.clone());
            }
            _ => {}
        }
    }
    if let Some(previous) = previous {
        return Verdict::Changed { previous };
    }

    if let Some(path) = openssh_file {
        match russh::keys::check_known_hosts_path(host, port, key, path) {
            Ok(true) => return Verdict::Trusted,
            Ok(false) => {}
            Err(russh::keys::Error::KeyChanged { line }) => {
                return Verdict::Changed {
                    previous: format!("{} line {line}", path.display()),
                };
            }
            Err(error) => tracing::debug!(%error, "couldn't read OpenSSH known_hosts"),
        }
    }
    Verdict::Unknown
}

#[derive(Default, Serialize, Deserialize)]
struct KnownHostsFile {
    #[serde(rename = "host", default)]
    entries: Vec<KnownHost>,
}

pub struct KnownHostStore {
    path: Option<PathBuf>,
    file: KnownHostsFile,
}

impl KnownHostStore {
    pub fn load() -> Self {
        let path = paths::data_dir().join("known_hosts.toml");
        Self {
            file: load_toml(&path),
            path: Some(path),
        }
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self {
            path: None,
            file: KnownHostsFile::default(),
        }
    }

    pub fn entries(&self) -> &[KnownHost] {
        &self.file.entries
    }

    /// Adds a host key, replacing any key of the same type for that host.
    pub fn trust(&mut self, entry: KnownHost) -> anyhow::Result<()> {
        self.file.entries.retain(|e| {
            !(e.host == entry.host && e.port == entry.port && e.key_type == entry.key_type)
        });
        self.file.entries.push(entry);
        self.save()
    }

    pub fn remove(&mut self, host: &str, port: u16, fingerprint: &str) -> anyhow::Result<()> {
        self.file
            .entries
            .retain(|e| !(e.host == host && e.port == port && e.fingerprint == fingerprint));
        self.save()
    }

    fn save(&self) -> anyhow::Result<()> {
        match &self.path {
            Some(path) => save_toml(path, &self.file),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::{Algorithm, PrivateKey};

    fn key() -> PublicKey {
        PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .clone()
    }

    #[test]
    fn trust_on_first_use() {
        let mut store = KnownHostStore::in_memory();
        let server = key();
        assert_eq!(
            verify(store.entries(), None, "web", 22, &server),
            Verdict::Unknown
        );

        store.trust(KnownHost::new("web", 22, &server)).unwrap();
        assert_eq!(
            verify(store.entries(), None, "web", 22, &server),
            Verdict::Trusted
        );
        // A different port is a different host.
        assert_eq!(
            verify(store.entries(), None, "web", 2222, &server),
            Verdict::Unknown
        );
    }

    #[test]
    fn detects_changed_keys_and_replaces_them() {
        let mut store = KnownHostStore::in_memory();
        let old = key();
        let new = key();
        store.trust(KnownHost::new("db", 22, &old)).unwrap();
        let verdict = verify(store.entries(), None, "db", 22, &new);
        assert_eq!(
            verdict,
            Verdict::Changed {
                previous: fingerprint(&old)
            }
        );

        store.trust(KnownHost::new("db", 22, &new)).unwrap();
        assert_eq!(store.entries().len(), 1);
        assert_eq!(
            verify(store.entries(), None, "db", 22, &new),
            Verdict::Trusted
        );
    }

    #[test]
    fn reads_openssh_known_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("known_hosts");
        let server = key();
        std::fs::write(&path, format!("[box]:2222 {}\n", openssh_line(&server))).unwrap();
        assert_eq!(
            verify(&[], Some(&path), "box", 2222, &server),
            Verdict::Trusted
        );
        assert!(matches!(
            verify(&[], Some(&path), "box", 2222, &key()),
            Verdict::Changed { .. }
        ));
    }

    #[test]
    fn formats_endpoints_like_openssh() {
        assert_eq!(endpoint("web", 22), "web");
        assert_eq!(endpoint("web", 2222), "web:2222");
        assert_eq!(endpoint("::1", 22), "[::1]");
        assert_eq!(endpoint("::1", 2222), "[::1]:2222");
        assert!(fingerprint(&key()).starts_with("SHA256:"));
    }
}
