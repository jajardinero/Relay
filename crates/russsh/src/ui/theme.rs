//! RusSSH's palette: a deep navy dark theme (and a light variant) layered on GPUI Kit's theme.

use std::sync::OnceLock;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Global, Hsla, Rgba, SharedString, Window, WindowAppearance, rgb};

use crate::store::settings::ThemePref;

#[derive(Clone, Copy)]
pub struct Palette {
    pub window: Hsla,
    pub sidebar: Hsla,
    pub content: Hsla,
    pub card: Hsla,
    pub card_hover: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub danger: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

const DARK: fn() -> Palette = || Palette {
    window: c(0x10131c),
    sidebar: c(0x151925),
    content: c(0x1b2030),
    card: c(0x232a3b),
    card_hover: c(0x2b3347),
    border: c(0x2c3345),
    text: c(0xe6e9f2),
    muted: c(0x8a93a8),
    accent: c(0x5b8cff),
    accent_soft: c(0x5b8cff).opacity(0.16),
    danger: c(0xf2667a),
    success: c(0x4cc38a),
    warning: c(0xf2b24c),
};

const LIGHT: fn() -> Palette = || Palette {
    window: c(0xe8ecf3),
    sidebar: c(0xf3f5f9),
    content: c(0xfbfcfe),
    card: c(0xffffff),
    card_hover: c(0xeef2f8),
    border: c(0xdce1ea),
    text: c(0x1c2333),
    muted: c(0x667089),
    accent: c(0x3b6cf0),
    accent_soft: c(0x3b6cf0).opacity(0.12),
    danger: c(0xd1364b),
    success: c(0x1f9d61),
    warning: c(0xc27c0e),
};

/// An embedding app's colors, used in place of RusSSH's own.
struct EmbeddedPalettes {
    dark: Palette,
    light: Palette,
}

impl Global for EmbeddedPalettes {}

/// Draws RusSSH in an embedding app's colors: `dark` while GPUI Kit's theme is dark, `light`
/// otherwise. The app keeps the GPUI Kit theme itself.
pub fn set_palettes(dark: Palette, light: Palette, cx: &mut App) {
    cx.set_global(EmbeddedPalettes { dark, light });
}

pub fn palette(cx: &App) -> Palette {
    let dark = Theme::global(cx).mode == ThemeMode::Dark;
    match cx.try_global::<EmbeddedPalettes>() {
        Some(embedded) if dark => embedded.dark,
        Some(embedded) => embedded.light,
        None if dark => DARK(),
        None => LIGHT(),
    }
}

pub fn mode_for(pref: ThemePref, window: &Window) -> ThemeMode {
    match pref {
        ThemePref::Dark => ThemeMode::Dark,
        ThemePref::Light => ThemeMode::Light,
        ThemePref::System => match window.appearance() {
            WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
            _ => ThemeMode::Dark,
        },
    }
}

static MONO_FONT: OnceLock<SharedString> = OnceLock::new();

/// The monospace font for terminals and fingerprints: the desktop's `monospace` font
/// (fontconfig) when it's installed, otherwise a common terminal font, otherwise GPUI Kit's pick.
pub fn mono_font(cx: &App) -> SharedString {
    MONO_FONT
        .get_or_init(|| {
            let installed = cx.text_system().all_font_names();
            let desktop = std::process::Command::new("fc-match")
                .args(["-f", "%{family[0]}", "monospace"])
                .output()
                .ok()
                .filter(|out| out.status.success())
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string());
            const FALLBACKS: [&str; 8] = [
                "JetBrains Mono",
                "Cascadia Mono",
                "Fira Code",
                "Hack",
                "Source Code Pro",
                "Ubuntu Mono",
                "DejaVu Sans Mono",
                "Liberation Mono",
            ];
            desktop
                .into_iter()
                .chain(FALLBACKS.iter().map(|f| f.to_string()))
                .find(|family| installed.contains(family))
                .map(SharedString::from)
                .unwrap_or_else(|| Theme::global(cx).mono_font_family.clone())
        })
        .clone()
}

pub fn apply(pref: ThemePref, window: &mut Window, cx: &mut App) {
    let mode = mode_for(pref, window);
    Theme::change(mode, Some(window), cx);
    let p = palette(cx);
    let mono = mono_font(cx);
    Theme::update(cx, |theme| {
        theme.mono_font_family = mono;
        let colors = &mut theme.colors;
        colors.background = p.content;
        colors.foreground = p.text;
        colors.border = p.border;
        colors.input = p.border;
        colors.ring = p.accent;
        colors.caret = p.accent;
        colors.muted = p.card;
        colors.muted_foreground = p.muted;
        colors.accent = p.card_hover;
        colors.accent_foreground = p.text;
        colors.popover = p.card;
        colors.popover_foreground = p.text;
        colors.primary = p.accent;
        colors.primary_hover = p.accent.opacity(0.88);
        colors.primary_active = p.accent.opacity(0.76);
        colors.primary_foreground = c(0xffffff);
        colors.button_primary = p.accent;
        colors.button_primary_hover = p.accent.opacity(0.88);
        colors.button_primary_active = p.accent.opacity(0.76);
        colors.button_primary_foreground = c(0xffffff);
        colors.danger = p.danger;
        colors.success = p.success;
        colors.warning = p.warning;
        colors.sidebar = p.sidebar;
        colors.sidebar_foreground = p.text;
        colors.sidebar_border = p.border;
        colors.sidebar_accent = p.card_hover;
        colors.sidebar_accent_foreground = p.text;
        colors.sidebar_primary = p.accent;
        colors.sidebar_primary_foreground = c(0xffffff);
        colors.title_bar = p.window;
        colors.title_bar_border = p.window;
        colors.tab_bar = p.window;
        colors.tab = p.window;
        colors.tab_foreground = p.muted;
        colors.tab_active = p.content;
        colors.tab_active_foreground = p.text;
        colors.list_hover = p.card_hover;
        colors.list_active = p.accent_soft;
        colors.list_active_border = p.accent;
        colors.selection = p.accent.opacity(0.35);
        colors.overlay = Rgba {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.45,
        }
        .into();
        colors.window_border = p.border;
    });
}

/// Tile colors for host cards, picked from the host id so a host keeps its color.
pub const TILE_COLORS: [u32; 8] = [
    0xf28c4b, 0x5b8cff, 0x4cc38a, 0xc792ea, 0xf2667a, 0x3fbfcf, 0xe2b33c, 0x8f7bf0,
];

pub fn tile_color(seed: &uuid::Uuid) -> Hsla {
    let index = seed
        .as_bytes()
        .iter()
        .fold(0usize, |acc, b| acc.wrapping_add(*b as usize));
    c(TILE_COLORS[index % TILE_COLORS.len()])
}
