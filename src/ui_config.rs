use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

fn default_theme_preset() -> String {
    "omp-dark".to_string()
}

fn default_accent() -> String {
    "auto".to_string()
}

fn default_symbols() -> String {
    "unicode".to_string()
}

fn default_view_mode() -> String {
    "dashboard".to_string()
}

fn default_reset_format() -> String {
    "countdown".to_string()
}

fn default_daemon_record() -> String {
    "auto".to_string()
}

fn default_true() -> bool {
    true
}

fn default_graph_hours() -> u64 {
    24
}

fn default_auto_refresh() -> u64 {
    60
}

fn default_daemon_interval() -> u64 {
    300
}

/// Persistent UI, Theme, Display, and Daemon Graph configuration (`ui_settings.toml`),
/// driven by the `omp`-modeled interactive `Preferences` overlay (`[s]` / `[,]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiSettings {
    #[serde(default = "default_theme_preset")]
    pub theme_preset: String,
    #[serde(default = "default_accent")]
    pub accent_color: String,
    #[serde(default = "default_symbols")]
    pub symbol_preset: String,
    #[serde(default)]
    pub color_blind_mode: bool,
    #[serde(default = "default_view_mode")]
    pub default_view: String,
    #[serde(default = "default_true")]
    pub compact_numbers: bool,
    #[serde(default = "default_reset_format")]
    pub reset_format: String,
    #[serde(default = "default_true")]
    pub collapse_untouched: bool,
    #[serde(default = "default_graph_hours")]
    pub graph_window_hours: u64,
    #[serde(default = "default_auto_refresh")]
    pub auto_refresh_secs: u64,
    #[serde(default = "default_daemon_record")]
    pub daemon_record: String,
    #[serde(default = "default_daemon_interval")]
    pub daemon_interval_secs: u64,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            theme_preset: default_theme_preset(),
            accent_color: default_accent(),
            symbol_preset: default_symbols(),
            color_blind_mode: false,
            default_view: default_view_mode(),
            compact_numbers: true,
            reset_format: default_reset_format(),
            collapse_untouched: true,
            graph_window_hours: default_graph_hours(),
            auto_refresh_secs: default_auto_refresh(),
            daemon_record: default_daemon_record(),
            daemon_interval_secs: default_daemon_interval(),
        }
    }
}

pub fn ui_settings_path_for(accounts_config_path: &Path) -> PathBuf {
    let base = accounts_config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    base.join("ui_settings.toml")
}

pub fn load_ui_settings(accounts_config_path: &Path) -> UiSettings {
    let path = ui_settings_path_for(accounts_config_path);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return UiSettings::default();
    };
    toml::from_str(&text).unwrap_or_default()
}

#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn save_ui_settings(accounts_config_path: &Path, settings: &UiSettings) -> Result<(), String> {
    let path = ui_settings_path_for(accounts_config_path);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
        }
    }
    let body = toml::to_string_pretty(settings)
        .map_err(|e| format!("failed serializing UI settings: {e}"))?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, body).map_err(|e| format!("failed writing {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("failed saving {}: {e}", path.display()))
}

#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

#[cfg(feature = "tui")]
pub mod tui_theme {
    use ratatui::style::Color;

    use super::{parse_hex_rgb, UiSettings};

    pub const THEME_PRESETS: &[(&str, &str)] = &[
        ("omp-dark", "omp Dark (amber #febc38 + cyan #4ca1ff)"),
        ("omp-light", "omp Light (high-contrast daylight palette)"),
        (
            "tokyo-night",
            "Tokyo Night (sapphire #7aa2f7 + violet #bb9af7)",
        ),
        (
            "catppuccin",
            "Catppuccin Mocha (mauve #cba6f7 + sky #89dcfe)",
        ),
        ("nord", "Nord Frost (arctic #88c0d0 + aurora #a3be8c)"),
        ("monochrome", "Monochrome Minimal (crisp neutral grayscale)"),
    ];

    pub const ACCENT_OPTIONS: &[(&str, &str)] = &[
        ("auto", "Theme default accent"),
        ("amber", "omp Amber (#febc38)"),
        ("cyan", "Electric Cyan (#4ca1ff)"),
        ("emerald", "Emerald Green (#89d281)"),
        ("violet", "Soft Violet (#b281d6)"),
        ("coral", "Coral Red (#ff5c61)"),
    ];

    pub const SYMBOL_OPTIONS: &[(&str, &str)] = &[
        ("unicode", "Unicode Smooth (● █ ░ ▸ ▁..█)"),
        ("blocks", "Dense Geometric (◆ ▉ ▒ ▶ ▁..█)"),
        ("ascii", "Plain ASCII (* # - > _..@)"),
    ];

    #[derive(Debug, Clone, Copy)]
    pub struct ResolvedTheme {
        pub accent: Color,
        pub accent_rgb: (u8, u8, u8),
        pub border: Color,
        pub border_accent: Color,
        pub border_muted: Color,
        pub success: Color,
        pub warning: Color,
        pub error: Color,
        pub text: Color,
        pub muted: Color,
        pub dim: Color,
        pub selected_bg: Color,
        pub badge_fg: Color,
        pub is_light: bool,
        pub ascii_symbols: bool,
        pub dot: &'static str,
        pub bar_fill: &'static str,
        pub bar_empty: &'static str,
        pub cursor: &'static str,
        pub heat_cell: &'static str,
    }

    impl ResolvedTheme {
        pub fn from_settings(settings: &UiSettings) -> Self {
            let mut theme = match settings.theme_preset.as_str() {
                // Exact colors from `omp` `packages/tui/src/theme/data/dark.json`
                "omp-light" => Self {
                    accent: Color::Rgb(196, 118, 0),
                    accent_rgb: (196, 118, 0),
                    border: Color::Rgb(36, 114, 200),
                    border_accent: Color::Rgb(15, 118, 178),
                    border_muted: Color::Rgb(180, 186, 196),
                    success: Color::Rgb(26, 127, 55),
                    warning: Color::Rgb(154, 103, 0),
                    error: Color::Rgb(207, 34, 46),
                    text: Color::Rgb(31, 35, 40),
                    muted: Color::Rgb(87, 96, 106),
                    dim: Color::Rgb(130, 139, 150),
                    selected_bg: Color::Rgb(226, 232, 240),
                    badge_fg: Color::Rgb(255, 255, 255),
                    is_light: true,
                    ascii_symbols: false,
                    dot: "●",
                    bar_fill: "█",
                    bar_empty: "░",
                    cursor: "▸ ",
                    heat_cell: "■",
                },
                "tokyo-night" => Self {
                    accent: Color::Rgb(122, 162, 247),
                    accent_rgb: (122, 162, 247),
                    border: Color::Rgb(61, 89, 161),
                    border_accent: Color::Rgb(187, 154, 247),
                    border_muted: Color::Rgb(59, 66, 97),
                    success: Color::Rgb(158, 206, 106),
                    warning: Color::Rgb(224, 175, 104),
                    error: Color::Rgb(247, 118, 142),
                    text: Color::Rgb(192, 202, 245),
                    muted: Color::Rgb(169, 177, 214),
                    dim: Color::Rgb(86, 95, 137),
                    selected_bg: Color::Rgb(41, 46, 66),
                    badge_fg: Color::Rgb(26, 27, 38),
                    is_light: false,
                    ascii_symbols: false,
                    dot: "●",
                    bar_fill: "█",
                    bar_empty: "░",
                    cursor: "▸ ",
                    heat_cell: "■",
                },
                "catppuccin" => Self {
                    accent: Color::Rgb(203, 166, 247),
                    accent_rgb: (203, 166, 247),
                    border: Color::Rgb(137, 180, 250),
                    border_accent: Color::Rgb(137, 220, 235),
                    border_muted: Color::Rgb(69, 71, 90),
                    success: Color::Rgb(166, 227, 161),
                    warning: Color::Rgb(249, 226, 175),
                    error: Color::Rgb(243, 139, 168),
                    text: Color::Rgb(205, 214, 244),
                    muted: Color::Rgb(166, 173, 200),
                    dim: Color::Rgb(108, 112, 134),
                    selected_bg: Color::Rgb(49, 50, 68),
                    badge_fg: Color::Rgb(30, 30, 46),
                    is_light: false,
                    ascii_symbols: false,
                    dot: "●",
                    bar_fill: "█",
                    bar_empty: "░",
                    cursor: "▸ ",
                    heat_cell: "■",
                },
                "nord" => Self {
                    accent: Color::Rgb(136, 192, 208),
                    accent_rgb: (136, 192, 208),
                    border: Color::Rgb(129, 161, 193),
                    border_accent: Color::Rgb(143, 188, 187),
                    border_muted: Color::Rgb(76, 86, 106),
                    success: Color::Rgb(163, 190, 140),
                    warning: Color::Rgb(235, 203, 139),
                    error: Color::Rgb(191, 97, 106),
                    text: Color::Rgb(236, 239, 244),
                    muted: Color::Rgb(216, 222, 233),
                    dim: Color::Rgb(116, 129, 154),
                    selected_bg: Color::Rgb(59, 66, 82),
                    badge_fg: Color::Rgb(46, 52, 64),
                    is_light: false,
                    ascii_symbols: false,
                    dot: "●",
                    bar_fill: "█",
                    bar_empty: "░",
                    cursor: "▸ ",
                    heat_cell: "■",
                },
                "monochrome" => Self {
                    accent: Color::Rgb(240, 240, 240),
                    accent_rgb: (240, 240, 240),
                    border: Color::Rgb(140, 140, 140),
                    border_accent: Color::Rgb(220, 220, 220),
                    border_muted: Color::Rgb(80, 80, 80),
                    success: Color::Rgb(230, 230, 230),
                    warning: Color::Rgb(180, 180, 180),
                    error: Color::Rgb(255, 110, 110),
                    text: Color::Rgb(235, 235, 235),
                    muted: Color::Rgb(170, 170, 170),
                    dim: Color::Rgb(115, 115, 115),
                    selected_bg: Color::Rgb(52, 52, 52),
                    badge_fg: Color::Rgb(20, 20, 20),
                    is_light: false,
                    ascii_symbols: false,
                    dot: "●",
                    bar_fill: "█",
                    bar_empty: "░",
                    cursor: "▸ ",
                    heat_cell: "■",
                },
                // Default: `omp-dark` (`packages/tui/src/theme/data/dark.json`)
                _ => Self {
                    accent: Color::Rgb(254, 188, 56),
                    accent_rgb: (254, 188, 56),
                    border: Color::Rgb(48, 166, 211),
                    border_accent: Color::Rgb(76, 161, 255),
                    border_muted: Color::Rgb(61, 66, 74),
                    success: Color::Rgb(137, 210, 129),
                    warning: Color::Rgb(225, 210, 42),
                    error: Color::Rgb(255, 92, 97),
                    text: Color::Rgb(212, 212, 212),
                    muted: Color::Rgb(162, 168, 180),
                    dim: Color::Rgb(143, 151, 165),
                    selected_bg: Color::Rgb(41, 45, 54),
                    badge_fg: Color::Rgb(18, 18, 18),
                    is_light: false,
                    ascii_symbols: false,
                    dot: "●",
                    bar_fill: "█",
                    bar_empty: "░",
                    cursor: "▸ ",
                    heat_cell: "■",
                },
            };

            let custom_rgb = match settings.accent_color.as_str() {
                "auto" | "" => None,
                "amber" => Some((254, 188, 56)),
                "cyan" => Some((76, 161, 255)),
                "emerald" => Some((137, 210, 129)),
                "violet" => Some((178, 129, 214)),
                "coral" => Some((255, 92, 97)),
                other => parse_hex_rgb(other),
            };
            if let Some((r, g, b)) = custom_rgb {
                theme.accent = Color::Rgb(r, g, b);
                theme.accent_rgb = (r, g, b);
            }

            if settings.color_blind_mode {
                theme.success = Color::Rgb(76, 161, 255);
                theme.warning = Color::Rgb(254, 188, 56);
                theme.error = Color::Rgb(213, 94, 0);
            }

            match settings.symbol_preset.as_str() {
                "blocks" => {
                    theme.dot = "◆";
                    theme.bar_fill = "▉";
                    theme.bar_empty = "▒";
                    theme.cursor = "▶ ";
                    theme.heat_cell = "■";
                    theme.ascii_symbols = false;
                }
                "ascii" => {
                    theme.dot = "*";
                    theme.bar_fill = "#";
                    theme.bar_empty = "-";
                    theme.cursor = "> ";
                    theme.heat_cell = "#";
                    theme.ascii_symbols = true;
                }
                _ => {}
            }

            theme
        }

        /// 4-step calendar heat ramp interpolated toward `accent_rgb`, matching `omp`'s `heatRamp()`.
        pub fn heat_color(&self, level: u8) -> Color {
            if level == 0 {
                return self.dim;
            }
            let base = if self.is_light {
                (238.0, 240.0, 244.0)
            } else {
                (28.0, 30.0, 36.0)
            };
            let t = match level {
                1 => 0.32,
                2 => 0.54,
                3 => 0.76,
                _ => 1.0,
            };
            let r = (base.0 + (self.accent_rgb.0 as f64 - base.0) * t).round() as u8;
            let g = (base.1 + (self.accent_rgb.1 as f64 - base.1) * t).round() as u8;
            let b = (base.2 + (self.accent_rgb.2 as f64 - base.2) * t).round() as u8;
            Color::Rgb(r, g, b)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_colors_and_round_trips_ui_settings() {
        assert_eq!(parse_hex_rgb("#febc38"), Some((254, 188, 56)));
        assert_eq!(parse_hex_rgb("4ca1ff"), Some((76, 161, 255)));
        assert_eq!(parse_hex_rgb("invalid"), None);

        let tmp_dir =
            std::env::temp_dir().join(format!("llm_usage_uicfg_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let acc_path = tmp_dir.join("accounts.toml");

        let cfg = UiSettings {
            theme_preset: "tokyo-night".to_string(),
            accent_color: "#7aa2f7".to_string(),
            graph_window_hours: 168,
            ..Default::default()
        };
        save_ui_settings(&acc_path, &cfg).unwrap();

        let loaded = load_ui_settings(&acc_path);
        assert_eq!(loaded.theme_preset, "tokyo-night");
        assert_eq!(loaded.accent_color, "#7aa2f7");
        assert_eq!(loaded.graph_window_hours, 168);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
