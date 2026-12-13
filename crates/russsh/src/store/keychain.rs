//! SSH keys the user generated or imported.
//!
//! Metadata lives in `keychain.toml` in the config folder; each private key is an OpenSSH-format
//! file in `keys/<id>` in the data folder (see [`super::paths`]), readable only by the user, encrypted when it has a
//! passphrase. Passphrases themselves may be kept in the system keyring.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use russh::keys::ssh_key::{LineEnding, private::RsaKeypair};
use russh::keys::{Algorithm, EcdsaCurve, PrivateKey};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::known_hosts::{fingerprint, openssh_line};
use super::{load_toml, paths, save_toml, write_private};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeyEntry {
    pub id: Uuid,
    pub label: String,
    /// e.g. `ssh-ed25519`
    pub algorithm: String,
    pub fingerprint: String,
    /// The public key in OpenSSH `type base64 comment` form (for authorized_keys).
    pub public_key: String,
    pub encrypted: bool,
    pub created: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyKind {
    Ed25519,
    EcdsaP256,
    Rsa4096,
}

impl KeyKind {
    pub const ALL: [KeyKind; 3] = [KeyKind::Ed25519, KeyKind::EcdsaP256, KeyKind::Rsa4096];

    pub fn label(self) -> &'static str {
        match self {
            KeyKind::Ed25519 => "Ed25519",
            KeyKind::EcdsaP256 => "ECDSA P-256",
            KeyKind::Rsa4096 => "RSA 4096",
        }
    }
}

/// A key ready to be added to the keychain: metadata plus the OpenSSH private key text.
pub struct NewKey {
    pub entry: KeyEntry,
    pub private_pem: Zeroizing<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("This key is protected by a passphrase")]
    NeedsPassphrase,
    #[error("The passphrase is not correct")]
    WrongPassphrase,
    #[error("This doesn't look like a private key Relay can read")]
    Unreadable,
}

fn entry_for(key: &PrivateKey, label: &str, encrypted: bool) -> KeyEntry {
    let public = key.public_key();
    let mut public_line = openssh_line(public);
    if !label.is_empty() {
        public_line = format!("{public_line} {label}");
    }
    KeyEntry {
        id: Uuid::new_v4(),
        label: label.to_string(),
        algorithm: key.algorithm().as_str().to_string(),
        fingerprint: fingerprint(public),
        public_key: public_line,
        encrypted,
        created: Utc::now(),
    }
}

fn finish(mut key: PrivateKey, label: &str, passphrase: Option<&str>) -> anyhow::Result<NewKey> {
    key.set_comment(label);
    let passphrase = passphrase.filter(|p| !p.is_empty());
    let entry = entry_for(&key, label, passphrase.is_some());
    let stored = match passphrase {
        Some(passphrase) => key.encrypt(&mut rand::rng(), passphrase)?,
        None => key,
    };
    Ok(NewKey {
        entry,
        private_pem: stored.to_openssh(LineEnding::LF)?,
    })
}

/// Generates a new key pair. RSA takes a few seconds; call this off the UI thread.
pub fn generate(kind: KeyKind, label: &str, passphrase: Option<&str>) -> anyhow::Result<NewKey> {
    let mut rng = rand::rng();
    let key = match kind {
        KeyKind::Ed25519 => PrivateKey::random(&mut rng, Algorithm::Ed25519)?,
        KeyKind::EcdsaP256 => PrivateKey::random(
            &mut rng,
            Algorithm::Ecdsa {
                curve: EcdsaCurve::NistP256,
            },
        )?,
        KeyKind::Rsa4096 => PrivateKey::new(RsaKeypair::random(&mut rng, 4096)?.into(), label)?,
    };
    finish(key, label, passphrase)
}

/// Imports a private key in OpenSSH, PEM/PKCS#8 or PuTTY format. The stored copy is always
/// OpenSSH format, encrypted with the same passphrase when one was needed.
pub fn import(text: &str, label: &str, passphrase: Option<&str>) -> Result<NewKey, ImportError> {
    let passphrase = passphrase.filter(|p| !p.is_empty());
    let key = match russh::keys::decode_secret_key(text, passphrase) {
        Ok(key) => key,
        Err(russh::keys::Error::KeyIsEncrypted) => return Err(ImportError::NeedsPassphrase),
        Err(_) if passphrase.is_some() && looks_like_key(text) => {
            return Err(ImportError::WrongPassphrase);
        }
        Err(_) => return Err(ImportError::Unreadable),
    };
    let label = if label.trim().is_empty() {
        let comment = key.comment().as_str_lossy().trim().to_string();
        if comment.is_empty() {
            "Imported key".to_string()
        } else {
            comment
        }
    } else {
        label.trim().to_string()
    };
    finish(key, &label, passphrase).map_err(|_| ImportError::Unreadable)
}

fn looks_like_key(text: &str) -> bool {
    text.contains("PRIVATE KEY") || text.starts_with("PuTTY-User-Key-File-")
}

/// Loads a stored private key, decrypting it with `passphrase` if it is encrypted.
pub fn load_private(
    path: &Path,
    passphrase: Option<&str>,
) -> Result<PrivateKey, russh::keys::Error> {
    russh::keys::load_secret_key(path, passphrase)
}

#[derive(Default, Serialize, Deserialize)]
struct KeychainFile {
    #[serde(rename = "key", default)]
    keys: Vec<KeyEntry>,
}

pub struct Keychain {
    path: Option<PathBuf>,
    dir: PathBuf,
    file: KeychainFile,
}

impl Keychain {
    pub fn load() -> Self {
        let path = paths::config_dir().join("keychain.toml");
        Self {
            file: load_toml(&path),
            path: Some(path),
            dir: paths::keys_dir(),
        }
    }

    #[cfg(test)]
    pub fn at(dir: &Path) -> Self {
        Self {
            path: Some(dir.join("keychain.toml")),
            dir: dir.join("keys"),
            file: KeychainFile::default(),
        }
    }

    pub fn entries(&self) -> &[KeyEntry] {
        &self.file.keys
    }

    pub fn get(&self, id: Uuid) -> Option<&KeyEntry> {
        self.file.keys.iter().find(|k| k.id == id)
    }

    pub fn private_key_path(&self, id: Uuid) -> PathBuf {
        self.dir.join(id.to_string())
    }

    pub fn add(&mut self, key: NewKey) -> anyhow::Result<Uuid> {
        let id = key.entry.id;
        write_private(&self.private_key_path(id), key.private_pem.as_bytes())?;
        self.file.keys.push(key.entry);
        self.save()?;
        Ok(id)
    }

    pub fn rename(&mut self, id: Uuid, label: &str) -> anyhow::Result<()> {
        if let Some(entry) = self.file.keys.iter_mut().find(|k| k.id == id) {
            entry.label = label.trim().to_string();
            self.save()?;
        }
        Ok(())
    }

    pub fn remove(&mut self, id: Uuid) -> anyhow::Result<()> {
        self.file.keys.retain(|k| k.id != id);
        match std::fs::remove_file(self.private_key_path(id)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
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

    #[test]
    fn generates_and_reloads_keys() {
        let dir = tempfile::tempdir().unwrap();
        let mut keychain = Keychain::at(dir.path());

        let plain = generate(KeyKind::Ed25519, "laptop", None).unwrap();
        assert!(plain.entry.public_key.starts_with("ssh-ed25519 "));
        assert!(plain.entry.public_key.ends_with(" laptop"));
        let id = keychain.add(plain).unwrap();
        let loaded = load_private(&keychain.private_key_path(id), None).unwrap();
        assert_eq!(
            fingerprint(loaded.public_key()),
            keychain.get(id).unwrap().fingerprint
        );

        let locked = generate(KeyKind::EcdsaP256, "work", Some("hunter2")).unwrap();
        assert!(locked.entry.encrypted);
        let id = keychain.add(locked).unwrap();
        let path = keychain.private_key_path(id);
        assert!(matches!(
            load_private(&path, None),
            Err(russh::keys::Error::KeyIsEncrypted)
        ));
        assert!(load_private(&path, Some("hunter2")).is_ok());

        keychain.remove(id).unwrap();
        assert!(!path.exists());
        assert_eq!(keychain.entries().len(), 1);
    }

    #[test]
    fn imports_with_and_without_passphrase() {
        let source = generate(KeyKind::Ed25519, "imported", Some("pw")).unwrap();
        assert!(matches!(
            import(&source.private_pem, "", None),
            Err(ImportError::NeedsPassphrase)
        ));
        assert!(matches!(
            import(&source.private_pem, "", Some("nope")),
            Err(ImportError::WrongPassphrase)
        ));
        let imported = import(&source.private_pem, "", Some("pw")).unwrap();
        assert_eq!(imported.entry.fingerprint, source.entry.fingerprint);
        assert_eq!(imported.entry.label, "imported");
        assert!(imported.entry.encrypted);
        assert!(matches!(
            import("hello", "", None),
            Err(ImportError::Unreadable)
        ));

        let unlabeled = generate(KeyKind::Ed25519, "", None).unwrap();
        let imported = import(&unlabeled.private_pem, "", None).unwrap();
        assert_eq!(imported.entry.label, "Imported key");
    }
}
