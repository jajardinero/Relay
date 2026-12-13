//! The Known Hosts screen: host keys the user has accepted.

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::{prelude::*, *};

use super::RusSsh;
use super::theme::Palette;
use super::widgets::{empty_state, page_title, tile};

impl RusSsh {
    pub(super) fn render_known_hosts(
        &self,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let query = self.known_search.read(cx).value().trim().to_lowercase();
        let mono = cx.theme().mono_font_family.clone();
        let mut entries: Vec<_> = self
            .known
            .entries()
            .iter()
            .filter(|e| {
                query.is_empty()
                    || e.host.to_lowercase().contains(&query)
                    || e.fingerprint.to_lowercase().contains(&query)
                    || e.key_type.contains(&query)
            })
            .cloned()
            .collect();
        entries.sort_by(|a, b| a.host.cmp(&b.host).then(a.port.cmp(&b.port)));
        let total = self.known.entries().len();

        let body = if total == 0 {
            empty_state(
                IconName::ShieldCheck,
                "No known hosts yet",
                "When you connect to a server for the first time and choose \"Add and continue\", its host key is remembered here. Keys in ~/.ssh/known_hosts are trusted too.",
                div(),
                p,
            )
            .into_any_element()
        } else if entries.is_empty() {
            div()
                .py_6()
                .text_color(p.muted)
                .child("No known hosts match your search.")
                .into_any_element()
        } else {
            v_flex()
                .rounded_lg()
                .border_1()
                .border_color(p.border)
                .overflow_hidden()
                .children(entries.into_iter().enumerate().map(|(index, entry)| {
                    let (host, port, fingerprint) =
                        (entry.host.clone(), entry.port, entry.fingerprint.clone());
                    h_flex()
                        .gap_3()
                        .px_4()
                        .py_3()
                        .bg(p.card)
                        .when(index > 0, |el| el.border_t_1().border_color(p.border))
                        .child(tile(IconName::ShieldCheck, p.accent_soft, 32.))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().font_semibold().truncate().child(entry.endpoint()))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .text_xs()
                                        .text_color(p.muted)
                                        .child(entry.key_type.clone())
                                        .child("·")
                                        .child(
                                            div()
                                                .font_family(mono.clone())
                                                .truncate()
                                                .child(entry.fingerprint.clone()),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.muted)
                                .child(entry.added.format("%Y-%m-%d").to_string()),
                        )
                        .child(
                            Button::new(SharedString::from(format!("forget-{index}")))
                                .ghost()
                                .small()
                                .icon(IconName::Trash)
                                .tooltip("Forget this key")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Err(error) = this.known.remove(&host, port, &fingerprint)
                                    {
                                        this.toast_error(
                                            format!("Couldn't remove the key: {error}"),
                                            window,
                                            cx,
                                        );
                                    }
                                    cx.notify();
                                })),
                        )
                }))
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
                    .child(page_title("Known Hosts", p))
                    .child(
                        div()
                            .text_sm()
                            .text_color(p.muted)
                            .child(format!("{total} trusted")),
                    )
                    .child(div().flex_1())
                    .child(
                        div().w(px(280.)).child(
                            Input::new(&self.known_search)
                                .prefix(Icon::new(IconName::Search).size_4().text_color(p.muted))
                                .cleanable(true),
                        ),
                    ),
            )
            .child(
                div()
                    .id("known-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .pb_6()
                    .child(body),
            )
    }
}
