//! The SSH section's palette. Relay supplies its own colors with [`set_palettes`]; the deep navy
//! dark and light palettes here are the fallback (and what the tests draw with).

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Global, Hsla, rgb};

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

/// Relay's colors, used in place of the fallback palettes.
struct EmbeddedPalettes {
    dark: Palette,
    light: Palette,
}

impl Global for EmbeddedPalettes {}

/// Draws the SSH section in Relay's colors: `dark` while GPUI Kit's theme is dark, `light`
/// otherwise. Relay keeps the GPUI Kit theme itself.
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
