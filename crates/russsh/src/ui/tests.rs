//! Headless smoke tests: every screen renders and the editors save through the UI code.

// GPUI's `test` macro expands to `#[test]`; keep that pointing at Rust's built-in one.
use core::prelude::v1::test;
use std::sync::Arc;

use super::*;
use crate::store::hosts::{Group, Host};
use crate::store::secrets::MemoryKeyring;

fn draw(window: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    })
    .unwrap();
}

fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<RusSsh>, tempfile::TempDir) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys(crate::terminal::view::key_bindings());
        cx.bind_keys(session::key_bindings());
        cx.bind_keys(key_bindings());
    });
    let dir = tempfile::tempdir().unwrap();
    let mut hosts = HostStore::in_memory();
    let group = Group {
        label: "Production".into(),
        username: "deploy".into(),
        ..Default::default()
    };
    hosts.upsert_group(group.clone()).unwrap();
    hosts
        .upsert_host(Host {
            label: "web-1".into(),
            address: "10.0.0.1".into(),
            group: Some(group.id),
            tags: vec!["nginx".into()],
            ..Default::default()
        })
        .unwrap();
    hosts
        .upsert_host(Host {
            address: "db.internal".into(),
            username: "postgres".into(),
            ..Default::default()
        })
        .unwrap();
    let stores = Stores {
        hosts,
        keychain: Keychain::at(dir.path()),
        known: KnownHostStore::in_memory(),
        settings: AppSettings::default(),
    };
    let (window, view) = cx.update(|cx| {
        let bounds = Bounds::new(Point::default(), size(px(1280.), px(820.)));
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            cx,
            move |window, cx| {
                cx.new(|cx| {
                    RusSsh::new(stores, None, Arc::new(MemoryKeyring::default()), window, cx)
                })
            },
        )
        .expect("open test window")
    });
    draw(window, cx);
    (window, view, dir)
}

fn update<R>(
    window: AnyWindowHandle,
    view: &Entity<RusSsh>,
    cx: &mut TestAppContext,
    f: impl FnOnce(&mut RusSsh, &mut Window, &mut Context<RusSsh>) -> R,
) -> R {
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |this, cx| f(this, window, cx))
    })
    .unwrap()
}

#[gpui_kit::test]
fn every_page_renders(cx: &mut TestAppContext) {
    let (window, view, _dir) = open(cx);
    for page in [
        Page::Hosts,
        Page::Keychain,
        Page::KnownHosts,
        Page::Settings,
    ] {
        update(window, &view, cx, |this, _, cx| {
            this.page = page;
            cx.notify();
        });
        draw(window, cx);
    }

    // List layout, inside a group, and a search that offers quick connect.
    update(window, &view, cx, |this, window, cx| {
        this.page = Page::Hosts;
        this.layout = HostLayout::List;
        this.group = this.hosts.groups().first().map(|g| g.id);
        this.search
            .update(cx, |s, cx| s.set_value("root@example.com:2222", window, cx));
        cx.notify();
    });
    draw(window, cx);

    // The editors and the key dialog open on top of the vault.
    let host = update(window, &view, cx, |this, _, _| {
        this.hosts.hosts()[0].clone()
    });
    update(window, &view, cx, |this, window, cx| {
        let _ = this.open_host_editor(Some(host), window, cx);
    });
    draw(window, cx);
    update(window, &view, cx, |this, window, cx| {
        this.open_group_editor(None, window, cx)
    });
    draw(window, cx);
    update(window, &view, cx, |this, window, cx| {
        this.open_key_form(false, window, cx)
    });
    draw(window, cx);
}

#[gpui_kit::test]
fn host_editor_validates_and_saves(cx: &mut TestAppContext) {
    let (window, view, _dir) = open(cx);
    let editor = update(window, &view, cx, |this, window, cx| {
        this.open_host_editor(None, window, cx)
    });
    draw(window, cx);

    // Empty address: the editor shows an error and nothing is saved.
    update(window, &view, cx, |this, window, cx| {
        this.save_host(&editor, false, window, cx)
    });
    cx.update(|cx| {
        assert!(
            editor
                .read(cx)
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("address")
        )
    });
    cx.update(|cx| assert_eq!(view.read(cx).hosts.hosts().len(), 2));

    // A bad port is rejected too.
    cx.update_window(window, |_, window, cx| {
        HostEditor::fill(&editor, "192.168.1.20", "99999", "admin", window, cx)
    })
    .unwrap();
    update(window, &view, cx, |this, window, cx| {
        this.save_host(&editor, false, window, cx)
    });
    cx.update(|cx| {
        assert!(
            editor
                .read(cx)
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("port")
        )
    });

    cx.update_window(window, |_, window, cx| {
        HostEditor::fill(&editor, "192.168.1.20", "2200", "admin", window, cx)
    })
    .unwrap();
    update(window, &view, cx, |this, window, cx| {
        this.save_host(&editor, false, window, cx)
    });
    draw(window, cx);
    cx.update(|cx| {
        let hosts = view.read(cx).hosts.hosts().to_vec();
        let saved = hosts
            .iter()
            .find(|h| h.address == "192.168.1.20")
            .expect("host saved");
        assert_eq!((saved.port, saved.username.as_str()), (2200, "admin"));
    });
}

/// Polls sessions (as the wake pump would) until `done` holds, in real time: the SSH session
/// runs on the tokio runtime, outside GPUI's test clock.
fn wait_until(
    window: AnyWindowHandle,
    view: &Entity<RusSsh>,
    cx: &mut TestAppContext,
    what: &str,
    mut done: impl FnMut(&RusSsh, &App) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        update(window, view, cx, |this, window, cx| this.poll(window, cx));
        draw(window, cx);
        if cx.update(|cx| done(view.read(cx), cx)) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Buttons activate when the key is released, so send both halves.
fn press_and_release(window: AnyWindowHandle, key: &'static str, cx: &mut TestAppContext) {
    let keystroke = Keystroke::parse(key).unwrap();
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
        window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
    })
    .unwrap();
    draw(window, cx);
}

fn session(this: &RusSsh, cx: &App) -> (Option<&'static str>, bool) {
    let view = this.tabs[0].view.read(cx);
    (view.pending(), view.is_connected())
}

#[gpui_kit::test]
fn first_connection_with_the_keyboard_only(cx: &mut TestAppContext) {
    let server = crate::ssh::test_server::start_server(&[russh::MethodKind::Password], None);
    let (window, view, _dir) = open(cx);
    update(window, &view, cx, |this, window, cx| {
        let target = Target {
            user: Some("tester".into()),
            host: "127.0.0.1".into(),
            port: Some(server.port),
        };
        this.quick_connect(target, window, cx);
    });

    // Unknown host: the card takes focus; Tab reaches Close, Continue once, Add and continue.
    wait_until(window, &view, cx, "the host key prompt", |this, cx| {
        session(this, cx).0 == Some("host-key")
    });
    cx.simulate_keystrokes(window, "tab tab tab");
    press_and_release(window, "enter", cx);

    // The password prompt focuses its field; Enter submits it.
    wait_until(window, &view, cx, "the password prompt", |this, cx| {
        session(this, cx).0 == Some("prompt")
    });
    cx.simulate_input(window, "secret");
    cx.simulate_keystrokes(window, "enter");

    wait_until(window, &view, cx, "the shell", |this, cx| {
        session(this, cx).1
    });
    cx.update(|cx| {
        let this = view.read(cx);
        let known = this.known.entries();
        assert_eq!(known.len(), 1, "Add and continue remembers the key");
        assert_eq!(
            (known[0].host.as_str(), known[0].port),
            ("127.0.0.1", server.port)
        );
        assert_eq!(this.tabs[0].view.read(cx).status(), Status::Connected);
    });
}

#[gpui_kit::test]
fn host_editor_handles_ipv6_and_forget_then_replace_password(cx: &mut TestAppContext) {
    let (window, view, _dir) = open(cx);
    let existing = Host {
        label: "ipv6-box".into(),
        address: "::1".into(),
        save_password: true,
        ..Default::default()
    };
    update(window, &view, cx, |this, _, _| {
        this.hosts.upsert_host(existing.clone()).unwrap();
    });

    let editor = update(window, &view, cx, |this, window, cx| {
        this.open_host_editor(Some(existing.clone()), window, cx)
    });
    draw(window, cx);

    // Bracketed IPv6 is normalized, and typing a new password after "Forget it" keeps save_password.
    cx.update_window(window, |_, window, cx| {
        HostEditor::fill(&editor, "[::1]", "22", "root", window, cx);
        HostEditor::forget_and_set_password(&editor, "new-secret", window, cx);
    })
    .unwrap();
    let draft = cx.update(|cx| editor.read(cx).draft(cx).unwrap());
    assert_eq!(draft.host.address, "::1");
    assert!(draft.host.save_password);
    assert!(!draft.forget_password);
    assert_eq!(
        draft.password.as_deref().map(String::as_str),
        Some("new-secret")
    );

    // Forgetting without a replacement clears save_password and marks forget_password.
    cx.update_window(window, |_, window, cx| {
        HostEditor::forget_and_set_password(&editor, "", window, cx);
    })
    .unwrap();
    let draft = cx.update(|cx| editor.read(cx).draft(cx).unwrap());
    assert!(!draft.host.save_password);
    assert!(draft.forget_password);
    assert!(draft.password.is_none());
}

#[gpui_kit::test]
fn key_dialog_enter_validates_and_generates_instead_of_discarding(cx: &mut TestAppContext) {
    let (window, view, _dir) = open(cx);
    update(window, &view, cx, |this, window, cx| {
        this.page = Page::Keychain;
        this.open_key_form(false, window, cx);
    });
    draw(window, cx);

    // Pressing Enter with an empty label must keep the dialog open rather than discarding it.
    cx.simulate_keystrokes(window, "enter");
    draw(window, cx);
    let still_open = cx
        .update_window(window, |_, window, cx| window.has_active_dialog(cx))
        .unwrap();
    assert!(still_open, "empty label should keep the dialog open");
    cx.update(|cx| assert!(view.read(cx).keychain.entries().is_empty()));

    // Typing a label (already focused by open_key_form) and pressing Enter generates the key.
    cx.simulate_input(window, "laptop");
    cx.simulate_keystrokes(window, "enter");
    cx.run_until_parked();
    draw(window, cx);

    let closed = !cx
        .update_window(window, |_, window, cx| window.has_active_dialog(cx))
        .unwrap();
    assert!(closed, "dialog should close after generating the key");
    cx.update(|cx| {
        let keys = view.read(cx).keychain.entries();
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].label, "laptop");
    });
}

#[gpui_kit::test]
fn prompt_allows_tab_navigation_and_known_hosts_search_renders_empty_state(
    cx: &mut TestAppContext,
) {
    let server = crate::ssh::test_server::start_server(&[russh::MethodKind::Password], None);
    let (window, view, _dir) = open(cx);

    // Known Hosts page with entries and a non-matching search renders cleanly.
    update(window, &view, cx, |this, window, cx| {
        this.known
            .trust(crate::store::known_hosts::KnownHost::new(
                "127.0.0.1",
                server.port,
                &server.host_key,
            ))
            .unwrap();
        this.page = Page::KnownHosts;
        this.known_search
            .update(cx, |s, cx| s.set_value("nonexistent-host", window, cx));
        cx.notify();
    });
    draw(window, cx);

    // Connect with known host key -> goes straight to password prompt; Tab must move focus.
    update(window, &view, cx, |this, window, cx| {
        this.quick_connect(
            Target {
                user: Some("tester".into()),
                host: "127.0.0.1".into(),
                port: Some(server.port),
            },
            window,
            cx,
        );
    });
    wait_until(window, &view, cx, "the password prompt", |this, cx| {
        session(this, cx).0 == Some("prompt")
    });
    let before = cx
        .update_window(window, |_, window, cx| window.focused(cx))
        .unwrap();
    cx.simulate_keystrokes(window, "tab");
    draw(window, cx);
    let after = cx
        .update_window(window, |_, window, cx| window.focused(cx))
        .unwrap();
    assert_ne!(
        before, after,
        "Tab should move focus out of the prompt input"
    );
}

#[gpui_kit::test]
fn deleting_unencrypted_key_does_not_touch_keyring(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingKeyring(AtomicUsize);
    impl crate::store::secrets::SecretBackend for CountingKeyring {
        fn load(&self, _: SecretId) -> anyhow::Result<Option<zeroize::Zeroizing<String>>> {
            Ok(None)
        }
        fn save(&self, _: SecretId, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn delete(&self, _: SecretId) -> anyhow::Result<()> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys(crate::terminal::view::key_bindings());
        cx.bind_keys(session::key_bindings());
        cx.bind_keys(key_bindings());
    });
    let dir = tempfile::tempdir().unwrap();
    let mut keychain = Keychain::at(dir.path());
    let plain_id = keychain
        .add(
            crate::store::keychain::generate(
                crate::store::keychain::KeyKind::Ed25519,
                "plain",
                None,
            )
            .unwrap(),
        )
        .unwrap();
    let enc_id = keychain
        .add(
            crate::store::keychain::generate(
                crate::store::keychain::KeyKind::Ed25519,
                "locked",
                Some("pw"),
            )
            .unwrap(),
        )
        .unwrap();
    let keyring = Arc::new(CountingKeyring(AtomicUsize::new(0)));
    let stores = Stores {
        hosts: HostStore::in_memory(),
        keychain,
        known: KnownHostStore::in_memory(),
        settings: AppSettings::default(),
    };
    let keyring_for_view = keyring.clone();
    let (window, view) = cx.update(|cx| {
        let bounds = Bounds::new(Point::default(), size(px(1280.), px(820.)));
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            cx,
            move |window, cx| cx.new(|cx| RusSsh::new(stores, None, keyring_for_view, window, cx)),
        )
        .expect("open test window")
    });
    draw(window, cx);

    update(window, &view, cx, |this, window, cx| {
        this.delete_key(plain_id, false, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        keyring.0.load(Ordering::SeqCst),
        0,
        "unencrypted key delete must not hit the keyring"
    );

    update(window, &view, cx, |this, window, cx| {
        this.delete_key(enc_id, true, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        keyring.0.load(Ordering::SeqCst),
        1,
        "encrypted key delete must remove the saved passphrase"
    );
}

#[gpui_kit::test]
fn session_appearance_panel_switches_themes_and_views_live(cx: &mut TestAppContext) {
    let server = crate::ssh::test_server::start_server(&[russh::MethodKind::Password], None);
    let (window, view, _dir) = open(cx);
    update(window, &view, cx, |this, window, cx| {
        this.known
            .trust(crate::store::known_hosts::KnownHost::new(
                "127.0.0.1",
                server.port,
                &server.host_key,
            ))
            .unwrap();
        this.quick_connect(
            Target {
                user: Some("tester".into()),
                host: "127.0.0.1".into(),
                port: Some(server.port),
            },
            window,
            cx,
        );
    });
    wait_until(window, &view, cx, "the password prompt", |this, cx| {
        session(this, cx).0 == Some("prompt")
    });
    cx.simulate_input(window, "secret");
    cx.simulate_keystrokes(window, "enter");
    wait_until(window, &view, cx, "the shell", |this, cx| {
        session(this, cx).1
    });

    // Toggle panel open via Ctrl+Shift+B and render Themes list, Font subview, and Info tab.
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    draw(window, cx);
    cx.update(|cx| assert!(view.read(cx).panel_open));

    // Selecting Night Owl updates both settings and the live terminal color scheme.
    update(window, &view, cx, |this, window, cx| {
        this.select_color_scheme("night-owl", window, cx);
    });
    draw(window, cx);
    cx.update(|cx| {
        let this = view.read(cx);
        assert_eq!(this.settings.color_scheme, "night-owl");
        assert_eq!(this.tabs[0].view.read(cx).color_scheme(), "night-owl");
    });

    // Render the Font subview and Session Info tab.
    update(window, &view, cx, |this, _, cx| {
        this.panel_font_view = true;
        cx.notify();
    });
    draw(window, cx);
    update(window, &view, cx, |this, _, cx| {
        this.panel_tab = SessionPanelTab::Info;
        cx.notify();
    });
    draw(window, cx);

    // Toggle panel closed via Ctrl+Shift+B.
    cx.simulate_keystrokes(window, "ctrl-shift-b");
    draw(window, cx);
    cx.update(|cx| assert!(!view.read(cx).panel_open));
}

/// An app that embeds RusSSH the way Relay does: its own navigation and tabs around the vault's
/// pages and the active session.
struct Shell {
    vault: Entity<RusSsh>,
    events: Vec<VaultEvent>,
    _subscriptions: Vec<Subscription>,
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = self.vault.update(cx, |vault, cx| {
            vault
                .render_session(window, cx)
                .unwrap_or_else(|| vault.render_page(window, cx))
        });
        div().size_full().child(body)
    }
}

#[gpui_kit::test]
fn embedded_in_another_app(cx: &mut TestAppContext) {
    let server = crate::ssh::test_server::start_server(&[russh::MethodKind::Password], None);
    let app_accent: Hsla = rgb(0xff0000).into();
    let app_background = cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys(crate::terminal::view::key_bindings());
        cx.bind_keys(session::key_bindings());
        cx.bind_keys(embedded_key_bindings());
        let ours = theme::palette(cx);
        let app = Palette {
            accent: app_accent,
            ..ours
        };
        theme::set_palettes(app, app, cx);
        cx.theme().colors.background
    });
    let dir = tempfile::tempdir().unwrap();
    let stores = Stores {
        hosts: HostStore::in_memory(),
        keychain: Keychain::at(dir.path()),
        known: KnownHostStore::in_memory(),
        settings: AppSettings::default(),
    };
    let (window, shell) = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
            cx.new(|cx| {
                let secrets = Arc::new(MemoryKeyring::default());
                let vault = cx.new(|cx| RusSsh::embedded(stores, secrets, window, cx));
                let subscriptions = vec![
                    cx.observe(&vault, |_, _, cx| cx.notify()),
                    cx.subscribe(&vault, |shell: &mut Shell, _, event: &VaultEvent, _| {
                        shell.events.push(*event)
                    }),
                ];
                Shell {
                    vault,
                    events: Vec::new(),
                    _subscriptions: subscriptions,
                }
            })
        })
        .expect("open test window")
    });
    draw(window, cx);
    let vault = cx.update(|cx| shell.read(cx).vault.clone());
    cx.update(|cx| {
        assert_eq!(
            cx.theme().colors.background,
            app_background,
            "the app keeps its own theme"
        );
        assert_eq!(
            theme::palette(cx).accent,
            app_accent,
            "RusSSH uses the app's colors"
        );
    });

    for (page, _, _) in Page::ALL {
        update(window, &vault, cx, |this, window, cx| {
            this.show_vault(page, window, cx)
        });
        draw(window, cx);
    }

    // Connecting shows the new session and tells the app.
    update(window, &vault, cx, |this, window, cx| {
        let target = Target {
            user: Some("tester".into()),
            host: "127.0.0.1".into(),
            port: Some(server.port),
        };
        this.quick_connect(target, window, cx);
    });
    draw(window, cx);
    let id = cx
        .update(|cx| vault.read(cx).active())
        .expect("the new session is shown");
    cx.update(|cx| {
        assert_eq!(
            shell.read(cx).events.last(),
            Some(&VaultEvent::Activated(Some(id)))
        )
    });
    wait_until(window, &vault, cx, "the host key prompt", |this, cx| {
        session(this, cx).0 == Some("host-key")
    });

    // The session's own shortcuts work inside the app: Ctrl+Shift+W closes it.
    cx.simulate_keystrokes(window, "ctrl-shift-w");
    draw(window, cx);
    cx.update(|cx| {
        assert_eq!(vault.read(cx).sessions().count(), 0);
        assert_eq!(
            shell.read(cx).events.last(),
            Some(&VaultEvent::Activated(None))
        );
    });
}
