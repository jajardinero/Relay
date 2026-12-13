//! The Keychain screen: SSH keys the user generated or imported.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _};
use gpui_kit::component::{Icon, Placement, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::RusSsh;
use super::host_editor::short_algorithm;
use super::hosts::uuid_key;
use super::theme::{self, Palette};
use super::widgets::{empty_state, field, inline_error, page_title, section_label, tile};
use crate::store::keychain::{self, ImportError, KeyEntry, KeyKind, NewKey};
use crate::store::secrets::SecretId;

pub struct KeyForm {
    import: bool,
    label: Entity<InputState>,
    passphrase: Entity<InputState>,
    text: Entity<TextareaState>,
    kind: KeyKind,
    save_passphrase: bool,
    busy: bool,
    error: Option<String>,
}

impl KeyForm {
    fn new(import: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            import,
            label: cx.new(|cx| {
                InputState::new(window, cx).placeholder(if import {
                    "Taken from the key if empty"
                } else {
                    "e.g. Laptop"
                })
            }),
            passphrase: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(if import {
                        "Only if the key has one"
                    } else {
                        "Optional, encrypts the key"
                    })
            }),
            text: cx.new(|cx| {
                TextareaState::new(window, cx).placeholder("-----BEGIN OPENSSH PRIVATE KEY-----")
            }),
            kind: KeyKind::Ed25519,
            save_passphrase: true,
            busy: false,
            error: None,
        }
    }

    fn focus_first(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.import {
            self.text.update(cx, |t, cx| t.focus(window, cx));
        } else {
            self.label.update(cx, |l, cx| l.focus(window, cx));
        }
    }

    fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = crate::store::paths::ssh_dir();
        let task = cx.background_spawn(async move {
            let mut dialog = rfd::FileDialog::new().set_title("Import a private key");
            if let Some(dir) = start.filter(|d| d.exists()) {
                dialog = dialog.set_directory(dir);
            }
            let path = dialog.pick_file()?;
            let text = std::fs::read_to_string(&path).ok()?;
            Some((path, text))
        });
        cx.spawn_in(window, async move |form, cx| {
            if let Some((path, text)) = task.await {
                let _ = form.update_in(cx, |form, window, cx| {
                    form.text.update(cx, |t, cx| t.set_value(text, window, cx));
                    if form.label.read(cx).value().is_empty()
                        && let Some(name) = path.file_name()
                    {
                        let name = name.to_string_lossy().to_string();
                        form.label.update(cx, |l, cx| l.set_value(name, window, cx));
                    }
                    form.error = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

impl Render for KeyForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        v_flex()
            .gap_4()
            .when_some(self.error.clone(), |el, error| {
                el.child(inline_error(error, &p))
            })
            .when(self.import, |el| {
                el.child(field(
                    "Private key",
                    v_flex()
                        .gap_2()
                        .child(Textarea::new(&self.text).h(px(140.)))
                        .child(
                            Button::new("pick-key-file")
                                .outline()
                                .small()
                                .icon(IconName::Upload)
                                .label("Choose file…")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.pick_file(window, cx)),
                                ),
                        ),
                    &p,
                ))
            })
            .child(field("Label", Input::new(&self.label), &p))
            .when(!self.import, |el| {
                el.child(field(
                    "Key type",
                    h_flex().gap_1().children(KeyKind::ALL.iter().map(|&kind| {
                        let button = Button::new(SharedString::from(kind.label()))
                            .small()
                            .label(kind.label());
                        let button = if self.kind == kind {
                            button.primary()
                        } else {
                            button.outline()
                        };
                        button.on_click(cx.listener(move |this, _, _, cx| {
                            this.kind = kind;
                            cx.notify();
                        }))
                    })),
                    &p,
                ))
            })
            .child(field(
                "Passphrase",
                Input::new(&self.passphrase).mask_toggle(),
                &p,
            ))
            .child(
                Switch::new("save-passphrase")
                    .checked(self.save_passphrase)
                    .label("Remember the passphrase in the system keyring")
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.save_passphrase = *checked;
                        cx.notify();
                    })),
            )
    }
}

impl RusSsh {
    pub(super) fn open_key_form(
        &mut self,
        import: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = cx.new(|cx| KeyForm::new(import, window, cx));
        let focus_form = form.clone();
        let weak = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let busy = form.read(cx).busy;
            let (submit_form, submit_weak) = (form.clone(), weak.clone());
            let (ok_form, ok_weak) = (form.clone(), weak.clone());
            dialog
                .title(if import { "Import key" } else { "Generate key" })
                .w(px(480.))
                .child(form.clone())
                .on_ok(move |_, window, cx| {
                    let form = ok_form.clone();
                    let _ = ok_weak.update(cx, |this, cx| this.submit_key_form(form, window, cx));
                    false
                })
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("key-cancel")
                                .ghost()
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("key-submit")
                                .primary()
                                .loading(busy)
                                .label(if import { "Import" } else { "Generate & save" })
                                .on_click(move |_, window, cx| {
                                    let form = submit_form.clone();
                                    let _ = submit_weak.update(cx, |this, cx| {
                                        this.submit_key_form(form, window, cx)
                                    });
                                }),
                        ),
                )
        });
        window.defer(cx, move |window, cx| {
            focus_form.update(cx, |form, cx| form.focus_first(window, cx));
        });
    }

    fn submit_key_form(
        &mut self,
        form: Entity<KeyForm>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (import, kind, save, label, passphrase, text) = {
            let f = form.read(cx);
            if f.busy {
                return;
            }
            (
                f.import,
                f.kind,
                f.save_passphrase,
                f.label.read(cx).value().trim().to_string(),
                Zeroizing::new(f.passphrase.read(cx).value().to_string()),
                Zeroizing::new(f.text.read(cx).value().to_string()),
            )
        };
        if import && text.trim().is_empty() {
            form.update(cx, |f, cx| {
                f.error = Some("Paste a private key or choose a file.".into());
                cx.notify();
            });
            return;
        }
        if !import && label.is_empty() {
            form.update(cx, |f, cx| {
                f.error = Some("Give the key a label.".into());
                cx.notify();
            });
            return;
        }
        form.update(cx, |f, cx| {
            f.busy = true;
            f.error = None;
            cx.notify();
        });

        let pass = passphrase.clone();
        let task = cx.background_spawn(async move {
            let pass = (!pass.is_empty()).then_some(pass.as_str());
            if import {
                keychain::import(&text, &label, pass).map_err(|e| match e {
                    ImportError::NeedsPassphrase => {
                        "This key is protected: enter its passphrase.".to_string()
                    }
                    other => other.to_string(),
                })
            } else {
                keychain::generate(kind, &label, pass).map_err(|e| e.to_string())
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result: Result<NewKey, String> = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(key) => {
                    let encrypted = key.entry.encrypted;
                    let name = key.entry.label.clone();
                    match this.keychain.add(key) {
                        Ok(id) => {
                            if encrypted && save {
                                let secrets = this.secrets.clone();
                                this.run_secret(
                                    move || secrets.save(SecretId::KeyPassphrase(id), &passphrase),
                                    "save the passphrase",
                                    window,
                                    cx,
                                );
                            }
                            window.close_dialog(cx);
                            this.toast(format!("Added \"{name}\" to the keychain"), window, cx);
                        }
                        Err(error) => form.update(cx, |f, cx| {
                            f.busy = false;
                            f.error = Some(format!("Couldn't save the key: {error}"));
                            cx.notify();
                        }),
                    }
                    cx.notify();
                }
                Err(error) => form.update(cx, |f, cx| {
                    f.busy = false;
                    f.error = Some(error);
                    cx.notify();
                }),
            });
        })
        .detach();
    }

    fn open_key_details(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.keychain.get(id).cloned() else {
            return;
        };
        let label = cx.new(|cx| InputState::new(window, cx).default_value(entry.label.clone()));
        let weak = cx.weak_entity();
        let mono = cx.theme().mono_font_family.clone();
        window.open_sheet_at(Placement::Right, cx, move |sheet, _, cx| {
            let p = theme::palette(cx);
            let public = entry.public_key.clone();
            let (rename_weak, delete_weak, rename_label) = (weak.clone(), weak.clone(), label.clone());
            sheet
                .title("Key details")
                .size(px(460.))
                .child(
                    v_flex()
                        .gap_4()
                        .child(
                            h_flex()
                                .gap_3()
                                .child(tile(IconName::KeyRound, theme::tile_color(&entry.id), 44.))
                                .child(
                                    v_flex()
                                        .child(div().font_semibold().child(entry.label.clone()))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(p.muted)
                                                .child(format!("{} · added {}", short_algorithm(&entry.algorithm), entry.created.format("%Y-%m-%d"))),
                                        ),
                                ),
                        )
                        .child(field("Label", Input::new(&label), &p))
                        .child(field(
                            "Fingerprint",
                            div().font_family(mono.clone()).text_xs().child(entry.fingerprint.clone()),
                            &p,
                        ))
                        .child(field(
                            "Public key — add it to ~/.ssh/authorized_keys on your servers",
                            v_flex()
                                .gap_2()
                                .child(
                                    div()
                                        .p_3()
                                        .rounded_md()
                                        .bg(p.window)
                                        .font_family(mono.clone())
                                        .text_xs()
                                        .text_color(p.text)
                                        .child(public.clone()),
                                )
                                .child(
                                    Button::new("copy-public")
                                        .outline()
                                        .small()
                                        .icon(IconName::Copy)
                                        .label("Copy public key")
                                        .on_click(move |_, window, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(public.clone()));
                                            window.push_notification(
                                                gpui_kit::component::notification::Notification::success("Public key copied"),
                                                cx,
                                            );
                                        }),
                                ),
                            &p,
                        ))
                        .when(entry.encrypted, |el| {
                            el.child(
                                h_flex()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .child(Icon::new(IconName::Lock).size_3())
                                    .child("The private key is encrypted with a passphrase."),
                            )
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .child(
                            Button::new("delete-key")
                                .ghost()
                                .icon(IconName::Trash)
                                .tooltip("Delete key")
                                .on_click(move |_, window, cx| {
                                    let _ = delete_weak.update(cx, |this, cx| this.confirm_delete_key(id, window, cx));
                                }),
                        )
                        .child(div().flex_1())
                        .child(Button::new("rename-key").primary().label("Save").on_click(move |_, window, cx| {
                            let name = rename_label.read(cx).value().trim().to_string();
                            let _ = rename_weak.update(cx, |this, cx| {
                                if !name.is_empty() && let Err(error) = this.keychain.rename(id, &name) {
                                    this.toast_error(format!("Couldn't rename the key: {error}"), window, cx);
                                }
                                window.close_sheet(cx);
                                cx.notify();
                            });
                        })),
                )
        });
    }

    pub(super) fn confirm_delete_key(
        &mut self,
        id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.keychain.get(id) else {
            return;
        };
        let (name, encrypted) = (entry.label.clone(), entry.encrypted);
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let weak = weak.clone();
            alert
                .title(format!("Delete the key \"{name}\"?"))
                .description("The private key file is deleted. Hosts and groups using it will fall back to other methods.")
                .ok_text("Delete key")
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.delete_key(id, encrypted, window, cx);
                    });
                    true
                })
        });
    }

    pub(super) fn delete_key(
        &mut self,
        id: Uuid,
        encrypted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self
            .keychain
            .remove(id)
            .and_then(|()| self.hosts.forget_key(id));
        if let Err(error) = result {
            self.toast_error(format!("Couldn't delete the key: {error}"), window, cx);
        }
        if encrypted {
            let secrets = self.secrets.clone();
            self.run_secret(
                move || secrets.delete(SecretId::KeyPassphrase(id)),
                "remove the passphrase",
                window,
                cx,
            );
        }
        window.close_sheet(cx);
        cx.notify();
    }

    fn render_key_card(
        &self,
        entry: &KeyEntry,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = entry.id;
        let weak = cx.weak_entity();
        let fingerprint = entry.fingerprint.trim_start_matches("SHA256:");
        let short = fingerprint.chars().take(16).collect::<String>();
        h_flex()
            .id(("key", uuid_key(id)))
            .w_full()
            .min_w_0()
            .gap_3()
            .p_3()
            .rounded_lg()
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .cursor_pointer()
            .hover(|el| el.bg(p.card_hover))
            .on_click(cx.listener(move |this, _, window, cx| this.open_key_details(id, window, cx)))
            .child(tile(IconName::KeyRound, theme::tile_color(&id), 40.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(div().font_semibold().truncate().child(entry.label.clone()))
                            .when(entry.encrypted, |el| {
                                el.child(Icon::new(IconName::Lock).size_3().text_color(p.muted))
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .truncate()
                            .child(format!(
                                "{} · SHA256:{short}…",
                                short_algorithm(&entry.algorithm).to_uppercase()
                            )),
                    ),
            )
            .context_menu(move |menu, _, _| {
                let (details, delete) = (weak.clone(), weak.clone());
                menu.item(PopupMenuItem::new("Details").icon(IconName::Eye).on_click(
                    move |_, window, cx| {
                        let _ =
                            details.update(cx, |this, cx| this.open_key_details(id, window, cx));
                    },
                ))
                .separator()
                .item(
                    PopupMenuItem::new("Delete").icon(IconName::Trash).on_click(
                        move |_, window, cx| {
                            let _ = delete
                                .update(cx, |this, cx| this.confirm_delete_key(id, window, cx));
                        },
                    ),
                )
            })
    }

    pub(super) fn render_keychain(
        &self,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let weak = cx.weak_entity();
        let add = Button::new("add-key")
            .primary()
            .icon(IconName::Plus)
            .label("KEY")
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let (generate, import) = (weak.clone(), weak.clone());
                menu.item(
                    PopupMenuItem::new("Generate key")
                        .icon(IconName::KeyRound)
                        .on_click(move |_, window, cx| {
                            let _ = generate
                                .update(cx, |this, cx| this.open_key_form(false, window, cx));
                        }),
                )
                .item(
                    PopupMenuItem::new("Import key")
                        .icon(IconName::Upload)
                        .on_click(move |_, window, cx| {
                            let _ =
                                import.update(cx, |this, cx| this.open_key_form(true, window, cx));
                        }),
                )
            });

        let entries = self.keychain.entries().to_vec();
        let body = if entries.is_empty() {
            let weak = cx.weak_entity();
            empty_state(
                IconName::KeyRound,
                "No keys yet",
                "Generate a key pair or import an existing private key, then pick it in a host's settings. Keys in ssh-agent and ~/.ssh are used automatically.",
                Button::new("empty-generate")
                    .primary()
                    .icon(IconName::KeyRound)
                    .label("Generate key")
                    .on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| this.open_key_form(false, window, cx));
                    }),
                p,
            )
            .into_any_element()
        } else {
            let mut cards = Vec::new();
            for entry in &entries {
                cards.push(self.render_key_card(entry, p, cx));
            }
            let columns = ((f32::from(window.viewport_size().width) - 272.0) / 280.0)
                .clamp(1.0, 4.0) as usize;
            v_flex()
                .gap_3()
                .child(section_label("Keys", p))
                .child(self.key_grid(cards, columns))
                .into_any_element()
        };

        v_flex()
            .size_full()
            .child(
                h_flex()
                    .px_6()
                    .pt_5()
                    .pb_4()
                    .gap_3()
                    .child(page_title("Keychain", p))
                    .child(div().flex_1())
                    .child(add),
            )
            .child(
                div()
                    .id("keys-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .pb_6()
                    .child(body),
            )
    }

    fn key_grid<E: IntoElement>(&self, items: Vec<E>, columns: usize) -> impl IntoElement {
        let mut rows = Vec::new();
        let mut items = items.into_iter().peekable();
        while items.peek().is_some() {
            let mut row = h_flex().w_full().gap_3();
            for _ in 0..columns {
                row = match items.next() {
                    Some(item) => row.child(div().flex_1().min_w_0().child(item)),
                    None => row.child(div().flex_1()),
                };
            }
            rows.push(row);
        }
        v_flex().gap_3().children(rows)
    }
}
