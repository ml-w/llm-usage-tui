use std::collections::BTreeMap;

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

use crate::config::ConfigFile;
use crate::history::{
    build_activity_calendar, peak_buckets, render_eighth_block_bars, render_sparkline,
    sample_metric_value, DaemonHeartbeat, UsageSample,
};
use crate::models::{
    format_compact_number, format_reset_countdown, parse_compact_number, ProviderKind, QueryStatus,
    UsageSnapshot,
};
use crate::providers::{now_unix_secs, unix_to_rfc3339};
use crate::ui_config::tui_theme::{
    render_meter_spans, resolve_viewport_layout, ResolvedTheme, ACCENT_OPTIONS,
    METER_STYLE_OPTIONS, PADDING_OPTIONS, SYMBOL_OPTIONS, THEME_PRESETS,
};
use crate::ui_config::UiSettings;

const CARD_MIN_WIDTH: usize = 36;
const CARD_GUTTER: usize = 3;
const CARD_MAX_WINDOWS: usize = 4;
const IDLE_FRACTION: f64 = 0.005;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitStatus {
    Ok,
    Warning,
    Exhausted,
    Unknown,
}

impl LimitStatus {
    pub fn color(self, theme: &ResolvedTheme) -> Color {
        match self {
            Self::Exhausted => theme.error,
            Self::Warning => theme.warning,
            Self::Ok => theme.success,
            Self::Unknown => theme.dim,
        }
    }
}

pub struct DashboardRow {
    pub label: String,
    pub used_fraction: Option<f64>,
    pub status: LimitStatus,
    pub reset_text: Option<String>,
    pub allowance_text: Option<String>,
    pub amount_only: Option<String>,
}

pub struct ProviderCard {
    pub name: String,
    pub accounts: usize,
    pub plan_badge: Option<String>,
    pub unavailable: Vec<String>,
    pub rows: Vec<DashboardRow>,
    pub idle: bool,
    pub sparkline: Option<String>,
}

impl ProviderCard {
    pub fn status(&self) -> LimitStatus {
        if !self.unavailable.is_empty() && self.rows.is_empty() {
            return LimitStatus::Unknown;
        }
        let has_exh = self.rows.iter().any(|r| r.status == LimitStatus::Exhausted);
        let has_warn = self.rows.iter().any(|r| r.status == LimitStatus::Warning)
            || !self.unavailable.is_empty();
        let has_ok = self.rows.iter().any(|r| r.status == LimitStatus::Ok);
        if has_exh {
            LimitStatus::Exhausted
        } else if has_warn {
            LimitStatus::Warning
        } else if has_ok {
            LimitStatus::Ok
        } else {
            LimitStatus::Unknown
        }
    }
}

pub fn format_number_pref(val: f64, compact: bool, decimals_if_exact: usize) -> String {
    if compact {
        format_compact_number(val)
    } else if decimals_if_exact == 0 || (val - val.round()).abs() < 1e-6 {
        format!("{val:.0}")
    } else {
        format!("{val:.decimals_if_exact$}")
    }
}

pub fn format_reset_pref(resets_at: &str, settings: &UiSettings, now_secs: i64) -> String {
    if settings.reset_format == "countdown" {
        if let Some(cd) = format_reset_countdown(resets_at, now_secs) {
            return cd;
        }
    }
    if resets_at.len() >= 16 && resets_at.as_bytes().get(10) == Some(&b'T') {
        format!("{} {}", &resets_at[5..10], &resets_at[11..16])
    } else {
        resets_at.chars().take(12).collect()
    }
}

/// Builds `ProviderCard` summaries across snapshots, modeled directly on `omp`'s
/// `UsageDashboardModel` (`packages/coding-agent/src/ui/overlays/panels/usage-dashboard-model.ts`).
pub fn build_provider_cards(
    snapshots: &[UsageSnapshot],
    samples: &[UsageSample],
    settings: &UiSettings,
    theme: &ResolvedTheme,
    daemon_active: bool,
    now_secs: i64,
) -> Vec<ProviderCard> {
    let mut grouped: BTreeMap<usize, Vec<&UsageSnapshot>> = BTreeMap::new();
    for snap in snapshots {
        let key = provider_order_key(snap.provider);
        grouped.entry(key).or_default().push(snap);
    }

    let since_ts = now_secs - (settings.graph_window_hours as i64 * 3_600);
    let mut cards = Vec::new();

    for (_ord, group) in grouped {
        let provider = group[0].provider;
        let name = if group.len() == 1 && !group[0].label.trim().is_empty() {
            format!("{} ({})", provider.display_name(), group[0].label)
        } else {
            provider.display_name().to_string()
        };
        let plan_badge = if group.len() == 1 {
            group[0].plan.clone()
        } else {
            None
        };

        let mut unavailable = Vec::new();
        let mut rows = Vec::new();

        for snap in &group {
            if matches!(snap.status, QueryStatus::Error) {
                let err = snap
                    .error
                    .as_deref()
                    .unwrap_or("usage unavailable")
                    .chars()
                    .take(44)
                    .collect::<String>();
                unavailable.push(format!("{} — {err}", snap.label));
                continue;
            }

            let prefix = if group.len() > 1 {
                format!("{} · ", snap.label)
            } else {
                String::new()
            };

            for q in &snap.quotas {
                let used_frac = q
                    .used_percent
                    .map(|u| (u / 100.0).clamp(0.0, 1.0))
                    .or_else(|| {
                        q.remaining_percent
                            .map(|r| ((100.0 - r) / 100.0).clamp(0.0, 1.0))
                    });
                let rem_frac = used_frac.map(|u| (1.0 - u).clamp(0.0, 1.0));
                let status = match rem_frac {
                    Some(r) if r <= 0.0 => LimitStatus::Exhausted,
                    Some(r) if r <= 0.15 => LimitStatus::Warning,
                    Some(_) => LimitStatus::Ok,
                    None => LimitStatus::Ok,
                };
                let reset_text = q
                    .resets_at
                    .as_deref()
                    .map(|r| format_reset_pref(r, settings, now_secs));

                let allowance_text = match (q.used, q.limit, q.unit.as_deref()) {
                    (Some(u), Some(l), Some(unit))
                        if l > 0.0 && unit != "percent" && unit != "unlimited" =>
                    {
                        let rem = (l - u).max(0.0);
                        Some(format!(
                            "{} / {} {unit} left",
                            format_number_pref(rem, settings.compact_numbers, 0),
                            format_number_pref(l, settings.compact_numbers, 0)
                        ))
                    }
                    _ => None,
                };

                rows.push(DashboardRow {
                    label: format!("{prefix}{}", q.name),
                    used_fraction: used_frac,
                    status,
                    reset_text,
                    allowance_text,
                    amount_only: if used_frac.is_none() {
                        q.used.map(|u| {
                            format!(
                                "{} {}",
                                format_number_pref(u, settings.compact_numbers, 0),
                                q.unit.as_deref().unwrap_or("used")
                            )
                        })
                    } else {
                        None
                    },
                });
            }

            // Add one-sided balance/spend rows when no quota bar already covers that unit
            if snap.quotas.is_empty() {
                for b in &snap.balances {
                    let is_usd = b.currency.eq_ignore_ascii_case("USD");
                    let amount_str = if let (Some(rem), Some(tot)) = (b.remaining, b.total) {
                        format!(
                            "{} / {} {} left",
                            format_number_pref(rem, settings.compact_numbers && !is_usd, 2),
                            format_number_pref(tot, settings.compact_numbers && !is_usd, 2),
                            b.currency
                        )
                    } else if let Some(rem) = b.remaining {
                        if is_usd {
                            format!("${rem:.2} left")
                        } else {
                            format!(
                                "{} {} left",
                                format_number_pref(rem, settings.compact_numbers, 2),
                                b.currency
                            )
                        }
                    } else if let Some(used) = b.used {
                        if is_usd {
                            format!("${used:.2} used")
                        } else {
                            format!(
                                "{} {} used",
                                format_number_pref(used, settings.compact_numbers, 2),
                                b.currency
                            )
                        }
                    } else {
                        continue;
                    };

                    let status = match b.remaining {
                        Some(r) if r <= 0.0 => LimitStatus::Exhausted,
                        _ => LimitStatus::Ok,
                    };
                    let reset_text = b
                        .period
                        .as_deref()
                        .filter(|p| p.contains('-') && p.len() >= 10)
                        .map(|p| format_reset_pref(p, settings, now_secs));

                    rows.push(DashboardRow {
                        label: format!("{prefix}{}", b.currency),
                        used_fraction: None,
                        status,
                        reset_text,
                        allowance_text: None,
                        amount_only: Some(amount_str),
                    });
                }
            }
        }

        // Sort fullest / highest-pressure quota rows first (matching `omp` `CARD_MAX_WINDOWS`)
        rows.sort_by(|a, b| {
            b.used_fraction
                .unwrap_or(-1.0)
                .partial_cmp(&a.used_fraction.unwrap_or(-1.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let idle = unavailable.is_empty()
            && !rows.is_empty()
            && rows
                .iter()
                .all(|r| r.amount_only.is_none() && r.used_fraction.unwrap_or(0.0) < IDLE_FRACTION);

        let sparkline = if daemon_active || !samples.is_empty() {
            let pts: Vec<(i64, f64)> = samples
                .iter()
                .filter(|s| s.provider == provider)
                .filter_map(|s| sample_metric_value(s).map(|(v, _, _)| (s.ts, v)))
                .collect();
            if pts.len() >= 2 {
                let buckets = peak_buckets(&pts, since_ts, now_secs, 12);
                Some(render_sparkline(&buckets, 0.0, 100.0, theme.ascii_symbols))
            } else {
                None
            }
        } else {
            None
        };

        cards.push(ProviderCard {
            name,
            accounts: group.len(),
            plan_badge,
            unavailable,
            rows,
            idle,
            sparkline,
        });
    }

    cards
}

fn provider_order_key(p: ProviderKind) -> usize {
    match p {
        ProviderKind::Antigravity => 0,
        ProviderKind::Gemini => 1,
        ProviderKind::ClaudeOauth => 2,
        ProviderKind::Codex => 3,
        ProviderKind::GithubCopilot => 4,
        ProviderKind::Poe => 5,
        ProviderKind::Openrouter => 6,
        ProviderKind::Openai => 7,
        ProviderKind::Anthropic => 8,
        ProviderKind::Deepseek => 9,
        ProviderKind::Xai => 10,
        ProviderKind::Moonshot => 11,
        ProviderKind::Siliconflow => 12,
        ProviderKind::Custom => 13,
    }
}

/// Draws the fullscreen `omp /usage` Dashboard (`Overview` cards + Daemon Time-Paired Graph +
/// Activity Calendar, or `Usage · Details` report).
#[allow(clippy::too_many_arguments)]
pub fn draw_omp_dashboard(
    f: &mut Frame,
    area: Rect,
    snapshots: &[UsageSnapshot],
    samples: &[UsageSample],
    daemon: Option<&DaemonHeartbeat>,
    daemon_active: bool,
    settings: &UiSettings,
    theme: &ResolvedTheme,
    detail_tab: bool,
    scroll: usize,
    selected_idx: usize,
    loading: bool,
    checked_ago: &str,
    status_notice: &str,
) {
    let now_secs = now_unix_secs();
    let vlayout = resolve_viewport_layout(settings, area);
    let vp = vlayout.viewport;
    let inner_width = vp.width.saturating_sub(2 + vlayout.frame_pad_x) as usize;

    let title = if detail_tab {
        " Usage · Details (omp /usage) "
    } else {
        " Usage · Overview (omp /usage) "
    };

    let mut lines: Vec<Line> = Vec::new();

    // Top toolbar row inside frame: [Overview] [Details]   checked Ns ago   ● daemon status
    let ov_style = if !detail_tab {
        Style::default()
            .fg(theme.badge_fg)
            .bg(theme.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.muted)
    };
    let dt_style = if detail_tab {
        Style::default()
            .fg(theme.badge_fg)
            .bg(theme.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.muted)
    };

    let daemon_span = if let Some(hb) = daemon.filter(|_| daemon_active) {
        Span::styled(
            format!(
                "   {} daemon active (pid {} · {}s · {} samples)",
                theme.dot,
                hb.pid,
                hb.interval_secs,
                samples.len().max(hb.samples_recorded as usize)
            ),
            Style::default().fg(theme.success),
        )
    } else if !samples.is_empty() {
        Span::styled(
            format!("   {} history ({} samples)", theme.dot, samples.len()),
            Style::default().fg(theme.border_accent),
        )
    } else {
        Span::styled(
            "   daemon idle (`./scripts/run.sh daemon` for live graphs)",
            Style::default().fg(theme.dim),
        )
    };

    lines.push(Line::from(vec![
        Span::styled(" Overview ", ov_style),
        Span::raw(" "),
        Span::styled(" Details ", dt_style),
        Span::styled(
            format!(
                "   {}",
                if loading {
                    "refreshing…"
                } else {
                    checked_ago
                }
            ),
            Style::default().fg(theme.dim),
        ),
        daemon_span,
    ]));
    lines.push(Line::raw(""));

    if detail_tab {
        append_detail_report_lines(&mut lines, snapshots, settings, theme, now_secs);
    } else {
        let cards =
            build_provider_cards(snapshots, samples, settings, theme, daemon_active, now_secs);
        append_cards_grid(&mut lines, &cards, settings, theme, inner_width);

        // Conditional Time-Paired Daemon Graph Widget (shown when daemon is active or history exists)
        if daemon_active || !samples.is_empty() {
            lines.push(Line::raw(""));
            append_daemon_graph_widget(
                &mut lines,
                snapshots,
                samples,
                selected_idx,
                settings,
                theme,
                daemon_active,
                now_secs,
                inner_width,
            );
        }

        // Width-fitted `omp` Activity Calendar
        lines.push(Line::raw(""));
        append_activity_calendar(&mut lines, samples, theme, now_secs, inner_width);
    }

    let body_height = vp.height.saturating_sub(4 + vlayout.frame_pad_y) as usize;
    let max_scroll = lines.len().saturating_sub(body_height);
    let clamped_scroll = scroll.min(max_scroll);
    let mut visible: Vec<Line> = lines
        .into_iter()
        .skip(clamped_scroll)
        .take(body_height)
        .collect();
    while visible.len() < body_height {
        visible.push(Line::raw(""));
    }

    // Divider + `omp`-style key hints footer
    let rule = "─".repeat(inner_width);
    visible.push(Line::from(Span::styled(
        rule,
        Style::default().fg(theme.border_muted),
    )));

    let hints = Line::from(vec![
        Span::styled("[↑↓]", Style::default().fg(theme.border_accent)),
        Span::styled(" nav · ", Style::default().fg(theme.dim)),
        Span::styled("[Tab]", Style::default().fg(theme.accent)),
        Span::styled(
            if detail_tab {
                " overview · "
            } else {
                " details · "
            },
            Style::default().fg(theme.dim),
        ),
        Span::styled("[m]", Style::default().fg(theme.accent)),
        Span::styled(
            format!(" {} · ", settings.meter_style),
            Style::default().fg(theme.dim),
        ),
        Span::styled("[v]", Style::default().fg(theme.border_accent)),
        Span::styled(" split · ", Style::default().fg(theme.dim)),
        Span::styled("[g]", Style::default().fg(theme.success)),
        Span::styled(" graph · ", Style::default().fg(theme.dim)),
        Span::styled("[s]", Style::default().fg(theme.accent)),
        Span::styled(" prefs · ", Style::default().fg(theme.dim)),
        Span::styled("[c/e]", Style::default().fg(theme.border_accent)),
        Span::styled(" endpoint/edit · ", Style::default().fg(theme.dim)),
        Span::styled("[a]", Style::default().fg(theme.success)),
        Span::styled(" add · ", Style::default().fg(theme.dim)),
        Span::styled("[r/R]", Style::default().fg(theme.border_accent)),
        Span::styled(" sync · ", Style::default().fg(theme.dim)),
        Span::styled("[q]", Style::default().fg(theme.error)),
        Span::styled(
            format!(" quit  {status_notice}"),
            Style::default().fg(theme.dim),
        ),
    ]);
    visible.push(hints);

    let block = Block::default()
        .title(Span::styled(
            title,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .padding(vlayout.frame_pad)
        .border_style(Style::default().fg(theme.border));

    f.render_widget(Paragraph::new(visible).block(block), vp);
}

fn append_cards_grid(
    out: &mut Vec<Line<'static>>,
    cards: &[ProviderCard],
    settings: &UiSettings,
    theme: &ResolvedTheme,
    inner_width: usize,
) {
    if cards.is_empty() {
        out.push(Line::from(Span::styled(
            "No provider accounts configured yet. Press [a] to add a provider or [c] for a custom endpoint.",
            Style::default().fg(theme.warning),
        )));
        return;
    }

    let (active, idle): (Vec<&ProviderCard>, Vec<&ProviderCard>) = if settings.collapse_untouched {
        cards.iter().partition(|c| !c.idle)
    } else {
        (cards.iter().collect(), Vec::new())
    };

    let cards_to_draw = if active.is_empty() {
        cards.iter().collect::<Vec<_>>()
    } else {
        active
    };

    let cols = ((inner_width + CARD_GUTTER) / (CARD_MIN_WIDTH + CARD_GUTTER)).clamp(1, 3);
    let col_width = (inner_width.saturating_sub((cols - 1) * CARD_GUTTER)) / cols;

    for chunk in cards_to_draw.chunks(cols) {
        let rendered_cols: Vec<Vec<Line<'static>>> = chunk
            .iter()
            .map(|card| render_single_card(card, col_width, settings, theme))
            .collect();
        let max_h = rendered_cols.iter().map(Vec::len).max().unwrap_or(0);

        for row_idx in 0..max_h {
            let mut combined_spans: Vec<Span<'static>> = Vec::new();
            for (c_idx, col_lines) in rendered_cols.iter().enumerate() {
                if c_idx > 0 {
                    combined_spans.push(Span::raw(" ".repeat(CARD_GUTTER)));
                }
                if let Some(line) = col_lines.get(row_idx) {
                    let used_w: usize = line.spans.iter().map(|s| s.content.chars().count()).sum();
                    combined_spans.extend(line.spans.clone());
                    if used_w < col_width {
                        combined_spans.push(Span::raw(" ".repeat(col_width - used_w)));
                    }
                } else {
                    combined_spans.push(Span::raw(" ".repeat(col_width)));
                }
            }
            out.push(Line::from(combined_spans));
        }
        out.push(Line::raw(""));
    }

    if !idle.is_empty() && cards_to_draw.len() < cards.len() {
        let names = idle
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>()
            .join(" · ");
        out.push(Line::from(vec![
            Span::styled(
                format!("{} ", theme.dot),
                Style::default().fg(theme.success),
            ),
            Span::styled(
                format!("untouched: {names}"),
                Style::default().fg(theme.dim),
            ),
        ]));
    }
}

fn render_single_card(
    card: &ProviderCard,
    width: usize,
    settings: &UiSettings,
    theme: &ResolvedTheme,
) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let status = card.status();
    let right_tag = if card.accounts > 1 {
        format!("{} accts", card.accounts)
    } else {
        card.plan_badge.clone().unwrap_or_default()
    };

    let right_len = right_tag.chars().count();
    let max_name = width.saturating_sub(3 + right_len + usize::from(right_len > 0));
    let name_trunc: String = card.name.chars().take(max_name).collect();
    let pad = width.saturating_sub(2 + name_trunc.chars().count() + right_len);

    lines.push(Line::from(vec![
        Span::styled(
            format!("{} ", theme.dot),
            Style::default().fg(status.color(theme)),
        ),
        Span::styled(
            name_trunc,
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" ".repeat(pad)),
        Span::styled(right_tag, Style::default().fg(theme.dim)),
    ]));

    for unavail in &card.unavailable {
        let clean: String = unavail.chars().take(width.saturating_sub(2)).collect();
        lines.push(Line::from(Span::styled(
            format!("  {clean}"),
            Style::default().fg(theme.error),
        )));
    }

    let shown_rows = card.rows.iter().take(CARD_MAX_WINDOWS).collect::<Vec<_>>();
    let label_w = shown_rows
        .iter()
        .map(|r| r.label.chars().count().min(18))
        .max()
        .unwrap_or(10);

    for row in shown_rows {
        let lbl: String = row.label.chars().take(18).collect();
        let lbl_padded = format!("  {lbl:<label_w$} ");

        if let Some(used_frac) = row.used_fraction {
            let rem_pct = ((1.0 - used_frac) * 100.0).round().clamp(0.0, 100.0);
            let reset_str = row.reset_text.as_deref().unwrap_or("");
            let reset_w = if reset_str.is_empty() {
                0
            } else {
                reset_str.chars().count() + 1
            };
            let avail_for_bar = width
                .saturating_sub(lbl_padded.chars().count() + 6 + reset_w)
                .clamp(8, 20);
            let bar_color = row.status.color(theme);

            let mut spans = vec![Span::styled(lbl_padded, Style::default().fg(theme.muted))];
            spans.extend(render_meter_spans(
                (1.0 - used_frac).clamp(0.0, 1.0),
                used_frac.clamp(0.0, 1.0),
                avail_for_bar,
                &settings.meter_style,
                theme,
                false,
            ));
            spans.push(Span::styled(
                format!(" {rem_pct:>3.0}%"),
                Style::default().fg(bar_color).add_modifier(Modifier::BOLD),
            ));
            if !reset_str.is_empty() {
                spans.push(Span::styled(
                    format!(" {reset_str}"),
                    Style::default().fg(theme.dim),
                ));
            }
            lines.push(Line::from(spans));

            if let Some(allow) = &row.allowance_text {
                let clipped: String = allow.chars().take(width.saturating_sub(4)).collect();
                lines.push(Line::from(Span::styled(
                    format!("    {clipped}"),
                    Style::default().fg(theme.dim),
                )));
            }
        } else {
            let txt = row.amount_only.as_deref().unwrap_or("no data");
            let mut spans = vec![
                Span::styled(lbl_padded, Style::default().fg(theme.muted)),
                Span::styled(txt.to_string(), Style::default().fg(theme.border_accent)),
            ];
            if let Some(rst) = &row.reset_text {
                spans.push(Span::styled(
                    format!(" · resets {rst}"),
                    Style::default().fg(theme.dim),
                ));
            }
            lines.push(Line::from(spans));
        }
    }

    if card.rows.len() > CARD_MAX_WINDOWS {
        lines.push(Line::from(Span::styled(
            format!("  +{} more", card.rows.len() - CARD_MAX_WINDOWS),
            Style::default().fg(theme.dim),
        )));
    }

    if let Some(spark) = &card.sparkline {
        lines.push(Line::from(vec![
            Span::styled("  trend ", Style::default().fg(theme.dim)),
            Span::styled(spark.clone(), Style::default().fg(theme.accent)),
        ]));
    }

    lines
}

#[allow(clippy::too_many_arguments)]
pub fn append_daemon_graph_widget(
    out: &mut Vec<Line<'static>>,
    snapshots: &[UsageSnapshot],
    samples: &[UsageSample],
    selected_idx: usize,
    settings: &UiSettings,
    theme: &ResolvedTheme,
    daemon_active: bool,
    now_secs: i64,
    inner_width: usize,
) {
    let target_snap = snapshots.get(selected_idx).or_else(|| snapshots.first());
    let target_id = target_snap.map(|s| s.account_id.as_str());
    let target_label = target_snap
        .map(|s| format!("{} ({})", s.label, s.provider.display_name()))
        .unwrap_or_else(|| "All Accounts".to_string());

    let window_secs = (settings.graph_window_hours.max(1) * 3_600) as i64;
    let since_ts = now_secs - window_secs;

    let filtered: Vec<&UsageSample> = samples
        .iter()
        .filter(|s| s.ts >= since_ts && target_id.is_none_or(|id| s.account_id == id))
        .collect();

    let mut unit_label = "% used";
    let mut is_percent = true;
    let mut pts: Vec<(i64, f64)> = Vec::new();
    for s in &filtered {
        if let Some((val, u_lbl, is_pct)) = sample_metric_value(s) {
            unit_label = u_lbl;
            is_percent = is_pct;
            pts.push((s.ts, val));
        }
    }

    let win_badge = match settings.graph_window_hours {
        6 => "last 6h",
        24 => "last 24h",
        168 => "last 7d",
        720 => "last 30d",
        other => {
            if other >= 24 {
                "multi-day"
            } else {
                "recent"
            }
        }
    };

    out.push(Line::from(vec![
        Span::styled(
            "Time-Paired Usage Graph ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("· {target_label} · {win_badge} · {} samples ", pts.len()),
            Style::default().fg(theme.muted),
        ),
        Span::styled(
            if daemon_active {
                "[● daemon recording]"
            } else {
                "[recorded history]"
            },
            Style::default().fg(if daemon_active {
                theme.success
            } else {
                theme.dim
            }),
        ),
    ]));

    if pts.is_empty() {
        out.push(Line::from(Span::styled(
            "  Waiting for daemon samples on selected account (use [↑/↓] to switch account or [g] to widen window)…",
            Style::default().fg(theme.dim),
        )));
        return;
    }

    let y_axis_w = 9usize;
    let plot_w = inner_width.saturating_sub(y_axis_w + 2).clamp(16, 96);
    let buckets = peak_buckets(&pts, since_ts, now_secs, plot_w);

    let max_val = if is_percent {
        100.0
    } else {
        pts.iter().map(|(_, v)| *v).fold(1.0_f64, f64::max) * 1.1
    };
    let latest_val = pts.last().map(|(_, v)| *v).unwrap_or(0.0);
    let mark = is_percent.then_some(80.0);
    let bar_rows = render_eighth_block_bars(&buckets, 4, 0.0, max_val, mark, theme.ascii_symbols);

    for (r_idx, row_str) in bar_rows.iter().enumerate() {
        let y_lbl = if r_idx == 0 {
            if is_percent {
                "  100% │ ".to_string()
            } else {
                format!("{:>6} │ ", format_compact_number(max_val))
            }
        } else if r_idx + 1 == bar_rows.len() {
            if is_percent {
                "    0% │ ".to_string()
            } else {
                "     0 │ ".to_string()
            }
        } else if r_idx == 1 && is_percent {
            "   80% │ ".to_string()
        } else {
            "       │ ".to_string()
        };

        let row_color = if is_percent && r_idx == 0 && latest_val >= 85.0 {
            theme.error
        } else if is_percent && r_idx <= 1 && latest_val >= 70.0 {
            theme.warning
        } else {
            theme.border_accent
        };

        out.push(Line::from(vec![
            Span::styled(y_lbl, Style::default().fg(theme.dim)),
            Span::styled(row_str.clone(), Style::default().fg(row_color)),
        ]));
    }

    let start_iso = unix_to_rfc3339(since_ts);
    let end_iso = unix_to_rfc3339(now_secs);
    let left_ts = &start_iso[5..16];
    let right_ts = &end_iso[5..16];
    let latest_txt = format!(
        "latest: {} {unit_label}",
        if is_percent {
            format!("{latest_val:.1}")
        } else {
            format_compact_number(latest_val)
        }
    );
    let gap = plot_w.saturating_sub(left_ts.len() + right_ts.len() + latest_txt.len() + 4);
    out.push(Line::from(vec![
        Span::styled("       └─", Style::default().fg(theme.dim)),
        Span::styled(left_ts.to_string(), Style::default().fg(theme.dim)),
        Span::raw(" ".repeat(gap / 2 + 1)),
        Span::styled(latest_txt, Style::default().fg(theme.accent)),
        Span::raw(" ".repeat(gap.saturating_sub(gap / 2) + 1)),
        Span::styled(right_ts.to_string(), Style::default().fg(theme.dim)),
    ]));
}

fn append_activity_calendar(
    out: &mut Vec<Line<'static>>,
    samples: &[UsageSample],
    theme: &ResolvedTheme,
    now_secs: i64,
    inner_width: usize,
) {
    let weeks = ((inner_width.saturating_sub(4)) / 2).clamp(8, 52);
    let cal = build_activity_calendar(samples, weeks, now_secs);

    out.push(Line::from(vec![
        Span::styled(
            "Activity ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "· {} active day(s) · {} sample(s) · last {} weeks",
                cal.active_days, cal.total_samples, cal.weeks
            ),
            Style::default().fg(theme.dim),
        ),
    ]));

    let mut month_line = String::from("   ");
    for (wk, m_opt) in cal.month_labels.iter().enumerate() {
        let target_col = 3 + wk * 2;
        if let Some(m) = m_opt {
            if month_line.len() <= target_col {
                month_line.push_str(&" ".repeat(target_col - month_line.len()));
                month_line.push_str(m);
            }
        }
    }
    out.push(Line::from(Span::styled(
        month_line,
        Style::default().fg(theme.dim),
    )));

    let day_labels = ["M", "T", "W", "T", "F", "S", "S"];
    for (dow, day_lbl) in day_labels.iter().enumerate() {
        let mut spans = vec![Span::styled(
            format!(" {day_lbl} "),
            Style::default().fg(theme.dim),
        )];
        for cell in cal.cells[dow].iter().take(cal.weeks) {
            match *cell {
                None => spans.push(Span::raw("  ")),
                Some(0) => spans.push(Span::styled("· ", Style::default().fg(theme.dim))),
                Some(lvl) => spans.push(Span::styled(
                    format!("{} ", theme.heat_cell),
                    Style::default().fg(theme.heat_color(lvl)),
                )),
            }
        }
        out.push(Line::from(spans));
    }
}

fn append_detail_report_lines(
    out: &mut Vec<Line<'static>>,
    snapshots: &[UsageSnapshot],
    settings: &UiSettings,
    theme: &ResolvedTheme,
    now_secs: i64,
) {
    for snap in snapshots {
        let status_col = match snap.status {
            QueryStatus::Ok => theme.success,
            QueryStatus::Error => theme.error,
        };
        out.push(Line::from(vec![
            Span::styled(format!("{} ", theme.dot), Style::default().fg(status_col)),
            Span::styled(
                format!("{} ", snap.label),
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("[{}]", snap.provider.as_str()),
                Style::default().fg(theme.border_accent),
            ),
            Span::styled(
                snap.plan
                    .as_ref()
                    .map(|p| format!(" · {p}"))
                    .unwrap_or_default(),
                Style::default().fg(theme.accent),
            ),
            Span::styled(
                format!(" · {}", snap.method),
                Style::default().fg(theme.dim),
            ),
        ]));

        if let Some(err) = &snap.error {
            out.push(Line::from(Span::styled(
                format!("    Error: {err}"),
                Style::default().fg(theme.error),
            )));
        }

        for q in &snap.quotas {
            let rem = q.remaining_percent.unwrap_or(0.0);
            let c = if rem <= 0.0 {
                theme.error
            } else if rem <= 15.0 {
                theme.warning
            } else {
                theme.success
            };
            let rst = q
                .resets_at
                .as_deref()
                .map(|r| format!(" · resets {}", format_reset_pref(r, settings, now_secs)))
                .unwrap_or_default();
            let mut q_spans = vec![Span::styled(
                format!("    {:<22} ", q.name),
                Style::default().fg(theme.muted),
            )];
            q_spans.extend(render_meter_spans(
                (rem / 100.0).clamp(0.0, 1.0),
                ((100.0 - rem) / 100.0).clamp(0.0, 1.0),
                14,
                &settings.meter_style,
                theme,
                false,
            ));
            q_spans.push(Span::styled(
                format!(" {:>5.1}% left", rem),
                Style::default().fg(c),
            ));
            q_spans.push(Span::styled(rst, Style::default().fg(theme.dim)));
            out.push(Line::from(q_spans));
        }

        for b in &snap.balances {
            let is_usd = b.currency.eq_ignore_ascii_case("USD");
            let mut parts = Vec::new();
            if let Some(r) = b.remaining {
                parts.push(format!(
                    "rem {} {}",
                    format_number_pref(r, settings.compact_numbers && !is_usd, 2),
                    b.currency
                ));
            }
            if let Some(u) = b.used {
                parts.push(format!(
                    "used {} {}",
                    format_number_pref(u, settings.compact_numbers && !is_usd, 2),
                    b.currency
                ));
            }
            if let Some(t) = b.total {
                parts.push(format!(
                    "total {} {}",
                    format_number_pref(t, settings.compact_numbers && !is_usd, 2),
                    b.currency
                ));
            }
            if let Some(p) = &b.period {
                parts.push(format!("({p})"));
            }
            out.push(Line::from(Span::styled(
                format!("    Balance: {}", parts.join(" · ")),
                Style::default().fg(theme.text),
            )));
        }

        if matches!(snap.provider, ProviderKind::Custom) {
            if let Some(details) = &snap.details {
                if let Ok(pretty) = serde_json::to_string(details) {
                    out.push(Line::from(Span::styled(
                        format!("    Returned JSON: {pretty}"),
                        Style::default().fg(theme.border_accent),
                    )));
                }
            }
        }
        out.push(Line::raw(""));
    }
}

// ─── Interactive Preferences Framework (modeled on `omp` `prefs.ts` + `settings.tsx`) ───

pub const PREFS_TABS: &[(&str, &str)] = &[
    (
        "Appearance",
        "Theme palette, usage meter format, custom accent hue, and symbol glyphs.",
    ),
    (
        "Display",
        "Viewport & frame padding, default view, short-form 1.25M numbers, and timers.",
    ),
    (
        "Daemon & Graph",
        "Auto-refresh cadence, background time-series daemon, and graph window.",
    ),
    (
        "Providers & API",
        "Fine-grained TUI/API return controls + Poe 1.25M & reset-day overrides.",
    ),
];

pub enum PrefsControl {
    None,
    Menu {
        setting_id: &'static str,
        options: Vec<(String, String)>,
        cursor: usize,
        prior_theme: String,
        prior_accent: String,
        prior_symbols: String,
        prior_meter: String,
        prior_padding: String,
    },
    Editor {
        setting_id: &'static str,
        buffer: String,
    },
    Search {
        query: String,
    },
}

pub struct PrefsItem {
    pub id: &'static str,
    pub tab: usize,
    pub label: &'static str,
    pub description: &'static str,
    pub value: String,
}

pub struct PrefsModalState {
    pub tab: usize,
    pub row_idx: usize,
    pub search_query: String,
    pub control: PrefsControl,
    pub poe_plan_points: String,
    pub poe_reset_day: String,
    pub notice: Option<String>,
}

impl PrefsModalState {
    pub fn new(cfg: Option<&ConfigFile>) -> Self {
        let mut poe_pts = String::new();
        let mut poe_day = String::new();
        if let Some(c) = cfg {
            if let Some(acc) = c.accounts.iter().find(|a| a.provider == ProviderKind::Poe) {
                if let Some(v) = acc
                    .auth
                    .get("plan_total_points")
                    .or_else(|| acc.auth.get("point_limit"))
                {
                    if let Some(s) = v.as_str() {
                        poe_pts = s.to_string();
                    } else if let Some(i) = v.as_integer() {
                        poe_pts = format_compact_number(i as f64);
                    } else if let Some(f) = v.as_float() {
                        poe_pts = format_compact_number(f);
                    }
                }
                if let Some(d) = acc.auth.get("reset_day") {
                    if let Some(i) = d.as_integer() {
                        poe_day = i.to_string();
                    } else if let Some(s) = d.as_str() {
                        poe_day = s.to_string();
                    }
                }
            }
        }
        Self {
            tab: 0,
            row_idx: 0,
            search_query: String::new(),
            control: PrefsControl::None,
            poe_plan_points: poe_pts,
            poe_reset_day: poe_day,
            notice: None,
        }
    }

    pub fn items(&self, settings: &UiSettings) -> Vec<PrefsItem> {
        let all = vec![
            PrefsItem {
                id: "theme.preset",
                tab: 0,
                label: "Theme Preset",
                description: "Live-previewed terminal color scheme (modeled on omp ThemeService).",
                value: settings.theme_preset.clone(),
            },
            PrefsItem {
                id: "theme.accent",
                tab: 0,
                label: "Accent Color",
                description: "Named preset or custom #RRGGBB hex accent override.",
                value: settings.accent_color.clone(),
            },
            PrefsItem {
                id: "theme.accent_hex",
                tab: 0,
                label: "Custom Accent Hex",
                description: "Enter any #RRGGBB hex color (or `auto` for theme default).",
                value: settings.accent_color.clone(),
            },
            PrefsItem {
                id: "theme.meter_style",
                tab: 0,
                label: "Usage Meter Format",
                description:
                    "Segmented pills, Braille sub-pixel, RGB gradient, slider needle, arc ring, or classic bar (`[m]`).",
                value: settings.meter_style.clone(),
            },
            PrefsItem {
                id: "theme.symbols",
                tab: 0,
                label: "Symbol Preset",
                description: "Meter, dot, and sparkline glyphs (unicode, blocks, ascii).",
                value: settings.symbol_preset.clone(),
            },
            PrefsItem {
                id: "theme.color_blind",
                tab: 0,
                label: "Color-Blind Safe Ramp",
                description: "High-contrast blue/amber/vermilion status indicators.",
                value: if settings.color_blind_mode {
                    "on"
                } else {
                    "off"
                }
                .to_string(),
            },
            PrefsItem {
                id: "display.frame_padding",
                tab: 1,
                label: "Viewport & Frame Padding",
                description:
                    "Fine-tune outer terminal breathing margin and rounded inner frame padding.",
                value: settings.frame_padding.clone(),
            },
            PrefsItem {
                id: "display.default_view",
                tab: 1,
                label: "Default Startup View",
                description:
                    "omp `/usage` multi-card Dashboard (`dashboard`) or Split Table (`classic`).",
                value: settings.default_view.clone(),
            },
            PrefsItem {
                id: "display.compact_numbers",
                tab: 1,
                label: "Short-Form Numbers (1.25M)",
                description: "Display large point/token counts in short form (e.g. 1.25M, 660K).",
                value: if settings.compact_numbers {
                    "on"
                } else {
                    "off"
                }
                .to_string(),
            },
            PrefsItem {
                id: "display.reset_format",
                tab: 1,
                label: "Reset Timer Format",
                description: "Relative countdown (`6d 22h`) or UTC date/time (`01-15 00:00`).",
                value: settings.reset_format.clone(),
            },
            PrefsItem {
                id: "display.collapse_untouched",
                tab: 1,
                label: "Collapse Untouched Providers",
                description: "Fold 0%-used providers into `● untouched: ...` line in Dashboard.",
                value: if settings.collapse_untouched {
                    "on"
                } else {
                    "off"
                }
                .to_string(),
            },
            PrefsItem {
                id: "daemon.auto_refresh",
                tab: 2,
                label: "TUI Auto-Refresh (secs)",
                description: "Background TUI polling cadence in seconds (15..3600).",
                value: format!("{}s", settings.auto_refresh_secs),
            },
            PrefsItem {
                id: "daemon.graph_window",
                tab: 2,
                label: "Time-Paired Graph Window",
                description: "Lookback span for the daemon usage graph widget (6h, 24h, 7d, 30d).",
                value: format!("{}h", settings.graph_window_hours),
            },
            PrefsItem {
                id: "daemon.record_mode",
                tab: 2,
                label: "History Recording Mode",
                description:
                    "`auto` (daemon/server), `always` (also record on TUI refresh), or `off`.",
                value: settings.daemon_record.clone(),
            },
            PrefsItem {
                id: "daemon.interval",
                tab: 2,
                label: "Daemon Sample Interval (secs)",
                description: "Default sampling interval for `./scripts/run.sh daemon`.",
                value: format!("{}s", settings.daemon_interval_secs),
            },
            PrefsItem {
                id: "poe.plan_total_points",
                tab: 3,
                label: "Poe Plan Total Points",
                description:
                    "Short-form or integer cap (e.g. `1.25M`, `1M`, `660K`) saved to Poe account.",
                value: if self.poe_plan_points.is_empty() {
                    "(from API / unset)".to_string()
                } else {
                    self.poe_plan_points.clone()
                },
            },
            PrefsItem {
                id: "poe.reset_day",
                tab: 3,
                label: "Poe Monthly Reset Day (1-31)",
                description: "Billing renewal day of month (1..31) when API omits reset timestamp.",
                value: if self.poe_reset_day.is_empty() {
                    "(from API / unset)".to_string()
                } else {
                    self.poe_reset_day.clone()
                },
            },
            PrefsItem {
                id: "api.quotas",
                tab: 3,
                label: "Return Quota Windows (/api/usage)",
                description: "Include rate-limit & subscription quota windows in HTTP API JSON.",
                value: if settings.api_include_quotas {
                    "included"
                } else {
                    "omitted"
                }
                .to_string(),
            },
            PrefsItem {
                id: "api.balances",
                tab: 3,
                label: "Return Balances & Spend (/api/usage)",
                description:
                    "Include prepaid credits, points, and spend balances in HTTP API JSON.",
                value: if settings.api_include_balances {
                    "included"
                } else {
                    "omitted"
                }
                .to_string(),
            },
            PrefsItem {
                id: "api.tokens",
                tab: 3,
                label: "Return Token & Request Counts",
                description: "Include input/output token and request counters in HTTP API JSON.",
                value: if settings.api_include_tokens {
                    "included"
                } else {
                    "omitted"
                }
                .to_string(),
            },
            PrefsItem {
                id: "api.details",
                tab: 3,
                label: "Return Provider/Custom Details JSON",
                description:
                    "Include `details` payload in `/api/usage` (custom `/api/custom/{id}` always works).",
                value: if settings.api_include_details {
                    "included"
                } else {
                    "omitted"
                }
                .to_string(),
            },
        ];

        if !self.search_query.trim().is_empty() {
            let q = self.search_query.trim().to_ascii_lowercase();
            all.into_iter()
                .filter(|item| {
                    item.label.to_ascii_lowercase().contains(&q)
                        || item.description.to_ascii_lowercase().contains(&q)
                        || item.id.to_ascii_lowercase().contains(&q)
                })
                .collect()
        } else {
            all.into_iter()
                .filter(|item| item.tab == self.tab)
                .collect()
        }
    }

    pub fn open_control_for_selected(
        &mut self,
        settings: &mut UiSettings,
    ) -> Option<PoeOverrideUpdate> {
        let items = self.items(settings);
        let item = items.get(self.row_idx)?;
        match item.id {
            "theme.preset" => {
                let opts: Vec<(String, String)> = THEME_PRESETS
                    .iter()
                    .map(|(k, d)| (k.to_string(), d.to_string()))
                    .collect();
                let cursor = opts
                    .iter()
                    .position(|(k, _)| k == &settings.theme_preset)
                    .unwrap_or(0);
                self.control = PrefsControl::Menu {
                    setting_id: "theme.preset",
                    options: opts,
                    cursor,
                    prior_theme: settings.theme_preset.clone(),
                    prior_accent: settings.accent_color.clone(),
                    prior_symbols: settings.symbol_preset.clone(),
                    prior_meter: settings.meter_style.clone(),
                    prior_padding: settings.frame_padding.clone(),
                };
            }
            "theme.accent" => {
                let opts: Vec<(String, String)> = ACCENT_OPTIONS
                    .iter()
                    .map(|(k, d)| (k.to_string(), d.to_string()))
                    .collect();
                let cursor = opts
                    .iter()
                    .position(|(k, _)| k == &settings.accent_color)
                    .unwrap_or(0);
                self.control = PrefsControl::Menu {
                    setting_id: "theme.accent",
                    options: opts,
                    cursor,
                    prior_theme: settings.theme_preset.clone(),
                    prior_accent: settings.accent_color.clone(),
                    prior_symbols: settings.symbol_preset.clone(),
                    prior_meter: settings.meter_style.clone(),
                    prior_padding: settings.frame_padding.clone(),
                };
            }
            "theme.accent_hex" => {
                self.control = PrefsControl::Editor {
                    setting_id: "theme.accent_hex",
                    buffer: settings.accent_color.clone(),
                };
            }
            "theme.symbols" => {
                let opts: Vec<(String, String)> = SYMBOL_OPTIONS
                    .iter()
                    .map(|(k, d)| (k.to_string(), d.to_string()))
                    .collect();
                let cursor = opts
                    .iter()
                    .position(|(k, _)| k == &settings.symbol_preset)
                    .unwrap_or(0);
                self.control = PrefsControl::Menu {
                    setting_id: "theme.symbols",
                    options: opts,
                    cursor,
                    prior_theme: settings.theme_preset.clone(),
                    prior_accent: settings.accent_color.clone(),
                    prior_symbols: settings.symbol_preset.clone(),
                    prior_meter: settings.meter_style.clone(),
                    prior_padding: settings.frame_padding.clone(),
                };
            }
            "theme.meter_style" => {
                let opts: Vec<(String, String)> = METER_STYLE_OPTIONS
                    .iter()
                    .map(|(k, d)| (k.to_string(), d.to_string()))
                    .collect();
                let cursor = opts
                    .iter()
                    .position(|(k, _)| k == &settings.meter_style)
                    .unwrap_or(0);
                self.control = PrefsControl::Menu {
                    setting_id: "theme.meter_style",
                    options: opts,
                    cursor,
                    prior_theme: settings.theme_preset.clone(),
                    prior_accent: settings.accent_color.clone(),
                    prior_symbols: settings.symbol_preset.clone(),
                    prior_meter: settings.meter_style.clone(),
                    prior_padding: settings.frame_padding.clone(),
                };
            }
            "display.frame_padding" => {
                let opts: Vec<(String, String)> = PADDING_OPTIONS
                    .iter()
                    .map(|(k, d)| (k.to_string(), d.to_string()))
                    .collect();
                let cursor = opts
                    .iter()
                    .position(|(k, _)| k == &settings.frame_padding)
                    .unwrap_or(1);
                self.control = PrefsControl::Menu {
                    setting_id: "display.frame_padding",
                    options: opts,
                    cursor,
                    prior_theme: settings.theme_preset.clone(),
                    prior_accent: settings.accent_color.clone(),
                    prior_symbols: settings.symbol_preset.clone(),
                    prior_meter: settings.meter_style.clone(),
                    prior_padding: settings.frame_padding.clone(),
                };
            }
            "theme.color_blind" => {
                settings.color_blind_mode = !settings.color_blind_mode;
            }
            "api.quotas" => settings.api_include_quotas = !settings.api_include_quotas,
            "api.balances" => settings.api_include_balances = !settings.api_include_balances,
            "api.tokens" => settings.api_include_tokens = !settings.api_include_tokens,
            "api.details" => settings.api_include_details = !settings.api_include_details,
            "display.default_view" => {
                settings.default_view = if settings.default_view == "dashboard" {
                    "classic".to_string()
                } else {
                    "dashboard".to_string()
                };
            }
            "display.compact_numbers" => {
                settings.compact_numbers = !settings.compact_numbers;
            }
            "display.reset_format" => {
                settings.reset_format = if settings.reset_format == "countdown" {
                    "timestamp".to_string()
                } else {
                    "countdown".to_string()
                };
            }
            "display.collapse_untouched" => {
                settings.collapse_untouched = !settings.collapse_untouched;
            }
            "daemon.auto_refresh" => {
                self.control = PrefsControl::Editor {
                    setting_id: "daemon.auto_refresh",
                    buffer: settings.auto_refresh_secs.to_string(),
                };
            }
            "daemon.graph_window" => {
                settings.graph_window_hours = match settings.graph_window_hours {
                    6 => 24,
                    24 => 168,
                    168 => 720,
                    _ => 6,
                };
            }
            "daemon.record_mode" => {
                settings.daemon_record = match settings.daemon_record.as_str() {
                    "auto" => "always".to_string(),
                    "always" => "off".to_string(),
                    _ => "auto".to_string(),
                };
            }
            "daemon.interval" => {
                self.control = PrefsControl::Editor {
                    setting_id: "daemon.interval",
                    buffer: settings.daemon_interval_secs.to_string(),
                };
            }
            "poe.plan_total_points" => {
                self.control = PrefsControl::Editor {
                    setting_id: "poe.plan_total_points",
                    buffer: self.poe_plan_points.clone(),
                };
            }
            "poe.reset_day" => {
                self.control = PrefsControl::Editor {
                    setting_id: "poe.reset_day",
                    buffer: self.poe_reset_day.clone(),
                };
            }
            _ => {}
        }
        None
    }

    pub fn apply_menu_preview(&self, settings: &mut UiSettings) {
        if let PrefsControl::Menu {
            setting_id,
            options,
            cursor,
            ..
        } = &self.control
        {
            if let Some((key, _)) = options.get(*cursor) {
                match *setting_id {
                    "theme.preset" => settings.theme_preset = key.clone(),
                    "theme.accent" => settings.accent_color = key.clone(),
                    "theme.symbols" => settings.symbol_preset = key.clone(),
                    "theme.meter_style" => settings.meter_style = key.clone(),
                    "display.frame_padding" => settings.frame_padding = key.clone(),
                    _ => {}
                }
            }
        }
    }

    pub fn revert_menu_preview(&self, settings: &mut UiSettings) {
        if let PrefsControl::Menu {
            prior_theme,
            prior_accent,
            prior_symbols,
            prior_meter,
            prior_padding,
            ..
        } = &self.control
        {
            settings.theme_preset = prior_theme.clone();
            settings.accent_color = prior_accent.clone();
            settings.symbol_preset = prior_symbols.clone();
            settings.meter_style = prior_meter.clone();
            settings.frame_padding = prior_padding.clone();
        }
    }

    pub fn commit_editor(&mut self, settings: &mut UiSettings) -> Option<PoeOverrideUpdate> {
        let PrefsControl::Editor { setting_id, buffer } =
            std::mem::replace(&mut self.control, PrefsControl::None)
        else {
            return None;
        };
        let trimmed = buffer.trim();
        match setting_id {
            "theme.accent_hex" => {
                if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                    settings.accent_color = "auto".to_string();
                } else if crate::ui_config::parse_hex_rgb(trimmed).is_some() {
                    settings.accent_color = if trimmed.starts_with('#') {
                        trimmed.to_string()
                    } else {
                        format!("#{trimmed}")
                    };
                } else {
                    self.notice =
                        Some("Invalid hex color (expected #RRGGBB or `auto`)".to_string());
                }
            }
            "daemon.auto_refresh" => {
                if let Ok(n) = trimmed.parse::<u64>() {
                    settings.auto_refresh_secs = n.clamp(10, 3600);
                }
            }
            "daemon.interval" => {
                if let Ok(n) = trimmed.parse::<u64>() {
                    settings.daemon_interval_secs = n.clamp(15, 3600);
                }
            }
            "poe.plan_total_points" => {
                if trimmed.is_empty() || parse_compact_number(trimmed).is_some() {
                    self.poe_plan_points = trimmed.to_string();
                    return Some(PoeOverrideUpdate {
                        plan_total_points: (!trimmed.is_empty()).then(|| trimmed.to_string()),
                        reset_day: (!self.poe_reset_day.is_empty())
                            .then(|| self.poe_reset_day.clone()),
                    });
                } else {
                    self.notice =
                        Some("Invalid points (e.g. `1.25M`, `660K`, `1000000`)".to_string());
                }
            }
            "poe.reset_day" => {
                if trimmed.is_empty() {
                    self.poe_reset_day.clear();
                    return Some(PoeOverrideUpdate {
                        plan_total_points: (!self.poe_plan_points.is_empty())
                            .then(|| self.poe_plan_points.clone()),
                        reset_day: None,
                    });
                } else if let Ok(d) = trimmed.parse::<u32>() {
                    if (1..=31).contains(&d) {
                        self.poe_reset_day = d.to_string();
                        return Some(PoeOverrideUpdate {
                            plan_total_points: (!self.poe_plan_points.is_empty())
                                .then(|| self.poe_plan_points.clone()),
                            reset_day: Some(d.to_string()),
                        });
                    }
                }
                self.notice = Some("Reset day must be 1..31 (or blank)".to_string());
            }
            _ => {}
        }
        None
    }
}

pub struct PoeOverrideUpdate {
    pub plan_total_points: Option<String>,
    pub reset_day: Option<String>,
}

pub fn draw_prefs_modal(
    f: &mut Frame,
    prefs: &PrefsModalState,
    settings: &UiSettings,
    theme: &ResolvedTheme,
) {
    let popup = centered_rect_pct(78, 84, f.area());
    f.render_widget(Clear, popup);

    let mut lines: Vec<Line> = Vec::new();

    // Tab strip
    let mut tab_spans = vec![Span::raw(" ")];
    for (idx, (name, _)) in PREFS_TABS.iter().enumerate() {
        let active = prefs.search_query.is_empty() && prefs.tab == idx;
        let st = if active {
            Style::default()
                .fg(theme.badge_fg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.muted)
        };
        tab_spans.push(Span::styled(format!(" {} ", name), st));
        tab_spans.push(Span::raw("  "));
    }
    lines.push(Line::from(tab_spans));

    // Lead description or Search field (`omp.prefs.search`)
    if matches!(prefs.control, PrefsControl::Search { .. }) || !prefs.search_query.is_empty() {
        let q = match &prefs.control {
            PrefsControl::Search { query } => format!("{query}▏"),
            _ => prefs.search_query.clone(),
        };
        lines.push(Line::from(vec![
            Span::styled("  Search (/): ", Style::default().fg(theme.accent)),
            Span::styled(q, Style::default().fg(theme.text)),
        ]));
    } else {
        lines.push(Line::from(Span::styled(
            format!("  {}", PREFS_TABS[prefs.tab].1),
            Style::default().fg(theme.dim),
        )));
    }
    lines.push(Line::raw(""));

    match &prefs.control {
        PrefsControl::Menu {
            setting_id,
            options,
            cursor,
            ..
        } => {
            lines.push(Line::from(Span::styled(
                format!("  Select `{setting_id}` (live preview active — Enter apply, Esc revert):"),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::raw(""));
            for (idx, (key, desc)) in options.iter().enumerate() {
                let sel = idx == *cursor;
                let prefix = if sel { theme.cursor } else { "  " };
                let row_style = if sel {
                    Style::default()
                        .fg(theme.accent)
                        .bg(theme.selected_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text)
                };
                lines.push(Line::from(vec![
                    Span::styled(format!("  {prefix}{key:<16}"), row_style),
                    Span::styled(format!("  {desc}"), Style::default().fg(theme.muted)),
                ]));
            }
        }
        PrefsControl::Editor { setting_id, buffer } => {
            lines.push(Line::from(Span::styled(
                format!("  Edit `{setting_id}` (Enter save, Esc cancel):"),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {}", theme.cursor),
                    Style::default().fg(theme.accent),
                ),
                Span::styled(
                    format!("{buffer}▏"),
                    Style::default()
                        .fg(theme.border_accent)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
        }
        _ => {
            let items = prefs.items(settings);
            if items.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  No matching settings.",
                    Style::default().fg(theme.dim),
                )));
            } else {
                let active_idx = prefs.row_idx.min(items.len() - 1);
                for (idx, item) in items.iter().enumerate() {
                    let sel = idx == active_idx;
                    let prefix = if sel { theme.cursor } else { "  " };
                    let lbl_style = if sel {
                        Style::default()
                            .fg(theme.accent)
                            .bg(theme.selected_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text)
                    };
                    lines.push(Line::from(vec![
                        Span::styled(format!("  {prefix}{:<30}", item.label), lbl_style),
                        Span::styled(
                            format!(" {}", item.value),
                            Style::default().fg(theme.border_accent),
                        ),
                    ]));
                }
                lines.push(Line::raw(""));
                if let Some(focused) = items.get(active_idx) {
                    lines.push(Line::from(Span::styled(
                        format!("  {}", focused.description),
                        Style::default().fg(theme.dim),
                    )));
                }
            }
        }
    }

    // Live theme + compact number + sparkline preview footer (`omp.prefs.preview.status`)
    lines.push(Line::raw(""));
    let sample_pts = if settings.compact_numbers {
        "1M / 1.25M pts"
    } else {
        "1000000 / 1250000 pts"
    };
    let spark_preview = if theme.ascii_symbols {
        "_.-=+*#@"
    } else {
        "▁▂▃▄▅▆▇█"
    };
    let mut prev_spans = vec![
        Span::styled("  Preview: ", Style::default().fg(theme.dim)),
        Span::styled(
            format!("{} OK  ", theme.dot),
            Style::default().fg(theme.success),
        ),
        Span::styled(
            format!("{} Warn  ", theme.dot),
            Style::default().fg(theme.warning),
        ),
        Span::styled(
            format!("{} Exh   ", theme.dot),
            Style::default().fg(theme.error),
        ),
    ];
    prev_spans.extend(render_meter_spans(
        0.72,
        0.28,
        12,
        &settings.meter_style,
        theme,
        false,
    ));
    prev_spans.push(Span::styled(
        format!("  {sample_pts}  "),
        Style::default().fg(theme.text),
    ));
    prev_spans.push(Span::styled(
        spark_preview,
        Style::default().fg(theme.accent),
    ));
    lines.push(Line::from(prev_spans));

    if let Some(note) = &prefs.notice {
        lines.push(Line::from(Span::styled(
            format!("  Notice: {note}"),
            Style::default().fg(theme.warning),
        )));
    }

    lines.push(Line::from(Span::styled(
        "  [←/→] Page   [↑/↓] Select   [Enter/Space] Edit/Toggle   [/] Search   [Esc] Close",
        Style::default().fg(theme.border_accent),
    )));

    let vlayout = resolve_viewport_layout(settings, f.area());
    let block = Block::default()
        .title(Span::styled(
            " Preferences (omp interactive config) ",
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .padding(vlayout.modal_pad)
        .border_style(Style::default().fg(theme.border));

    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        popup,
    );
}

fn centered_rect_pct(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}
