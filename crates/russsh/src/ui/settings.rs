//! The Settings screen. Changes apply immediately and are saved to `settings.toml`.

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::SearchableListItem;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::{prelude::*, *};

use super::RusSsh;
use super::theme::Palette;
use super::widgets::{page_title, section_label};
use crate::store::paths;
use crate::store::settings::{AppSettings, CursorPref, MAX_FONT_SIZE, MIN_FONT_SIZE, ThemePref};
use crate::terminal::colors::{SCHEMES, Scheme};
use crate::terminal::element::hsla;

#[derive(Clone, Debug, PartialEq)]
pub struct FontChoice {
    pub(super) value: String,
    pub(super) title: SharedString,
}

impl SearchableListItem for FontChoice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &String {
        &self.value
    }
}

fn looks_monospace(name: &str) -> bool {
    let lower = name.to_lowercase();
    [
        "mono",
        "code",
        "console",
        "courier",
        "terminal",
        "term",
        "fixed",
        "nerd font",
        "hack",
        "iosevka",
        "menlo",
        "consolas",
        "inconsolata",
    ]
    .iter()
    .any(|hint| lower.contains(hint))
}

pub(super) fn monospace_fonts(selected: &str, cx: &App) -> Vec<FontChoice> {
    let mut fonts: Vec<FontChoice> = cx
        .text_system()
        .all_font_names()
        .into_iter()
        .filter(|name| looks_monospace(name) || name == selected)
        .map(|name| FontChoice {
            title: name.clone().into(),
            value: name,
        })
        .collect();
    fonts.insert(
        0,
        FontChoice {
            value: String::new(),
            title: format!("Default ({})", cx.theme().mono_font_family).into(),
        },
    );
    fonts
}

pub struct SettingsForm {
    font: Entity<SelectState<Vec<FontChoice>>>,
    font_size: Entity<InputState>,
    scrollback: Entity<InputState>,
    keepalive: Entity<InputState>,
}

impl SettingsForm {
    pub fn new(settings: &AppSettings, window: &mut Window, cx: &mut Context<RusSsh>) -> Self {
        let fonts = monospace_fonts(&settings.font_family, cx);
        let selected = settings.font_family.clone();
        let number = |value: String, window: &mut Window, cx: &mut Context<RusSsh>| {
            cx.new(|cx| InputState::new(window, cx).default_value(value))
        };
        Self {
            font: cx.new(|cx| {
                let mut state = SelectState::new(fonts, None, window, cx).searchable(true);
                state.set_selected_value(&selected, window, cx);
                state
            }),
            font_size: number(format!("{}", settings.font_size), window, cx),
            scrollback: number(settings.scrollback.to_string(), window, cx),
            keepalive: number(settings.keepalive_secs.to_string(), window, cx),
        }
    }

    pub fn subscribe(&self, window: &mut Window, cx: &mut Context<RusSsh>) -> Vec<Subscription> {
        let numeric = |input: &Entity<InputState>,
                       apply: fn(&mut AppSettings, &str) -> bool,
                       window: &mut Window,
                       cx: &mut Context<RusSsh>| {
            cx.subscribe_in(
                input,
                window,
                move |this, input, event: &InputEvent, window, cx| {
                    if matches!(
                        event,
                        InputEvent::Change | InputEvent::PressEnter { .. } | InputEvent::Blur
                    ) {
                        let text = input.read(cx).value().trim().to_string();
                        if apply(&mut this.settings, &text) {
                            this.settings_changed(window, cx);
                        }
                    }
                },
            )
        };
        vec![
            cx.subscribe_in(
                &self.font,
                window,
                |this, _, event: &SelectEvent<Vec<FontChoice>>, window, cx| {
                    let SelectEvent::Confirm(value) = event;
                    this.settings.font_family = value.clone().unwrap_or_default();
                    this.settings_changed(window, cx);
                },
            ),
            numeric(
                &self.font_size,
                |settings, text| match text.parse::<f32>() {
                    Ok(size)
                        if (MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&size)
                            && size != settings.font_size =>
                    {
                        settings.font_size = size;
                        true
                    }
                    _ => false,
                },
                window,
                cx,
            ),
            numeric(
                &self.scrollback,
                |settings, text| match text.parse::<usize>() {
                    Ok(lines) if lines <= 200_000 && lines != settings.scrollback => {
                        settings.scrollback = lines;
                        true
                    }
                    _ => false,
                },
                window,
                cx,
            ),
            numeric(
                &self.keepalive,
                |settings, text| match text.parse::<u64>() {
                    Ok(secs) if secs <= 3600 && secs != settings.keepalive_secs => {
                        settings.keepalive_secs = secs;
                        true
                    }
                    _ => false,
                },
                window,
                cx,
            ),
        ]
    }

    pub fn sync_font_size(&self, size: f32, window: &mut Window, cx: &mut App) {
        self.font_size.update(cx, |input, cx| {
            input.set_value(format!("{size}"), window, cx)
        });
    }

    pub fn sync_font(&self, family: &str, window: &mut Window, cx: &mut App) {
        let value = family.to_string();
        self.font.update(cx, |select, cx| {
            select.set_selected_value(&value, window, cx)
        });
    }
}

fn row(title: &str, description: &str, control: impl IntoElement, p: &Palette) -> impl IntoElement {
    h_flex()
        .gap_6()
        .py_3()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .font_medium()
                        .text_color(p.text)
                        .child(title.to_string()),
                )
                .when(!description.is_empty(), |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(description.to_string()),
                    )
                }),
        )
        .child(control)
}

fn card(title: &str, p: &Palette) -> Div {
    v_flex()
        .gap_1()
        .px_5()
        .py_4()
        .rounded_lg()
        .bg(p.card)
        .border_1()
        .border_color(p.border)
        .child(section_label(title.to_string(), p))
}

fn scheme_swatch(
    scheme: &'static Scheme,
    selected: bool,
    p: &Palette,
    cx: &mut Context<RusSsh>,
) -> impl IntoElement + use<> {
    let fg = hsla(scheme.foreground);
    v_flex()
        .id(SharedString::from(scheme.id))
        .w(px(132.))
        .gap_1p5()
        .p_2()
        .rounded_lg()
        .border_2()
        .border_color(if selected { p.accent } else { p.border })
        .cursor_pointer()
        .hover(|el| el.border_color(p.accent.opacity(0.6)))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.settings.color_scheme = scheme.id.to_string();
            this.settings_changed(window, cx);
        }))
        .child(
            v_flex()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(hsla(scheme.background))
                .child(div().text_xs().text_color(fg).child("$ ls -la"))
                .child(
                    h_flex().gap_1().children(
                        scheme.ansi[1..7]
                            .iter()
                            .map(|c| div().size_2p5().rounded_sm().bg(hsla(*c))),
                    ),
                ),
        )
        .child(div().text_xs().text_center().child(scheme.name))
}

impl RusSsh {
    fn segmented<T: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        options: &[(T, &'static str)],
        current: T,
        apply: fn(&mut AppSettings, T),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .gap_1()
            .children(options.iter().map(|&(value, label)| {
                let button = Button::new(SharedString::from(format!("{id}-{label}")))
                    .small()
                    .label(label);
                let button = if current == value {
                    button.primary()
                } else {
                    button.outline()
                };
                button.on_click(cx.listener(move |this, _, window, cx| {
                    apply(&mut this.settings, value);
                    this.settings_changed(window, cx);
                }))
            }))
    }

    pub(super) fn render_settings(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.settings.clone();
        let form = &self.settings_form;

        // Embedded, the host app's theme applies, so the theme choice is its own.
        let appearance = (self.mode == super::Mode::Standalone).then(|| {
            card("Appearance", p).child(row(
                "Theme",
                "Follow the desktop with System.",
                self.segmented(
                    "theme",
                    &[
                        (ThemePref::Dark, "Dark"),
                        (ThemePref::Light, "Light"),
                        (ThemePref::System, "System"),
                    ],
                    s.theme,
                    |settings, value| settings.theme = value,
                    cx,
                ),
                p,
            ))
        });

        let terminal = card("Terminal", p)
            .child(row("Font", "Monospace fonts installed on this computer.", div().w(px(260.)).child(Select::new(&form.font)), p))
            .child(row(
                "Font size",
                "Ctrl+= and Ctrl+- also change it.",
                h_flex()
                    .gap_1()
                    .child(
                        Button::new("font-smaller")
                            .outline()
                            .small()
                            .icon(IconName::Minus)
                            .on_click(cx.listener(|this, _, window, cx| this.zoom(Some(-1.0), window, cx))),
                    )
                    .child(div().w(px(64.)).child(Input::new(&form.font_size)))
                    .child(
                        Button::new("font-larger")
                            .outline()
                            .small()
                            .icon(IconName::Plus)
                            .on_click(cx.listener(|this, _, window, cx| this.zoom(Some(1.0), window, cx))),
                    ),
                p,
            ))
            .child(
                v_flex()
                    .gap_3()
                    .py_3()
                    .child(div().font_medium().child("Color scheme"))
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .children({
                                let mut swatches = Vec::new();
                                for scheme in SCHEMES.iter() {
                                    swatches.push(scheme_swatch(scheme, scheme.id == s.color_scheme, p, cx));
                                }
                                swatches
                            }),
                    ),
            )
            .child(row(
                "Cursor",
                "Programs can still change the cursor shape.",
                self.segmented(
                    "cursor",
                    &[(CursorPref::Block, "Block"), (CursorPref::Bar, "Bar"), (CursorPref::Underline, "Underline")],
                    s.cursor,
                    |settings, value| settings.cursor = value,
                    cx,
                ),
                p,
            ))
            .child(row(
                "Blinking cursor",
                "",
                Switch::new("cursor-blink")
                    .checked(s.cursor_blink)
                    .on_click(cx.listener(|this, checked: &bool, window, cx| {
                        this.settings.cursor_blink = *checked;
                        this.settings_changed(window, cx);
                    })),
                p,
            ))
            .child(row(
                "Copy on select",
                "Selected text always goes to the primary selection; this also copies it to the clipboard.",
                Switch::new("copy-on-select")
                    .checked(s.copy_on_select)
                    .on_click(cx.listener(|this, checked: &bool, window, cx| {
                        this.settings.copy_on_select = *checked;
                        this.settings_changed(window, cx);
                    })),
                p,
            ))
            .child(row(
                "Scrollback",
                "Lines kept per session. Applies to new sessions.",
                div().w(px(110.)).child(Input::new(&form.scrollback)),
                p,
            ));

        let connection = card("Connection", p).child(row(
            "Keepalive interval",
            "Seconds between keepalives when the server is idle; 0 turns them off.",
            div().w(px(110.)).child(Input::new(&form.keepalive)),
            p,
        ));

        let mono = cx.theme().mono_font_family.clone();
        let path_line = |label: &str, path: String| {
            h_flex()
                .gap_2()
                .text_xs()
                .child(
                    div()
                        .w(px(110.))
                        .text_color(p.muted)
                        .child(label.to_string()),
                )
                .child(div().font_family(mono.clone()).child(path))
        };
        let about = card("About", p)
            .child(
                h_flex()
                    .gap_2()
                    .py_2()
                    .child(Icon::new(IconName::SquareTerminal).size_4().text_color(p.accent))
                    .child(div().font_medium().child(format!("{} {}", crate::APP_NAME, env!("CARGO_PKG_VERSION")))),
            )
            .child(path_line("Hosts & keys", paths::config_dir().display().to_string()))
            .child(path_line("Private keys", paths::keys_dir().display().to_string()))
            .child(path_line("Known hosts", paths::data_dir().join("known_hosts.toml").display().to_string()))
            .child(path_line("Logs", paths::log_dir().display().to_string()))
            .child(
                div()
                    .pt_2()
                    .text_xs()
                    .text_color(p.muted)
                    .child("Passwords and key passphrases are stored in the system keyring, never in these files."),
            );

        v_flex()
            .size_full()
            .child(div().px_6().pt_5().pb_4().child(page_title("Settings", p)))
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_6()
                    .pb_6()
                    .child(
                        v_flex()
                            .max_w(px(820.))
                            .gap_4()
                            .children(appearance)
                            .child(terminal)
                            .child(connection)
                            .child(about),
                    ),
            )
    }
}
