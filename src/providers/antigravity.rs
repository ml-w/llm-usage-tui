use std::path::PathBuf;
use std::time::Duration;

use reqwest::Client;
use serde_json::{json, Value};
use tokio::process::Command;
use tokio::time::timeout;

use crate::config::AccountConfig;
use crate::models::{BalanceInfo, ProviderKind, QuotaWindow, UsageSnapshot};
use crate::providers::{parse_json_response, value_as_f64};

const FETCH_MODELS_URL: &str =
    "https://cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels";

/// Queries Google Antigravity usage via:
/// - `mode = "cli"` (default): Official Antigravity CLI `agy usage --json`
///   (with automatic fallback to `agy -p "/usage" --output-format json`).
///   Supports optional `binary` path and `home_dir` override for multi-account isolation.
/// - `mode = "oauth"`: Direct OAuth call to `cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels`.
pub async fn fetch(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let mode = account
        .auth_str("mode")
        .ok()
        .flatten()
        .unwrap_or_else(|| "cli".to_string());

    match mode.as_str() {
        "cli" => fetch_via_agy_cli(account, now).await,
        "oauth" => fetch_via_oauth(client, account, now).await,
        other => UsageSnapshot::err(
            account.id.clone(),
            ProviderKind::Antigravity,
            account.effective_label(),
            "antigravity",
            now,
            format!("unsupported antigravity auth.mode `{other}` (use `cli` or `oauth`)"),
        ),
    }
}

fn resolve_agy_binary(configured: &str, home_override: Option<&str>) -> String {
    let expanded = AccountConfig::expand_tilde(configured);
    if configured.contains('/') {
        return expanded.to_string_lossy().into_owned();
    }

    // Check PATH first, then standard Antigravity installer paths (`~/.local/bin/agy`).
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(configured);
            if cand.is_file() {
                return cand.to_string_lossy().into_owned();
            }
        }
    }

    let home = home_override
        .map(PathBuf::from)
        .or_else(|| std::env::var("HOME").ok().map(PathBuf::from));
    if let Some(h) = home {
        for rel in [".local/bin/agy", ".antigravity/bin/agy"] {
            let cand = h.join(rel);
            if cand.is_file() {
                return cand.to_string_lossy().into_owned();
            }
        }
    }

    let app_cand = PathBuf::from("/Applications/Antigravity.app/Contents/Resources/app/bin/agy");
    if app_cand.is_file() {
        return app_cand.to_string_lossy().into_owned();
    }

    configured.to_string()
}

async fn run_agy_command(
    binary: &str,
    args: &[&str],
    account: &AccountConfig,
    timeout_secs: u64,
) -> Result<std::process::Output, String> {
    let mut cmd = Command::new(binary);
    cmd.args(args);

    if let Ok(Some(home_dir)) = account.auth_str("home_dir") {
        let expanded = AccountConfig::expand_tilde(&home_dir);
        cmd.env("HOME", &expanded);
    }
    if let Ok(Some(config_dir)) = account.auth_str("xdg_config_home") {
        let expanded = AccountConfig::expand_tilde(&config_dir);
        cmd.env("XDG_CONFIG_HOME", &expanded);
    }

    match timeout(Duration::from_secs(timeout_secs), cmd.output()).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(format!(
            "failed to execute `{binary} {}`: {e}",
            args.join(" ")
        )),
        Err(_) => Err(format!(
            "`{binary} {}` timed out after {timeout_secs}s",
            args.join(" ")
        )),
    }
}

async fn fetch_via_agy_cli(account: &AccountConfig, now: String) -> UsageSnapshot {
    let mut method = "agy usage --json";
    let configured_bin = match account.auth_str("binary") {
        Ok(Some(b)) if !b.trim().is_empty() => b,
        Ok(_) => "agy".to_string(),
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Antigravity,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let home_override = account.auth_str("home_dir").ok().flatten();
    let binary = resolve_agy_binary(&configured_bin, home_override.as_deref());
    let timeout_secs = account.auth_u64("timeout_secs", 35);

    let mut output =
        match run_agy_command(&binary, &["usage", "--json"], account, timeout_secs).await {
            Ok(out) => out,
            Err(e) => {
                return UsageSnapshot::err(
                    account.id.clone(),
                    ProviderKind::Antigravity,
                    account.effective_label(),
                    method,
                    now,
                    e,
                );
            }
        };

    // Older `agy` CLI builds (e.g. 1.2.x) expand `/usage` via print mode rather than `agy usage`.
    if !output.status.success() {
        if let Ok(fallback_out) = run_agy_command(
            &binary,
            &["-p", "/usage", "--output-format", "json"],
            account,
            timeout_secs,
        )
        .await
        {
            if fallback_out.status.success() {
                method = "agy -p \"/usage\" --output-format json";
                output = fallback_out;
            }
        }
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let msg = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        return UsageSnapshot::err(
            account.id.clone(),
            ProviderKind::Antigravity,
            account.effective_label(),
            method,
            now,
            format!("`{binary}` exited with {}: {msg}", output.status),
        );
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: Value = match serde_json::from_str(stdout.trim()) {
        Ok(v) => v,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Antigravity,
                account.effective_label(),
                method,
                now,
                format!("failed to parse JSON from `{method}`: {e}"),
            );
        }
    };

    let mut snap = parse_agy_usage_json(
        account.id.clone(),
        account.effective_label(),
        method,
        now,
        parsed,
    );

    // Optional `/credits` query when `include_credits = true` in `[accounts.auth]`.
    let include_credits = account
        .auth
        .get("include_credits")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if include_credits && snap.balances.is_empty() {
        if let Ok(cred_out) = run_agy_command(
            &binary,
            &["-p", "/credits", "--output-format", "json"],
            account,
            timeout_secs,
        )
        .await
        {
            if cred_out.status.success() {
                let cred_txt = String::from_utf8_lossy(&cred_out.stdout);
                if let Ok(cred_json) = serde_json::from_str::<Value>(cred_txt.trim()) {
                    extract_agy_credits(&cred_json, &mut snap.balances);
                }
            }
        }
    }

    snap
}

/// Parses the JSON output of `agy usage --json` / `agy -p "/usage" --output-format json`.
///
/// Handles both:
/// 1. The official `agy` print-mode envelope:
///    `{ "status": "SUCCESS", "response": "...", "command": { "name": "usage", "data": { "groups": [ { "name": "...", "buckets": [...] } ] } } }`
/// 2. Direct/top-level `groups`, `buckets`, `models`, `quotas`, and TSV `response` fallbacks.
pub fn parse_agy_usage_json(
    account_id: String,
    label: String,
    method: &str,
    now: String,
    parsed: Value,
) -> UsageSnapshot {
    if let Some(status) = parsed.get("status").and_then(|v| v.as_str()) {
        if !status.eq_ignore_ascii_case("SUCCESS") && !status.eq_ignore_ascii_case("OK") {
            let err_msg = parsed
                .get("error")
                .and_then(|v| v.as_str())
                .or_else(|| parsed.get("message").and_then(|v| v.as_str()))
                .or_else(|| parsed.get("response").and_then(|v| v.as_str()))
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Antigravity CLI returned non-success status");
            return UsageSnapshot::err(
                account_id,
                ProviderKind::Antigravity,
                label,
                method,
                now,
                err_msg.trim(),
            );
        }
    }

    let mut snap = UsageSnapshot::ok(account_id, ProviderKind::Antigravity, label, method, now);

    // Unwrap `.command.data` envelope produced by `agy usage --json` / `agy -p "/usage"`.
    let data = parsed
        .get("command")
        .and_then(|c| c.get("data"))
        .or_else(|| parsed.get("data"))
        .unwrap_or(&parsed);

    snap.plan = extract_plan(data).or_else(|| extract_plan(&parsed));

    // 1. Primary schema: `data.groups[].buckets[]`
    if let Some(groups) = data.get("groups").and_then(|v| v.as_array()) {
        extract_nested_groups(groups, &mut snap.quotas);
    }

    // 2. Flat-list fallbacks (`buckets`, `models`, `quotas`, `modelQuotas`)
    if snap.quotas.is_empty() {
        let candidate_lists = [
            data.get("buckets"),
            data.get("models"),
            data.get("quotas"),
            data.get("modelQuotas"),
            parsed.get("models"),
            parsed.get("quotas"),
            parsed.get("buckets"),
        ];
        for list in candidate_lists.into_iter().flatten() {
            extract_quota_items(list, &mut snap.quotas);
        }
    }

    // 3. TSV `response` fallback (`"Gemini Models\tWeekly Limit Remaining\t99%\t2026-09-25T20:02:08Z\n..."`)
    if snap.quotas.is_empty() {
        if let Some(resp_tsv) = parsed.get("response").and_then(|v| v.as_str()) {
            extract_tsv_response_quotas(resp_tsv, &mut snap.quotas);
        }
    }

    // 4. AI / Model Credits
    extract_agy_credits(data, &mut snap.balances);
    if snap.balances.is_empty() {
        extract_agy_credits(&parsed, &mut snap.balances);
    }

    snap.details = Some(parsed);
    snap
}

fn extract_plan(v: &Value) -> Option<String> {
    for key in [
        "plan",
        "tier",
        "plan_name",
        "planName",
        "tier_label",
        "tierLabel",
        "subscription",
    ] {
        if let Some(val) = v.get(key) {
            if let Some(s) = val.as_str().filter(|s| !s.trim().is_empty()) {
                return Some(s.to_string());
            }
            if let Some(s) = val
                .get("name")
                .or_else(|| val.get("label"))
                .and_then(|n| n.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                return Some(s.to_string());
            }
        }
    }
    None
}

fn shorten_group_name(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    for suffix in [" Models", " models", " Model", " model"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim().to_string();
            break;
        }
    }
    s.replace(" and ", "/").replace(" & ", "/")
}

fn shorten_window_label(window_code: Option<&str>, raw_name: Option<&str>) -> String {
    if let Some(w) = window_code.map(str::trim).filter(|s| !s.is_empty()) {
        return match w.to_ascii_lowercase().as_str() {
            "weekly" | "7d" | "week" => "Weekly".to_string(),
            "5h" | "five_hour" | "5_hour" | "5hr" => "5h".to_string(),
            "daily" | "24h" | "day" => "Daily".to_string(),
            _ => w.to_string(),
        };
    }
    if let Some(name) = raw_name.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = name.to_ascii_lowercase();
        if lower.contains("five hour") || lower.contains("5-hour") || lower.contains("5 hour") {
            return "5h".to_string();
        }
        if lower.contains("weekly") || lower.contains("week") {
            return "Weekly".to_string();
        }
        if lower.contains("daily") || lower.contains("24-hour") {
            return "Daily".to_string();
        }
        return name
            .trim_end_matches(" Remaining")
            .trim_end_matches(" Limit")
            .to_string();
    }
    "Quota".to_string()
}

fn extract_nested_groups(groups: &[Value], out: &mut Vec<QuotaWindow>) {
    for group in groups {
        let Some(g_obj) = group.as_object() else {
            continue;
        };
        let group_prefix = g_obj
            .get("name")
            .or_else(|| g_obj.get("group"))
            .or_else(|| g_obj.get("id"))
            .and_then(|v| v.as_str())
            .map(shorten_group_name);

        let nested_buckets = g_obj
            .get("buckets")
            .or_else(|| g_obj.get("limits"))
            .or_else(|| g_obj.get("quotas"))
            .or_else(|| g_obj.get("windows"));

        if let Some(Value::Array(buckets)) = nested_buckets {
            for bucket in buckets {
                if bucket
                    .get("disabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                {
                    continue;
                }
                let win_label = shorten_window_label(
                    bucket.get("window").and_then(|v| v.as_str()),
                    bucket.get("name").and_then(|v| v.as_str()),
                );
                let combined_name = match &group_prefix {
                    Some(gp) if !gp.is_empty() => format!("{gp} · {win_label}"),
                    _ => win_label,
                };
                if let Some(mut q) = parse_quota_object(Some(&combined_name), bucket) {
                    q.name = combined_name;
                    out.push(q);
                }
            }
        } else if let Some(q) = parse_quota_object(group_prefix.as_deref(), group) {
            out.push(q);
        }
    }
}

fn extract_tsv_response_quotas(tsv: &str, out: &mut Vec<QuotaWindow>) {
    for line in tsv.lines() {
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        if cols.len() < 3 {
            continue;
        }
        let pct_str = cols[2].trim_end_matches('%').trim();
        let Ok(rem_pct) = pct_str.parse::<f64>() else {
            continue;
        };
        let clamped_rem = rem_pct.clamp(0.0, 100.0);
        let group = shorten_group_name(cols[0]);
        let win = shorten_window_label(None, Some(cols[1]));
        let name = if group.is_empty() {
            win
        } else {
            format!("{group} · {win}")
        };
        let resets_at = cols
            .get(3)
            .copied()
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        out.push(QuotaWindow {
            name,
            used_percent: Some((100.0 - clamped_rem).clamp(0.0, 100.0)),
            remaining_percent: Some(clamped_rem),
            used: None,
            limit: None,
            unit: Some("percent".to_string()),
            resets_at,
        });
    }
}

fn extract_agy_credits(root: &Value, out: &mut Vec<BalanceInfo>) {
    let data = root
        .get("command")
        .and_then(|c| c.get("data"))
        .unwrap_or(root);

    if let Some(rem) = data
        .get("remaining_credits")
        .or_else(|| data.get("remainingCredits"))
        .and_then(value_as_f64)
    {
        if rem > 0.0 || data.get("total_credits").is_some() || data.get("used_credits").is_some() {
            out.push(BalanceInfo {
                currency: "AI_CREDITS".to_string(),
                remaining: Some(rem),
                used: data
                    .get("used_credits")
                    .or_else(|| data.get("usedCredits"))
                    .and_then(value_as_f64),
                total: data
                    .get("total_credits")
                    .or_else(|| data.get("totalCredits"))
                    .and_then(value_as_f64),
                period: None,
            });
            return;
        }
    }

    if let Some(credits) = data
        .get("aiCredits")
        .or_else(|| data.get("ai_credits"))
        .or_else(|| data.get("modelCredits"))
        .or_else(|| data.get("model_credits"))
        .or_else(|| data.get("credits"))
    {
        let remaining = value_as_f64(credits)
            .or_else(|| credits.get("remaining").and_then(value_as_f64))
            .or_else(|| credits.get("remaining_credits").and_then(value_as_f64))
            .or_else(|| credits.get("available").and_then(value_as_f64));
        let used = credits.get("used").and_then(value_as_f64);
        let total = credits.get("total").and_then(value_as_f64);
        if remaining.filter(|&r| r > 0.0).is_some() || used.is_some() || total.is_some() {
            out.push(BalanceInfo {
                currency: "AI_CREDITS".to_string(),
                remaining,
                used,
                total,
                period: None,
            });
        }
    }
}

async fn fetch_via_oauth(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let method = "POST cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels";
    let token = match account.require_auth_str("token") {
        Ok(t) => t,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Antigravity,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let body = match account.auth_str("project_id").ok().flatten() {
        Some(project) if !project.is_empty() => json!({ "project": project }),
        _ => json!({}),
    };

    let resp = match client
        .post(FETCH_MODELS_URL)
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Antigravity,
                account.effective_label(),
                method,
                now,
                format!("request failed: {e}"),
            );
        }
    };

    let json = match parse_json_response(resp).await {
        Ok(v) => v,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Antigravity,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Antigravity,
        account.effective_label(),
        method,
        now,
    );

    if let Some(models) = json.get("models").and_then(|v| v.as_object()) {
        for (model_id, info) in models {
            let quota_info = info.get("quotaInfo").unwrap_or(info);
            let remaining_frac = quota_info.get("remainingFraction").and_then(value_as_f64);
            let resets_at = quota_info
                .get("resetTime")
                .or_else(|| quota_info.get("reset_time"))
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            if remaining_frac.is_some() || resets_at.is_some() {
                let rem_pct = remaining_frac.map(|f| (f * 100.0).clamp(0.0, 100.0));
                snap.quotas.push(QuotaWindow {
                    name: model_id.clone(),
                    used_percent: rem_pct.map(|r| (100.0 - r).clamp(0.0, 100.0)),
                    remaining_percent: rem_pct,
                    used: None,
                    limit: None,
                    unit: Some("percent".to_string()),
                    resets_at,
                });
            }
        }
    }

    snap
}

fn extract_quota_items(val: &Value, out: &mut Vec<QuotaWindow>) {
    match val {
        Value::Array(arr) => {
            for item in arr {
                if let Some(q) = parse_quota_object(None, item) {
                    out.push(q);
                }
            }
        }
        Value::Object(map) => {
            for (k, item) in map {
                if let Some(q) = parse_quota_object(Some(k), item) {
                    out.push(q);
                }
            }
        }
        _ => {}
    }
}

fn parse_quota_object(fallback_name: Option<&str>, item: &Value) -> Option<QuotaWindow> {
    let obj = item.as_object()?;
    if obj
        .get("disabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return None;
    }

    let name = fallback_name.map(ToString::to_string).or_else(|| {
        obj.get("model")
            .or_else(|| obj.get("modelId"))
            .or_else(|| obj.get("group"))
            .or_else(|| obj.get("name"))
            .or_else(|| obj.get("id"))
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
    })?;

    let remaining_amount = obj
        .get("remaining_amount")
        .or_else(|| obj.get("remainingAmount"))
        .and_then(value_as_f64);
    let limit = obj
        .get("limit")
        .or_else(|| obj.get("max_amount"))
        .or_else(|| obj.get("maxAmount"))
        .or_else(|| obj.get("total_amount"))
        .and_then(value_as_f64);
    let used = obj
        .get("used")
        .and_then(value_as_f64)
        .or_else(|| match (limit, remaining_amount) {
            (Some(l), Some(r)) => Some((l - r).max(0.0)),
            _ => None,
        });

    let mut remaining_pct = obj
        .get("remainingPercent")
        .or_else(|| obj.get("remaining_percent"))
        .or_else(|| obj.get("remainingPercentage"))
        .and_then(value_as_f64)
        .or_else(|| {
            obj.get("remainingFraction")
                .or_else(|| obj.get("remaining_fraction"))
                .and_then(value_as_f64)
                .map(|f| (f * 100.0).clamp(0.0, 100.0))
        });

    if remaining_pct.is_none() {
        if let (Some(r), Some(l)) = (remaining_amount, limit) {
            if l > 0.0 {
                remaining_pct = Some(((r / l) * 100.0).clamp(0.0, 100.0));
            }
        }
    }

    let used_pct = obj
        .get("usedPercent")
        .or_else(|| obj.get("used_percent"))
        .or_else(|| obj.get("usedPercentage"))
        .and_then(value_as_f64)
        .or_else(|| {
            obj.get("usedFraction")
                .or_else(|| obj.get("used_fraction"))
                .and_then(value_as_f64)
                .map(|f| (f * 100.0).clamp(0.0, 100.0))
        })
        .or_else(|| remaining_pct.map(|r| (100.0 - r).clamp(0.0, 100.0)));

    let resets_at = obj
        .get("reset_time")
        .or_else(|| obj.get("resetTime"))
        .or_else(|| obj.get("resetsAt"))
        .or_else(|| obj.get("resets_at"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string);

    if remaining_pct.is_none()
        && used_pct.is_none()
        && remaining_amount.is_none()
        && resets_at.is_none()
    {
        return None;
    }

    let unit = if remaining_pct.is_some() || used_pct.is_some() {
        Some("percent".to_string())
    } else {
        Some("count".to_string())
    };

    Some(QuotaWindow {
        name,
        used_percent: used_pct,
        remaining_percent: remaining_pct
            .or_else(|| used_pct.map(|u| (100.0 - u).clamp(0.0, 100.0))),
        used: used.or(remaining_amount),
        limit,
        unit,
        resets_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::QueryStatus;

    #[test]
    fn parses_real_agy_usage_command_data_envelope() {
        let raw = r#"{
            "conversation_id": "",
            "status": "SUCCESS",
            "response": "Gemini Models\tWeekly Limit Remaining\t99%\t2026-09-25T20:02:08Z\nGemini Models\tFive Hour Limit Remaining\t74%\t2026-09-19T01:02:08Z\nClaude and GPT models\tWeekly Limit Remaining\t100%\t2026-09-25T21:02:38Z\nClaude and GPT models\tFive Hour Limit Remaining\t100%\t2026-09-19T02:02:38Z\n",
            "duration_seconds": 0,
            "num_turns": 0,
            "usage": {"input_tokens": 0, "output_tokens": 0, "thinking_tokens": 0, "cache_read_tokens": 0, "total_tokens": 0},
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {
                                    "id": "gemini-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "remaining_fraction": 0.99,
                                    "reset_time": "2026-09-25T20:02:08Z"
                                },
                                {
                                    "id": "gemini-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 0.74,
                                    "reset_time": "2026-09-19T01:02:08Z"
                                }
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "buckets": [
                                {
                                    "id": "3p-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "remaining_fraction": 1,
                                    "reset_time": "2026-09-25T21:02:38Z"
                                },
                                {
                                    "id": "3p-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 1,
                                    "reset_time": "2026-09-19T02:02:38Z"
                                }
                            ]
                        }
                    ]
                }
            }
        }"#;

        let json: Value = serde_json::from_str(raw).unwrap();
        let snap = parse_agy_usage_json(
            "Primary".to_string(),
            "Primary".to_string(),
            "agy usage --json",
            "2026-12-25T00:00:00Z".to_string(),
            json,
        );

        assert!(matches!(snap.status, QueryStatus::Ok));
        assert_eq!(snap.quotas.len(), 4);
        assert_eq!(snap.quotas[0].name, "Gemini · Weekly");
        assert_eq!(snap.quotas[0].remaining_percent, Some(99.0));
        assert_eq!(
            snap.quotas[0].resets_at.as_deref(),
            Some("2026-09-25T20:02:08Z")
        );
        assert_eq!(snap.quotas[1].name, "Gemini · 5h");
        assert_eq!(snap.quotas[1].remaining_percent, Some(74.0));
        assert_eq!(snap.quotas[2].name, "Claude/GPT · Weekly");
        assert_eq!(snap.quotas[2].remaining_percent, Some(100.0));
        assert_eq!(snap.quotas[3].name, "Claude/GPT · 5h");
        assert_eq!(snap.quotas[3].remaining_percent, Some(100.0));
    }

    #[test]
    fn falls_back_to_tsv_response_when_groups_missing() {
        let json = json!({
            "status": "SUCCESS",
            "response": "Gemini Models\tWeekly Limit Remaining\t88%\t2026-09-25T20:02:08Z\nClaude and GPT models\tFive Hour Limit Remaining\t65%\t2026-09-19T02:02:38Z\n"
        });
        let snap = parse_agy_usage_json(
            "Primary".to_string(),
            "Primary".to_string(),
            "agy usage --json",
            "2026-12-25T00:00:00Z".to_string(),
            json,
        );
        assert_eq!(snap.quotas.len(), 2);
        assert_eq!(snap.quotas[0].name, "Gemini · Weekly");
        assert_eq!(snap.quotas[0].remaining_percent, Some(88.0));
        assert_eq!(snap.quotas[1].name, "Claude/GPT · 5h");
        assert_eq!(snap.quotas[1].remaining_percent, Some(65.0));
    }
}
