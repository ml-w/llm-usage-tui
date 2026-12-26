use std::collections::BTreeMap;

use reqwest::header::HeaderMap;
use reqwest::Client;
use serde_json::{json, Value};

use crate::config::AccountConfig;
use crate::models::{
    civil_to_days, format_compact_number, parse_compact_number, BalanceInfo, ProviderKind,
    QuotaWindow, TokenUsage, UsageSnapshot,
};
use crate::providers::copilot::fetch_via_omp_cli;
use crate::providers::{now_unix_secs, parse_json_response, unix_to_rfc3339, value_as_f64};

const DEFAULT_POE_BASE_URL: &str = "https://api.poe.com";

/// Queries Poe point balance, plan total points, plan reset date, and 30-day usage history:
/// - `GET {base_url}/usage/current_balance` (`current_point_balance` + plan total / reset metadata)
/// - `GET {base_url}/usage/points_history?limit={history_limit}` (`data[].cost_points`, `cost_usd`, `bot_name`)
/// - Optional `subscription_url` (for custom/proxied Poe subscription metadata endpoints)
///
/// Displays point figures in compact short form (e.g. `1.25M`, `660K`).
/// Also supports `mode = "omp"` to delegate to `omp usage --provider poe --json`.
pub async fn fetch(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let mode = account
        .auth_str("mode")
        .ok()
        .flatten()
        .unwrap_or_else(|| "api".to_string());

    if mode.eq_ignore_ascii_case("omp") {
        return fetch_via_omp_cli(account, ProviderKind::Poe, "poe", now).await;
    }

    let base_url = account
        .auth_str("base_url")
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_POE_BASE_URL.to_string());
    let base = base_url.trim_end_matches('/');
    let balance_url = format!("{base}/usage/current_balance");
    let method = format!("GET {base}/usage/{{current_balance,points_history}}");

    let api_key = match resolve_poe_api_key(account) {
        Ok(k) => k,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Poe,
                account.effective_label(),
                &method,
                now,
                e,
            );
        }
    };

    let history_limit = account.auth_u64("history_limit", 50).clamp(1, 100);
    let history_url = format!("{base}/usage/points_history?limit={history_limit}");
    let sub_url_opt = account
        .auth_str("subscription_url")
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty());

    let bal_fut = async {
        let resp = client
            .get(&balance_url)
            .bearer_auth(&api_key)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| format!("current_balance request failed: {e}"))?;
        let headers = resp.headers().clone();
        let json = parse_json_response(resp).await?;
        Ok::<(Value, HeaderMap), String>((json, headers))
    };

    let hist_fut = async {
        let resp = client
            .get(&history_url)
            .bearer_auth(&api_key)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| format!("points_history request failed: {e}"))?;
        parse_json_response(resp).await
    };

    let sub_fut = async {
        let sub_url = sub_url_opt.as_deref()?;
        let resp = client
            .get(sub_url)
            .bearer_auth(&api_key)
            .header("Accept", "application/json")
            .send()
            .await
            .ok()?;
        parse_json_response(resp).await.ok()
    };

    let (bal_res, hist_res, sub_json) = tokio::join!(bal_fut, hist_fut, sub_fut);

    let (bal_json, bal_headers) = match bal_res {
        Ok(pair) => pair,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Poe,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Poe,
        account.effective_label(),
        method,
        now,
    );

    let now_secs = now_unix_secs();
    let plan_total = extract_poe_plan_total(account, &bal_json, sub_json.as_ref(), &bal_headers);
    let plan_reset = extract_poe_reset_date(
        account,
        &bal_json,
        sub_json.as_ref(),
        &bal_headers,
        now_secs,
    );
    let plan_name = extract_poe_plan_name(account, &bal_json, sub_json.as_ref(), plan_total);

    snap.plan = plan_name;
    populate_poe_snapshot(
        &mut snap,
        &bal_json,
        hist_res.ok().as_ref(),
        plan_total,
        plan_reset,
    );
    snap
}

fn resolve_poe_api_key(account: &AccountConfig) -> Result<String, String> {
    if let Some(k) = account
        .auth_str("api_key")?
        .or(account.auth_str("token")?)
        .filter(|s| !s.trim().is_empty())
    {
        return Ok(k);
    }
    if let Ok(env_key) = std::env::var("POE_API_KEY") {
        if !env_key.trim().is_empty() {
            return Ok(env_key.trim().to_string());
        }
    }
    Err("missing Poe API key: set `auth.api_key = \"env:POE_API_KEY\"` (or `.config:POE_API_KEY` from https://poe.com/api/keys)".to_string())
}

fn read_auth_number(account: &AccountConfig, keys: &[&str]) -> Option<f64> {
    for key in keys {
        if let Some(val) = account.auth.get(*key) {
            if let Some(f) = val
                .as_float()
                .or_else(|| val.as_integer().map(|i| i as f64))
            {
                if f > 0.0 {
                    return Some(f);
                }
            }
        }
        if let Ok(Some(s)) = account.auth_str(key) {
            if let Some(parsed) = parse_compact_number(&s) {
                if parsed > 0.0 {
                    return Some(parsed);
                }
            }
        }
    }
    None
}

fn tier_default_points(tier: &str) -> Option<f64> {
    match tier.trim().to_ascii_lowercase().as_str() {
        "free" => Some(300.0),
        "starter" | "daily_10k" => Some(10_000.0),
        "plan" | "660k" | "monthly_660k" => Some(660_000.0),
        "standard" | "monthly" | "1m" => Some(1_000_000.0),
        "1.25m" => Some(1_250_000.0),
        "pro" | "2.5m" => Some(2_500_000.0),
        "5m" => Some(5_000_000.0),
        "ultra" | "12.5m" => Some(12_500_000.0),
        _ => parse_compact_number(tier).filter(|&n| n > 0.0),
    }
}

fn find_json_number(v: &Value, keys: &[&str]) -> Option<f64> {
    for k in keys {
        if let Some(cur) = crate::providers::custom::extract_json_path(v, k) {
            if let Some(n) =
                value_as_f64(cur).or_else(|| cur.as_str().and_then(parse_compact_number))
            {
                if n > 0.0 {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn normalize_timestamp_value(v: &Value) -> Option<String> {
    if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(num) = s.parse::<i64>() {
            return epoch_any_precision_to_rfc3339(num);
        }
        if s.len() == 10 && s.as_bytes().get(4) == Some(&b'-') && s.as_bytes().get(7) == Some(&b'-')
        {
            return Some(format!("{s}T00:00:00Z"));
        }
        return Some(s.to_string());
    }
    if let Some(n) = v.as_i64() {
        return epoch_any_precision_to_rfc3339(n);
    }
    if let Some(f) = v.as_f64() {
        return epoch_any_precision_to_rfc3339(f as i64);
    }
    None
}

fn epoch_any_precision_to_rfc3339(raw: i64) -> Option<String> {
    if raw <= 0 {
        return None;
    }
    // Poe timestamps are often microseconds (`> 10^14`) or milliseconds (`> 10^11`).
    let secs = if raw > 100_000_000_000_000 {
        raw / 1_000_000
    } else if raw > 100_000_000_000 {
        raw / 1_000
    } else {
        raw
    };
    (secs > 1_000_000_000).then(|| unix_to_rfc3339(secs))
}

fn find_json_timestamp(v: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(cur) = crate::providers::custom::extract_json_path(v, k) {
            if let Some(ts) = normalize_timestamp_value(cur) {
                return Some(ts);
            }
        }
    }
    None
}

fn extract_poe_plan_total(
    account: &AccountConfig,
    bal_json: &Value,
    sub_json: Option<&Value>,
    headers: &HeaderMap,
) -> Option<f64> {
    let json_keys = &[
        "plan_total_points",
        "plan_point_limit",
        "total_point_limit",
        "monthly_point_limit",
        "daily_point_limit",
        "point_limit",
        "total_points",
        "allotted_point_balance",
        "allottedPointBalance",
        "totalPointLimit",
        "monthlyPointLimit",
        "defaultPointLimit",
        "subscription.plan_total_points",
        "subscription.total_points",
        "subscription.point_limit",
        "plan.total_points",
        "plan.point_limit",
        "messagePointInfo.totalPointLimit",
        "messagePointInfo.allottedPointBalance",
        "data.viewer.messagePointInfo.totalPointLimit",
        "data.viewer.messagePointInfo.allottedPointBalance",
    ];

    if let Some(n) = find_json_number(bal_json, json_keys) {
        return Some(n);
    }
    if let Some(sub) = sub_json {
        if let Some(n) = find_json_number(sub, json_keys) {
            return Some(n);
        }
    }
    for hdr in [
        "x-poe-plan-points",
        "x-poe-point-limit",
        "x-ratelimit-limit-points",
    ] {
        if let Some(val) = headers
            .get(hdr)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_compact_number)
        {
            if val > 0.0 {
                return Some(val);
            }
        }
    }
    if let Some(cfg_num) = read_auth_number(
        account,
        &[
            "plan_total_points",
            "point_limit",
            "plan_points",
            "monthly_points",
        ],
    ) {
        return Some(cfg_num);
    }
    if let Ok(Some(tier)) = account
        .auth_str("plan_tier")
        .or_else(|_| account.auth_str("plan"))
    {
        if let Some(t) = tier_default_points(&tier) {
            return Some(t);
        }
    }
    None
}

fn extract_poe_reset_date(
    account: &AccountConfig,
    bal_json: &Value,
    sub_json: Option<&Value>,
    headers: &HeaderMap,
    now_secs: i64,
) -> Option<String> {
    let ts_keys = &[
        "plan_reset_date",
        "plan_reset_at",
        "reset_time",
        "resets_at",
        "reset_at",
        "next_reset_at",
        "next_reset_time",
        "point_reset_time",
        "points_reset_at",
        "message_point_reset_time",
        "messagePointResetTime",
        "billing_cycle_reset_at",
        "current_period_end",
        "renews_at",
        "subscription.current_period_end",
        "subscription.renews_at",
        "subscription.reset_time",
        "subscription.resets_at",
        "plan.resets_at",
        "plan.reset_time",
        "messagePointInfo.messagePointResetTime",
        "data.viewer.messagePointInfo.messagePointResetTime",
    ];

    if let Some(ts) = find_json_timestamp(bal_json, ts_keys) {
        return Some(ts);
    }
    if let Some(sub) = sub_json {
        if let Some(ts) = find_json_timestamp(sub, ts_keys) {
            return Some(ts);
        }
    }
    for hdr in [
        "x-poe-reset-at",
        "x-poe-reset-time",
        "x-ratelimit-reset-points",
    ] {
        if let Some(raw) = headers.get(hdr).and_then(|v| v.to_str().ok()) {
            if let Some(ts) = normalize_timestamp_value(&Value::String(raw.to_string())) {
                return Some(ts);
            }
        }
    }

    for cfg_key in ["plan_reset_date", "reset_at", "resets_at"] {
        if let Ok(Some(raw)) = account.auth_str(cfg_key) {
            if let Some(ts) = normalize_timestamp_value(&Value::String(raw)) {
                return Some(ts);
            }
        }
    }

    // Compute next reset UTC timestamp from `reset_day` (1..=31) or `reset_cycle` ("daily" | "monthly")
    let reset_day = account.auth_u64("reset_day", 0).max(
        account
            .auth_str("reset_day")
            .ok()
            .flatten()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0),
    );
    if (1..=31).contains(&reset_day) {
        return Some(next_monthly_reset_rfc3339(now_secs, reset_day as u32));
    }

    if let Ok(Some(cycle)) = account.auth_str("reset_cycle") {
        match cycle.trim().to_ascii_lowercase().as_str() {
            "daily" | "day" | "24h" => {
                let next_midnight = ((now_secs.div_euclid(86_400)) + 1) * 86_400;
                return Some(unix_to_rfc3339(next_midnight));
            }
            "monthly" | "month" => {
                return Some(next_monthly_reset_rfc3339(now_secs, 1));
            }
            _ => {}
        }
    }

    None
}

fn next_monthly_reset_rfc3339(now_secs: i64, target_day: u32) -> String {
    let cur_iso = unix_to_rfc3339(now_secs);
    let year: i64 = cur_iso
        .get(0..4)
        .and_then(|s| s.parse().ok())
        .unwrap_or(2026);
    let month: u32 = cur_iso.get(5..7).and_then(|s| s.parse().ok()).unwrap_or(1);

    let clamped_this = target_day.min(days_in_month(year, month));
    let candidate_this = civil_to_days(year, month, clamped_this) * 86_400;
    if candidate_this > now_secs {
        return unix_to_rfc3339(candidate_this);
    }

    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let clamped_next = target_day.min(days_in_month(ny, nm));
    unix_to_rfc3339(civil_to_days(ny, nm, clamped_next) * 86_400)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

fn extract_poe_plan_name(
    account: &AccountConfig,
    bal_json: &Value,
    sub_json: Option<&Value>,
    plan_total: Option<f64>,
) -> Option<String> {
    for src in [Some(bal_json), sub_json].into_iter().flatten() {
        for key in [
            "plan_name",
            "plan",
            "tier",
            "subscription.plan_name",
            "subscription.tier",
        ] {
            if let Some(s) = crate::providers::custom::extract_json_path(src, key)
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                return Some(s.to_string());
            }
        }
    }
    if let Ok(Some(tier)) = account
        .auth_str("plan_tier")
        .or_else(|_| account.auth_str("plan"))
    {
        if !tier.trim().is_empty() {
            return Some(tier);
        }
    }
    plan_total.map(|tot| format!("{} pts plan", format_compact_number(tot)))
}

pub fn populate_poe_snapshot(
    snap: &mut UsageSnapshot,
    bal_json: &Value,
    hist_json: Option<&Value>,
    plan_total: Option<f64>,
    plan_reset: Option<String>,
) {
    let remaining_points = find_json_number(
        bal_json,
        &[
            "current_point_balance",
            "message_point_balance",
            "messagePointBalance",
            "remaining_points",
            "balance",
            "data.viewer.messagePointInfo.messagePointBalance",
        ],
    )
    .or_else(|| bal_json.get("current_point_balance").and_then(value_as_f64));

    let mut recent_points_used: Option<f64> = None;
    let mut recent_usd_used = 0.0_f64;
    let mut has_usd = false;
    let mut query_count: Option<u64> = None;
    let mut by_bot: BTreeMap<String, u64> = BTreeMap::new();

    if let Some(hist) = hist_json {
        if let Some(entries) = hist.get("data").and_then(|v| v.as_array()) {
            query_count = Some(entries.len() as u64);
            let mut pts_sum = 0.0_f64;
            for entry in entries {
                if let Some(pts) = entry.get("cost_points").and_then(value_as_f64) {
                    pts_sum += pts;
                    if let Some(bot) = entry.get("bot_name").and_then(|v| v.as_str()) {
                        *by_bot.entry(bot.to_string()).or_insert(0) += pts.round() as u64;
                    }
                }
                if let Some(usd) = entry.get("cost_usd").and_then(value_as_f64) {
                    recent_usd_used += usd;
                    has_usd = true;
                }
            }
            if !entries.is_empty() {
                recent_points_used = Some(pts_sum);
            }
        }
    }

    let derived_used = match (plan_total, remaining_points) {
        (Some(tot), Some(rem)) => Some((tot - rem).max(0.0)),
        _ => recent_points_used,
    };

    if remaining_points.is_some() || derived_used.is_some() || plan_total.is_some() {
        snap.balances.push(BalanceInfo {
            currency: "POINTS".to_string(),
            remaining: remaining_points,
            used: derived_used,
            total: plan_total,
            period: plan_reset
                .clone()
                .or_else(|| recent_points_used.map(|_| "recent_history".to_string())),
        });
    }

    if has_usd && recent_usd_used > 0.0 {
        snap.balances.push(BalanceInfo {
            currency: "USD".to_string(),
            remaining: None,
            used: Some(recent_usd_used),
            total: None,
            period: Some("recent_history".to_string()),
        });
    }

    // Percentage quota bar with short-form `rem / total` label (e.g. `980K / 1.25M`) and reset timestamp
    if let (Some(rem), Some(limit)) = (remaining_points, plan_total) {
        if limit > 0.0 {
            let rem_pct = ((rem / limit) * 100.0).clamp(0.0, 100.0);
            let label = format!(
                "Points ({}/{})",
                format_compact_number(rem),
                format_compact_number(limit)
            );
            snap.quotas.push(QuotaWindow {
                name: label,
                used_percent: Some((100.0 - rem_pct).clamp(0.0, 100.0)),
                remaining_percent: Some(rem_pct),
                used: Some((limit - rem).max(0.0)),
                limit: Some(limit),
                unit: Some("points".to_string()),
                resets_at: plan_reset.clone(),
            });
        }
    } else if remaining_points.is_some() && plan_reset.is_some() {
        // Even without a plan total, surface the plan reset timestamp
        let rem = remaining_points.unwrap_or(0.0);
        snap.quotas.push(QuotaWindow {
            name: format!("Points ({})", format_compact_number(rem)),
            used_percent: None,
            remaining_percent: None,
            used: recent_points_used,
            limit: None,
            unit: Some("points".to_string()),
            resets_at: plan_reset.clone(),
        });
    }

    if let Some(reqs) = query_count.filter(|&c| c > 0) {
        snap.tokens = Some(TokenUsage {
            input_tokens: 0,
            output_tokens: 0,
            cached_input_tokens: None,
            requests: Some(reqs),
            period: Some("recent_history".to_string()),
        });
    }

    snap.details = Some(json!({
        "current_point_balance": remaining_points,
        "remaining_short": remaining_points.map(format_compact_number),
        "plan_total_points": plan_total,
        "plan_total_short": plan_total.map(format_compact_number),
        "plan_reset_at": plan_reset,
        "recent_points_used": recent_points_used,
        "recent_points_used_short": recent_points_used.map(format_compact_number),
        "recent_queries_sampled": query_count,
        "recent_points_by_bot": by_bot,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::QueryStatus;
    use crate::providers::fetch_account_usage;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::get;
    use axum::{Json, Router};

    #[test]
    fn formats_and_parses_short_form_point_numbers() {
        assert_eq!(format_compact_number(1_250_000.0), "1.25M");
        assert_eq!(format_compact_number(1_000_000.0), "1M");
        assert_eq!(format_compact_number(660_000.0), "660K");
        assert_eq!(format_compact_number(12_500.0), "12.5K");
        assert_eq!(format_compact_number(300.0), "300");
        assert_eq!(parse_compact_number("1.25M"), Some(1_250_000.0));
        assert_eq!(parse_compact_number("660K"), Some(660_000.0));
    }

    #[tokio::test]
    async fn queries_poe_balance_plan_total_reset_date_and_short_form() {
        let app = Router::new()
            .route(
                "/usage/current_balance",
                get(|headers: HeaderMap| async move {
                    let auth = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if auth != "Bearer poe-live-key-123" {
                        return (
                            StatusCode::UNAUTHORIZED,
                            Json(json!({ "error": { "message": "Incorrect API key" } })),
                        );
                    }
                    (
                        StatusCode::OK,
                        Json(json!({
                            "current_point_balance": 1_000_000,
                            "plan_total_points": 1_250_000,
                            "reset_time": "2027-01-15T00:00:00Z"
                        })),
                    )
                }),
            )
            .route(
                "/usage/points_history",
                get(|| async move {
                    (
                        StatusCode::OK,
                        Json(json!({
                            "has_more": false,
                            "length": 2,
                            "data": [
                                {
                                    "creation_time": 1_766_592_000_000_000_i64,
                                    "bot_name": "Claude-3.7-Sonnet",
                                    "query_id": "q1",
                                    "usage_type": "API",
                                    "cost_points": 350,
                                    "cost_usd": "0.0105"
                                },
                                {
                                    "creation_time": 1_766_591_000_000_000_i64,
                                    "bot_name": "GPT-5",
                                    "query_id": "q2",
                                    "usage_type": "Chat",
                                    "cost_points": 650,
                                    "cost_usd": "0.0195"
                                }
                            ]
                        })),
                    )
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let mut auth = BTreeMap::new();
        auth.insert(
            "api_key".to_string(),
            toml::Value::String("poe-live-key-123".to_string()),
        );
        auth.insert(
            "base_url".to_string(),
            toml::Value::String(format!("http://{addr}")),
        );

        let account = AccountConfig {
            id: "poe-main".to_string(),
            provider: ProviderKind::Poe,
            label: "Poe Subscription".to_string(),
            enabled: true,
            cache_ttl_secs: 120,
            auth,
            base_dir: None,
        };

        let client = Client::new();
        let snap = fetch_account_usage(&client, &account).await;
        assert!(
            matches!(snap.status, QueryStatus::Ok),
            "err: {:?}",
            snap.error
        );
        assert_eq!(snap.balances[0].currency, "POINTS");
        assert_eq!(snap.balances[0].remaining, Some(1_000_000.0));
        assert_eq!(snap.balances[0].total, Some(1_250_000.0));
        assert_eq!(snap.balances[0].used, Some(250_000.0));
        assert_eq!(snap.quotas.len(), 1);
        assert_eq!(snap.quotas[0].name, "Points (1M/1.25M)");
        assert_eq!(snap.quotas[0].remaining_percent, Some(80.0));
        assert_eq!(
            snap.quotas[0].resets_at.as_deref(),
            Some("2027-01-15T00:00:00Z")
        );
        assert_eq!(
            snap.details
                .as_ref()
                .and_then(|d| d.get("plan_total_short"))
                .and_then(|v| v.as_str()),
            Some("1.25M")
        );
    }
}
