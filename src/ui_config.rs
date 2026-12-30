use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::models::UsageSnapshot;

fn default_theme_preset() -> String {
    "omp-dark".to_string()
}

fn default_accent() -> String {
    "auto".to_string()
}

fn default_symbols() -> String {
    "unicode".to_string()
}

fn default_meter_style() -> String {
    "segmented".to_string()
}

fn default_frame_padding() -> String {
    "comfortable".to_string()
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

/// Persistent UI, Theme, Meter, Viewport Padding, API Return Control, and Daemon Graph
/// configuration (`ui_settings.toml`), driven by the `omp`-modeled interactive `Preferences`
/// overlay (`[s]` / `[,]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiSettings {
    #[serde(default = "default_theme_preset")]
    pub theme_preset: String,
    #[serde(default = "default_accent")]
    pub accent_color: String,
    #[serde(default = "default_symbols")]
    pub symbol_preset: String,
    #[serde(default = "default_meter_style")]
    pub meter_style: String,
    #[serde(default = "default_frame_padding")]
    pub frame_padding: String,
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
    /// TUI-configured fine-grained control over sections returned in `/api/usage*` responses.
    #[serde(default = "default_true")]
    pub api_include_quotas: bool,
    #[serde(default = "default_true")]
    pub api_include_balances: bool,
    #[serde(default = "default_true")]
    pub api_include_tokens: bool,
    #[serde(default = "default_true")]
    pub api_include_details: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            theme_preset: default_theme_preset(),
            accent_color: default_accent(),
            symbol_preset: default_symbols(),
            meter_style: default_meter_style(),
            frame_padding: default_frame_padding(),
            color_blind_mode: false,
            default_view: default_view_mode(),
            compact_numbers: true,
            reset_format: default_reset_format(),
            collapse_untouched: true,
            graph_window_hours: default_graph_hours(),
            auto_refresh_secs: default_auto_refresh(),
            daemon_record: default_daemon_record(),
            daemon_interval_secs: default_daemon_interval(),
            api_include_quotas: true,
            api_include_balances: true,
            api_include_tokens: true,
            api_include_details: true,
        }
    }
}

/// Filters a `UsageSnapshot` according to the TUI-configured fine-grained API return switches.
pub fn apply_api_return_preferences(snap: &mut UsageSnapshot, settings: &UiSettings) {
    if !settings.api_include_quotas {
        snap.quotas.clear();
    }
    if !settings.api_include_balances {
        snap.balances.clear();
    }
    if !settings.api_include_tokens {
        snap.tokens = None;
    }
    if !settings.api_include_details {
        snap.details = None;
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

#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn cycle_meter_style_name(current: &str) -> &'static str {
    match current {
        "segmented" => "braille",
        "braille" => "gradient",
        "gradient" => "slider",
        "slider" => "arc",
        "arc" => "classic",
        _ => "segmented",
    }
}

#[cfg(feature = "tui")]
pub mod tui_theme {
    use ratatui::layout::Rect;
    use ratatui::style::{Color, Modifier, Style};
    use ratatui::text::Span;
    use ratatui::widgets::Padding;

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

    pub const METER_STYLE_OPTIONS: &[(&str, &str)] = &[
        (
            "segmented",
            "Segmented Battery Cells (▰▰▰▰▱▱ per-cell heat gradient)",
        ),
        (
            "braille",
            "Braille Sub-Pixel Wave (⣿⣿⣿⣿⡇···· 4x horizontal resolution)",
        ),
        (
            "gradient",
            "Truecolor Smooth Spectrum (██▉░ 24-bit RGB heat ramp)",
        ),
        (
            "slider",
            "Precision Fader & Needle (┠━━━━◈───┨ audio-fader track)",
        ),
        (
            "arc",
            "Ring Pie + Micro-Rail (◕ ━━━╸── circular quadrant arc)",
        ),
        (
            "classic",
            "Classic Block Bar (████░░░░ traditional omp meter)",
        ),
    ];

    pub const PADDING_OPTIONS: &[(&str, &str)] = &[
        (
            "compact",
            "Compact (tight viewport, minimal 1-col frame inset)",
        ),
        (
            "comfortable",
            "Comfortable (outer breathing margin + balanced inner frame padding)",
        ),
        (
            "spacious",
            "Spacious (wide gallery margins + generous card & modal padding)",
        ),
    ];

    /// Fine-tuned outer viewport inset and inner frame/modal paddings adapted to terminal size.
    #[derive(Debug, Clone, Copy)]
    pub struct ViewportLayout {
        pub viewport: Rect,
        pub frame_pad: Padding,
        pub frame_pad_x: u16,
        pub frame_pad_y: u16,
        pub panel_pad: Padding,
        pub header_pad: Padding,
        pub modal_pad: Padding,
        pub split_gap: u16,
    }

    pub fn resolve_viewport_layout(settings: &UiSettings, area: Rect) -> ViewportLayout {
        let (want_ox, want_oy, fx, fy, px, py, mx, my, gap) = match settings.frame_padding.as_str()
        {
            "compact" => (
                0_u16, 0_u16, 1_u16, 0_u16, 1_u16, 0_u16, 1_u16, 0_u16, 1_u16,
            ),
            "spacious" => (3, 1, 3, 1, 2, 1, 3, 1, 2),
            _ => (2, 1, 2, 1, 2, 1, 2, 1, 1),
        };

        let ox = if area.width >= 104 {
            want_ox
        } else if area.width >= 86 {
            want_ox.min(1)
        } else {
            0
        };
        let oy = if area.height >= 32 { want_oy } else { 0 };
        let eff_fy = if area.height >= 28 { fy } else { 0 };
        let eff_py = if area.height >= 28 { py } else { 0 };

        let viewport = Rect {
            x: area.x + ox,
            y: area.y + oy,
            width: area.width.saturating_sub(ox * 2),
            height: area.height.saturating_sub(oy * 2),
        };

        ViewportLayout {
            viewport,
            frame_pad: Padding::new(fx, fx, eff_fy, 0),
            frame_pad_x: fx * 2,
            frame_pad_y: eff_fy,
            panel_pad: Padding::new(px, px, eff_py, 0),
            header_pad: Padding::new(px.max(1), px.max(1), 0, 0),
            modal_pad: Padding::new(mx, mx, my, my),
            split_gap: gap,
        }
    }

    #[derive(Debug, Clone, Copy)]
    pub struct ResolvedTheme {
        pub accent: Color,
        pub accent_rgb: (u8, u8, u8),
        pub border: Color,
        pub border_accent: Color,
        pub border_muted: Color,
        pub success: Color,
        pub success_rgb: (u8, u8, u8),
        pub warning: Color,
        pub warning_rgb: (u8, u8, u8),
        pub error: Color,
        pub error_rgb: (u8, u8, u8),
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
                "omp-light" => Self {
                    accent: Color::Rgb(196, 118, 0),
                    accent_rgb: (196, 118, 0),
                    border: Color::Rgb(36, 114, 200),
                    border_accent: Color::Rgb(15, 118, 178),
                    border_muted: Color::Rgb(180, 186, 196),
                    success: Color::Rgb(26, 127, 55),
                    success_rgb: (26, 127, 55),
                    warning: Color::Rgb(154, 103, 0),
                    warning_rgb: (154, 103, 0),
                    error: Color::Rgb(207, 34, 46),
                    error_rgb: (207, 34, 46),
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
                    success_rgb: (158, 206, 106),
                    warning: Color::Rgb(224, 175, 104),
                    warning_rgb: (224, 175, 104),
                    error: Color::Rgb(247, 118, 142),
                    error_rgb: (247, 118, 142),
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
                    success_rgb: (166, 227, 161),
                    warning: Color::Rgb(249, 226, 175),
                    warning_rgb: (249, 226, 175),
                    error: Color::Rgb(243, 139, 168),
                    error_rgb: (243, 139, 168),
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
                    success_rgb: (163, 190, 140),
                    warning: Color::Rgb(235, 203, 139),
                    warning_rgb: (235, 203, 139),
                    error: Color::Rgb(191, 97, 106),
                    error_rgb: (191, 97, 106),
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
                    success_rgb: (230, 230, 230),
                    warning: Color::Rgb(180, 180, 180),
                    warning_rgb: (180, 180, 180),
                    error: Color::Rgb(255, 110, 110),
                    error_rgb: (255, 110, 110),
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
                _ => Self {
                    accent: Color::Rgb(254, 188, 56),
                    accent_rgb: (254, 188, 56),
                    border: Color::Rgb(48, 166, 211),
                    border_accent: Color::Rgb(76, 161, 255),
                    border_muted: Color::Rgb(61, 66, 74),
                    success: Color::Rgb(137, 210, 129),
                    success_rgb: (137, 210, 129),
                    warning: Color::Rgb(225, 210, 42),
                    warning_rgb: (225, 210, 42),
                    error: Color::Rgb(255, 92, 97),
                    error_rgb: (255, 92, 97),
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
                theme.success_rgb = (76, 161, 255);
                theme.warning = Color::Rgb(254, 188, 56);
                theme.warning_rgb = (254, 188, 56);
                theme.error = Color::Rgb(213, 94, 0);
                theme.error_rgb = (213, 94, 0);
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

        /// Interpolates across `success -> warning -> error` for `pos` in `0.0..=1.0`.
        pub fn spectrum_color(&self, pos: f64) -> Color {
            let t = pos.clamp(0.0, 1.0);
            let (c0, c1, local_t) = if t < 0.6 {
                (self.success_rgb, self.warning_rgb, t / 0.6)
            } else {
                (self.warning_rgb, self.error_rgb, (t - 0.6) / 0.4)
            };
            let r = (c0.0 as f64 + (c1.0 as f64 - c0.0 as f64) * local_t).round() as u8;
            let g = (c0.1 as f64 + (c1.1 as f64 - c0.1 as f64) * local_t).round() as u8;
            let b = (c0.2 as f64 + (c1.2 as f64 - c0.2 as f64) * local_t).round() as u8;
            Color::Rgb(r, g, b)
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

    /// Renders a rich usage meter across 6 selectable meter styles (`segmented`, `braille`,
    /// `gradient`, `slider`, `arc`, `classic`).
    pub fn render_meter_spans(
        fill_fraction: f64,
        pressure_fraction: f64,
        width: usize,
        meter_style: &str,
        theme: &ResolvedTheme,
        bracketed: bool,
    ) -> Vec<Span<'static>> {
        let w = width.max(4);
        let fill = fill_fraction.clamp(0.0, 1.0);
        let pressure = pressure_fraction.clamp(0.0, 1.0);
        let status_color = if pressure >= 0.999 {
            theme.error
        } else if pressure >= 0.85 {
            theme.warning
        } else {
            theme.success
        };

        if theme.ascii_symbols {
            let n_fill = (fill * w as f64).round() as usize;
            let n_empty = w.saturating_sub(n_fill);
            let mut out = Vec::new();
            if bracketed {
                out.push(Span::styled("[", Style::default().fg(theme.border_muted)));
            }
            out.push(Span::styled(
                "#".repeat(n_fill),
                Style::default().fg(status_color),
            ));
            out.push(Span::styled(
                "-".repeat(n_empty),
                Style::default().fg(theme.border_muted),
            ));
            if bracketed {
                out.push(Span::styled("]", Style::default().fg(theme.border_muted)));
            }
            return out;
        }

        match meter_style {
            "segmented" => {
                let n_fill = (fill * w as f64).round() as usize;
                let mut spans = Vec::with_capacity(w);
                for i in 0..w {
                    if i < n_fill {
                        let cell_pos = if w <= 1 {
                            pressure
                        } else {
                            ((i as f64 / (w - 1) as f64) * 0.65 + pressure * 0.35).clamp(0.0, 1.0)
                        };
                        spans.push(Span::styled(
                            "▰",
                            Style::default().fg(theme.spectrum_color(cell_pos)),
                        ));
                    } else {
                        spans.push(Span::styled("▱", Style::default().fg(theme.border_muted)));
                    }
                }
                spans
            }
            "braille" => {
                const BRAILLE_PARTIAL: [&str; 4] = ["⡀", "⡄", "⡆", "⡇"];
                let total_units = (fill * (w * 4) as f64).round() as usize;
                let full_cells = (total_units / 4).min(w);
                let rem_units = total_units % 4;
                let mut spans = Vec::with_capacity(w);
                for i in 0..w {
                    let cell_pos = if w <= 1 {
                        pressure
                    } else {
                        ((i as f64 / (w - 1) as f64) * 0.55 + pressure * 0.45).clamp(0.0, 1.0)
                    };
                    if i < full_cells {
                        spans.push(Span::styled(
                            "⣿",
                            Style::default().fg(theme.spectrum_color(cell_pos)),
                        ));
                    } else if i == full_cells && rem_units > 0 {
                        spans.push(Span::styled(
                            BRAILLE_PARTIAL[rem_units - 1],
                            Style::default().fg(theme.spectrum_color(cell_pos)),
                        ));
                    } else {
                        spans.push(Span::styled("·", Style::default().fg(theme.border_muted)));
                    }
                }
                spans
            }
            "gradient" => {
                const EIGHTH_HORIZ: [&str; 7] = ["▏", "▎", "▍", "▌", "▋", "▊", "▉"];
                let total_eighths = (fill * (w * 8) as f64).round() as usize;
                let full_cells = (total_eighths / 8).min(w);
                let rem_eighths = total_eighths % 8;
                let mut spans = Vec::with_capacity(w + 2);
                for i in 0..w {
                    let cell_pos = if w <= 1 {
                        pressure
                    } else {
                        ((i as f64 / (w - 1) as f64) * 0.6 + pressure * 0.4).clamp(0.0, 1.0)
                    };
                    let col = theme.spectrum_color(cell_pos);
                    if i < full_cells {
                        spans.push(Span::styled("█", Style::default().fg(col)));
                    } else if i == full_cells && rem_eighths > 0 {
                        spans.push(Span::styled(
                            EIGHTH_HORIZ[rem_eighths - 1],
                            Style::default().fg(col),
                        ));
                    } else {
                        spans.push(Span::styled("░", Style::default().fg(theme.border_muted)));
                    }
                }
                spans
            }
            "slider" => {
                let track_w = w.saturating_sub(2).max(3);
                let thumb_idx = ((fill * (track_w - 1) as f64).round() as usize).min(track_w - 1);
                let mut spans = Vec::with_capacity(track_w + 2);
                spans.push(Span::styled("┠", Style::default().fg(theme.border_muted)));
                for i in 0..track_w {
                    if i < thumb_idx {
                        spans.push(Span::styled("━", Style::default().fg(status_color)));
                    } else if i == thumb_idx {
                        spans.push(Span::styled(
                            "◈",
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        ));
                    } else {
                        spans.push(Span::styled("─", Style::default().fg(theme.border_muted)));
                    }
                }
                spans.push(Span::styled("┨", Style::default().fg(theme.border_muted)));
                spans
            }
            "arc" => {
                let ring = if fill <= 0.08 {
                    "○"
                } else if fill <= 0.35 {
                    "◔"
                } else if fill <= 0.65 {
                    "◑"
                } else if fill <= 0.90 {
                    "◕"
                } else {
                    "●"
                };
                let rail_w = w.saturating_sub(2).max(2);
                let filled = (fill * rail_w as f64).round() as usize;
                let empty = rail_w.saturating_sub(filled);
                vec![
                    Span::styled(
                        format!("{ring} "),
                        Style::default()
                            .fg(status_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("━".repeat(filled), Style::default().fg(status_color)),
                    Span::styled("─".repeat(empty), Style::default().fg(theme.border_muted)),
                ]
            }
            _ => {
                let n_fill = (fill * w as f64).round() as usize;
                let n_empty = w.saturating_sub(n_fill);
                let mut out = Vec::new();
                if bracketed {
                    out.push(Span::styled("[", Style::default().fg(theme.border_muted)));
                }
                out.push(Span::styled(
                    theme.bar_fill.repeat(n_fill),
                    Style::default().fg(status_color),
                ));
                out.push(Span::styled(
                    theme.bar_empty.repeat(n_empty),
                    Style::default().fg(theme.border_muted),
                ));
                if bracketed {
                    out.push(Span::styled("]", Style::default().fg(theme.border_muted)));
                }
                out
            }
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
        assert_eq!(cycle_meter_style_name("segmented"), "braille");
        assert_eq!(cycle_meter_style_name("classic"), "segmented");

        let tmp_dir =
            std::env::temp_dir().join(format!("llm_usage_uicfg_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let acc_path = tmp_dir.join("accounts.toml");

        let cfg = UiSettings {
            theme_preset: "tokyo-night".to_string(),
            accent_color: "#7aa2f7".to_string(),
            meter_style: "braille".to_string(),
            frame_padding: "spacious".to_string(),
            graph_window_hours: 168,
            api_include_tokens: false,
            ..Default::default()
        };
        save_ui_settings(&acc_path, &cfg).unwrap();

        let loaded = load_ui_settings(&acc_path);
        assert_eq!(loaded.theme_preset, "tokyo-night");
        assert_eq!(loaded.accent_color, "#7aa2f7");
        assert_eq!(loaded.meter_style, "braille");
        assert_eq!(loaded.frame_padding, "spacious");
        assert_eq!(loaded.graph_window_hours, 168);
        assert!(!loaded.api_include_tokens);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
