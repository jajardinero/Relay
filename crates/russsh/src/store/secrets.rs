//! Passwords and key passphrases live in the desktop keyring (Secret Service: gnome-keyring,
//! KWallet, KeePassXC, …).
//!
//! Every call talks to D-Bus and may block (e.g. while the keyring asks to be unlocked), so
//! callers stay off the UI thread: the SSH session uses `spawn_blocking`, the UI uses GPUI's
//! background executor.

use std::sync::Arc;

use uuid::Uuid;
use zeroize::Zeroizing;

/// RusSSH's own keyring service name.
pub const SERVICE: &str = "russsh";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SecretId {
    HostPassword(Uuid),
    KeyPassphrase(Uuid),
}

impl SecretId {
    fn key(self) -> String {
        match self {
            Self::HostPassword(id) => format!("host:{id}"),
            Self::KeyPassphrase(id) => format!("key:{id}"),
        }
    }
}

pub trait SecretBackend: Send + Sync + 'static {
    fn load(&self, id: SecretId) -> anyhow::Result<Option<Zeroizing<String>>>;
    fn save(&self, id: SecretId, secret: &str) -> anyhow::Result<()>;
    fn delete(&self, id: SecretId) -> anyhow::Result<()>;
}

pub type Secrets = Arc<dyn SecretBackend>;

/// The desktop keyring. Entries are stored under a service name: RusSSH's own ([`SERVICE`]) or
/// the embedding app's, so the two keep separate secrets.
pub struct DesktopKeyring {
    service: String,
}

impl DesktopKeyring {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }
}

impl Default for DesktopKeyring {
    fn default() -> Self {
        Self::new(SERVICE)
    }
}

impl SecretBackend for DesktopKeyring {
    fn load(&self, id: SecretId) -> anyhow::Result<Option<Zeroizing<String>>> {
        match keyring::Entry::new(&self.service, &id.key())?.get_password() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn save(&self, id: SecretId, secret: &str) -> anyhow::Result<()> {
        keyring::Entry::new(&self.service, &id.key())?.set_password(secret)?;
        Ok(())
    }

    fn delete(&self, id: SecretId) -> anyhow::Result<()> {
        match keyring::Entry::new(&self.service, &id.key())?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

/// An in-memory keyring for tests.
#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
pub struct MemoryKeyring(parking_lot::Mutex<std::collections::HashMap<SecretId, String>>);

#[cfg(any(test, feature = "test-support"))]
impl SecretBackend for MemoryKeyring {
    fn load(&self, id: SecretId) -> anyhow::Result<Option<Zeroizing<String>>> {
        Ok(self.0.lock().get(&id).cloned().map(Zeroizing::new))
    }

    fn save(&self, id: SecretId, secret: &str) -> anyhow::Result<()> {
        self.0.lock().insert(id, secret.to_string());
        Ok(())
    }

    fn delete(&self, id: SecretId) -> anyhow::Result<()> {
        self.0.lock().remove(&id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_do_not_collide() {
        let id = Uuid::new_v4();
        assert_ne!(
            SecretId::HostPassword(id).key(),
            SecretId::KeyPassphrase(id).key()
        );
    }

    #[test]
    fn memory_keyring_round_trips() {
        let keyring = MemoryKeyring::default();
        let id = SecretId::HostPassword(Uuid::new_v4());
        assert!(keyring.load(id).unwrap().is_none());
        keyring.save(id, "pw").unwrap();
        assert_eq!(keyring.load(id).unwrap().unwrap().as_str(), "pw");
        keyring.delete(id).unwrap();
        assert!(keyring.load(id).unwrap().is_none());
    }
}
