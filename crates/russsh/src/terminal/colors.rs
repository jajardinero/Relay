//! Terminal color schemes and resolution of the colors alacritty_terminal stores in cells.

use std::sync::atomic::{AtomicUsize, Ordering};

use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

pub const DEFAULT_SCHEME: &str = "russsh-dark";

#[derive(Debug)]
pub struct Scheme {
    pub id: &'static str,
    pub name: &'static str,
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub selection: Rgb,
    pub ansi: [Rgb; 16],
}

const fn rgb(hex: u32) -> Rgb {
    Rgb {
        r: (hex >> 16) as u8,
        g: (hex >> 8) as u8,
        b: hex as u8,
    }
}

const fn ansi(colors: [u32; 16]) -> [Rgb; 16] {
    let mut out = [rgb(0); 16];
    let mut i = 0;
    while i < 16 {
        out[i] = rgb(colors[i]);
        i += 1;
    }
    out
}

pub static SCHEMES: [Scheme; 17] = [
    Scheme {
        id: "russsh-dark",
        name: "RusSSH Dark",
        foreground: rgb(0xd5dae6),
        background: rgb(0x12151f),
        cursor: rgb(0x5b8cff),
        selection: rgb(0x2e3a59),
        ansi: ansi([
            0x1d2230, 0xf2667a, 0x7ed491, 0xf2c46d, 0x6aa0ff, 0xc792ea, 0x5fd3e0, 0xc7cdd9,
            0x4b5368, 0xff8a9b, 0x9fe6ad, 0xffd88f, 0x8db8ff, 0xdab0f5, 0x86e4ee, 0xf4f6fb,
        ]),
    },
    Scheme {
        id: "russsh-light",
        name: "RusSSH Light",
        foreground: rgb(0x24292f),
        background: rgb(0xfafbfc),
        cursor: rgb(0x3b6cf0),
        selection: rgb(0xcfe0ff),
        ansi: ansi([
            0x24292f, 0xcf222e, 0x116329, 0x7d4e00, 0x0550ae, 0x8250df, 0x1b7c83, 0x6e7781,
            0x57606a, 0xa40e26, 0x1a7f37, 0x633c01, 0x218bff, 0xa475f9, 0x3192aa, 0x8c959f,
        ]),
    },
    Scheme {
        id: "flexoki-dark",
        name: "Flexoki Dark",
        foreground: rgb(0xcecdc3),
        background: rgb(0x100f0f),
        cursor: rgb(0xcecdc3),
        selection: rgb(0x282726),
        ansi: ansi([
            0x1c1b1a, 0xd14d41, 0x879a39, 0xd0a215, 0x4385be, 0x8b7ec8, 0x3aa99f, 0xcecdc3,
            0x575653, 0xaf3029, 0x66800b, 0xad8301, 0x205ea6, 0x5e409d, 0x24837b, 0xfffcf0,
        ]),
    },
    Scheme {
        id: "flexoki-light",
        name: "Flexoki Light",
        foreground: rgb(0x100f0f),
        background: rgb(0xfffcf0),
        cursor: rgb(0x100f0f),
        selection: rgb(0xe6e4d9),
        ansi: ansi([
            0x100f0f, 0xaf3029, 0x66800b, 0xad8301, 0x205ea6, 0x5e409d, 0x24837b, 0x6f6e69,
            0x575653, 0xd14d41, 0x879a39, 0xd0a215, 0x4385be, 0x8b7ec8, 0x3aa99f, 0xcecdc3,
        ]),
    },
    Scheme {
        id: "kanagawa-wave",
        name: "Kanagawa Wave",
        foreground: rgb(0xdcd7ba),
        background: rgb(0x1f1f28),
        cursor: rgb(0xc8c093),
        selection: rgb(0x2d4f67),
        ansi: ansi([
            0x16161d, 0xc34043, 0x76946a, 0xc0a36e, 0x7e9cd8, 0x957fb8, 0x6a9589, 0xc8c093,
            0x727169, 0xe82424, 0x98bb6c, 0xe6c384, 0x7fb4ca, 0x938aa9, 0x7aa89f, 0xdcd7ba,
        ]),
    },
    Scheme {
        id: "kanagawa-dragon",
        name: "Kanagawa Dragon",
        foreground: rgb(0xc5c9c5),
        background: rgb(0x181616),
        cursor: rgb(0xc8c093),
        selection: rgb(0x2d4f67),
        ansi: ansi([
            0x0d0c0c, 0xc4746e, 0x8a9a7b, 0xc4b28a, 0x8ba4b0, 0xa292a3, 0x8ea4a2, 0xc8c093,
            0xa6a69c, 0xe46876, 0x87a987, 0xe6c384, 0x7fb4ca, 0x938aa9, 0x7aa89f, 0xc5c9c5,
        ]),
    },
    Scheme {
        id: "kanagawa-lotus",
        name: "Kanagawa Lotus",
        foreground: rgb(0x545464),
        background: rgb(0xf2ecbc),
        cursor: rgb(0x43436c),
        selection: rgb(0xc9cbd1),
        ansi: ansi([
            0x1f1f28, 0xc84053, 0x6f894e, 0x77713f, 0x4d699b, 0xb35b79, 0x597b75, 0x545464,
            0x8a8980, 0xd7474b, 0x6e915f, 0x836f4a, 0x6693bf, 0x624c83, 0x5e857a, 0x43436c,
        ]),
    },
    Scheme {
        id: "hacker-blue",
        name: "Hacker Blue",
        foreground: rgb(0x7dd3fc),
        background: rgb(0x07101c),
        cursor: rgb(0x38bdf8),
        selection: rgb(0x143352),
        ansi: ansi([
            0x0d1b2a, 0x38bdf8, 0x22d3ee, 0x60a5fa, 0x2563eb, 0x818cf8, 0x06b6d4, 0xbae6fd,
            0x335275, 0x7dd3fc, 0x67e8f9, 0x93c5fd, 0x3b82f6, 0xa5b4fc, 0x22d3ee, 0xe0f2fe,
        ]),
    },
    Scheme {
        id: "hacker-green",
        name: "Hacker Green",
        foreground: rgb(0x4ade80),
        background: rgb(0x07120b),
        cursor: rgb(0x22c55e),
        selection: rgb(0x143822),
        ansi: ansi([
            0x0c1f13, 0x22c55e, 0x4ade80, 0x86efac, 0x16a34a, 0x34d399, 0x10b981, 0xbbf7d0,
            0x2d5e3e, 0x4ade80, 0x86efac, 0xd9f99d, 0x22c55e, 0x6ee7b7, 0x34d399, 0xecfdf5,
        ]),
    },
    Scheme {
        id: "hacker-red",
        name: "Hacker Red",
        foreground: rgb(0xfda4af),
        background: rgb(0x14080a),
        cursor: rgb(0xf43f5e),
        selection: rgb(0x471520),
        ansi: ansi([
            0x240d11, 0xf43f5e, 0xfb7185, 0xfda4af, 0xe11d48, 0xf472b6, 0xfb923c, 0xffe4e6,
            0x6b2834, 0xfb7185, 0xfda4af, 0xfecdd3, 0xf43f5e, 0xf9a8d4, 0xfdba74, 0xfff1f2,
        ]),
    },
    Scheme {
        id: "everforest-dark",
        name: "Everforest Dark",
        foreground: rgb(0xd3c6aa),
        background: rgb(0x2d353b),
        cursor: rgb(0xd3c6aa),
        selection: rgb(0x475258),
        ansi: ansi([
            0x343f44, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xd3c6aa,
            0x859289, 0xe67e80, 0xa7c080, 0xdbbc7f, 0x7fbbb3, 0xd699b6, 0x83c092, 0xfffbef,
        ]),
    },
    Scheme {
        id: "everforest-light",
        name: "Everforest Light",
        foreground: rgb(0x5c6a72),
        background: rgb(0xfdf6e3),
        cursor: rgb(0x5c6a72),
        selection: rgb(0xe6e2cc),
        ansi: ansi([
            0x5c6a72, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0xdfddc8,
            0x939f91, 0xf85552, 0x8da101, 0xdfa000, 0x3a94c5, 0xdf69ba, 0x35a77c, 0x5c6a72,
        ]),
    },
    Scheme {
        id: "night-owl",
        name: "Night Owl",
        foreground: rgb(0xd6deeb),
        background: rgb(0x011627),
        cursor: rgb(0x80a4c2),
        selection: rgb(0x1d3b53),
        ansi: ansi([
            0x011627, 0xef5350, 0x22da6e, 0xaddb67, 0x82aaff, 0xc792ea, 0x21c7a8, 0xffffff,
            0x575656, 0xef5350, 0x22da6e, 0xffeb95, 0x82aaff, 0xc792ea, 0x7fdbca, 0xffffff,
        ]),
    },
    Scheme {
        id: "light-owl",
        name: "Light Owl",
        foreground: rgb(0x403f53),
        background: rgb(0xfbfbfb),
        cursor: rgb(0x90a7b2),
        selection: rgb(0xe0e0e0),
        ansi: ansi([
            0x403f53, 0xde3d3b, 0x08916a, 0xe0af02, 0x288ed7, 0xd6438a, 0x2aa298, 0x989fb1,
            0x403f53, 0xde3d3b, 0x08916a, 0xdaaa01, 0x288ed7, 0xd6438a, 0x2aa298, 0x989fb1,
        ]),
    },
    Scheme {
        id: "solarized-dark",
        name: "Solarized Dark",
        foreground: rgb(0x839496),
        background: rgb(0x002b36),
        cursor: rgb(0x93a1a1),
        selection: rgb(0x073642),
        ansi: ansi([
            0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5,
            0x002b36, 0xcb4b16, 0x586e75, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3,
        ]),
    },
    Scheme {
        id: "dracula",
        name: "Dracula",
        foreground: rgb(0xf8f8f2),
        background: rgb(0x282a36),
        cursor: rgb(0xf8f8f2),
        selection: rgb(0x44475a),
        ansi: ansi([
            0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2,
            0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff, 0xffffff,
        ]),
    },
    Scheme {
        id: "nord",
        name: "Nord",
        foreground: rgb(0xd8dee9),
        background: rgb(0x2e3440),
        cursor: rgb(0xd8dee9),
        selection: rgb(0x434c5e),
        ansi: ansi([
            0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0,
            0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb, 0xeceff4,
        ]),
    },
];

impl Scheme {
    pub fn is_light(&self) -> bool {
        let Rgb { r, g, b } = self.background;
        (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) > 140.0
    }
}

static ACTIVE: AtomicUsize = AtomicUsize::new(0);

/// The scheme all terminals draw with. SSH sessions read it to answer OSC color queries.
pub fn active() -> &'static Scheme {
    &SCHEMES[ACTIVE.load(Ordering::Relaxed).min(SCHEMES.len() - 1)]
}

pub fn set_active(id: &str) {
    let index = SCHEMES.iter().position(|s| s.id == id).unwrap_or(0);
    ACTIVE.store(index, Ordering::Relaxed);
}

pub fn by_id(id: &str) -> &'static Scheme {
    SCHEMES.iter().find(|s| s.id == id).unwrap_or(&SCHEMES[0])
}

fn dim(color: Rgb) -> Rgb {
    let scale = |c: u8| (c as f32 * 0.66) as u8;
    Rgb {
        r: scale(color.r),
        g: scale(color.g),
        b: scale(color.b),
    }
}

/// Colors 16–255 of the xterm palette: a 6×6×6 cube followed by a 24-step gray ramp.
fn xterm_256(index: u8) -> Rgb {
    if index >= 232 {
        let level = 8 + (index - 232) * 10;
        return Rgb {
            r: level,
            g: level,
            b: level,
        };
    }
    let index = index - 16;
    let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
    Rgb {
        r: level(index / 36),
        g: level((index / 6) % 6),
        b: level(index % 6),
    }
}

pub fn named(color: NamedColor, colors: &Colors, scheme: &Scheme) -> Rgb {
    if let Some(color) = colors[color] {
        return color;
    }
    let index = color as usize;
    match color {
        NamedColor::Foreground | NamedColor::BrightForeground => scheme.foreground,
        NamedColor::Background => scheme.background,
        NamedColor::Cursor => scheme.cursor,
        NamedColor::DimForeground => dim(scheme.foreground),
        _ if index < 16 => scheme.ansi[index],
        // DimBlack..DimWhite follow Cursor in the enum.
        _ => dim(scheme.ansi[(index - NamedColor::DimBlack as usize).min(7)]),
    }
}

pub fn indexed(index: u8, colors: &Colors, scheme: &Scheme) -> Rgb {
    if let Some(color) = colors[index as usize] {
        return color;
    }
    if index < 16 {
        scheme.ansi[index as usize]
    } else {
        xterm_256(index)
    }
}

pub fn resolve(color: Color, colors: &Colors, scheme: &Scheme) -> Rgb {
    match color {
        Color::Named(name) => named(name, colors, scheme),
        Color::Spec(rgb) => rgb,
        Color::Indexed(index) => indexed(index, colors, scheme),
    }
}

/// Foreground and background for a cell after DIM, INVERSE and HIDDEN. The flag says whether
/// the background is the terminal's default (so it doesn't need painting).
pub fn cell_colors(cell: &Cell, colors: &Colors, scheme: &Scheme) -> (Rgb, Rgb, bool) {
    let flags = cell.flags;
    let mut fg = match cell.fg {
        Color::Named(name) if flags.contains(Flags::DIM) => named(name.to_dim(), colors, scheme),
        other if flags.contains(Flags::DIM) => dim(resolve(other, colors, scheme)),
        other => resolve(other, colors, scheme),
    };
    let mut bg = resolve(cell.bg, colors, scheme);
    let mut default_bg = cell.bg == Color::Named(NamedColor::Background);

    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
        default_bg = false;
    }
    if flags.contains(Flags::HIDDEN) {
        fg = bg;
    }
    (fg, bg, default_bg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_the_xterm_palette() {
        assert_eq!(xterm_256(16), Rgb { r: 0, g: 0, b: 0 });
        assert_eq!(xterm_256(196), Rgb { r: 255, g: 0, b: 0 });
        assert_eq!(
            xterm_256(231),
            Rgb {
                r: 255,
                g: 255,
                b: 255
            }
        );
        assert_eq!(xterm_256(232), Rgb { r: 8, g: 8, b: 8 });
        assert_eq!(
            xterm_256(255),
            Rgb {
                r: 238,
                g: 238,
                b: 238
            }
        );
    }

    #[test]
    fn osc_overrides_win_over_the_scheme() {
        let scheme = &SCHEMES[0];
        let mut colors = Colors::default();
        assert_eq!(indexed(1, &colors, scheme), scheme.ansi[1]);
        colors[1] = Some(rgb(0x123456));
        assert_eq!(indexed(1, &colors, scheme), rgb(0x123456));
        assert_eq!(
            named(NamedColor::Background, &colors, scheme),
            scheme.background
        );
    }

    #[test]
    fn inverse_and_hidden_cells() {
        let scheme = &SCHEMES[0];
        let colors = Colors::default();
        let mut cell = Cell::default();
        let (_, _, default_bg) = cell_colors(&cell, &colors, scheme);
        assert!(default_bg);

        cell.flags = Flags::INVERSE;
        let (fg, bg, default_bg) = cell_colors(&cell, &colors, scheme);
        assert_eq!(
            (fg, bg, default_bg),
            (scheme.background, scheme.foreground, false)
        );

        cell.flags = Flags::HIDDEN;
        let (fg, bg, _) = cell_colors(&cell, &colors, scheme);
        assert_eq!(fg, bg);
    }

    #[test]
    fn dim_named_colors() {
        let scheme = &SCHEMES[0];
        let colors = Colors::default();
        assert_eq!(
            named(NamedColor::DimRed, &colors, scheme),
            dim(scheme.ansi[1])
        );
        assert_eq!(
            named(NamedColor::DimWhite, &colors, scheme),
            dim(scheme.ansi[7])
        );
    }

    #[test]
    fn schemes_have_unique_ids_and_lightness() {
        let mut ids = std::collections::HashSet::new();
        for scheme in &SCHEMES {
            assert!(ids.insert(scheme.id), "duplicate scheme id {}", scheme.id);
        }
        assert!(
            !SCHEMES
                .iter()
                .find(|s| s.id == "night-owl")
                .unwrap()
                .is_light()
        );
        assert!(
            SCHEMES
                .iter()
                .find(|s| s.id == "light-owl")
                .unwrap()
                .is_light()
        );
        assert!(
            SCHEMES
                .iter()
                .find(|s| s.id == "flexoki-light")
                .unwrap()
                .is_light()
        );
        assert!(
            !SCHEMES
                .iter()
                .find(|s| s.id == "kanagawa-dragon")
                .unwrap()
                .is_light()
        );
    }
}
