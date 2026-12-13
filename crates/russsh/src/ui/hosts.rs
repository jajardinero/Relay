//! The Hosts screen: search / quick connect, group cards and host cards.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, StyledExt as _};
use gpui_kit::component::{Icon, Selectable as _, Sizable, h_flex, v_flex};
use gpui_kit::{prelude::*, *};
use uuid::Uuid;

use super::theme::{self, Palette};
use super::widgets::{chip, empty_state, page_title, section_label, tile};
use super::{HostLayout, RusSsh, local_username};
use crate::store::hosts::{Group, Host, parse_target};
use crate::store::known_hosts::endpoint;

const CARD_MIN_WIDTH: f32 = 250.0;
const SIDEBAR_WIDTH: f32 = 224.0;

impl RusSsh {
    fn columns(&self, window: &Window) -> usize {
        if self.layout == HostLayout::List {
            return 1;
        }
        let available = f32::from(window.viewport_size().width) - SIDEBAR_WIDTH - 48.0;
        ((available / CARD_MIN_WIDTH) as usize).clamp(1, 5)
    }

    fn host_subtitle(&self, host: &Host) -> String {
        let user = self.hosts.resolve(host).username;
        let user = if user.is_empty() {
            local_username()
        } else {
            user
        };
        if self.layout == HostLayout::List {
            format!("ssh, {user}@{}", endpoint(&host.address, host.port))
        } else {
            format!("ssh, {user}")
        }
    }

    fn render_host_card(
        &self,
        host: &Host,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = host.id;
        let weak = cx.weak_entity();
        let name = host.display_name().to_string();
        let list = self.layout == HostLayout::List;
        let group_name: SharedString = format!("host-{id}").into();
        let key_icon = self.hosts.resolve(host).key.is_some();

        h_flex()
            .id(("host", uuid_key(id)))
            .group(group_name.clone())
            .w_full()
            .h_full()
            .min_w_0()
            .gap_3()
            .p(if list { px(10.) } else { px(12.) })
            .rounded_lg()
            .bg(p.card)
            .border_1()
            .border_color(p.border)
            .cursor_pointer()
            .hover(|el| el.bg(p.card_hover).border_color(p.accent.opacity(0.4)))
            .on_click(cx.listener(move |this, _, window, cx| this.connect_host(id, window, cx)))
            .child(tile(
                IconName::Server,
                theme::tile_color(&id),
                if list { 32. } else { 40. },
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .min_w_0()
                            .child(div().font_semibold().truncate().child(name))
                            .when(key_icon, |el| {
                                el.child(Icon::new(IconName::KeyRound).size_3().text_color(p.muted))
                            })
                            .when(host.save_password, |el| {
                                el.child(Icon::new(IconName::Lock).size_3().text_color(p.muted))
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .truncate()
                            .child(self.host_subtitle(host)),
                    )
                    .when(!host.tags.is_empty(), |el| {
                        el.child(
                            h_flex()
                                .gap_1()
                                .flex_wrap()
                                .children(host.tags.iter().take(4).map(|t| chip(t.clone(), p))),
                        )
                    }),
            )
            .child(
                div()
                    .invisible()
                    .group_hover(group_name, |el| el.visible())
                    .child(
                        Button::new(("edit-host", uuid_key(id)))
                            .ghost()
                            .small()
                            .icon(IconName::Pencil)
                            .tooltip("Edit")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                let host = this.hosts.host(id).cloned();
                                this.open_host_editor(host, window, cx);
                            })),
                    ),
            )
            .context_menu(move |menu, _, _| {
                let (connect, edit, duplicate, delete) =
                    (weak.clone(), weak.clone(), weak.clone(), weak.clone());
                menu.item(PopupMenuItem::new("Connect").icon(IconName::Plug).on_click(
                    move |_, window, cx| {
                        let _ = connect.update(cx, |this, cx| this.connect_host(id, window, cx));
                    },
                ))
                .item(PopupMenuItem::new("Edit").icon(IconName::Pencil).on_click(
                    move |_, window, cx| {
                        let _ = edit.update(cx, |this, cx| {
                            let host = this.hosts.host(id).cloned();
                            this.open_host_editor(host, window, cx);
                        });
                    },
                ))
                .item(
                    PopupMenuItem::new("Duplicate")
                        .icon(IconName::Copy)
                        .on_click(move |_, window, cx| {
                            let _ = duplicate
                                .update(cx, |this, cx| this.duplicate_host(id, window, cx));
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new("Delete").icon(IconName::Trash).on_click(
                        move |_, window, cx| {
                            let _ = delete
                                .update(cx, |this, cx| this.confirm_delete_host(id, window, cx));
                        },
                    ),
                )
            })
    }

    fn render_group_card(
        &self,
        group: &Group,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = group.id;
        let weak = cx.weak_entity();
        let count = self.hosts.count_hosts(id);
        let group_name: SharedString = format!("group-{id}").into();
        h_flex()
            .id(("group", uuid_key(id)))
            .group(group_name.clone())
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
            .on_click(cx.listener(move |this, _, _, cx| {
                this.group = Some(id);
                cx.notify();
            }))
            .child(tile(IconName::Folder, p.accent_soft, 40.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_semibold().truncate().child(group.label.clone()))
                    .child(div().text_xs().text_color(p.muted).child(if count == 1 {
                        "1 host".to_string()
                    } else {
                        format!("{count} hosts")
                    })),
            )
            .child(
                div()
                    .invisible()
                    .group_hover(group_name, |el| el.visible())
                    .child(
                        Button::new(("edit-group", uuid_key(id)))
                            .ghost()
                            .small()
                            .icon(IconName::Pencil)
                            .tooltip("Edit group")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                let group = this.hosts.group(id).cloned();
                                this.open_group_editor(group, window, cx);
                            })),
                    ),
            )
            .context_menu(move |menu, _, _| {
                let (edit, delete) = (weak.clone(), weak.clone());
                menu.item(
                    PopupMenuItem::new("Edit group")
                        .icon(IconName::Pencil)
                        .on_click(move |_, window, cx| {
                            let _ = edit.update(cx, |this, cx| {
                                let group = this.hosts.group(id).cloned();
                                this.open_group_editor(group, window, cx);
                            });
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new("Delete group")
                        .icon(IconName::Trash)
                        .on_click(move |_, window, cx| {
                            let _ = delete
                                .update(cx, |this, cx| this.confirm_delete_group(id, window, cx));
                        }),
                )
            })
    }

    fn render_breadcrumb(
        &self,
        searching: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut crumbs = h_flex().gap_1().min_w_0().text_sm();
        let root_active = self.group.is_none() && !searching;
        crumbs = crumbs.child(
            div()
                .id("crumb-root")
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .text_color(if root_active { p.text } else { p.muted })
                .when(root_active, |el| el.font_semibold())
                .hover(|el| el.text_color(p.text))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.group = None;
                    this.search.update(cx, |s, cx| s.set_value("", window, cx));
                    cx.notify();
                }))
                .child("All hosts"),
        );
        if searching {
            return crumbs
                .child(
                    Icon::new(IconName::ChevronRight)
                        .size_3()
                        .text_color(p.muted),
                )
                .child(div().font_semibold().child("Search results"));
        }
        if let Some(group) = self.group {
            let path = self.hosts.group_path(group);
            let last = path.len().saturating_sub(1);
            for (index, g) in path.into_iter().enumerate() {
                let id = g.id;
                crumbs = crumbs
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .size_3()
                            .text_color(p.muted),
                    )
                    .child(
                        div()
                            .id(("crumb", uuid_key(id)))
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .truncate()
                            .text_color(if index == last { p.text } else { p.muted })
                            .when(index == last, |el| el.font_semibold())
                            .hover(|el| el.text_color(p.text))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.group = Some(id);
                                cx.notify();
                            }))
                            .child(g.label.clone()),
                    );
            }
        }
        crumbs
    }

    fn grid<E: IntoElement>(&self, items: Vec<E>, columns: usize) -> impl IntoElement {
        let mut rows = Vec::new();
        let mut items = items.into_iter().peekable();
        while items.peek().is_some() {
            let mut row = h_flex().w_full().gap_3().items_stretch();
            for slot in 0..columns {
                match items.next() {
                    Some(item) => row = row.child(div().flex().flex_1().min_w_0().child(item)),
                    None => {
                        row = row.child(div().flex_1().id(("pad", slot)));
                    }
                }
            }
            rows.push(row);
        }
        v_flex().gap_3().children(rows)
    }

    pub(super) fn render_hosts(
        &self,
        p: &Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let query = self.search.read(cx).value().trim().to_string();
        let searching = !query.is_empty();
        let target = parse_target(&query);
        let columns = self.columns(window);

        let (groups, hosts): (Vec<Group>, Vec<Host>) = if searching {
            (
                Vec::new(),
                self.hosts.search(&query).into_iter().cloned().collect(),
            )
        } else {
            (
                self.hosts
                    .child_groups(self.group)
                    .into_iter()
                    .cloned()
                    .collect(),
                self.hosts
                    .hosts_in(self.group)
                    .into_iter()
                    .cloned()
                    .collect(),
            )
        };
        let vault_empty = self.hosts.hosts().is_empty() && self.hosts.groups().is_empty();

        let weak = cx.weak_entity();
        let new_menu = Button::new("new-menu")
            .outline()
            .icon(IconName::Plus)
            .label("NEW HOST")
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let (host, group) = (weak.clone(), weak.clone());
                menu.item(
                    PopupMenuItem::new("New host")
                        .icon(IconName::Server)
                        .on_click(move |_, window, cx| {
                            let _ =
                                host.update(cx, |this, cx| this.open_host_editor(None, window, cx));
                        }),
                )
                .item(
                    PopupMenuItem::new("New group")
                        .icon(IconName::FolderPlus)
                        .on_click(move |_, window, cx| {
                            let _ = group
                                .update(cx, |this, cx| this.open_group_editor(None, window, cx));
                        }),
                )
            });

        let toolbar = v_flex()
            .gap_3()
            .px_6()
            .pt_5()
            .pb_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().child(
                            Input::new(&self.search)
                                .prefix(Icon::new(IconName::Search).size_4().text_color(p.muted))
                                .cleanable(true),
                        ),
                    )
                    .child(
                        Button::new("quick-connect")
                            .primary()
                            .label("CONNECT")
                            .disabled(!searching || (target.is_none() && hosts.len() != 1))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.connect_from_search(window, cx)
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(new_menu)
                    .child(self.render_breadcrumb(searching, p, cx))
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .gap_0p5()
                            .p_0p5()
                            .rounded_md()
                            .bg(p.card)
                            .child(
                                Button::new("layout-grid")
                                    .ghost()
                                    .small()
                                    .icon(IconName::LayoutGrid)
                                    .tooltip("Grid")
                                    .selected(self.layout == HostLayout::Grid)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.layout = HostLayout::Grid;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("layout-list")
                                    .ghost()
                                    .small()
                                    .icon(IconName::List)
                                    .tooltip("List")
                                    .selected(self.layout == HostLayout::List)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.layout = HostLayout::List;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );

        // Offer quick connect when the text looks like a destination rather than a filter word.
        let looks_like_destination = |t: &crate::store::hosts::Target| {
            t.user.is_some()
                || t.port.is_some()
                || t.host.contains('.')
                || t.host.contains(':')
                || hosts.is_empty()
        };
        let quick_card = target
            .filter(|t| searching && looks_like_destination(t))
            .map(|target| {
                let user = target.user.clone().unwrap_or_else(local_username);
                let label = format!(
                    "{user}@{}",
                    endpoint(&target.host, target.port.unwrap_or(22))
                );
                h_flex()
                    .id("quick-card")
                    .gap_3()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_dashed()
                    .border_color(p.accent.opacity(0.6))
                    .bg(p.accent_soft)
                    .cursor_pointer()
                    .hover(|el| el.bg(p.accent.opacity(0.22)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.quick_connect(target.clone(), window, cx);
                        this.search.update(cx, |s, cx| s.set_value("", window, cx));
                    }))
                    .child(tile(IconName::SquareTerminal, p.accent, 40.))
                    .child(
                        v_flex()
                            .flex_1()
                            .child(div().font_semibold().child(format!("Connect to {label}")))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .child("Press Enter to open a new session"),
                            ),
                    )
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .size_4()
                            .text_color(p.accent),
                    )
            });

        let body = if vault_empty && !searching {
            let weak = cx.weak_entity();
            empty_state(
                IconName::Server,
                "Add your first host",
                "Save servers with their address, user and key, then connect with one click. Or type user@host above and press Enter.",
                Button::new("empty-new-host")
                    .primary()
                    .icon(IconName::Plus)
                    .label("New host")
                    .on_click(move |_, window, cx| {
                        let _ = weak.update(cx, |this, cx| this.open_host_editor(None, window, cx));
                    }),
                p,
            )
            .into_any_element()
        } else {
            let mut group_cards = Vec::new();
            for group in &groups {
                group_cards.push(self.render_group_card(group, p, cx));
            }
            let mut host_cards = Vec::new();
            for host in &hosts {
                host_cards.push(self.render_host_card(host, p, cx));
            }
            let no_hosts = host_cards.is_empty();
            v_flex()
                .gap_5()
                .when_some(quick_card, |el, card| el.child(card))
                .when(!group_cards.is_empty(), |el| {
                    el.child(
                        v_flex()
                            .gap_3()
                            .child(section_label("Groups", p))
                            .child(self.grid(group_cards, columns.max(2))),
                    )
                })
                .child(
                    v_flex()
                        .gap_3()
                        .child(section_label("Hosts", p))
                        .when(no_hosts, |el| {
                            el.child(div().py_6().text_color(p.muted).child(if searching {
                                "No saved host matches your search."
                            } else {
                                "No hosts in this group yet."
                            }))
                        })
                        .when(!no_hosts, |el| el.child(self.grid(host_cards, columns))),
                )
                .into_any_element()
        };

        v_flex()
            .size_full()
            .child(div().px_6().pt_5().child(page_title("Hosts", p)))
            .child(toolbar)
            .child(
                div()
                    .id("hosts-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .pb_6()
                    .child(body),
            )
    }
}

/// A stable number for element ids derived from a host, group or key id.
pub(super) fn uuid_key(id: Uuid) -> u64 {
    id.as_u64_pair().0
}
