//! Collapsible right-hand panel inside active terminal sessions: live theme & font
//! customization (with mini terminal previews) and session details.

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable, h_flex, v_flex};
use gpui_kit::{prelude::*, *};

use super::RusSsh;
use super::session::{SessionView, SessionViewEvent, Status};
use super::settings::FontChoice;
use super::theme::Palette;
use crate::store::known_hosts::endpoint;
use crate::store::settings::CursorPref;
use crate::terminal::colors::{SCHEMES, Scheme};
use crate::terminal::element::hsla;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionPanelTab {
    Appearance,
    Info,
}

/// Miniature terminal thumbnail previewing a color scheme's background and syntax hues.
fn theme_preview(scheme: &'static Scheme, p: &Palette) -> impl IntoElement {
    let bg = hsla(scheme.background);
    let fg = hsla(scheme.foreground);
    let red = hsla(scheme.ansi[1]);
    let green = hsla(scheme.ansi[2]);
    let yellow = hsla(scheme.ansi[3]);
    let blue = hsla(scheme.ansi[4]);
    let magenta = hsla(scheme.ansi[5]);
    let cyan = hsla(scheme.ansi[6]);
    let bar = |width: f32, color: Hsla| div().h(px(3.)).w(px(width)).rounded_full().bg(color);

    v_flex()
        .flex_shrink_0()
        .w(px(58.))
        .h(px(38.))
        .p(px(6.))
        .gap(px(4.))
        .justify_center()
        .rounded_md()
        .bg(bg)
        .border_1()
        .border_color(if scheme.is_light() {
            p.border
        } else {
            fg.opacity(0.16)
        })
        .child(
            h_flex()
                .gap(px(3.))
                .child(bar(10., blue))
                .child(bar(18., fg.opacity(0.85)))
                .child(bar(8., magenta)),
        )
        .child(
            h_flex()
                .gap(px(3.))
                .child(bar(14., fg.opacity(0.65)))
                .child(bar(12., green))
                .child(bar(10., yellow)),
        )
        .child(
            h_flex()
                .gap(px(3.))
                .child(bar(12., cyan))
                .child(bar(16., fg.opacity(0.5)))
                .child(bar(6., red)),
        )
}

impl RusSsh {
    /// Opens or closes the Appearance & session panel beside the active session.
    pub fn toggle_session_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active.is_none() {
            return;
        }
        self.panel_open = !self.panel_open;
        if !self.panel_open
            && let Some(view) = self
                .active
                .and_then(|id| self.tabs.iter().find(|t| t.id == id))
                .map(|t| t.view.clone())
        {
            view.read(cx).focus_target(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn select_color_scheme(
        &mut self,
        scheme_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.color_scheme != scheme_id {
            self.settings.color_scheme = scheme_id.to_string();
            self.settings_changed(window, cx);
        }
    }

    pub(super) fn select_font_family(
        &mut self,
        family: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.font_family != family {
            self.settings.font_family = family.clone();
            self.settings_form.sync_font(&family, window, cx);
            self.settings_changed(window, cx);
        }
    }

    fn render_panel_header(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let tab_btn = |id: &'static str,
                       icon: IconName,
                       tooltip: &'static str,
                       tab: SessionPanelTab,
                       cx: &mut Context<Self>| {
            let active = self.panel_tab == tab;
            let button = Button::new(id)
                .small()
                .icon(icon)
                .tooltip(tooltip)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.panel_tab = tab;
                    if tab != SessionPanelTab::Appearance {
                        this.panel_font_view = false;
                    }
                    cx.notify();
                }));
            if active {
                button.secondary()
            } else {
                button.ghost()
            }
        };

        h_flex()
            .gap_1()
            .px_3()
            .py_2p5()
            .border_b_1()
            .border_color(p.border)
            .child(tab_btn(
                "panel-tab-appearance",
                IconName::Palette,
                "Appearance & themes",
                SessionPanelTab::Appearance,
                cx,
            ))
            .child(tab_btn(
                "panel-tab-info",
                IconName::Info,
                "Session details",
                SessionPanelTab::Info,
                cx,
            ))
            .child(div().flex_1())
            .child(
                Button::new("panel-close")
                    .ghost()
                    .xsmall()
                    .icon(IconName::X)
                    .tooltip("Close panel (Ctrl+Shift+B)")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_session_panel(window, cx);
                    })),
            )
    }

    fn render_theme_row(
        &self,
        scheme: &'static Scheme,
        selected: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        h_flex()
            .id(SharedString::from(format!("panel-theme-{}", scheme.id)))
            .w_full()
            .gap_3()
            .px_2p5()
            .py_2()
            .rounded_lg()
            .cursor_pointer()
            .border_1()
            .border_color(if selected {
                p.accent.opacity(0.55)
            } else {
                gpui_kit::transparent_black()
            })
            .when(selected, |el| el.bg(p.card))
            .hover(|el| el.bg(if selected { p.card } else { p.card_hover }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_color_scheme(scheme.id, window, cx);
            }))
            .child(theme_preview(scheme, p))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_sm()
                            .when(selected, |el| el.font_medium())
                            .text_color(p.text)
                            .truncate()
                            .child(scheme.name),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if selected { p.accent } else { p.muted })
                            .child(if selected {
                                "Active"
                            } else if scheme.is_light() {
                                "Light"
                            } else {
                                "Dark"
                            }),
                    ),
            )
            .when(selected, |el| {
                el.child(Icon::new(IconName::Check).size_4().text_color(p.accent))
            })
    }

    fn render_font_subview(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.settings;
        let fonts: Vec<FontChoice> = self.panel_fonts.clone();
        let current_family = s.font_family.clone();

        v_flex()
            .size_full()
            .child(
                h_flex()
                    .id("panel-font-back")
                    .gap_2()
                    .px_3()
                    .py_2p5()
                    .border_b_1()
                    .border_color(p.border)
                    .cursor_pointer()
                    .hover(|el| el.bg(p.card_hover))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.panel_font_view = false;
                        cx.notify();
                    }))
                    .child(
                        Icon::new(IconName::ChevronLeft)
                            .size_4()
                            .text_color(p.muted),
                    )
                    .child(div().font_medium().text_color(p.text).child("Font")),
            )
            .child(
                v_flex()
                    .gap_3()
                    .px_3()
                    .py_3()
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        h_flex()
                            .justify_between()
                            .child(div().text_xs().text_color(p.muted).child("Size"))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .child(
                                        Button::new("panel-font-smaller")
                                            .outline()
                                            .xsmall()
                                            .icon(IconName::Minus)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.zoom(Some(-1.0), window, cx)
                                            })),
                                    )
                                    .child(
                                        div()
                                            .w(px(36.))
                                            .text_center()
                                            .text_xs()
                                            .font_medium()
                                            .child(format!("{}px", s.font_size)),
                                    )
                                    .child(
                                        Button::new("panel-font-larger")
                                            .outline()
                                            .xsmall()
                                            .icon(IconName::Plus)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.zoom(Some(1.0), window, cx)
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .child(div().text_xs().text_color(p.muted).child("Cursor"))
                            .child(
                                h_flex().gap_1().children(
                                    [
                                        (CursorPref::Block, "Block"),
                                        (CursorPref::Bar, "Bar"),
                                        (CursorPref::Underline, "Line"),
                                    ]
                                    .into_iter()
                                    .map(|(pref, label)| {
                                        let btn = Button::new(SharedString::from(format!(
                                            "panel-cursor-{label}"
                                        )))
                                        .xsmall()
                                        .label(label)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.settings.cursor = pref;
                                            this.settings_changed(window, cx);
                                        }));
                                        if s.cursor == pref {
                                            btn.primary()
                                        } else {
                                            btn.outline()
                                        }
                                    }),
                                ),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .child(div().text_xs().text_color(p.muted).child("Blinking cursor"))
                            .child(
                                Switch::new("panel-cursor-blink")
                                    .checked(s.cursor_blink)
                                    .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                        this.settings.cursor_blink = *checked;
                                        this.settings_changed(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .pt_3()
                    .pb_1p5()
                    .text_xs()
                    .font_medium()
                    .text_color(p.muted)
                    .child("Font family"),
            )
            .child(
                div()
                    .id("panel-fonts-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_3()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .children(fonts.into_iter().enumerate().map(|(index, choice)| {
                                let selected = choice.value == current_family;
                                let value = choice.value.clone();
                                let preview_family: SharedString = if choice.value.is_empty() {
                                    cx.theme().mono_font_family.clone()
                                } else {
                                    choice.value.clone().into()
                                };
                                h_flex()
                                    .id(("panel-font-item", index))
                                    .w_full()
                                    .gap_2()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .when(selected, |el| el.bg(p.card))
                                    .hover(|el| el.bg(if selected { p.card } else { p.card_hover }))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.select_font_family(value.clone(), window, cx);
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .font_family(preview_family)
                                            .text_xs()
                                            .text_color(if selected { p.text } else { p.muted })
                                            .truncate()
                                            .child(choice.title),
                                    )
                                    .when(selected, |el| {
                                        el.child(
                                            Icon::new(IconName::Check)
                                                .size_3p5()
                                                .text_color(p.accent),
                                        )
                                    })
                            })),
                    ),
            )
    }

    fn render_appearance_tab(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        if self.panel_font_view {
            return self.render_font_subview(p, cx).into_any_element();
        }

        let current_font: SharedString = if self.settings.font_family.is_empty() {
            cx.theme().mono_font_family.clone()
        } else {
            self.settings.font_family.clone().into()
        };
        let font_summary = format!("{current_font}, {}px", self.settings.font_size);

        let mut theme_rows = Vec::with_capacity(SCHEMES.len());
        for scheme in &SCHEMES {
            let selected = scheme.id == self.settings.color_scheme;
            theme_rows.push(self.render_theme_row(scheme, selected, p, cx));
        }

        v_flex()
            .size_full()
            .child(
                h_flex()
                    .id("panel-open-font")
                    .gap_2()
                    .px_3p5()
                    .py_3()
                    .border_b_1()
                    .border_color(p.border)
                    .cursor_pointer()
                    .hover(|el| el.bg(p.card_hover))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.panel_font_view = true;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .text_color(p.text)
                            .child("Font"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .max_w(px(140.))
                            .text_xs()
                            .text_color(p.muted)
                            .truncate()
                            .child(font_summary),
                    )
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .size_4()
                            .text_color(p.muted),
                    ),
            )
            .child(
                div()
                    .px_3p5()
                    .pt_3()
                    .pb_1p5()
                    .text_xs()
                    .font_medium()
                    .text_color(p.muted)
                    .child("Themes"),
            )
            .child(
                div()
                    .id("panel-themes-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_3()
                    .child(v_flex().gap_1().children(theme_rows)),
            )
            .into_any_element()
    }

    fn render_info_tab(
        &self,
        view: &Entity<SessionView>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let session = view.read(cx);
        let request = session.request.clone();
        let status = session.status();
        let geometry = session.geometry(cx);
        let log: Vec<String> = session.log().to_vec();
        let mono = cx.theme().mono_font_family.clone();

        let (status_label, status_color) = match status {
            Status::Connecting => ("Connecting", p.muted),
            Status::NeedsInput => ("Waiting for input", p.warning),
            Status::Connected | Status::Unread => ("Connected", p.success),
            Status::Ended => ("Ended", p.danger),
        };
        let row = |label: &'static str, value: String| {
            h_flex()
                .justify_between()
                .gap_2()
                .text_xs()
                .child(div().text_color(p.muted).child(label))
                .child(
                    div()
                        .font_family(mono.clone())
                        .text_color(p.text)
                        .truncate()
                        .child(value),
                )
        };

        let reconnect_view = view.clone();
        let disconnect_view = view.clone();
        let edit_host = request.host_id;

        v_flex()
            .size_full()
            .gap_3()
            .p_3()
            .child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .bg(p.card)
                    .border_1()
                    .border_color(p.border)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().size_2().rounded_full().bg(status_color))
                            .child(
                                div()
                                    .font_semibold()
                                    .text_color(p.text)
                                    .truncate()
                                    .child(request.label.clone()),
                            ),
                    )
                    .child(row("Status", status_label.into()))
                    .child(row("Host", endpoint(&request.host, request.port)))
                    .child(row("User", request.username.clone()))
                    .child(row(
                        "Terminal",
                        format!("{}×{}", geometry.cols, geometry.rows),
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .when_some(edit_host, |el, host_id| {
                        el.child(
                            Button::new("panel-edit-host")
                                .outline()
                                .small()
                                .icon(IconName::Pencil)
                                .label("Edit")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let host = this.hosts.host(host_id).cloned();
                                    this.open_host_editor(host, window, cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("panel-reconnect")
                            .outline()
                            .small()
                            .icon(IconName::RotateCw)
                            .label("Reconnect")
                            .on_click(move |_, _, cx| {
                                reconnect_view.update(cx, |_, cx| {
                                    cx.emit(SessionViewEvent::Reconnect);
                                });
                            }),
                    )
                    .when(status != Status::Ended, |el| {
                        el.child(
                            Button::new("panel-disconnect")
                                .ghost()
                                .small()
                                .icon(IconName::Unplug)
                                .tooltip("Disconnect")
                                .on_click(move |_, _, cx| {
                                    disconnect_view.update(cx, |view, _| view.disconnect());
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(p.muted)
                    .child("Session log"),
            )
            .child(
                div()
                    .id("panel-log-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2p5()
                    .rounded_md()
                    .bg(p.window)
                    .border_1()
                    .border_color(p.border)
                    .font_family(mono)
                    .text_xs()
                    .text_color(p.muted)
                    .child(
                        v_flex()
                            .gap_1()
                            .when(log.is_empty(), |el| el.child("No log entries yet."))
                            .children(log.into_iter().map(|line| div().child(line))),
                    ),
            )
    }

    pub(super) fn render_session_panel(
        &self,
        view: &Entity<SessionView>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .w(px(284.))
            .h_full()
            .p_2()
            .pl_0()
            .child(
                v_flex()
                    .size_full()
                    .rounded_lg()
                    .bg(p.sidebar)
                    .border_1()
                    .border_color(p.border)
                    .overflow_hidden()
                    .child(self.render_panel_header(p, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(match self.panel_tab {
                                SessionPanelTab::Appearance => {
                                    self.render_appearance_tab(p, cx).into_any_element()
                                }
                                SessionPanelTab::Info => {
                                    self.render_info_tab(view, p, cx).into_any_element()
                                }
                            }),
                    ),
            )
    }
}
