//! Small building blocks shared by the screens.

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::{prelude::*, *};

use super::theme::Palette;

/// A rounded colored square with a white icon, like the host and key tiles in the vault.
pub fn tile(icon: IconName, color: Hsla, size: f32) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .size(px(size))
        .rounded(px(size * 0.28))
        .bg(color)
        .flex()
        .items_center()
        .justify_center()
        .child(
            Icon::new(icon)
                .size(px(size * 0.5))
                .text_color(rgb(0xffffff)),
        )
}

pub fn section_label(text: impl Into<SharedString>, p: &Palette) -> impl IntoElement {
    div()
        .text_xs()
        .font_semibold()
        .text_color(p.muted)
        .child(text.into().to_uppercase())
}

pub fn page_title(title: impl Into<SharedString>, p: &Palette) -> impl IntoElement {
    div()
        .text_xl()
        .font_semibold()
        .text_color(p.text)
        .child(title.into())
}

/// A labelled form row.
pub fn field(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    p: &Palette,
) -> impl IntoElement {
    v_flex()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_medium()
                .text_color(p.muted)
                .child(label.into()),
        )
        .child(control)
}

/// A titled group of fields in the editor sheets.
pub fn form_section(title: impl Into<SharedString>, p: &Palette) -> Div {
    v_flex()
        .gap_3()
        .p_4()
        .rounded_lg()
        .bg(p.card)
        .border_1()
        .border_color(p.border)
        .child(section_label(title, p))
}

pub fn empty_state(
    icon: IconName,
    title: &str,
    body: &str,
    action: impl IntoElement,
    p: &Palette,
) -> impl IntoElement {
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap_3()
        .py_16()
        .child(tile(icon, p.accent_soft, 56.))
        .child(
            div()
                .text_lg()
                .font_semibold()
                .text_color(p.text)
                .child(title.to_string()),
        )
        .child(
            div()
                .max_w(px(380.))
                .text_sm()
                .text_center()
                .text_color(p.muted)
                .child(body.to_string()),
        )
        .child(action)
}

pub fn chip(text: impl Into<SharedString>, p: &Palette) -> impl IntoElement {
    div()
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .bg(p.accent_soft)
        .text_color(p.accent)
        .text_xs()
        .child(text.into())
}

pub fn inline_error(message: impl Into<SharedString>, p: &Palette) -> impl IntoElement {
    h_flex()
        .gap_2()
        .px_3()
        .py_2()
        .rounded_md()
        .bg(p.danger.opacity(0.12))
        .text_color(p.danger)
        .text_sm()
        .child(Icon::new(IconName::CircleAlert).size_4())
        .child(message.into())
}
