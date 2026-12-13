//! User preferences (`~/.config/russsh/settings.toml`). Every field has a default so older
//! files keep loading after new settings are added.

use serde::{Deserialize, Serialize};

use super::{load_toml, paths, save_toml};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemePref {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CursorPref {
    #[default]
    Block,
    Bar,
    Underline,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemePref,
    /// Empty means the platform's default monospace font.
    pub font_family: String,
    pub font_size: f32,
    pub color_scheme: String,
    pub cursor: CursorPref,
    pub cursor_blink: bool,
    pub scrollback: usize,
    pub copy_on_select: bool,
    /// Seconds between SSH keepalives; 0 disables them.
    pub keepalive_secs: u64,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemePref::Dark,
            font_family: String::new(),
            font_size: 14.0,
            color_scheme: crate::terminal::colors::DEFAULT_SCHEME.to_string(),
            cursor: CursorPref::Block,
            cursor_blink: true,
            scrollback: 10_000,
            copy_on_select: false,
            keepalive_secs: 30,
        }
    }
}

pub const MIN_FONT_SIZE: f32 = 8.0;
pub const MAX_FONT_SIZE: f32 = 36.0;

impl AppSettings {
    pub fn load() -> Self {
        let mut settings: Self = load_toml(&paths::config_dir().join("settings.toml"));
        settings.font_size = settings.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        settings.scrollback = settings.scrollback.min(200_000);
        settings
    }

    pub fn save(&self) -> anyhow::Result<()> {
        save_toml(&paths::config_dir().join("settings.toml"), self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_files_fill_in_defaults() {
        let settings: AppSettings = toml::from_str("font_size = 16.0\ntheme = \"light\"").unwrap();
        assert_eq!(settings.font_size, 16.0);
        assert_eq!(settings.theme, ThemePref::Light);
        assert_eq!(settings.scrollback, 10_000);
        assert!(settings.cursor_blink);
    }
}
