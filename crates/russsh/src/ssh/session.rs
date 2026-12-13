//! One SSH session: connect, verify, authenticate, open a shell, then shuttle bytes between the
//! channel and the terminal until either side closes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
use russh::client::{self, Handle, Msg};
use russh::{Channel, ChannelMsg, ChannelWriteHalf, Disconnect};
use tokio::sync::{mpsc, watch};

use super::auth::{self, ssh_failure};
use super::handler::Client;
use super::{ConnectParams, EventSink, Failure, SessionCmd, SessionEvent, Stage};
use crate::store::known_hosts::endpoint;
use crate::store::secrets::Secrets;
use crate::terminal::{Geometry, SharedTerm, colors};

pub(super) struct Context {
    pub params: ConnectParams,
    pub term: SharedTerm,
    pub term_events: mpsc::UnboundedReceiver<TermEvent>,
    pub cmds: mpsc::UnboundedReceiver<SessionCmd>,
    pub cancel: watch::Receiver<bool>,
    pub events: EventSink,
    pub secrets: Secrets,
    pub output: Arc<AtomicBool>,
    pub geometry: Geometry,
}

async fn cancelled(cancel: &mut watch::Receiver<bool>) {
    // An error means the UI dropped the session handle: cancel as well.
    let _ = cancel.wait_for(|c| *c).await;
}

pub(super) async fn run(mut ctx: Context) {
    let mut cancel = ctx.cancel.clone();
    let established = tokio::select! {
        result = establish(&mut ctx) => result,
        _ = cancelled(&mut cancel) => Err(Failure::cancelled()),
    };

    match established {
        Ok((handle, channel)) => {
            ctx.events.send(SessionEvent::Stage(Stage::Connected));
            ctx.events.send(SessionEvent::Connected);
            let (exit_status, reason) = pump(&mut ctx, &handle, channel).await;
            let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
            ctx.events.send(SessionEvent::Closed {
                exit_status,
                reason,
            });
        }
        Err(failure) => {
            tracing::info!(host = %ctx.params.host, title = %failure.title, detail = %failure.detail, "connection failed");
            ctx.events.send(SessionEvent::Failed(failure));
        }
    }
}

fn io_failure(error: std::io::Error, host: &str, port: u16) -> Failure {
    use std::io::ErrorKind;
    let target = endpoint(host, port);
    match error.kind() {
        ErrorKind::ConnectionRefused => Failure::new(
            "Connection refused",
            format!(
                "Nothing is accepting SSH connections on {target}. Check the address and port."
            ),
        ),
        ErrorKind::HostUnreachable | ErrorKind::NetworkUnreachable => Failure::new(
            "Host unreachable",
            format!("There is no route to {target}."),
        ),
        ErrorKind::TimedOut => {
            Failure::new("Connection timed out", format!("{target} did not respond."))
        }
        _ if error.to_string().contains("lookup") || error.to_string().contains("resolve") => {
            Failure::new("Host not found", format!("Couldn't resolve \"{host}\"."))
        }
        _ => Failure::new("Couldn't connect", format!("{target}: {error}")),
    }
}

async fn establish(ctx: &mut Context) -> Result<(Handle<Client>, Channel<Msg>), Failure> {
    let p = &ctx.params;
    let events = &ctx.events;
    events.send(SessionEvent::Stage(Stage::Connecting));
    events.log(format!("Connecting to {}…", endpoint(&p.host, p.port)));

    let socket = match tokio::time::timeout(
        p.connect_timeout,
        tokio::net::TcpStream::connect((p.host.as_str(), p.port)),
    )
    .await
    {
        Err(_) => {
            return Err(Failure::new(
                "Connection timed out",
                format!(
                    "{} did not respond within {} seconds.",
                    endpoint(&p.host, p.port),
                    p.connect_timeout.as_secs()
                ),
            ));
        }
        Ok(Err(error)) => return Err(io_failure(error, &p.host, p.port)),
        Ok(Ok(socket)) => socket,
    };
    let _ = socket.set_nodelay(true);
    if let Ok(peer) = socket.peer_addr() {
        events.log(format!("Connected to {peer}, starting the SSH handshake"));
    }

    let config = Arc::new(client::Config {
        keepalive_interval: p.keepalive,
        keepalive_max: 3,
        nodelay: true,
        ..Default::default()
    });
    let rejected = Arc::new(AtomicBool::new(false));
    let banners = Arc::new(parking_lot::Mutex::new(Vec::new()));
    let handler = Client {
        host: p.host.clone(),
        port: p.port,
        known: p.known_hosts.clone(),
        openssh: p.openssh_known_hosts.clone(),
        events: events.clone(),
        rejected: rejected.clone(),
        banners: banners.clone(),
    };

    // No timeout here: the handshake waits while the user reads the host key prompt.
    let mut handle = client::connect_stream(config, socket, handler)
        .await
        .map_err(|error| {
            if rejected.load(Ordering::Relaxed) {
                Failure::new(
                    "Host key not accepted",
                    "The connection was closed because the host key was not trusted.",
                )
            } else {
                ssh_failure(error)
            }
        })?;

    events.send(SessionEvent::Stage(Stage::Authenticating));
    events.log(format!("Authenticating as {}", p.username));
    auth::authenticate(&mut handle, p, &ctx.secrets, events).await?;
    events.log("Authenticated");

    events.send(SessionEvent::Stage(Stage::OpeningShell));
    let channel = handle.channel_open_session().await.map_err(ssh_failure)?;

    // Use the newest size: the window may have been resized while connecting.
    while let Ok(cmd) = ctx.cmds.try_recv() {
        if let SessionCmd::Resize(geometry) = cmd {
            ctx.geometry = geometry;
        }
    }
    let g = ctx.geometry;
    channel
        .request_pty(
            true,
            "xterm-256color",
            g.cols as u32,
            g.rows as u32,
            g.pixel_width(),
            g.pixel_height(),
            &[],
        )
        .await
        .map_err(ssh_failure)?;
    if let Ok(lang) = std::env::var("LANG") {
        let _ = channel.set_env(false, "LANG", lang).await;
    }
    let _ = channel.set_env(false, "COLORTERM", "truecolor").await;
    channel.request_shell(true).await.map_err(ssh_failure)?;

    // Show the server's pre-login banner the way OpenSSH does: in the terminal.
    let banners = std::mem::take(&mut *banners.lock());
    if !banners.is_empty() {
        let text = banners.concat().replace("\r\n", "\n").replace('\n', "\r\n");
        let mut processor: Processor<StdSyncHandler> = Processor::new();
        processor.advance(&mut *ctx.term.lock(), text.as_bytes());
    }

    Ok((handle, channel))
}

async fn handle_term_event(event: TermEvent, writer: &ChannelWriteHalf<Msg>, ctx: &Context) {
    match event {
        TermEvent::PtyWrite(reply) => {
            let _ = writer.data_bytes(reply.into_bytes()).await;
        }
        TermEvent::ColorRequest(index, format) => {
            let term_colors = *ctx.term.lock().colors();
            let scheme = colors::active();
            let color = if index < 256 {
                colors::indexed(index as u8, &term_colors, scheme)
            } else {
                match index {
                    256 => term_colors[256].unwrap_or(scheme.foreground),
                    257 => term_colors[257].unwrap_or(scheme.background),
                    _ => term_colors[index].unwrap_or(scheme.cursor),
                }
            };
            let _ = writer.data_bytes(format(color).into_bytes()).await;
        }
        TermEvent::TextAreaSizeRequest(format) => {
            let reply = format(ctx.geometry.window_size());
            let _ = writer.data_bytes(reply.into_bytes()).await;
        }
        TermEvent::Title(title) => ctx.events.send(SessionEvent::Title(title)),
        TermEvent::ResetTitle => ctx.events.send(SessionEvent::Title(String::new())),
        TermEvent::Bell => ctx.events.send(SessionEvent::Bell),
        TermEvent::ClipboardStore(_, text) => ctx.events.send(SessionEvent::Clipboard(text)),
        _ => {}
    }
}

fn mark_output(ctx: &Context) {
    ctx.output.store(true, Ordering::Relaxed);
    ctx.events.wake.notify();
}

async fn pump(
    ctx: &mut Context,
    handle: &Handle<Client>,
    channel: Channel<Msg>,
) -> (Option<u32>, Option<String>) {
    let (mut reader, writer) = channel.split();
    let mut processor: Processor<StdSyncHandler> = Processor::new();
    let mut exit_status = None;
    let mut reason = None;
    let mut cancel = ctx.cancel.clone();

    loop {
        // Programs can batch a redraw with "synchronized updates"; flush it if it never ends.
        let sync_deadline = processor.sync_timeout().sync_timeout();
        let deadline =
            tokio::time::Instant::from_std(sync_deadline.unwrap_or_else(std::time::Instant::now));

        tokio::select! {
            message = reader.wait() => match message {
                Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                    processor.advance(&mut *ctx.term.lock(), &data);
                    mark_output(ctx);
                }
                Some(ChannelMsg::ExitStatus { exit_status: status }) => exit_status = Some(status),
                Some(ChannelMsg::ExitSignal { signal_name, error_message, .. }) => {
                    reason = Some(if error_message.is_empty() {
                        format!("Terminated by signal {signal_name:?}")
                    } else {
                        error_message
                    });
                }
                Some(ChannelMsg::Close) | None => break,
                Some(_) => {}
            },
            cmd = ctx.cmds.recv() => match cmd {
                Some(SessionCmd::Input(bytes)) => {
                    if writer.data_bytes(bytes).await.is_err() {
                        break;
                    }
                }
                Some(SessionCmd::Resize(g)) => {
                    ctx.geometry = g;
                    let _ = writer.window_change(g.cols as u32, g.rows as u32, g.pixel_width(), g.pixel_height()).await;
                }
                Some(SessionCmd::Disconnect) | None => {
                    reason = Some("Disconnected".into());
                    let _ = writer.close().await;
                    break;
                }
            },
            Some(event) = ctx.term_events.recv() => handle_term_event(event, &writer, ctx).await,
            _ = tokio::time::sleep_until(deadline), if sync_deadline.is_some() => {
                processor.stop_sync(&mut *ctx.term.lock());
                mark_output(ctx);
            }
            _ = cancelled(&mut cancel) => {
                let _ = writer.close().await;
                reason = Some("Disconnected".into());
                break;
            }
        }

        if handle.is_closed() && exit_status.is_none() && reason.is_none() {
            reason = Some("The connection was lost".into());
            break;
        }
    }
    (exit_status, reason)
}
