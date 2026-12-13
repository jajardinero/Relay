//! Terminal and connection preferences (`settings.toml` in the SSH config folder). Every field has
//! a default so older files keep loading after new settings are added, and fields that are gone
//! (such as the old `theme`) are ignored.

use serde::{Deserialize, Serialize};

use super::{load_toml, paths, save_toml};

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
        settings.migrate();
        settings
    }

    /// Brings settings saved by older versions up to date.
    fn migrate(&mut self) {
        // The built-in schemes were renamed from the standalone app's.
        let renamed = match self.color_scheme.as_str() {
            "russsh-dark" => "relay-dark",
            "russsh-light" => "relay-light",
            _ => return,
        };
        self.color_scheme = renamed.to_string();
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
        // `theme` is from older versions and is ignored.
        let settings: AppSettings = toml::from_str("font_size = 16.0\ntheme = \"light\"").unwrap();
        assert_eq!(settings.font_size, 16.0);
        assert_eq!(settings.scrollback, 10_000);
        assert!(settings.cursor_blink);
    }

    #[test]
    fn renamed_color_schemes_carry_over() {
        for (old, new) in [
            ("russsh-dark", "relay-dark"),
            ("russsh-light", "relay-light"),
            ("night-owl", "night-owl"),
        ] {
            let mut settings: AppSettings =
                toml::from_str(&format!("color_scheme = \"{old}\"")).unwrap();
            settings.migrate();
            assert_eq!(settings.color_scheme, new);
            assert_eq!(crate::terminal::colors::by_id(new).id, new);
        }
    }
}
