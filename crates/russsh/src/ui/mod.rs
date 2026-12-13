//! The RusSSH window: a title bar holding the Vault tab and session tabs, the vault (sidebar plus
//! Hosts, Keychain, Known Hosts and Settings) and the active session.
//!
//! Another GPUI Kit app can embed the same view ([`RusSsh::embedded`]): it draws its own
//! navigation and tabs, and asks this view for the vault pages ([`RusSsh::render_page`]) and the
//! active session ([`RusSsh::render_session`]).

mod host_editor;
mod hosts;
mod keychain;
mod known_hosts;
mod session;
mod session_panel;
mod settings;
#[cfg(test)]
mod tests;
pub mod theme;
mod widgets;

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::sidebar::{Sidebar, SidebarMenu, SidebarMenuItem};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme, Icon, Placement, Selectable as _, Sizable, TitleBar, WindowExt, h_flex, v_flex,
};
use gpui_kit::{prelude::*, *};
use uuid::Uuid;

use self::host_editor::{GroupEditor, HostEditor};
use self::session::{ConnectRequest, SessionViewEvent};
use self::session_panel::SessionPanelTab;
use self::theme::Palette;
use crate::ssh::{ConnectParams, KeySource, Wake};
use crate::store::hosts::{DEFAULT_PORT, Group, Host, HostStore, Target, parse_target};
use crate::store::keychain::Keychain;
use crate::store::known_hosts::KnownHostStore;
use crate::store::paths;
use crate::store::secrets::{SecretId, Secrets};
use crate::store::settings::{AppSettings, MAX_FONT_SIZE, MIN_FONT_SIZE};
use crate::terminal::colors;
use crate::terminal::view::TermStyle;

gpui_kit::actions!(
    russsh,
    [
        NewTab,
        CloseTab,
        NextTab,
        PrevTab,
        TogglePanel,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        Quit
    ]
);

pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("ctrl-shift-t", NewTab, None),
        KeyBinding::new("ctrl-shift-w", CloseTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        KeyBinding::new("ctrl-pagedown", NextTab, None),
        KeyBinding::new("ctrl-pageup", PrevTab, None),
        KeyBinding::new("ctrl-shift-b", TogglePanel, None),
        KeyBinding::new("ctrl-=", ZoomIn, None),
        KeyBinding::new("ctrl-+", ZoomIn, None),
        KeyBinding::new("ctrl--", ZoomOut, None),
        KeyBinding::new("ctrl-0", ZoomReset, None),
        KeyBinding::new("ctrl-shift-q", Quit, None),
    ]
}

pub use self::session::key_bindings as session_key_bindings;
pub use self::session::{SessionView, Status, TabId};

/// The key context around the active session when RusSSH is embedded; see
/// [`embedded_key_bindings`].
pub const SESSION_CONTEXT: &str = "SshSession";

/// Session shortcuts for an app that embeds RusSSH. They only apply inside a session, unlike the
/// standalone app's [`key_bindings`], which are global.
pub fn embedded_key_bindings() -> Vec<KeyBinding> {
    let context = Some(SESSION_CONTEXT);
    vec![
        KeyBinding::new("ctrl-shift-w", CloseTab, context),
        KeyBinding::new("ctrl-shift-b", TogglePanel, context),
        KeyBinding::new("ctrl-=", ZoomIn, context),
        KeyBinding::new("ctrl-+", ZoomIn, context),
        KeyBinding::new("ctrl--", ZoomOut, context),
        KeyBinding::new("ctrl-0", ZoomReset, context),
    ]
}

/// Whether RusSSH owns the window or lives inside another app's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// RusSSH's own window: its title bar, tabs, sidebar and theme.
    Standalone,
    /// Inside another app, which draws the navigation and tabs and owns the window title and the
    /// GPUI Kit theme.
    Embedded,
}

/// Sent when the shown session changes: a new session opened (`Some`), the user picked a session,
/// or the last shown one closed (`None`, back to the vault). An embedding app follows it with its
/// own tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultEvent {
    Activated(Option<TabId>),
}

/// Started from the command line: `russsh user@host:port`.
pub struct LaunchRequest {
    pub target: Target,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Hosts,
    Keychain,
    KnownHosts,
    Settings,
}

impl Page {
    /// Every page, in sidebar order, with its label and icon.
    pub const ALL: [(Page, &'static str, IconName); 4] = [
        (Page::Hosts, "Hosts", IconName::Server),
        (Page::Keychain, "Keychain", IconName::KeyRound),
        (Page::KnownHosts, "Known Hosts", IconName::ShieldCheck),
        (Page::Settings, "Settings", IconName::Settings),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HostLayout {
    Grid,
    List,
}

struct SessionTab {
    id: TabId,
    view: Entity<SessionView>,
    _subscriptions: [Subscription; 2],
}

pub struct RusSsh {
    mode: Mode,
    hosts: HostStore,
    keychain: Keychain,
    known: KnownHostStore,
    settings: AppSettings,
    secrets: Secrets,
    wake: Wake,
    tabs: Vec<SessionTab>,
    active: Option<TabId>,
    page: Page,
    group: Option<Uuid>,
    layout: HostLayout,
    search: Entity<InputState>,
    known_search: Entity<InputState>,
    settings_form: settings::SettingsForm,
    panel_open: bool,
    panel_tab: SessionPanelTab,
    panel_font_view: bool,
    panel_fonts: Vec<settings::FontChoice>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// Everything the vault keeps on disk.
pub struct Stores {
    pub hosts: HostStore,
    pub keychain: Keychain,
    pub known: KnownHostStore,
    pub settings: AppSettings,
}

impl Stores {
    pub fn load() -> Self {
        Self {
            hosts: HostStore::load(),
            keychain: Keychain::load(),
            known: KnownHostStore::load(),
            settings: AppSettings::load(),
        }
    }
}

/// The local user name, used when a host has none (like OpenSSH).
pub fn local_username() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "root".into())
}

impl EventEmitter<VaultEvent> for RusSsh {}

impl RusSsh {
    /// RusSSH as its own window.
    pub fn new(
        stores: Stores,
        launch: Option<LaunchRequest>,
        secrets: Secrets,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(Mode::Standalone, stores, launch, secrets, window, cx)
    }

    /// RusSSH inside another app's window. The app draws the vault pages with
    /// [`render_page`](Self::render_page) and the active session with
    /// [`render_session`](Self::render_session), switches with [`show_vault`](Self::show_vault)
    /// and [`activate`](Self::activate), and follows [`VaultEvent`]s. Its colors come from
    /// [`theme::set_palettes`].
    pub fn embedded(
        stores: Stores,
        secrets: Secrets,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(Mode::Embedded, stores, None, secrets, window, cx)
    }

    fn build(
        mode: Mode,
        stores: Stores,
        launch: Option<LaunchRequest>,
        secrets: Secrets,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let standalone = mode == Mode::Standalone;
        let Stores {
            hosts,
            keychain,
            known,
            mut settings,
        } = stores;
        if !settings.font_family.is_empty()
            && !cx
                .text_system()
                .all_font_names()
                .contains(&settings.font_family)
        {
            tracing::warn!(font = %settings.font_family, "terminal font isn't installed, using the default");
            settings.font_family.clear();
        }
        if standalone {
            theme::apply(settings.theme, window, cx);
        }
        colors::set_active(&settings.color_scheme);

        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Find a host or ssh user@hostname…")
                .clean_on_escape()
        });
        let known_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search known hosts"));
        let settings_form = settings::SettingsForm::new(&settings, window, cx);
        let panel_fonts = settings::monospace_fonts(&settings.font_family, cx);

        // Sessions wake the window from the tokio runtime. Tests poll by hand instead: GPUI's
        // deterministic test scheduler rejects wakes from other threads.
        let wake = if cfg!(test) {
            Wake::default()
        } else {
            let (wake, rx) = Wake::channel();
            cx.spawn_in(window, async move |view, cx| {
                while rx.recv().await.is_ok() {
                    if view
                        .update_in(cx, |this, window, cx| this.poll(window, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            wake
        };

        let mut subscriptions = vec![
            cx.subscribe_in(
                &search,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.connect_from_search(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
            cx.subscribe(&known_search, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        if standalone {
            subscriptions.push(cx.observe_window_appearance(window, |this, window, cx| {
                if this.settings.theme == crate::store::settings::ThemePref::System {
                    theme::apply(this.settings.theme, window, cx);
                }
            }));
        }
        subscriptions.extend(settings_form.subscribe(window, cx));

        let mut this = Self {
            mode,
            hosts,
            keychain,
            known,
            settings,
            secrets,
            wake,
            tabs: Vec::new(),
            active: None,
            page: Page::Hosts,
            group: None,
            layout: HostLayout::Grid,
            search,
            known_search,
            settings_form,
            panel_open: false,
            panel_tab: SessionPanelTab::Appearance,
            panel_font_view: false,
            panel_fonts,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };

        if let Some(launch) = launch {
            this.quick_connect(launch.target, window, cx);
        } else if standalone {
            let search = this.search.clone();
            window.defer(cx, move |window, cx| {
                search.update(cx, |s, cx| s.focus(window, cx))
            });
        }
        this
    }

    pub(crate) fn term_style(&self, cx: &App) -> TermStyle {
        let family: SharedString = if self.settings.font_family.is_empty() {
            cx.theme().mono_font_family.clone()
        } else {
            self.settings.font_family.clone().into()
        };
        TermStyle {
            font_family: family,
            font_size: px(self.settings.font_size),
            color_scheme: self.settings.color_scheme.clone().into(),
            cursor: self.settings.cursor,
            blink: self.settings.cursor_blink,
            copy_on_select: self.settings.copy_on_select,
        }
    }

    /// Applies changed settings everywhere and saves them.
    pub(crate) fn settings_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Standalone {
            theme::apply(self.settings.theme, window, cx);
        }
        colors::set_active(&self.settings.color_scheme);
        let style = self.term_style(cx);
        let scrollback = self.settings.scrollback;
        for tab in &self.tabs {
            tab.view
                .update(cx, |view, cx| view.set_style(style.clone(), scrollback, cx));
        }
        if let Err(error) = self.settings.save() {
            self.toast_error(format!("Couldn't save settings: {error}"), window, cx);
        }
        cx.notify();
    }

    pub(crate) fn toast_error(
        &self,
        message: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.push_notification(Notification::error(message.into()), cx);
    }

    pub(crate) fn toast(
        &self,
        message: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.push_notification(Notification::success(message.into()), cx);
    }

    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for tab in &self.tabs {
            let active = self.active == Some(tab.id);
            tab.view
                .update(cx, |view, cx| view.poll(active, window, cx));
        }
    }

    // ---- Connecting -------------------------------------------------------------------------

    fn request_for_host(&self, host: &Host) -> ConnectRequest {
        let resolved = self.hosts.resolve(host);
        let key = resolved
            .key
            .and_then(|id| self.keychain.get(id))
            .map(|entry| KeySource {
                id: entry.id,
                label: entry.label.clone(),
                path: self.keychain.private_key_path(entry.id),
                encrypted: entry.encrypted,
            });
        ConnectRequest {
            label: host.display_name().to_string(),
            host_id: Some(host.id),
            host: host.address.clone(),
            port: if host.port == 0 {
                DEFAULT_PORT
            } else {
                host.port
            },
            username: if resolved.username.is_empty() {
                local_username()
            } else {
                resolved.username
            },
            password_saved: host.save_password,
            key,
            use_agent: host.use_agent,
        }
    }

    fn params_for(&self, request: &ConnectRequest) -> ConnectParams {
        ConnectParams {
            host: request.host.clone(),
            port: request.port,
            username: request.username.clone(),
            host_id: request.host_id,
            password_saved: request.password_saved,
            key: request.key.clone(),
            use_agent: request.use_agent,
            try_default_keys: true,
            keepalive: (self.settings.keepalive_secs > 0)
                .then(|| Duration::from_secs(self.settings.keepalive_secs)),
            known_hosts: self.known.entries().to_vec(),
            openssh_known_hosts: paths::openssh_known_hosts(),
            connect_timeout: Duration::from_secs(15),
        }
    }

    pub(crate) fn connect_host(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.hosts.host(id).cloned() else {
            return;
        };
        let request = self.request_for_host(&host);
        self.open_session(request, window, cx);
    }

    pub(crate) fn quick_connect(
        &mut self,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let username = target.user.clone().unwrap_or_else(local_username);
        let port = target.port.unwrap_or(DEFAULT_PORT);
        // Reuse a saved host's settings when the target matches one exactly.
        if let Some(host) = self
            .hosts
            .hosts()
            .iter()
            .find(|h| {
                h.address == target.host
                    && h.port == port
                    && (target.user.is_none() || self.hosts.resolve(h).username == username)
            })
            .cloned()
        {
            let request = self.request_for_host(&host);
            self.open_session(request, window, cx);
            return;
        }
        let request = ConnectRequest {
            label: format!("{username}@{}", target.host),
            host_id: None,
            host: target.host,
            port,
            username,
            password_saved: false,
            key: None,
            use_agent: true,
        };
        self.open_session(request, window, cx);
    }

    fn connect_from_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_string();
        if query.is_empty() {
            return;
        }
        let matches = self.hosts.search(&query);
        if matches.len() == 1
            && parse_target(&query).is_none_or(|t| t.user.is_none() && t.port.is_none())
        {
            let id = matches[0].id;
            self.connect_host(id, window, cx);
        } else if let Some(target) = parse_target(&query) {
            self.quick_connect(target, window, cx);
        } else {
            return;
        }
        self.search.update(cx, |s, cx| s.set_value("", window, cx));
    }

    fn open_session(
        &mut self,
        request: ConnectRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let params = self.params_for(&request);
        let style = self.term_style(cx);
        let scrollback = self.settings.scrollback;
        let (secrets, wake) = (self.secrets.clone(), self.wake.clone());
        let view = cx.new(|cx| {
            SessionView::new(
                request, params, style, scrollback, secrets, wake, window, cx,
            )
        });
        let id = view.read(cx).id;
        let subscriptions = [
            cx.observe(&view, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &view,
                window,
                |this, view, event: &SessionViewEvent, window, cx| {
                    this.on_session_event(view.clone(), event, window, cx)
                },
            ),
        ];
        self.tabs.push(SessionTab {
            id,
            view,
            _subscriptions: subscriptions,
        });
        self.activate(Some(id), window, cx);
    }

    fn on_session_event(
        &mut self,
        view: Entity<SessionView>,
        event: &SessionViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = view.read(cx).id;
        match event {
            SessionViewEvent::Reconnect => {
                let previous = view.read(cx).request.clone();
                let request = previous
                    .host_id
                    .and_then(|host| self.hosts.host(host).cloned())
                    .map(|host| self.request_for_host(&host))
                    .unwrap_or(previous);
                let params = self.params_for(&request);
                view.update(cx, |view, cx| {
                    view.request = request;
                    view.start(params, window, cx);
                });
                view.read(cx).focus_target(cx).focus(window, cx);
            }
            SessionViewEvent::Close => self.close_tab(id, window, cx),
            SessionViewEvent::EditHost(host) => {
                let host = self.hosts.host(*host).cloned();
                if host.is_some() {
                    self.open_host_editor(host, window, cx);
                }
            }
            SessionViewEvent::TrustHostKey(entry) => {
                if let Err(error) = self.known.trust(entry.clone()) {
                    self.toast_error(format!("Couldn't save the host key: {error}"), window, cx);
                }
            }
            SessionViewEvent::PasswordSaved(host) => {
                let _ = self.hosts.set_password_saved(*host, true);
            }
            SessionViewEvent::Connected(host) => {
                if let Some(host) = host {
                    let _ = self.hosts.mark_connected(*host);
                }
            }
        }
        cx.notify();
    }

    // ---- Tabs -------------------------------------------------------------------------------

    /// Shows the session `id`, or the vault with `None`.
    pub fn activate(&mut self, id: Option<TabId>, window: &mut Window, cx: &mut Context<Self>) {
        let id = id.filter(|id| self.tabs.iter().any(|t| t.id == *id));
        self.active = id;
        let standalone = self.mode == Mode::Standalone;
        match id.and_then(|id| self.tabs.iter().find(|t| t.id == id)) {
            Some(tab) => {
                let view = tab.view.clone();
                if standalone {
                    window.set_window_title(&format!(
                        "{} — {}",
                        view.read(cx).title(),
                        crate::APP_NAME
                    ));
                }
                view.update(cx, |view, cx| view.mark_seen(cx));
                window.defer(cx, move |window, cx| {
                    view.read(cx).focus_target(cx).focus(window, cx)
                });
            }
            None if standalone => {
                window.set_window_title(crate::APP_NAME);
                self.focus.focus(window, cx);
            }
            None => {}
        }
        cx.emit(VaultEvent::Activated(id));
        cx.notify();
    }

    /// The session shown, if any.
    pub fn active(&self) -> Option<TabId> {
        self.active
    }

    /// The open sessions, in tab order.
    pub fn sessions(&self) -> impl Iterator<Item = &Entity<SessionView>> {
        self.tabs.iter().map(|tab| &tab.view)
    }

    /// The vault page shown when no session is.
    pub fn page(&self) -> Page {
        self.page
    }

    pub fn close_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let tab = self.tabs.remove(index);
        tab.view.update(cx, |view, _| view.disconnect());
        if self.active == Some(id) {
            let next = self
                .tabs
                .get(index)
                .or_else(|| self.tabs.last())
                .map(|t| t.id);
            self.activate(next, window, cx);
        }
        cx.notify();
    }

    fn cycle_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Position 0 is the vault; sessions follow.
        let count = self.tabs.len() + 1;
        let current = match self.active {
            None => 0,
            Some(id) => self
                .tabs
                .iter()
                .position(|t| t.id == id)
                .map_or(0, |i| i + 1),
        };
        let next = if forward {
            (current + 1) % count
        } else {
            (current + count - 1) % count
        };
        let id = (next > 0).then(|| self.tabs[next - 1].id);
        self.activate(id, window, cx);
    }

    /// Shows a vault page (and no session).
    pub fn show_vault(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        self.activate(None, window, cx);
        if page == Page::Hosts {
            let search = self.search.clone();
            window.defer(cx, move |window, cx| {
                search.update(cx, |s, cx| s.focus(window, cx))
            });
        }
    }

    fn zoom(&mut self, delta: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.font_size = match delta {
            Some(delta) => (self.settings.font_size + delta).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE),
            None => AppSettings::default().font_size,
        };
        self.settings_form
            .sync_font_size(self.settings.font_size, window, cx);
        self.settings_changed(window, cx);
    }

    // ---- Editors and deletions --------------------------------------------------------------

    pub(crate) fn open_host_editor(
        &mut self,
        host: Option<Host>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<HostEditor> {
        let host = host.or_else(|| {
            Some(Host {
                group: self.group,
                ..Default::default()
            })
        });
        let editor = cx.new(|cx| HostEditor::new(host, &self.hosts, &self.keychain, window, cx));
        let focus_editor = editor.clone();
        let existing = editor.read(cx).existing;
        let host_id = editor.read(cx).id();
        let weak = cx.weak_entity();
        window.open_sheet_at(Placement::Right, cx, move |sheet, _, _| {
            let (save_weak, connect_weak, delete_weak) = (weak.clone(), weak.clone(), weak.clone());
            let (save_editor, connect_editor) = (editor.clone(), editor.clone());
            sheet
                .title(if existing { "Edit host" } else { "New host" })
                .size(px(440.))
                .child(editor.clone())
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .when(existing, |el| {
                            el.child(
                                Button::new("delete-host")
                                    .ghost()
                                    .icon(IconName::Trash)
                                    .tooltip("Delete host")
                                    .on_click(move |_, window, cx| {
                                        let _ = delete_weak.update(cx, |this, cx| {
                                            this.confirm_delete_host(host_id, window, cx)
                                        });
                                    }),
                            )
                        })
                        .child(div().flex_1())
                        .child(Button::new("save-host").outline().label("Save").on_click(
                            move |_, window, cx| {
                                let _ = save_weak.update(cx, |this, cx| {
                                    this.save_host(&save_editor, false, window, cx)
                                });
                            },
                        ))
                        .child(
                            Button::new("connect-host")
                                .primary()
                                .icon(IconName::Plug)
                                .label("Connect")
                                .on_click(move |_, window, cx| {
                                    let _ = connect_weak.update(cx, |this, cx| {
                                        this.save_host(&connect_editor, true, window, cx)
                                    });
                                }),
                        ),
                )
        });
        let returned = focus_editor.clone();
        window.defer(cx, move |window, cx| {
            let input = focus_editor.read(cx).first_input();
            input.update(cx, |input, cx| input.focus(window, cx));
        });
        returned
    }

    fn save_host(
        &mut self,
        editor: &Entity<HostEditor>,
        connect: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = match editor.read(cx).draft(cx) {
            Ok(draft) => draft,
            Err(error) => {
                editor.update(cx, |e, cx| {
                    e.error = Some(error);
                    cx.notify();
                });
                return;
            }
        };
        let id = draft.host.id;
        if let Err(error) = self.hosts.upsert_host(draft.host) {
            self.toast_error(format!("Couldn't save the host: {error}"), window, cx);
            return;
        }
        let secrets = self.secrets.clone();
        if let Some(password) = draft.password {
            self.run_secret(
                move || secrets.save(SecretId::HostPassword(id), &password),
                "save the password",
                window,
                cx,
            );
        } else if draft.forget_password {
            self.run_secret(
                move || secrets.delete(SecretId::HostPassword(id)),
                "forget the password",
                window,
                cx,
            );
        }
        window.close_sheet(cx);
        if connect {
            self.connect_host(id, window, cx);
        }
        cx.notify();
    }

    /// Runs a keyring operation off the UI thread, reporting failures as a toast.
    pub(crate) fn run_secret(
        &self,
        operation: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
        what: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = cx.background_spawn(async move { operation() });
        cx.spawn_in(window, async move |view, cx| {
            if let Err(error) = task.await {
                let _ = view.update_in(cx, |this, window, cx| {
                    this.toast_error(
                        format!("Couldn't {what} in the system keyring: {error}"),
                        window,
                        cx,
                    )
                });
            }
        })
        .detach();
    }

    fn confirm_delete_host(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.hosts.host(id).map(|h| h.display_name().to_string()) else {
            return;
        };
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let weak = weak.clone();
            alert
                .title(format!("Delete {name}?"))
                .description("The host and its saved password will be removed. Open sessions stay connected.")
                .ok_text("Delete")
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| this.delete_host(id, window, cx));
                    true
                })
        });
    }

    fn delete_host(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        match self.hosts.remove_host(id) {
            Ok(Some(host)) => {
                if host.save_password {
                    let secrets = self.secrets.clone();
                    self.run_secret(
                        move || secrets.delete(SecretId::HostPassword(id)),
                        "remove the password",
                        window,
                        cx,
                    );
                }
                window.close_sheet(cx);
                self.toast(format!("Deleted {}", host.display_name()), window, cx);
            }
            Ok(None) => {}
            Err(error) => {
                self.toast_error(format!("Couldn't delete the host: {error}"), window, cx)
            }
        }
        cx.notify();
    }

    pub(crate) fn duplicate_host(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.hosts.duplicate_host(id) {
            self.toast_error(format!("Couldn't duplicate the host: {error}"), window, cx);
        }
        cx.notify();
    }

    pub(crate) fn open_group_editor(
        &mut self,
        group: Option<Group>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let group = group.or_else(|| {
            Some(Group {
                parent: self.group,
                ..Default::default()
            })
        });
        let editor = cx.new(|cx| GroupEditor::new(group, &self.hosts, &self.keychain, window, cx));
        let focus_editor = editor.clone();
        let existing = editor.read(cx).existing;
        let group_id = editor.read(cx).id();
        let weak = cx.weak_entity();
        window.open_sheet_at(Placement::Right, cx, move |sheet, _, _| {
            let (save_weak, delete_weak, save_editor) =
                (weak.clone(), weak.clone(), editor.clone());
            sheet
                .title(if existing { "Edit group" } else { "New group" })
                .size(px(440.))
                .child(editor.clone())
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .when(existing, |el| {
                            el.child(
                                Button::new("delete-group")
                                    .ghost()
                                    .icon(IconName::Trash)
                                    .tooltip("Delete group")
                                    .on_click(move |_, window, cx| {
                                        let _ = delete_weak.update(cx, |this, cx| {
                                            this.confirm_delete_group(group_id, window, cx)
                                        });
                                    }),
                            )
                        })
                        .child(div().flex_1())
                        .child(Button::new("save-group").primary().label("Save").on_click(
                            move |_, window, cx| {
                                let _ = save_weak.update(cx, |this, cx| {
                                    this.save_group(&save_editor, window, cx)
                                });
                            },
                        )),
                )
        });
        window.defer(cx, move |window, cx| {
            let input = focus_editor.read(cx).first_input();
            input.update(cx, |input, cx| input.focus(window, cx));
        });
    }

    fn save_group(
        &mut self,
        editor: &Entity<GroupEditor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = editor
            .read(cx)
            .draft(cx)
            .and_then(|group| self.hosts.upsert_group(group).map_err(|e| e.to_string()));
        match result {
            Ok(()) => {
                window.close_sheet(cx);
                cx.notify();
            }
            Err(error) => editor.update(cx, |e, cx| {
                e.error = Some(error);
                cx.notify();
            }),
        }
    }

    fn confirm_delete_group(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.hosts.group(id).map(|g| g.label.clone()) else {
            return;
        };
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let weak = weak.clone();
            alert
                .title(format!("Delete the group {name}?"))
                .description("Its hosts and subgroups move up one level; nothing else is deleted.")
                .ok_text("Delete group")
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if this.group == Some(id) {
                            this.group = this.hosts.group(id).and_then(|g| g.parent);
                        }
                        if let Err(error) = this.hosts.remove_group(id) {
                            this.toast_error(
                                format!("Couldn't delete the group: {error}"),
                                window,
                                cx,
                            );
                        }
                        window.close_sheet(cx);
                        cx.notify();
                    });
                    true
                })
        });
    }

    // ---- Rendering --------------------------------------------------------------------------

    fn render_tabs(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = match self.active {
            None => 0,
            Some(id) => self
                .tabs
                .iter()
                .position(|t| t.id == id)
                .map_or(0, |i| i + 1),
        };
        let vault = Tab::new()
            .label("Vault")
            .prefix(div().pl_2().child(Icon::new(IconName::Vault).size_4()));
        let sessions = self.tabs.iter().map(|tab| {
            let view = tab.view.read(cx);
            let id = tab.id;
            let is_active = self.active == Some(id);
            let dot = match view.status() {
                Status::Connecting => p.muted,
                Status::NeedsInput => p.warning,
                // The active pill is accent-colored; keep the dot visible on it.
                Status::Connected if is_active => rgb(0xffffff).into(),
                Status::Connected => p.accent,
                Status::Unread => p.success,
                Status::Ended => p.danger,
            };
            Tab::new()
                .label(truncate(&view.title(), 28))
                .prefix(div().pl_2().child(div().size_2().rounded_full().bg(dot)))
                .suffix(
                    Button::new(("close-tab", id_number(id)))
                        .ghost()
                        .xsmall()
                        .icon(IconName::X)
                        .tab_stop(false)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_tab(id, window, cx);
                        })),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| this.close_tab(id, window, cx)),
                )
        });

        h_flex()
            .h_full()
            .min_w_0()
            .flex_1()
            .items_center()
            .child(
                h_flex()
                    .h_full()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    // Clicking a tab must not start a window drag, while empty space to the right still can.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        TabBar::new("session-tabs")
                            .pill()
                            .min_w_0()
                            .bg(p.window)
                            .border_0()
                            .selected_index(selected)
                            .on_click(cx.listener(|this, index: &usize, window, cx| {
                                let id = index
                                    .checked_sub(1)
                                    .and_then(|i| this.tabs.get(i))
                                    .map(|t| t.id);
                                this.activate(id, window, cx);
                            }))
                            .child(vault)
                            .children(sessions),
                    )
                    .child(
                        Button::new("new-tab")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .tooltip("New connection (Ctrl+Shift+T)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_vault(Page::Hosts, window, cx)
                            })),
                    ),
            )
            .child(div().flex_1())
            .when(self.active.is_some(), |el| {
                el.child(
                    div()
                        .pr_1()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            Button::new("toggle-session-panel")
                                .ghost()
                                .small()
                                .icon(IconName::PanelRight)
                                .selected(self.panel_open)
                                .tooltip("Appearance & session panel (Ctrl+Shift+B)")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_session_panel(window, cx);
                                })),
                        ),
                )
            })
    }

    fn render_sidebar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let item = |label: &'static str, icon: IconName, page: Page, cx: &mut Context<Self>| {
            SidebarMenuItem::new(label)
                .icon(icon)
                .active(self.page == page)
                .on_click(cx.listener(move |this, _, window, cx| this.show_vault(page, window, cx)))
        };
        Sidebar::new("vault-sidebar")
            .w(px(224.))
            .h_full()
            .header(
                h_flex()
                    .gap_2p5()
                    .px_1()
                    .py_1()
                    .child(widgets::tile(IconName::SquareTerminal, p.accent, 32.))
                    .child(
                        v_flex()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(p.text)
                                    .child(crate::APP_NAME),
                            )
                            .child(div().text_xs().text_color(p.muted).child("Personal vault")),
                    ),
            )
            .child(
                SidebarMenu::new()
                    .child(item("Hosts", IconName::Server, Page::Hosts, cx))
                    .child(item("Keychain", IconName::KeyRound, Page::Keychain, cx))
                    .child(item(
                        "Known Hosts",
                        IconName::ShieldCheck,
                        Page::KnownHosts,
                        cx,
                    )),
            )
            .footer(
                h_flex()
                    .id("settings-nav")
                    .w_full()
                    .gap_2()
                    .px_2()
                    .py_1p5()
                    .rounded_md()
                    .cursor_pointer()
                    .text_sm()
                    .when(self.page == Page::Settings, |el| {
                        el.bg(p.card_hover).font_medium()
                    })
                    .hover(|el| el.bg(p.card_hover))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.show_vault(Page::Settings, window, cx)
                    }))
                    .child(Icon::new(IconName::Settings).size_4())
                    .child("Settings"),
            )
    }
}

fn id_number(id: TabId) -> u64 {
    id.0
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        text.chars().take(max - 1).collect::<String>() + "…"
    }
}

impl RusSsh {
    /// The current vault page: Hosts, Keychain, Known Hosts or Settings.
    pub fn render_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let page = match self.page {
            Page::Hosts => self.render_hosts(&p, window, cx).into_any_element(),
            Page::Keychain => self.render_keychain(&p, window, cx).into_any_element(),
            Page::KnownHosts => self.render_known_hosts(&p, cx).into_any_element(),
            Page::Settings => self.render_settings(&p, cx).into_any_element(),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(p.content)
            .text_color(p.text)
            .text_sm()
            .child(page)
            .into_any_element()
    }

    /// The active session's terminal (and the Appearance & session panel when it's open), or
    /// `None` while the vault is shown.
    pub fn render_session(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = theme::palette(cx);
        let view = self
            .active
            .and_then(|id| self.tabs.iter().find(|t| t.id == id))
            .map(|t| t.view.clone())?;
        Some(
            h_flex()
                .id("ssh-session")
                .key_context(SESSION_CONTEXT)
                .size_full()
                .bg(crate::terminal::element::hsla(colors::active().background))
                .text_color(p.text)
                .text_sm()
                .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                    if let Some(id) = this.active {
                        this.close_tab(id, window, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &TogglePanel, window, cx| {
                    this.toggle_session_panel(window, cx)
                }))
                .on_action(
                    cx.listener(|this, _: &ZoomIn, window, cx| this.zoom(Some(1.0), window, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &ZoomOut, window, cx| this.zoom(Some(-1.0), window, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &ZoomReset, window, cx| this.zoom(None, window, cx)),
                )
                .child(div().flex_1().min_w_0().h_full().child(view.clone()))
                .when(self.panel_open, |el| {
                    el.child(self.render_session_panel(&view, &p, cx))
                })
                .into_any_element(),
        )
    }

    /// Whether the Appearance & session panel is open beside sessions.
    pub fn session_panel_open(&self) -> bool {
        self.panel_open
    }
}

impl Render for RusSsh {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let body = match self.render_session(window, cx) {
            Some(session) => session,
            None => h_flex()
                .size_full()
                .child(self.render_sidebar(&p, cx))
                .child(self.render_page(window, cx))
                .into_any_element(),
        };

        v_flex()
            .id("russsh")
            .size_full()
            .bg(p.window)
            .text_color(p.text)
            .text_sm()
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &NewTab, window, cx| {
                    this.show_vault(Page::Hosts, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if let Some(id) = this.active {
                    this.close_tab(id, window, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PrevTab, window, cx| this.cycle_tab(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &TogglePanel, window, cx| {
                this.toggle_session_panel(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, window, cx| this.zoom(Some(1.0), window, cx)))
            .on_action(
                cx.listener(|this, _: &ZoomOut, window, cx| this.zoom(Some(-1.0), window, cx)),
            )
            .on_action(cx.listener(|this, _: &ZoomReset, window, cx| this.zoom(None, window, cx)))
            .on_action(cx.listener(|_, _: &Quit, _, cx| cx.quit()))
            .child(
                TitleBar::new()
                    .h(px(44.))
                    .bg(p.window)
                    .border_color(p.window)
                    .child(self.render_tabs(&p, cx)),
            )
            .child(div().flex_1().min_h_0().w_full().child(body))
    }
}
