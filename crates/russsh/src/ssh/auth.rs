//! Authentication, in the order OpenSSH users expect: the host's keychain key, ssh-agent keys,
//! unencrypted default keys in `~/.ssh`, then password and keyboard-interactive prompts.

use std::path::Path;
use std::sync::Arc;

use russh::MethodKind;
use russh::MethodSet;
use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::agent::client::AgentClient;
use russh::keys::{Algorithm, PrivateKey, PrivateKeyWithHashAlg};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use super::handler::Client;
use super::{
    AuthPrompt, ConnectParams, EventSink, Failure, KeySource, PromptAnswer, PromptField,
    PromptKind, SessionEvent,
};
use crate::store::keychain::load_private;
use crate::store::known_hosts::fingerprint;
use crate::store::paths;
use crate::store::secrets::{SecretId, Secrets};

const DEFAULT_KEYS: [&str; 3] = ["id_ed25519", "id_ecdsa", "id_rsa"];
const MAX_TRIES: usize = 3;

pub(super) fn ssh_failure(error: russh::Error) -> Failure {
    match error {
        russh::Error::Disconnect => {
            Failure::new("Disconnected", "The server closed the connection.")
        }
        russh::Error::ConnectionTimeout | russh::Error::KeepaliveTimeout => {
            Failure::new("Connection timed out", "The server stopped responding.")
        }
        russh::Error::IO(error) => Failure::new("Connection lost", error.to_string()),
        russh::Error::NoCommonAlgo { kind, ours, theirs } => Failure::new(
            "No common algorithm",
            format!(
                "The server and RusSSH share no {kind:?} algorithm (server offers: {}).",
                theirs.join(", ")
            ) + &format!(" RusSSH supports: {}.", ours.join(", ")),
        ),
        other => Failure::new("SSH error", other.to_string()),
    }
}

fn method_names(methods: &MethodSet) -> String {
    methods
        .iter()
        .map(<&str>::from)
        .collect::<Vec<_>>()
        .join(", ")
}

async fn ask(
    events: &EventSink,
    kind: PromptKind,
    fields: Vec<PromptField>,
    can_save: bool,
    retry: bool,
) -> Result<PromptAnswer, Failure> {
    let (reply, answer) = oneshot::channel();
    events.send(SessionEvent::Prompt(AuthPrompt {
        kind,
        fields,
        can_save,
        retry,
        reply,
    }));
    answer.await.map_err(|_| Failure::cancelled())
}

fn hidden(label: &str) -> Vec<PromptField> {
    vec![PromptField {
        label: label.to_string(),
        echo: false,
    }]
}

async fn load_secret(secrets: &Secrets, id: SecretId) -> Option<Zeroizing<String>> {
    let secrets = secrets.clone();
    match tokio::task::spawn_blocking(move || secrets.load(id)).await {
        Ok(Ok(secret)) => secret,
        Ok(Err(error)) => {
            tracing::warn!(%error, "couldn't read from the keyring");
            None
        }
        Err(_) => None,
    }
}

async fn save_secret(secrets: &Secrets, id: SecretId, secret: Zeroizing<String>) -> bool {
    let secrets = secrets.clone();
    match tokio::task::spawn_blocking(move || secrets.save(id, &secret)).await {
        Ok(Ok(())) => true,
        Ok(Err(error)) => {
            tracing::warn!(%error, "couldn't save to the keyring");
            false
        }
        Err(_) => false,
    }
}

async fn load_key(
    path: &Path,
    passphrase: Option<Zeroizing<String>>,
) -> Result<PrivateKey, russh::keys::Error> {
    let path = path.to_path_buf();
    // Decrypting runs bcrypt; keep it off the I/O threads.
    tokio::task::spawn_blocking(move || {
        load_private(&path, passphrase.as_deref().map(String::as_str))
    })
    .await
    .unwrap_or(Err(russh::keys::Error::CouldNotReadKey))
}

/// Loads (and if needed decrypts) a keychain key, using the saved passphrase or asking for one.
async fn unlock(
    key: &KeySource,
    secrets: &Secrets,
    events: &EventSink,
) -> Result<PrivateKey, Failure> {
    let unreadable = |e: russh::keys::Error| {
        Failure::new(
            "Couldn't read key",
            format!("The key \"{}\" couldn't be loaded: {e}", key.label),
        )
    };
    if !key.encrypted {
        return load_key(&key.path, None).await.map_err(unreadable);
    }

    if let Some(saved) = load_secret(secrets, SecretId::KeyPassphrase(key.id)).await {
        match load_key(&key.path, Some(saved)).await {
            Ok(private) => return Ok(private),
            Err(_) => events.log(format!(
                "The saved passphrase for \"{}\" is not correct",
                key.label
            )),
        }
    }

    for attempt in 0..MAX_TRIES {
        let answer = ask(
            events,
            PromptKind::Passphrase {
                key: key.label.clone(),
            },
            hidden("Passphrase"),
            true,
            attempt > 0,
        )
        .await?;
        let passphrase = answer.values.into_iter().next().unwrap_or_default();
        match load_key(&key.path, Some(passphrase.clone())).await {
            Ok(private) => {
                if answer.save
                    && save_secret(secrets, SecretId::KeyPassphrase(key.id), passphrase).await
                {
                    events.log("Passphrase saved in the keyring");
                }
                return Ok(private);
            }
            Err(russh::keys::Error::KeyIsEncrypted) | Err(russh::keys::Error::SshKey(_)) => {
                continue;
            }
            Err(error) => return Err(unreadable(error)),
        }
    }
    Err(Failure::new(
        "Wrong passphrase",
        format!("The passphrase for \"{}\" was not accepted.", key.label),
    ))
}

async fn rsa_hash(
    handle: &Handle<Client>,
    algorithm: &Algorithm,
) -> Result<Option<russh::keys::HashAlg>, Failure> {
    if matches!(algorithm, Algorithm::Rsa { .. }) {
        Ok(handle
            .best_supported_rsa_hash()
            .await
            .map_err(ssh_failure)?
            .flatten())
    } else {
        Ok(None)
    }
}

/// `Ok(None)` on success, otherwise the methods the server still accepts.
async fn try_key(
    handle: &mut Handle<Client>,
    user: &str,
    key: PrivateKey,
) -> Result<Option<MethodSet>, Failure> {
    let hash = rsa_hash(handle, &key.algorithm()).await?;
    match handle
        .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
        .await
        .map_err(ssh_failure)?
    {
        AuthResult::Success => Ok(None),
        AuthResult::Failure {
            remaining_methods, ..
        } => Ok(Some(remaining_methods)),
    }
}

/// Keyboard-interactive with a single hidden prompt is almost always a password prompt.
fn is_password_prompt(prompts: &[russh::client::Prompt]) -> bool {
    prompts.len() == 1 && !prompts[0].echo && prompts[0].prompt.to_lowercase().contains("password")
}

pub(super) async fn authenticate(
    handle: &mut Handle<Client>,
    p: &ConnectParams,
    secrets: &Secrets,
    events: &EventSink,
) -> Result<(), Failure> {
    let user = p.username.as_str();
    let mut methods = match handle.authenticate_none(user).await.map_err(ssh_failure)? {
        AuthResult::Success => return Ok(()),
        AuthResult::Failure {
            remaining_methods, ..
        } => remaining_methods,
    };
    events.log(format!("Server accepts: {}", method_names(&methods)));
    let allows = |methods: &MethodSet, kind: MethodKind| methods.contains(&kind);

    // 1. The key chosen for this host in the keychain.
    if let Some(key) = &p.key
        && allows(&methods, MethodKind::PublicKey)
    {
        let private = unlock(key, secrets, events).await?;
        events.log(format!(
            "Trying key \"{}\" ({})",
            key.label,
            fingerprint(private.public_key())
        ));
        match try_key(handle, user, private).await? {
            None => return Ok(()),
            Some(remaining) => {
                events.log("The server refused the key");
                methods = remaining;
            }
        }
    }

    // 2. Keys held by ssh-agent.
    if p.use_agent
        && allows(&methods, MethodKind::PublicKey)
        && std::env::var_os("SSH_AUTH_SOCK").is_some()
    {
        match AgentClient::connect_env().await {
            Ok(mut agent) => {
                let identities = agent.request_identities().await.unwrap_or_default();
                for identity in identities {
                    if !allows(&methods, MethodKind::PublicKey) {
                        break;
                    }
                    let key = identity.public_key().into_owned();
                    events.log(format!("Trying agent key {}", fingerprint(&key)));
                    let hash = rsa_hash(handle, &key.algorithm()).await?;
                    match handle
                        .authenticate_publickey_with(user, key, hash, &mut agent)
                        .await
                    {
                        Ok(AuthResult::Success) => return Ok(()),
                        Ok(AuthResult::Failure {
                            remaining_methods, ..
                        }) => methods = remaining_methods,
                        Err(error) => events.log(format!("ssh-agent couldn't sign: {error}")),
                    }
                }
            }
            Err(error) => events.log(format!("Couldn't reach ssh-agent: {error}")),
        }
    }

    // 3. Unencrypted default identities, as OpenSSH would try them.
    if p.try_default_keys
        && let Some(dir) = paths::ssh_dir()
    {
        for name in DEFAULT_KEYS {
            if !allows(&methods, MethodKind::PublicKey) {
                break;
            }
            let path = dir.join(name);
            if !path.exists() {
                continue;
            }
            match load_key(&path, None).await {
                Ok(private) => {
                    events.log(format!("Trying {}", path.display()));
                    match try_key(handle, user, private).await? {
                        None => return Ok(()),
                        Some(remaining) => methods = remaining,
                    }
                }
                Err(russh::keys::Error::KeyIsEncrypted) => events.log(format!(
                    "Skipping {}: it has a passphrase (add it to the Keychain or ssh-agent)",
                    path.display()
                )),
                Err(error) => events.log(format!("Couldn't read {}: {error}", path.display())),
            }
        }
    }

    // 4. Password.
    let password_id = p.host_id.map(SecretId::HostPassword);
    let mut saved = match password_id {
        Some(id) if p.password_saved => load_secret(secrets, id).await,
        _ => None,
    };
    if allows(&methods, MethodKind::Password) {
        let mut retry = false;
        for _ in 0..MAX_TRIES {
            let (password, save) = match saved.take() {
                Some(password) => {
                    events.log("Using the saved password");
                    (password, false)
                }
                None => {
                    let answer = ask(
                        events,
                        PromptKind::Password {
                            user: user.to_string(),
                        },
                        hidden("Password"),
                        password_id.is_some(),
                        retry,
                    )
                    .await?;
                    (
                        answer.values.into_iter().next().unwrap_or_default(),
                        answer.save,
                    )
                }
            };
            match handle
                .authenticate_password(user, password.as_str())
                .await
                .map_err(ssh_failure)?
            {
                AuthResult::Success => {
                    if save
                        && let Some(id) = password_id
                        && save_secret(secrets, id, password).await
                    {
                        events.send(SessionEvent::PasswordSaved);
                    }
                    return Ok(());
                }
                AuthResult::Failure {
                    remaining_methods, ..
                } => {
                    events.log("Password rejected");
                    methods = remaining_methods;
                    retry = true;
                    if !allows(&methods, MethodKind::Password) {
                        break;
                    }
                }
            }
        }
    }

    // 5. Keyboard-interactive (PAM prompts, one-time codes).
    if allows(&methods, MethodKind::KeyboardInteractive) {
        let mut retry = false;
        'rounds: for _ in 0..MAX_TRIES {
            let mut response = handle
                .authenticate_keyboard_interactive_start(user, None::<String>)
                .await
                .map_err(ssh_failure)?;
            let mut save_answer = None;
            loop {
                match response {
                    KeyboardInteractiveAuthResponse::Success => {
                        if let (Some(id), Some(password)) = (password_id, save_answer)
                            && save_secret(secrets, id, password).await
                        {
                            events.send(SessionEvent::PasswordSaved);
                        }
                        return Ok(());
                    }
                    KeyboardInteractiveAuthResponse::Failure {
                        remaining_methods, ..
                    } => {
                        events.log("Keyboard-interactive authentication failed");
                        methods = remaining_methods;
                        retry = true;
                        if !allows(&methods, MethodKind::KeyboardInteractive) {
                            break 'rounds;
                        }
                        continue 'rounds;
                    }
                    KeyboardInteractiveAuthResponse::InfoRequest {
                        name,
                        instructions,
                        prompts,
                    } => {
                        let answers: Vec<String> = if prompts.is_empty() {
                            Vec::new()
                        } else if is_password_prompt(&prompts)
                            && let Some(password) = saved.take()
                        {
                            events.log("Using the saved password");
                            vec![password.to_string()]
                        } else {
                            let password_like = is_password_prompt(&prompts);
                            let fields = prompts
                                .iter()
                                .map(|p| PromptField {
                                    label: p.prompt.trim().trim_end_matches(':').to_string(),
                                    echo: p.echo,
                                })
                                .collect();
                            let kind = if password_like {
                                PromptKind::Password {
                                    user: user.to_string(),
                                }
                            } else {
                                PromptKind::Interactive { name, instructions }
                            };
                            let answer = ask(
                                events,
                                kind,
                                fields,
                                password_like && password_id.is_some(),
                                retry,
                            )
                            .await?;
                            if answer.save && password_like {
                                save_answer = answer.values.first().cloned();
                            }
                            answer.values.iter().map(|v| v.to_string()).collect()
                        };
                        response = handle
                            .authenticate_keyboard_interactive_respond(answers)
                            .await
                            .map_err(ssh_failure)?;
                    }
                }
            }
        }
    }

    let accepted = method_names(&methods);
    Err(Failure::new(
        "Authentication failed",
        if accepted.is_empty() {
            format!("{user}@{} rejected every method RusSSH tried.", p.host)
        } else {
            format!(
                "{user}@{} rejected every method RusSSH tried (the server accepts: {accepted}). Check the username, password or key in the host settings.",
                p.host
            )
        },
    ))
}
