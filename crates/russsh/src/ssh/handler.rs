//! The russh client handler: host key verification and authentication banners.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use russh::client;
use russh::keys::PublicKeyOrCertificate;
use tokio::sync::oneshot;

use super::{EventSink, HostKeyDecision, HostKeyPrompt, SessionEvent, Stage};
use crate::store::known_hosts::{self, KnownHost, Verdict};

pub(super) struct Client {
    pub host: String,
    pub port: u16,
    pub known: Vec<KnownHost>,
    pub openssh: Option<PathBuf>,
    pub events: EventSink,
    /// Set when the user refused the host key, to explain why the handshake failed.
    pub rejected: Arc<AtomicBool>,
    pub banners: Arc<parking_lot::Mutex<Vec<String>>>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = server_key.public_key();
        self.events
            .send(SessionEvent::Stage(Stage::VerifyingHostKey));
        let entry = KnownHost::new(&self.host, self.port, &key);

        let previous = match known_hosts::verify(
            &self.known,
            self.openssh.as_deref(),
            &self.host,
            self.port,
            &key,
        ) {
            Verdict::Trusted => {
                self.events.log(format!(
                    "Host key {} {} is known",
                    entry.key_type, entry.fingerprint
                ));
                return Ok(true);
            }
            Verdict::Unknown => None,
            Verdict::Changed { previous } => Some(previous),
        };

        let (reply, decision) = oneshot::channel();
        self.events.send(SessionEvent::HostKey(HostKeyPrompt {
            entry: entry.clone(),
            previous,
            reply,
        }));
        match decision.await.unwrap_or(HostKeyDecision::Reject) {
            HostKeyDecision::AcceptAndSave => {
                self.events
                    .log(format!("Added {} to known hosts", entry.endpoint()));
                self.events.send(SessionEvent::TrustHostKey(entry));
                Ok(true)
            }
            HostKeyDecision::AcceptOnce => {
                self.events
                    .log("Host key accepted for this connection only");
                Ok(true)
            }
            HostKeyDecision::Reject => {
                self.rejected.store(true, Ordering::Relaxed);
                Ok(false)
            }
        }
    }

    async fn auth_banner(
        &mut self,
        banner: &str,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        self.banners.lock().push(banner.to_string());
        Ok(())
    }
}
