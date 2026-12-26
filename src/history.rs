use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::models::{ProviderKind, QueryStatus, UsageSnapshot};
use crate::providers::unix_to_rfc3339;

/// Eighth-block glyphs from `omp`'s `packages/tui/src/term/painters/chart.ts`.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub const SPARK_LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub const ASCII_LEVELS: [char; 8] = ['_', '.', '-', '=', '+', '*', '#', '@'];

/// One time-paired usage observation persisted by the background recording daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageSample {
    pub ts: i64,
    pub account_id: String,
    pub provider: ProviderKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rem_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bal_rem: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bal_used: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requests: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
}

/// Live heartbeat state written by the recording daemon (`usage_daemon.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonHeartbeat {
    pub pid: u32,
    pub started_at: i64,
    pub last_sample_at: i64,
    pub interval_secs: u64,
    pub samples_recorded: u64,
    pub mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryApiResponse {
    pub daemon_active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon: Option<DaemonHeartbeat>,
    pub since_ts: i64,
    pub now_ts: i64,
    pub samples: Vec<UsageSample>,
}

pub fn history_file_for(accounts_config_path: &Path) -> PathBuf {
    let base = accounts_config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    base.join("usage_history.jsonl")
}

pub fn daemon_state_file_for(accounts_config_path: &Path) -> PathBuf {
    let base = accounts_config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    base.join("usage_daemon.json")
}

pub fn sample_from_snapshot(snap: &UsageSnapshot, ts: i64) -> Option<UsageSample> {
    if !matches!(snap.status, QueryStatus::Ok) {
        return None;
    }
    let tightest_quota = snap
        .quotas
        .iter()
        .filter(|q| q.remaining_percent.is_some() || q.used_percent.is_some())
        .min_by(|a, b| {
            a.remaining_percent
                .unwrap_or(100.0)
                .partial_cmp(&b.remaining_percent.unwrap_or(100.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .or_else(|| snap.quotas.first());

    let rem_pct = tightest_quota.and_then(|q| q.remaining_percent);
    let used_pct = tightest_quota
        .and_then(|q| q.used_percent)
        .or_else(|| rem_pct.map(|r| (100.0 - r).clamp(0.0, 100.0)));

    let bal = snap.balances.first();
    let bal_rem = bal.and_then(|b| b.remaining);
    let bal_used = bal.and_then(|b| b.used);
    let currency = bal.map(|b| b.currency.clone());

    let requests = snap.tokens.as_ref().and_then(|t| t.requests);
    let tokens = snap
        .tokens
        .as_ref()
        .map(|t| t.input_tokens.saturating_add(t.output_tokens))
        .filter(|&sum| sum > 0);

    if used_pct.is_none()
        && rem_pct.is_none()
        && bal_rem.is_none()
        && bal_used.is_none()
        && requests.is_none()
        && tokens.is_none()
    {
        return None;
    }

    Some(UsageSample {
        ts,
        account_id: snap.account_id.clone(),
        provider: snap.provider,
        used_pct,
        rem_pct,
        bal_rem,
        bal_used,
        currency,
        requests,
        tokens,
    })
}

pub fn append_snapshots_to_history(
    history_path: &Path,
    snapshots: &[UsageSnapshot],
    ts: i64,
) -> Result<usize, String> {
    if let Some(parent) = history_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
        }
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(history_path)
        .map_err(|e| format!("failed opening {}: {e}", history_path.display()))?;

    let mut written = 0usize;
    for snap in snapshots {
        if let Some(sample) = sample_from_snapshot(snap, ts) {
            if let Ok(line) = serde_json::to_string(&sample) {
                writeln!(file, "{line}")
                    .map_err(|e| format!("failed writing {}: {e}", history_path.display()))?;
                written += 1;
            }
        }
    }
    Ok(written)
}

pub fn load_history_samples(
    history_path: &Path,
    since_ts: i64,
    account_id: Option<&str>,
) -> Vec<UsageSample> {
    let Ok(file) = File::open(history_path) else {
        return Vec::new();
    };
    let reader = BufReader::new(file);
    let mut out = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(sample) = serde_json::from_str::<UsageSample>(trimmed) {
            if sample.ts < since_ts {
                continue;
            }
            if let Some(target_id) = account_id.filter(|s| !s.is_empty()) {
                if sample.account_id != target_id {
                    continue;
                }
            }
            out.push(sample);
        }
    }
    out.sort_by_key(|s| s.ts);
    out
}

pub fn write_daemon_heartbeat(state_path: &Path, hb: &DaemonHeartbeat) -> Result<(), String> {
    if let Some(parent) = state_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
        }
    }
    let tmp = state_path.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(hb)
        .map_err(|e| format!("failed serializing daemon heartbeat: {e}"))?;
    std::fs::write(&tmp, body).map_err(|e| format!("failed writing {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, state_path)
        .map_err(|e| format!("failed updating {}: {e}", state_path.display()))
}

pub fn clear_daemon_heartbeat(state_path: &Path) {
    let _ = std::fs::remove_file(state_path);
}

pub fn read_active_daemon(state_path: &Path, now_secs: i64) -> Option<DaemonHeartbeat> {
    let text = std::fs::read_to_string(state_path).ok()?;
    let hb: DaemonHeartbeat = serde_json::from_str(&text).ok()?;
    let max_stale = (hb.interval_secs as i64).saturating_mul(3).max(180);
    if now_secs.saturating_sub(hb.last_sample_at) > max_stale {
        return None;
    }
    Some(hb)
}

/// Primary numeric metric for a `UsageSample`: prefers `used_pct` (`0..=100%`), else `bal_rem`,
/// else `bal_used`, else `tokens`/`requests`.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn sample_metric_value(sample: &UsageSample) -> Option<(f64, &'static str, bool)> {
    if let Some(up) = sample.used_pct {
        return Some((up, "% used", true));
    }
    if let Some(rem) = sample.bal_rem {
        return Some((rem, "balance", false));
    }
    if let Some(used) = sample.bal_used {
        return Some((used, "spent", false));
    }
    if let Some(tok) = sample.tokens {
        return Some((tok as f64, "tok", false));
    }
    sample.requests.map(|r| (r as f64, "reqs", false))
}

/// `omp`'s `peakBuckets`: buckets `(ts, value)` pairs across `[since, now]` into `width` cells,
/// keeping the peak value in each cell (`None` for time buckets with no sample).
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn peak_buckets(points: &[(i64, f64)], since: i64, now: i64, width: usize) -> Vec<Option<f64>> {
    let mut out = vec![None; width];
    let span = now - since;
    if width == 0 || span <= 0 {
        return out;
    }
    for &(at, value) in points {
        if at < since || at > now || !value.is_finite() {
            continue;
        }
        let frac = (at - since) as f64 / span as f64;
        let idx = ((frac * width as f64).floor() as usize).min(width - 1);
        out[idx] = Some(match out[idx] {
            Some(prev) => prev.max(value),
            None => value,
        });
    }
    out
}

/// Renders a single-row sparkline (`▁`..`█`) from `buckets`, matching `omp`'s `sparkline()`.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn render_sparkline(
    buckets: &[Option<f64>],
    min_val: f64,
    max_val: f64,
    ascii: bool,
) -> String {
    let glyphs = if ascii { &ASCII_LEVELS } else { &SPARK_LEVELS };
    let hi = if max_val > min_val {
        max_val
    } else {
        buckets
            .iter()
            .flatten()
            .copied()
            .fold(min_val, f64::max)
            .max(min_val + 1.0)
    };
    let mut out = String::with_capacity(buckets.len() * 3);
    for cell in buckets {
        match cell {
            None => out.push('·'),
            Some(v) => {
                let frac = ((v - min_val) / (hi - min_val)).clamp(0.0, 1.0);
                let idx = ((frac * glyphs.len() as f64).floor() as usize).min(glyphs.len() - 1);
                out.push(glyphs[idx]);
            }
        }
    }
    out
}

/// Multi-row eighth-block bar chart (`paintBars` from `omp`'s `chart.ts`), with optional
/// dashed horizontal mark row (`┄`).
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn render_eighth_block_bars(
    buckets: &[Option<f64>],
    height: usize,
    min_val: f64,
    max_val: f64,
    mark_val: Option<f64>,
    ascii: bool,
) -> Vec<String> {
    if height == 0 || buckets.is_empty() {
        return Vec::new();
    }
    let glyphs = if ascii { &ASCII_LEVELS } else { &SPARK_LEVELS };
    let hi = if max_val > min_val {
        max_val
    } else {
        buckets
            .iter()
            .flatten()
            .copied()
            .fold(min_val, f64::max)
            .max(min_val + 1.0)
    };

    let eighths: Vec<Option<usize>> = buckets
        .iter()
        .map(|opt| {
            opt.map(|v| {
                let frac = ((v - min_val) / (hi - min_val)).clamp(0.0, 1.0);
                (frac * (height * 8) as f64).round() as usize
            })
        })
        .collect();

    let mark_row = mark_val.and_then(|mv| {
        if mv < min_val || mv > hi {
            None
        } else {
            let frac = ((mv - min_val) / (hi - min_val)).clamp(0.0, 1.0);
            let from_bottom = ((frac * height as f64).floor() as usize).min(height - 1);
            Some(height - 1 - from_bottom)
        }
    });

    let mark_char = if ascii { '-' } else { '┄' };
    let mut rows = Vec::with_capacity(height);
    for row in 0..height {
        let floor = (height - 1 - row) * 8;
        let mut line = String::with_capacity(buckets.len() * 3);
        for cell in &eighths {
            let fill = cell.map(|e| e.saturating_sub(floor).min(8)).unwrap_or(0);
            if fill == 0 {
                if mark_row == Some(row) {
                    line.push(mark_char);
                } else {
                    line.push(' ');
                }
            } else {
                line.push(glyphs[fill - 1]);
            }
        }
        rows.push(line);
    }
    rows
}

/// Width-fitted 7-day × N-week Activity Calendar (`buildCalendar` from `omp /usage`).
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub struct ActivityCalendar {
    pub weeks: usize,
    pub month_labels: Vec<Option<&'static str>>,
    /// `cells[weekday_mon_0..7][week_0..weeks]` -> `None` (future), `Some(0)` (idle), `Some(1..=4)` (intensity)
    pub cells: Vec<Vec<Option<u8>>>,
    pub active_days: usize,
    pub total_samples: usize,
}

#[cfg_attr(not(feature = "tui"), allow(dead_code))]
const MONTH_ABBR: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn build_activity_calendar(
    samples: &[UsageSample],
    weeks: usize,
    now_secs: i64,
) -> ActivityCalendar {
    let safe_weeks = weeks.clamp(4, 53);
    let today_days = now_secs.div_euclid(86_400);
    // 1970-01-01 was a Thursday (Monday = 0 -> (days + 3) % 7)
    let today_weekday = (today_days + 3).rem_euclid(7) as usize;
    let current_week_monday = today_days - today_weekday as i64;
    let start_monday = current_week_monday - ((safe_weeks as i64 - 1) * 7);

    let mut counts_by_day: HashMap<i64, usize> = HashMap::new();
    for s in samples {
        let d = s.ts.div_euclid(86_400);
        if d >= start_monday && d <= today_days {
            *counts_by_day.entry(d).or_insert(0) += 1;
        }
    }

    let max_count = counts_by_day.values().copied().max().unwrap_or(0);
    let mut cells = vec![vec![None; safe_weeks]; 7];
    let mut month_labels = vec![None; safe_weeks];
    let mut prev_month: Option<usize> = None;

    for wk in 0..safe_weeks {
        let mon_day = start_monday + (wk as i64 * 7);
        let iso = unix_to_rfc3339(mon_day * 86_400);
        if let Some(m) = iso
            .get(5..7)
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&m| (1..=12).contains(&m))
        {
            if prev_month != Some(m) {
                month_labels[wk] = Some(MONTH_ABBR[m - 1]);
                prev_month = Some(m);
            }
        }

        for (dow, day_row) in cells.iter_mut().enumerate() {
            let day = mon_day + dow as i64;
            if day > today_days {
                day_row[wk] = None;
            } else {
                let c = counts_by_day.get(&day).copied().unwrap_or(0);
                let level = if c == 0 || max_count == 0 {
                    0
                } else {
                    let ratio = c as f64 / max_count as f64;
                    if ratio <= 0.25 {
                        1
                    } else if ratio <= 0.50 {
                        2
                    } else if ratio <= 0.75 {
                        3
                    } else {
                        4
                    }
                };
                day_row[wk] = Some(level);
            }
        }
    }

    ActivityCalendar {
        weeks: safe_weeks,
        month_labels,
        cells,
        active_days: counts_by_day.len(),
        total_samples: counts_by_day.values().sum(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_time_series_and_renders_eighth_block_graph() {
        let pts = vec![(1_000, 15.0), (1_250, 45.0), (1_600, 82.0), (1_950, 95.0)];
        let buckets = peak_buckets(&pts, 1_000, 2_000, 8);
        assert_eq!(buckets.len(), 8);
        assert_eq!(buckets[0], Some(15.0));
        assert_eq!(buckets[7], Some(95.0));

        let spark = render_sparkline(&buckets, 0.0, 100.0, false);
        assert_eq!(spark.chars().count(), 8);

        let bars = render_eighth_block_bars(&buckets, 4, 0.0, 100.0, Some(80.0), false);
        assert_eq!(bars.len(), 4);
    }

    #[test]
    fn persists_and_reads_daemon_heartbeat_and_history_jsonl() {
        let tmp_dir =
            std::env::temp_dir().join(format!("llm_usage_hist_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let cfg = tmp_dir.join("accounts.toml");
        let hist = history_file_for(&cfg);
        let state = daemon_state_file_for(&cfg);

        let mut snap = UsageSnapshot::ok(
            "agy".to_string(),
            ProviderKind::Antigravity,
            "Primary".to_string(),
            "agy usage --json",
            "2026-12-26T00:00:00Z".to_string(),
        );
        snap.quotas.push(crate::models::QuotaWindow {
            name: "Gemini · 5h".to_string(),
            used_percent: Some(32.0),
            remaining_percent: Some(68.0),
            used: None,
            limit: None,
            unit: Some("percent".to_string()),
            resets_at: None,
        });

        let written = append_snapshots_to_history(&hist, &[snap], 1_798_200_000).unwrap();
        assert_eq!(written, 1);

        let loaded = load_history_samples(&hist, 1_798_100_000, Some("agy"));
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].used_pct, Some(32.0));

        let hb = DaemonHeartbeat {
            pid: std::process::id(),
            started_at: 1_798_200_000,
            last_sample_at: 1_798_200_010,
            interval_secs: 300,
            samples_recorded: 1,
            mode: "daemon".to_string(),
        };
        write_daemon_heartbeat(&state, &hb).unwrap();
        assert!(read_active_daemon(&state, 1_798_200_100).is_some());
        assert!(read_active_daemon(&state, 1_798_202_000).is_none());

        clear_daemon_heartbeat(&state);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
