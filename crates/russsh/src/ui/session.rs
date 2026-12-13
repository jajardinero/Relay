//! A session tab: the connection card (progress, host key and password prompts, errors) and,
//! once connected, the terminal.

use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use tokio::sync::oneshot;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::theme::{self, Palette};
use super::widgets;
use crate::ssh::{
    ConnectParams, Failure, HostKeyDecision, HostKeyPrompt, KeySource, PromptAnswer, PromptKind,
    SessionEvent, SessionHandle, Stage, Wake,
};
use crate::store::known_hosts::{KnownHost, endpoint};
use crate::store::secrets::Secrets;
use crate::terminal::view::{TermStyle, TerminalView};
use crate::terminal::{colors, new_term};

gpui_kit::actions!(connect_card, [CardNext, CardPrev]);

const CARD_CONTEXT: &str = "ConnectCard";

/// Tab cycles through the connection card's buttons (Enter or Space presses the focused one).
pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("tab", CardNext, Some(CARD_CONTEXT)),
        KeyBinding::new("shift-tab", CardPrev, Some(CARD_CONTEXT)),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);

impl TabId {
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// What to connect to, before known hosts and app settings are added.
#[derive(Clone, Debug)]
pub struct ConnectRequest {
    pub label: String,
    pub host_id: Option<Uuid>,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password_saved: bool,
    pub key: Option<KeySource>,
    pub use_agent: bool,
}

impl ConnectRequest {
    pub fn summary(&self) -> String {
        format!("ssh {}@{}", self.username, endpoint(&self.host, self.port))
    }
}

pub enum SessionViewEvent {
    Reconnect,
    Close,
    EditHost(Uuid),
    TrustHostKey(KnownHost),
    PasswordSaved(Uuid),
    Connected(Option<Uuid>),
}

pub enum FocusTarget {
    Input(Entity<InputState>),
    Handle(FocusHandle),
}

impl FocusTarget {
    pub fn focus(self, window: &mut Window, cx: &mut App) {
        match self {
            FocusTarget::Input(input) => input.update(cx, |input, cx| input.focus(window, cx)),
            FocusTarget::Handle(handle) => handle.focus(window, cx),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    NeedsInput,
    Connected,
    Unread,
    Ended,
}

enum Phase {
    Connecting,
    Connected,
    Closed {
        exit_status: Option<u32>,
        reason: Option<String>,
    },
    Failed(Failure),
}

struct PromptInput {
    label: String,
    echo: bool,
    state: Entity<InputState>,
}

struct Prompt {
    kind: PromptKind,
    inputs: Vec<PromptInput>,
    can_save: bool,
    save: bool,
    retry: bool,
    reply: Option<oneshot::Sender<PromptAnswer>>,
}

pub struct SessionView {
    pub id: TabId,
    pub request: ConnectRequest,
    terminal: Entity<TerminalView>,
    handle: Option<SessionHandle>,
    phase: Phase,
    stage: Stage,
    log: Vec<String>,
    host_key: Option<HostKeyPrompt>,
    prompt: Option<Prompt>,
    remote_title: Option<String>,
    unread: bool,
    secrets: Secrets,
    wake: Wake,
    /// Focus for the connection card and its (at most three) action buttons.
    card_focus: FocusHandle,
    card_buttons: [FocusHandle; 3],
    style: TermStyle,
    scrollback: usize,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SessionViewEvent> for SessionView {}

impl SessionView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        request: ConnectRequest,
        params: ConnectParams,
        style: TermStyle,
        scrollback: usize,
        secrets: Secrets,
        wake: Wake,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (term, _) = new_term(80, 24, scrollback);
        let terminal = cx.new(|cx| TerminalView::new(term, style.clone(), scrollback, window, cx));
        let mut view = Self {
            id: TabId::next(),
            request,
            terminal,
            handle: None,
            phase: Phase::Connecting,
            stage: Stage::Connecting,
            log: Vec::new(),
            host_key: None,
            prompt: None,
            remote_title: None,
            unread: false,
            secrets,
            wake,
            card_focus: cx.focus_handle(),
            card_buttons: [cx.focus_handle(), cx.focus_handle(), cx.focus_handle()],
            style,
            scrollback,
            _subscriptions: Vec::new(),
        };
        view.start(params, window, cx);
        view
    }

    /// (Re)connects with a fresh terminal.
    pub fn start(&mut self, params: ConnectParams, window: &mut Window, cx: &mut Context<Self>) {
        self.handle = None;
        let geometry = self.terminal.read(cx).geometry();
        let (term, term_events) = new_term(
            geometry.cols as usize,
            geometry.rows as usize,
            self.scrollback,
        );
        let style = self.style.clone();
        let scrollback = self.scrollback;
        self.terminal = cx.new(|cx| TerminalView::new(term.clone(), style, scrollback, window, cx));
        let handle = SessionHandle::spawn(
            params,
            term,
            term_events,
            geometry,
            self.secrets.clone(),
            self.wake.clone(),
        );
        self.terminal
            .update(cx, |t, _| t.set_sender(Some(handle.sender())));
        self.handle = Some(handle);
        self.phase = Phase::Connecting;
        self.stage = Stage::Connecting;
        self.log.clear();
        self.host_key = None;
        self.prompt = None;
        self.remote_title = None;
        cx.notify();
    }

    pub fn set_style(&mut self, style: TermStyle, scrollback: usize, cx: &mut Context<Self>) {
        self.style = style.clone();
        self.scrollback = scrollback;
        self.terminal
            .update(cx, |t, cx| t.set_style(style, scrollback, cx));
        cx.notify();
    }

    pub fn geometry(&self, cx: &App) -> crate::terminal::Geometry {
        self.terminal.read(cx).geometry()
    }

    pub fn log(&self) -> &[String] {
        &self.log
    }

    #[cfg(test)]
    pub fn color_scheme(&self) -> &str {
        &self.style.color_scheme
    }

    pub fn title(&self) -> String {
        match &self.remote_title {
            Some(title) if !title.trim().is_empty() => title.clone(),
            _ => self.request.label.clone(),
        }
    }

    pub fn status(&self) -> Status {
        match &self.phase {
            Phase::Connecting if self.host_key.is_some() || self.prompt.is_some() => {
                Status::NeedsInput
            }
            Phase::Connecting => Status::Connecting,
            Phase::Connected if self.unread => Status::Unread,
            Phase::Connected => Status::Connected,
            Phase::Closed { .. } | Phase::Failed(_) => Status::Ended,
        }
    }

    /// What the card is waiting for, for tests.
    #[cfg(test)]
    pub fn pending(&self) -> Option<&'static str> {
        if self.host_key.is_some() {
            Some("host-key")
        } else if self.prompt.is_some() {
            Some("prompt")
        } else {
            None
        }
    }

    pub fn is_connected(&self) -> bool {
        matches!(self.phase, Phase::Connected)
    }

    /// What should have keyboard focus: the first prompt field, or the terminal.
    pub fn focus_target(&self, cx: &App) -> FocusTarget {
        if let Some(input) = self.prompt.as_ref().and_then(|p| p.inputs.first()) {
            return FocusTarget::Input(input.state.clone());
        }
        if self.host_key.is_some() || matches!(self.phase, Phase::Failed(_)) {
            return FocusTarget::Handle(self.card_focus.clone());
        }
        FocusTarget::Handle(self.terminal.read(cx).focus_handle().clone())
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus_target(cx).focus(window, cx);
    }

    pub fn mark_seen(&mut self, cx: &mut Context<Self>) {
        if self.unread {
            self.unread = false;
            cx.notify();
        }
    }

    pub fn disconnect(&mut self) {
        if let Some(handle) = &self.handle {
            handle.send(crate::ssh::SessionCmd::Disconnect);
        }
    }

    /// Drains session events. Called whenever a session wakes the UI.
    pub fn poll(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = &self.handle else { return };
        let mut events = Vec::new();
        while let Some(event) = handle.try_event() {
            events.push(event);
        }
        let output = handle.take_output();
        if events.is_empty() && !output {
            return;
        }

        let had_events = !events.is_empty();
        for event in events {
            match event {
                SessionEvent::Stage(stage) => self.stage = stage,
                SessionEvent::Log(line) => {
                    self.log.push(line);
                    if self.log.len() > 200 {
                        self.log.remove(0);
                    }
                }
                SessionEvent::HostKey(prompt) => {
                    self.host_key = Some(prompt);
                    if active {
                        self.card_focus.focus(window, cx);
                    }
                }
                SessionEvent::Prompt(prompt) => {
                    let inputs = prompt
                        .fields
                        .iter()
                        .map(|field| PromptInput {
                            label: field.label.clone(),
                            echo: field.echo,
                            state: cx.new(|cx| InputState::new(window, cx).masked(!field.echo)),
                        })
                        .collect::<Vec<_>>();
                    let last = inputs.len().saturating_sub(1);
                    for (index, field) in inputs.iter().enumerate() {
                        let sub = cx.subscribe_in(
                            &field.state,
                            window,
                            move |this, _, event: &InputEvent, window, cx| {
                                if let InputEvent::PressEnter { .. } = event {
                                    if index < last
                                        && let Some(next) = this
                                            .prompt
                                            .as_ref()
                                            .and_then(|p| p.inputs.get(index + 1))
                                    {
                                        next.state.update(cx, |input, cx| input.focus(window, cx));
                                    } else {
                                        this.submit_prompt(window, cx);
                                    }
                                }
                            },
                        );
                        self._subscriptions.push(sub);
                    }
                    self.prompt = Some(Prompt {
                        kind: prompt.kind,
                        inputs,
                        can_save: prompt.can_save,
                        save: false,
                        retry: prompt.retry,
                        reply: Some(prompt.reply),
                    });
                    if active {
                        self.focus(window, cx);
                    }
                }
                SessionEvent::TrustHostKey(entry) => cx.emit(SessionViewEvent::TrustHostKey(entry)),
                SessionEvent::PasswordSaved => {
                    if let Some(id) = self.request.host_id {
                        cx.emit(SessionViewEvent::PasswordSaved(id));
                    }
                }
                SessionEvent::Connected => {
                    self.phase = Phase::Connected;
                    self.prompt = None;
                    self.host_key = None;
                    self._subscriptions.clear();
                    cx.emit(SessionViewEvent::Connected(self.request.host_id));
                    if active {
                        self.focus(window, cx);
                    }
                }
                SessionEvent::Title(title) => self.remote_title = Some(title),
                SessionEvent::Bell => {
                    if !active {
                        self.unread = true;
                    }
                }
                SessionEvent::Clipboard(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text))
                }
                SessionEvent::Closed {
                    exit_status,
                    reason,
                } => {
                    self.phase = Phase::Closed {
                        exit_status,
                        reason,
                    };
                }
                SessionEvent::Failed(failure) => {
                    self.prompt = None;
                    self.host_key = None;
                    self.phase = Phase::Failed(failure);
                    if active {
                        self.card_focus.focus(window, cx);
                    }
                }
            }
        }

        let mut unread_changed = false;
        if output {
            self.terminal.update(cx, |_, cx| cx.notify());
            // Only the first unread output changes the tab strip; don't re-render it per chunk.
            if !active && self.is_connected() && !self.unread {
                self.unread = true;
                unread_changed = true;
            }
        }
        if had_events || unread_changed {
            cx.notify();
        }
    }

    /// The card buttons currently shown, in visual order.
    fn visible_buttons(&self) -> Vec<&FocusHandle> {
        let has_edit = self.request.host_id.is_some()
            && matches!(&self.phase, Phase::Failed(failure) if !failure.cancelled);
        if self.host_key.is_some() {
            self.card_buttons.iter().collect()
        } else if matches!(self.phase, Phase::Failed(_)) {
            [&self.card_buttons[0]]
                .into_iter()
                .chain(has_edit.then_some(&self.card_buttons[1]))
                .chain([&self.card_buttons[2]])
                .collect()
        } else {
            Vec::new()
        }
    }

    fn cycle_card_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let buttons = self.visible_buttons();
        if buttons.is_empty() {
            return;
        }
        let current = buttons.iter().position(|b| b.is_focused(window));
        let next = match (current, forward) {
            (None, true) => 0,
            (None, false) => buttons.len() - 1,
            (Some(i), true) => (i + 1) % buttons.len(),
            (Some(i), false) => (i + buttons.len() - 1) % buttons.len(),
        };
        buttons[next].clone().focus(window, cx);
    }

    fn answer_host_key(&mut self, decision: HostKeyDecision, cx: &mut Context<Self>) {
        if let Some(prompt) = self.host_key.take() {
            let _ = prompt.reply.send(decision);
        }
        cx.notify();
    }

    fn submit_prompt(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(mut prompt) = self.prompt.take() else {
            return;
        };
        let values = prompt
            .inputs
            .iter()
            .map(|field| Zeroizing::new(field.state.read(cx).value().to_string()))
            .collect();
        if let Some(reply) = prompt.reply.take() {
            let _ = reply.send(PromptAnswer {
                values,
                save: prompt.save,
            });
        }
        self._subscriptions.clear();
        cx.notify();
    }

    fn cancel_prompt(&mut self, cx: &mut Context<Self>) {
        // Dropping the reply cancels the connection.
        self.prompt = None;
        self._subscriptions.clear();
        cx.notify();
    }

    fn render_steps(&self, p: &Palette) -> impl IntoElement {
        let failed = matches!(self.phase, Phase::Failed(_));
        v_flex().gap_2().children(Stage::STEPS.iter().map(|&step| {
            let done = step < self.stage;
            let current = step == self.stage;
            let (icon, color): (AnyElement, Hsla) = if done {
                (
                    Icon::new(IconName::CircleCheck)
                        .size_4()
                        .text_color(p.success)
                        .into_any_element(),
                    p.text,
                )
            } else if current && failed {
                (
                    Icon::new(IconName::CircleAlert)
                        .size_4()
                        .text_color(p.danger)
                        .into_any_element(),
                    p.text,
                )
            } else if current {
                (
                    Spinner::new().small().color(p.accent).into_any_element(),
                    p.text,
                )
            } else {
                (
                    div()
                        .size_4()
                        .rounded_full()
                        .border_1()
                        .border_color(p.border)
                        .into_any_element(),
                    p.muted,
                )
            };
            h_flex()
                .gap_2p5()
                .text_sm()
                .text_color(color)
                .child(
                    div()
                        .size_4()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon),
                )
                .child(step.label())
        }))
    }

    fn render_host_key(
        &self,
        prompt: &HostKeyPrompt,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let changed = prompt.previous.is_some();
        let accent = if changed { p.danger } else { p.warning };
        let title = if changed {
            "WARNING: the host key has changed"
        } else {
            "Unknown host"
        };
        let body = if changed {
            format!(
                "The key presented by {} doesn't match the one you accepted before ({}). Someone could be intercepting the connection, or the server was reinstalled.",
                prompt.entry.endpoint(),
                prompt.previous.clone().unwrap_or_default()
            )
        } else {
            format!(
                "The authenticity of {} can't be established. Check that the fingerprint matches the server before you continue.",
                prompt.entry.endpoint()
            )
        };
        v_flex()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(accent.opacity(0.5))
            .bg(accent.opacity(0.08))
            .child(
                h_flex()
                    .gap_2()
                    .text_color(accent)
                    .font_semibold()
                    .child(
                        Icon::new(if changed {
                            IconName::ShieldAlert
                        } else {
                            IconName::Shield
                        })
                        .size_4(),
                    )
                    .child(title),
            )
            .child(div().text_sm().text_color(p.text).child(body))
            .child(
                v_flex()
                    .gap_1()
                    .p_3()
                    .rounded_md()
                    .bg(p.window)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(prompt.entry.key_type.clone()),
                    )
                    .child(
                        div()
                            .text_color(p.text)
                            .child(prompt.entry.fingerprint.clone()),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("hk-close")
                            .track_focus(&self.card_buttons[0])
                            .ghost()
                            .label("Close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.answer_host_key(HostKeyDecision::Reject, cx)
                            })),
                    )
                    .child(
                        Button::new("hk-once")
                            .track_focus(&self.card_buttons[1])
                            .outline()
                            .label("Continue once")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.answer_host_key(HostKeyDecision::AcceptOnce, cx)
                            })),
                    )
                    .child({
                        let button = Button::new("hk-save")
                            .track_focus(&self.card_buttons[2])
                            .label(if changed {
                                "Replace and continue"
                            } else {
                                "Add and continue"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.answer_host_key(HostKeyDecision::AcceptAndSave, cx)
                            }));
                        if changed {
                            button.danger()
                        } else {
                            button.primary()
                        }
                    }),
            )
    }

    fn render_prompt(
        &self,
        prompt: &Prompt,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (title, subtitle) = match &prompt.kind {
            PromptKind::Password { user } => (
                "Password".to_string(),
                format!("Enter the password for {user}@{}", self.request.host),
            ),
            PromptKind::Passphrase { key } => (
                "Key passphrase".to_string(),
                format!("The key \"{key}\" is protected by a passphrase"),
            ),
            PromptKind::Interactive { name, instructions } => (
                if name.trim().is_empty() {
                    "Verification".to_string()
                } else {
                    name.clone()
                },
                if instructions.trim().is_empty() {
                    format!("{} asks for more information", self.request.host)
                } else {
                    instructions.clone()
                },
            ),
        };
        let save_label = match prompt.kind {
            PromptKind::Passphrase { .. } => "Remember the passphrase in the system keyring",
            _ => "Save the password in the system keyring",
        };
        v_flex()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(p.border)
            .bg(p.window.opacity(0.6))
            .child(
                h_flex()
                    .gap_2()
                    .font_semibold()
                    .child(Icon::new(IconName::Lock).size_4().text_color(p.accent))
                    .child(title),
            )
            .child(div().text_sm().text_color(p.muted).child(subtitle))
            .when(prompt.retry, |el| {
                el.child(widgets::inline_error(
                    "Permission denied, please try again.",
                    p,
                ))
            })
            .children(prompt.inputs.iter().map(|field| {
                widgets::field(
                    field.label.clone(),
                    Input::new(&field.state).when(!field.echo, |input| input.mask_toggle()),
                    p,
                )
            }))
            .when(prompt.can_save, |el| {
                el.child(
                    Switch::new("prompt-save")
                        .checked(prompt.save)
                        .label(save_label)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            if let Some(prompt) = &mut this.prompt {
                                prompt.save = *checked;
                                cx.notify();
                            }
                        })),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("prompt-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_prompt(cx))),
                    )
                    .child(
                        Button::new("prompt-ok")
                            .primary()
                            .label("Continue")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.submit_prompt(window, cx)),
                            ),
                    ),
            )
    }

    fn render_card(
        &self,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let failure = match &self.phase {
            Phase::Failed(failure) => Some(failure.clone()),
            _ => None,
        };
        let host_id = self.request.host_id;
        let tile_color = host_id.map(|id| theme::tile_color(&id)).unwrap_or(p.accent);
        let _ = window;

        let header = h_flex()
            .gap_3()
            .child(widgets::tile(IconName::Server, tile_color, 44.))
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .text_lg()
                            .font_semibold()
                            .truncate()
                            .child(self.request.label.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(p.muted)
                            .font_family(cx.theme().mono_font_family.clone())
                            .truncate()
                            .child(self.request.summary()),
                    ),
            );

        let log_lines = self
            .log
            .iter()
            .rev()
            .take(6)
            .rev()
            .cloned()
            .collect::<Vec<_>>();
        let log = v_flex()
            .gap_0p5()
            .p_3()
            .rounded_md()
            .bg(p.window)
            .font_family(cx.theme().mono_font_family.clone())
            .text_xs()
            .text_color(p.muted)
            .when(log_lines.is_empty(), |el| el.child("…"))
            .children(
                log_lines
                    .into_iter()
                    .map(|line| div().truncate().child(line)),
            );

        let footer = match &failure {
            Some(failure) => h_flex()
                .gap_2()
                .justify_end()
                .child(
                    Button::new("card-close")
                        .track_focus(&self.card_buttons[0])
                        .ghost()
                        .label("Close")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SessionViewEvent::Close))),
                )
                .when_some(host_id.filter(|_| !failure.cancelled), |el, id| {
                    el.child(
                        Button::new("card-edit")
                            .track_focus(&self.card_buttons[1])
                            .outline()
                            .icon(IconName::Pencil)
                            .label("Edit host")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(SessionViewEvent::EditHost(id))
                            })),
                    )
                })
                .child(
                    Button::new("card-retry")
                        .track_focus(&self.card_buttons[2])
                        .primary()
                        .icon(IconName::RotateCw)
                        .label("Retry")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SessionViewEvent::Reconnect))),
                ),
            None => h_flex().justify_end().when(
                self.prompt.is_none() && self.host_key.is_none(),
                |el| {
                    el.child(
                        Button::new("card-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SessionViewEvent::Close))),
                    )
                },
            ),
        };

        div()
            .absolute()
            .inset_0()
            .bg(p.content)
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .id("connect-card")
                    .when(!self.visible_buttons().is_empty(), |el| {
                        el.key_context(CARD_CONTEXT)
                    })
                    .track_focus(&self.card_focus)
                    .on_action(cx.listener(|this, _: &CardNext, window, cx| {
                        this.cycle_card_focus(true, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &CardPrev, window, cx| {
                        this.cycle_card_focus(false, window, cx)
                    }))
                    .w(px(560.))
                    .max_w_full()
                    .max_h_full()
                    .overflow_y_scroll()
                    .gap_5()
                    .p_6()
                    .rounded_xl()
                    .bg(p.card)
                    .border_1()
                    .border_color(p.border)
                    .shadow_lg()
                    .child(header)
                    .child(self.render_steps(p))
                    .when_some(failure.as_ref(), |el, failure| {
                        el.child(
                            v_flex()
                                .gap_1()
                                .p_3()
                                .rounded_md()
                                .bg(if failure.cancelled {
                                    p.window
                                } else {
                                    p.danger.opacity(0.1)
                                })
                                .child(
                                    div()
                                        .font_semibold()
                                        .text_color(if failure.cancelled {
                                            p.text
                                        } else {
                                            p.danger
                                        })
                                        .child(failure.title.clone()),
                                )
                                .when(!failure.detail.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_sm()
                                            .text_color(p.text)
                                            .child(failure.detail.clone()),
                                    )
                                }),
                        )
                    })
                    .when_some(self.host_key.as_ref(), |el, prompt| {
                        el.child(self.render_host_key(prompt, p, cx))
                    })
                    .when_some(self.prompt.as_ref(), |el, prompt| {
                        el.child(self.render_prompt(prompt, p, cx))
                    })
                    .child(log)
                    .child(footer),
            )
    }

    fn render_closed_banner(
        &self,
        exit_status: Option<u32>,
        reason: Option<String>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let message = match (exit_status, reason) {
            (_, Some(reason)) => reason,
            (Some(status), None) => format!("The shell exited with status {status}"),
            (None, None) => "The server closed the session".to_string(),
        };
        h_flex()
            .absolute()
            .bottom_4()
            .left_4()
            .right_4()
            .gap_3()
            .px_4()
            .py_3()
            .rounded_lg()
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .shadow_lg()
            .child(Icon::new(IconName::Unplug).size_4().text_color(p.muted))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_semibold().child("Connection closed"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(p.muted)
                            .truncate()
                            .child(message),
                    ),
            )
            .child(
                Button::new("closed-close")
                    .ghost()
                    .label("Close tab")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SessionViewEvent::Close))),
            )
            .child(
                Button::new("closed-reconnect")
                    .primary()
                    .icon(IconName::RotateCw)
                    .label("Reconnect")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SessionViewEvent::Reconnect))),
            )
    }
}

impl Render for SessionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let background =
            crate::terminal::element::hsla(colors::by_id(&self.style.color_scheme).background);
        let closed = match &self.phase {
            Phase::Closed {
                exit_status,
                reason,
            } => Some((*exit_status, reason.clone())),
            _ => None,
        };
        let show_card = matches!(self.phase, Phase::Connecting | Phase::Failed(_));

        div()
            .relative()
            .size_full()
            .bg(background)
            // The terminal is always laid out so its size is known before the shell opens.
            .child(
                div()
                    .size_full()
                    .px_2()
                    .pt_1()
                    .pb_2()
                    .child(self.terminal.clone()),
            )
            .when(show_card, |el| el.child(self.render_card(&p, window, cx)))
            .when_some(closed, |el, (status, reason)| {
                el.child(self.render_closed_banner(status, reason, &p, cx))
            })
    }
}
