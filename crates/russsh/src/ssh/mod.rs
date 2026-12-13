//! SSH sessions. Each session is a task on a shared tokio runtime; the UI talks to it with
//! [`SessionCmd`]s and receives [`SessionEvent`]s, woken through [`Wake`].

mod auth;
mod handler;
mod session;
#[cfg(any(test, feature = "test-support"))]
pub mod test_server;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use alacritty_terminal::event::Event as TermEvent;
use tokio::sync::{mpsc, oneshot, watch};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::store::known_hosts::KnownHost;
use crate::store::secrets::Secrets;
use crate::terminal::{Geometry, SharedTerm};

/// The tokio runtime all SSH sessions share. GPUI owns the main thread and isn't tokio-based.
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("russsh-io")
            .enable_all()
            .build()
            .expect("couldn't start the SSH runtime")
    })
}

/// A bounded notification channel: a burst of session events produces one pending UI wake.
#[derive(Clone, Default)]
pub struct Wake(Option<async_channel::Sender<()>>);

impl Wake {
    pub fn channel() -> (Self, async_channel::Receiver<()>) {
        let (tx, rx) = async_channel::bounded(1);
        (Self(Some(tx)), rx)
    }

    pub fn notify(&self) {
        if let Some(tx) = &self.0 {
            let _ = tx.try_send(());
        }
    }
}

/// A keychain key to authenticate with.
#[derive(Clone, Debug)]
pub struct KeySource {
    pub id: Uuid,
    pub label: String,
    pub path: PathBuf,
    pub encrypted: bool,
}

#[derive(Clone, Debug)]
pub struct ConnectParams {
    pub host: String,
    pub port: u16,
    pub username: String,
    /// The saved host, if any: its password may be in the keyring and can be saved there.
    pub host_id: Option<Uuid>,
    pub password_saved: bool,
    pub key: Option<KeySource>,
    pub use_agent: bool,
    /// Try unencrypted `~/.ssh/id_*` keys, like OpenSSH does.
    pub try_default_keys: bool,
    pub keepalive: Option<Duration>,
    pub known_hosts: Vec<KnownHost>,
    pub openssh_known_hosts: Option<PathBuf>,
    pub connect_timeout: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Connecting,
    VerifyingHostKey,
    Authenticating,
    OpeningShell,
    Connected,
}

impl Stage {
    pub const STEPS: [Stage; 4] = [
        Stage::Connecting,
        Stage::VerifyingHostKey,
        Stage::Authenticating,
        Stage::OpeningShell,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Stage::Connecting => "Connecting",
            Stage::VerifyingHostKey => "Verifying host key",
            Stage::Authenticating => "Authenticating",
            Stage::OpeningShell => "Opening shell",
            Stage::Connected => "Connected",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKeyDecision {
    Reject,
    AcceptOnce,
    AcceptAndSave,
}

pub struct HostKeyPrompt {
    pub entry: KnownHost,
    /// Set when a different key was accepted for this host before.
    pub previous: Option<String>,
    pub reply: oneshot::Sender<HostKeyDecision>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PromptKind {
    Password { user: String },
    Passphrase { key: String },
    Interactive { name: String, instructions: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PromptField {
    pub label: String,
    pub echo: bool,
}

pub struct AuthPrompt {
    pub kind: PromptKind,
    pub fields: Vec<PromptField>,
    /// Offer "save in keyring".
    pub can_save: bool,
    /// The previous answer was rejected.
    pub retry: bool,
    pub reply: oneshot::Sender<PromptAnswer>,
}

pub struct PromptAnswer {
    pub values: Vec<Zeroizing<String>>,
    pub save: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub title: String,
    pub detail: String,
    pub cancelled: bool,
}

impl Failure {
    pub fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            cancelled: false,
        }
    }

    pub fn cancelled() -> Self {
        Self {
            title: "Connection cancelled".into(),
            detail: String::new(),
            cancelled: true,
        }
    }
}

pub enum SessionEvent {
    Stage(Stage),
    Log(String),
    HostKey(HostKeyPrompt),
    Prompt(AuthPrompt),
    /// The user chose "Add and continue": remember this host key.
    TrustHostKey(KnownHost),
    /// A password typed at the prompt was saved in the keyring.
    PasswordSaved,
    Connected,
    Title(String),
    Bell,
    Clipboard(String),
    Closed {
        exit_status: Option<u32>,
        reason: Option<String>,
    },
    Failed(Failure),
}

pub enum SessionCmd {
    Input(Vec<u8>),
    Resize(Geometry),
    Disconnect,
}

/// Sends events to the UI and wakes it.
#[derive(Clone)]
pub(crate) struct EventSink {
    tx: std::sync::mpsc::Sender<SessionEvent>,
    wake: Wake,
}

impl EventSink {
    fn send(&self, event: SessionEvent) {
        let _ = self.tx.send(event);
        self.wake.notify();
    }

    fn log(&self, line: impl Into<String>) {
        let line = line.into();
        tracing::debug!(target: "russsh::session", "{line}");
        self.send(SessionEvent::Log(line));
    }
}

/// The UI's side of a running session. Dropping it disconnects.
pub struct SessionHandle {
    cmds: mpsc::UnboundedSender<SessionCmd>,
    events: std::sync::mpsc::Receiver<SessionEvent>,
    output: Arc<AtomicBool>,
    cancel: watch::Sender<bool>,
}

impl SessionHandle {
    pub fn spawn(
        params: ConnectParams,
        term: SharedTerm,
        term_events: mpsc::UnboundedReceiver<TermEvent>,
        geometry: Geometry,
        secrets: Secrets,
        wake: Wake,
    ) -> Self {
        let (cmds, cmd_rx) = mpsc::unbounded_channel();
        let (event_tx, events) = std::sync::mpsc::channel();
        let (cancel, cancel_rx) = watch::channel(false);
        let output = Arc::new(AtomicBool::new(false));

        let ctx = session::Context {
            params,
            term,
            term_events,
            cmds: cmd_rx,
            cancel: cancel_rx,
            events: EventSink { tx: event_tx, wake },
            secrets,
            output: output.clone(),
            geometry,
        };
        runtime().spawn(session::run(ctx));

        Self {
            cmds,
            events,
            output,
            cancel,
        }
    }

    pub fn send(&self, cmd: SessionCmd) {
        let _ = self.cmds.send(cmd);
    }

    pub fn sender(&self) -> mpsc::UnboundedSender<SessionCmd> {
        self.cmds.clone()
    }

    pub fn try_event(&self) -> Option<SessionEvent> {
        self.events.try_recv().ok()
    }

    /// Whether new output arrived since the last call.
    pub fn take_output(&self) -> bool {
        self.output.swap(false, Ordering::Relaxed)
    }
}

impl Drop for SessionHandle {
    fn drop(&mut self) {
        let _ = self.cancel.send(true);
    }
}
