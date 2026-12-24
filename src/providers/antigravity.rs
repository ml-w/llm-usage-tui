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
/// - `mode = "cli"` (default): Official Antigravity CLI `agy usage --json`.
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

async fn fetch_via_agy_cli(account: &AccountConfig, now: String) -> UsageSnapshot {
    let method = "agy usage --json";
    let binary = match account.auth_str("binary") {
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

    let mut cmd = Command::new(&binary);
    cmd.args(["usage", "--json"]);

    if let Ok(Some(home_dir)) = account.auth_str("home_dir") {
        let expanded = AccountConfig::expand_tilde(&home_dir);
        cmd.env("HOME", &expanded);
    }
    if let Ok(Some(config_dir)) = account.auth_str("xdg_config_home") {
        let expanded = AccountConfig::expand_tilde(&config_dir);
        cmd.env("XDG_CONFIG_HOME", &expanded);
    }

    let timeout_secs = account.auth_u64("timeout_secs", 20);
    let output = match timeout(Duration::from_secs(timeout_secs), cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Antigravity,
                account.effective_label(),
                method,
                now,
                format!("failed to execute `{binary} usage --json`: {e}"),
            );
        }
        Err(_) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Antigravity,
                account.effective_label(),
                method,
                now,
                format!("`{binary} usage --json` timed out after {timeout_secs}s"),
            );
        }
    };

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
                format!("failed to parse JSON from `{binary} usage --json`: {e}"),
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

    if let Some(plan) = parsed
        .get("plan")
        .or_else(|| parsed.get("tier"))
        .and_then(|v| v.as_str())
    {
        snap.plan = Some(plan.to_string());
    }

    // Extract per-model / model-group quota buckets from `agy usage --json`.
    let candidate_lists = [
        parsed.get("models"),
        parsed.get("quotas"),
        parsed.get("modelQuotas"),
        parsed.get("buckets"),
        parsed.get("groups"),
    ];
    for list in candidate_lists.into_iter().flatten() {
        extract_quota_items(list, &mut snap.quotas);
    }

    // Extract AI Credits if reported by `agy usage --json`.
    if let Some(credits) = parsed
        .get("aiCredits")
        .or_else(|| parsed.get("ai_credits"))
        .or_else(|| parsed.get("credits"))
    {
        let remaining = value_as_f64(credits)
            .or_else(|| credits.get("remaining").and_then(value_as_f64))
            .or_else(|| credits.get("available").and_then(value_as_f64));
        if remaining.is_some() {
            snap.balances.push(BalanceInfo {
                currency: "AI_CREDITS".to_string(),
                remaining,
                used: credits.get("used").and_then(value_as_f64),
                total: credits.get("total").and_then(value_as_f64),
                period: None,
            });
        }
    }

    snap.details = Some(parsed);
    snap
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
            let remaining_frac = quota_info
                .get("remainingFraction")
                .and_then(value_as_f64);
            let resets_at = quota_info
                .get("resetTime")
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
    let name = obj
        .get("model")
        .or_else(|| obj.get("modelId"))
        .or_else(|| obj.get("group"))
        .or_else(|| obj.get("name"))
        .or_else(|| obj.get("id"))
        .and_then(|v| v.as_str())
        .or(fallback_name)?
        .to_string();

    let remaining_pct = obj
        .get("remainingPercent")
        .or_else(|| obj.get("remaining_percent"))
        .or_else(|| obj.get("remainingPercentage"))
        .and_then(value_as_f64)
        .or_else(|| {
            obj.get("remainingFraction")
                .or_else(|| obj.get("remaining_fraction"))
                .and_then(value_as_f64)
                .map(|f| f * 100.0)
        });

    let used_pct = obj
        .get("usedPercent")
        .or_else(|| obj.get("used_percent"))
        .or_else(|| obj.get("usedPercentage"))
        .and_then(value_as_f64)
        .or_else(|| remaining_pct.map(|r| (100.0 - r).clamp(0.0, 100.0)));

    let resets_at = obj
        .get("resetTime")
        .or_else(|| obj.get("resetsAt"))
        .or_else(|| obj.get("resets_at"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    if remaining_pct.is_none() && used_pct.is_none() && resets_at.is_none() {
        return None;
    }

    Some(QuotaWindow {
        name,
        used_percent: used_pct,
        remaining_percent: remaining_pct.or_else(|| used_pct.map(|u| (100.0 - u).clamp(0.0, 100.0))),
        used: obj.get("used").and_then(value_as_f64),
        limit: obj.get("limit").and_then(value_as_f64),
        unit: Some("percent".to_string()),
        resets_at,
    })
}
