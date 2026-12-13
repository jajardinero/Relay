//! The slide-over editors for hosts and groups.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::searchable_list::SearchableListItem;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::theme;
use super::widgets::{field, form_section, inline_error};
use crate::store::hosts::{DEFAULT_PORT, Group, Host, HostStore};
use crate::store::keychain::Keychain;

/// An option in a group or key picker; `None` means "no group" / "no key".
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: Option<Uuid>,
    pub title: SharedString,
}

impl SearchableListItem for Choice {
    type Value = Option<Uuid>;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }
}

pub type Picker = Entity<SelectState<Vec<Choice>>>;

fn group_choices(hosts: &HostStore, exclude: Option<Uuid>, none: &str) -> Vec<Choice> {
    let mut choices: Vec<Choice> = hosts
        .groups()
        .iter()
        .filter(|g| exclude.is_none_or(|ex| g.id != ex && !hosts.is_ancestor(ex, g.id)))
        .map(|g| Choice {
            id: Some(g.id),
            title: hosts.group_title(g.id).into(),
        })
        .collect();
    choices.sort_by_key(|c| c.title.to_lowercase());
    choices.insert(
        0,
        Choice {
            id: None,
            title: none.to_string().into(),
        },
    );
    choices
}

fn key_choices(keychain: &Keychain, none: &str) -> Vec<Choice> {
    let mut choices = vec![Choice {
        id: None,
        title: none.to_string().into(),
    }];
    choices.extend(keychain.entries().iter().map(|k| Choice {
        id: Some(k.id),
        title: format!("{} ({})", k.label, short_algorithm(&k.algorithm)).into(),
    }));
    choices
}

pub fn short_algorithm(algorithm: &str) -> &str {
    match algorithm {
        "ssh-ed25519" => "Ed25519",
        "ssh-rsa" | "rsa-sha2-256" | "rsa-sha2-512" => "RSA",
        a if a.starts_with("ecdsa-sha2-") => "ECDSA",
        other => other,
    }
}

fn picker(
    choices: Vec<Choice>,
    selected: Option<Uuid>,
    window: &mut Window,
    cx: &mut App,
) -> Picker {
    cx.new(|cx| {
        let mut state = SelectState::new(choices, None, window, cx);
        state.set_selected_value(&selected, window, cx);
        state
    })
}

fn picked(picker: &Picker, cx: &App) -> Option<Uuid> {
    picker.read(cx).selected_value().cloned().flatten()
}

fn input(
    value: &str,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    let value = value.to_string();
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(value)
    })
}

fn text(state: &Entity<InputState>, cx: &App) -> String {
    state.read(cx).value().trim().to_string()
}

pub struct HostEditor {
    original: Host,
    pub existing: bool,
    address: Entity<InputState>,
    label: Entity<InputState>,
    tags: Entity<InputState>,
    port: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    group: Picker,
    key: Picker,
    use_agent: bool,
    forget_password: bool,
    pub error: Option<String>,
}

/// What saving the editor produced.
pub struct HostDraft {
    pub host: Host,
    /// A new password to store in the keyring.
    pub password: Option<Zeroizing<String>>,
    /// Remove the stored password.
    pub forget_password: bool,
}

impl HostEditor {
    pub fn new(
        host: Option<Host>,
        hosts: &HostStore,
        keychain: &Keychain,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let existing = host.as_ref().is_some_and(|h| hosts.host(h.id).is_some());
        let host = host.unwrap_or_default();
        let port = if host.port == 0 {
            DEFAULT_PORT
        } else {
            host.port
        };
        Self {
            address: input(&host.address, "IP address or hostname", window, cx),
            label: input(&host.label, "e.g. Production web", window, cx),
            tags: input(&host.tags.join(", "), "Comma-separated", window, cx),
            port: input(&port.to_string(), "22", window, cx),
            username: input(
                &host.username,
                "Inherited from the group if empty",
                window,
                cx,
            ),
            password: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(if host.save_password {
                        "Saved in keyring — type to replace"
                    } else {
                        "Ask when connecting"
                    })
            }),
            group: picker(
                group_choices(hosts, None, "No group"),
                host.group,
                window,
                cx,
            ),
            key: picker(
                key_choices(keychain, "No key (agent, default keys, password)"),
                host.key,
                window,
                cx,
            ),
            use_agent: host.use_agent,
            forget_password: false,
            error: None,
            original: host,
            existing,
        }
    }

    pub fn id(&self) -> Uuid {
        self.original.id
    }

    pub fn first_input(&self) -> Entity<InputState> {
        self.address.clone()
    }

    #[cfg(test)]
    pub fn fill(
        editor: &Entity<Self>,
        address: &str,
        port: &str,
        username: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        let inputs = {
            let e = editor.read(cx);
            [
                (e.address.clone(), address),
                (e.port.clone(), port),
                (e.username.clone(), username),
            ]
        };
        for (input, value) in inputs {
            let value = value.to_string();
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }

    #[cfg(test)]
    pub fn forget_and_set_password(
        editor: &Entity<Self>,
        password: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        let input = editor.update(cx, |e, _| {
            e.forget_password = true;
            e.password.clone()
        });
        let value = password.to_string();
        input.update(cx, |input, cx| input.set_value(value, window, cx));
    }

    pub fn draft(&self, cx: &App) -> Result<HostDraft, String> {
        let raw_address = text(&self.address, cx);
        let address = raw_address
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .filter(|inner| !inner.is_empty() && inner.contains(':'))
            .unwrap_or(&raw_address)
            .to_string();
        if address.is_empty() {
            return Err("Enter an IP address or hostname.".into());
        }
        if address.contains(char::is_whitespace) {
            return Err("The address can't contain spaces.".into());
        }
        let port = text(&self.port, cx);
        let port = if port.is_empty() {
            DEFAULT_PORT
        } else {
            port.parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or("The port must be a number between 1 and 65535.")?
        };
        let tags = text(&self.tags, cx)
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let password = self.password.read(cx).value().to_string();
        let password = (!password.is_empty()).then(|| Zeroizing::new(password));

        let host = Host {
            label: text(&self.label, cx),
            address,
            port,
            username: text(&self.username, cx),
            group: picked(&self.group, cx),
            tags,
            key: picked(&self.key, cx),
            use_agent: self.use_agent,
            save_password: password.is_some()
                || (self.original.save_password && !self.forget_password),
            ..self.original.clone()
        };
        Ok(HostDraft {
            host,
            forget_password: self.forget_password && password.is_none(),
            password,
        })
    }
}

impl Render for HostEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let saved = self.original.save_password && !self.forget_password;
        v_flex()
            .gap_4()
            .pb_4()
            .when_some(self.error.clone(), |el, error| {
                el.child(inline_error(error, &p))
            })
            .child(
                form_section("Address", &p).child(
                    Input::new(&self.address)
                        .prefix(Icon::new(IconName::Server).size_4().text_color(p.muted)),
                ),
            )
            .child(
                form_section("General", &p)
                    .child(field("Label", Input::new(&self.label), &p))
                    .child(field(
                        "Parent group",
                        Select::new(&self.group).placeholder("No group"),
                        &p,
                    ))
                    .child(field("Tags", Input::new(&self.tags), &p)),
            )
            .child(
                form_section("SSH", &p).child(
                    h_flex()
                        .gap_2()
                        .child(div().text_sm().text_color(p.text).child("SSH on port"))
                        .child(div().w(px(96.)).child(Input::new(&self.port))),
                ),
            )
            .child(
                form_section("Credentials", &p)
                    .child(field("Username", Input::new(&self.username), &p))
                    .child(field(
                        "Password",
                        v_flex()
                            .gap_1p5()
                            .child(Input::new(&self.password).mask_toggle())
                            .when(saved, |el| {
                                el.child(
                                    h_flex()
                                        .gap_2()
                                        .text_xs()
                                        .text_color(p.muted)
                                        .child(Icon::new(IconName::Lock).size_3())
                                        .child("A password is saved in the system keyring.")
                                        .child(
                                            Button::new("forget-password")
                                                .link()
                                                .label("Forget it")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.forget_password = true;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            }),
                        &p,
                    ))
                    .child(field(
                        "Key",
                        Select::new(&self.key).placeholder("No key"),
                        &p,
                    ))
                    .child(
                        Switch::new("use-agent")
                            .checked(self.use_agent)
                            .label("Try keys from ssh-agent")
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.use_agent = *checked;
                                cx.notify();
                            })),
                    ),
            )
    }
}

pub struct GroupEditor {
    original: Group,
    pub existing: bool,
    label: Entity<InputState>,
    username: Entity<InputState>,
    parent: Picker,
    key: Picker,
    pub error: Option<String>,
}

impl GroupEditor {
    pub fn new(
        group: Option<Group>,
        hosts: &HostStore,
        keychain: &Keychain,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let existing = group.as_ref().is_some_and(|g| hosts.group(g.id).is_some());
        let group = group.unwrap_or_default();
        let exclude = existing.then_some(group.id);
        Self {
            label: input(&group.label, "e.g. Production", window, cx),
            username: input(
                &group.username,
                "Used by hosts without their own",
                window,
                cx,
            ),
            parent: picker(
                group_choices(hosts, exclude, "Top level"),
                group.parent,
                window,
                cx,
            ),
            key: picker(
                key_choices(keychain, "No default key"),
                group.key,
                window,
                cx,
            ),
            error: None,
            original: group,
            existing,
        }
    }

    pub fn id(&self) -> Uuid {
        self.original.id
    }

    pub fn first_input(&self) -> Entity<InputState> {
        self.label.clone()
    }

    pub fn draft(&self, cx: &App) -> Result<Group, String> {
        let label = text(&self.label, cx);
        if label.is_empty() {
            return Err("Give the group a name.".into());
        }
        Ok(Group {
            label,
            parent: picked(&self.parent, cx),
            username: text(&self.username, cx),
            key: picked(&self.key, cx),
            ..self.original.clone()
        })
    }
}

impl Render for GroupEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        v_flex()
            .gap_4()
            .pb_4()
            .when_some(self.error.clone(), |el, error| {
                el.child(inline_error(error, &p))
            })
            .child(
                form_section("General", &p)
                    .child(field("Name", Input::new(&self.label), &p))
                    .child(field("Parent group", Select::new(&self.parent), &p)),
            )
            .child(
                form_section("Defaults for hosts in this group", &p)
                    .child(field("Username", Input::new(&self.username), &p))
                    .child(field("Key", Select::new(&self.key), &p)),
            )
    }
}
