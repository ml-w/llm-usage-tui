use crate::config::AccountConfig;
use crate::models::{BalanceInfo, ProviderKind, QuotaWindow, TokenUsage, UsageSnapshot};
use crate::providers::{
    now_unix_secs, parse_json_response, read_json_token, unix_to_rfc3339, value_as_f64,
};
use reqwest::Client;
use serde_json::{json, Value};

const ANTHROPIC_USAGE_URL: &str =
    "https://api.anthropic.com/v1/organizations/usage_report/messages";
const ANTHROPIC_COST_URL: &str = "https://api.anthropic.com/v1/organizations/cost_report";
const CLAUDE_OAUTH_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";

/// Queries Anthropic Organization Admin Usage & Cost APIs.
pub async fn fetch_admin(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let method = "GET api.anthropic.com/v1/organizations/{usage_report/messages,cost_report}";
    let api_key = match account.require_auth_str("api_key") {
        Ok(k) => k,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Anthropic,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let lookback_days = account.auth_u64("lookback_days", 30).clamp(1, 90);
    let end_secs = now_unix_secs();
    let start_secs = end_secs - (lookback_days as i64 * 86_400);
    let starting_at = unix_to_rfc3339(start_secs);
    let ending_at = unix_to_rfc3339(end_secs);
    let period = format!("last_{lookback_days}d");

    let usage_fut = async {
        let resp = client
            .get(ANTHROPIC_USAGE_URL)
            .header("x-api-key", &api_key)
            .header("anthropic-version", "2023-06-01")
            .query(&[
                ("starting_at", starting_at.as_str()),
                ("ending_at", ending_at.as_str()),
                ("bucket_width", "1d"),
            ])
            .send()
            .await
            .map_err(|e| format!("usage_report request failed: {e}"))?;
        parse_json_response(resp).await
    };

    let cost_fut = async {
        let resp = client
            .get(ANTHROPIC_COST_URL)
            .header("x-api-key", &api_key)
            .header("anthropic-version", "2023-06-01")
            .query(&[
                ("starting_at", starting_at.as_str()),
                ("ending_at", ending_at.as_str()),
            ])
            .send()
            .await
            .map_err(|e| format!("cost_report request failed: {e}"))?;
        parse_json_response(resp).await
    };

    let (usage_res, cost_res) = tokio::join!(usage_fut, cost_fut);

    if let (Err(u_err), Err(c_err)) = (&usage_res, &cost_res) {
        return UsageSnapshot::err(
            account.id.clone(),
            ProviderKind::Anthropic,
            account.effective_label(),
            method,
            now,
            format!("usage: {u_err}; cost: {c_err}"),
        );
    }

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Anthropic,
        account.effective_label(),
        method,
        now,
    );

    let mut warnings = Vec::new();
    match usage_res {
        Ok(ujson) => {
            let mut input_tokens = 0u64;
            let mut output_tokens = 0u64;
            let mut cached_read = 0u64;
            if let Some(buckets) = ujson.get("data").and_then(|v| v.as_array()) {
                for b in buckets {
                    if let Some(results) = b.get("results").and_then(|v| v.as_array()) {
                        for r in results {
                            input_tokens += r
                                .get("uncached_input_tokens")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                            output_tokens +=
                                r.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                            cached_read += r
                                .get("cache_read_input_tokens")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                        }
                    }
                }
            }
            snap.tokens = Some(TokenUsage {
                input_tokens,
                output_tokens,
                cached_input_tokens: Some(cached_read),
                requests: None,
                period: Some(period.clone()),
            });
        }
        Err(e) => warnings.push(format!("usage_error: {e}")),
    }

    match cost_res {
        Ok(cjson) => {
            let mut total_usd = 0.0;
            if let Some(buckets) = cjson.get("data").and_then(|v| v.as_array()) {
                for b in buckets {
                    if let Some(results) = b.get("results").and_then(|v| v.as_array()) {
                        for r in results {
                            if let Some(amt) = r.get("amount").and_then(value_as_f64) {
                                total_usd += amt;
                            }
                        }
                    }
                }
            }
            snap.balances.push(BalanceInfo {
                currency: "USD".to_string(),
                remaining: None,
                used: Some((total_usd * 10_000.0).round() / 10_000.0),
                total: None,
                period: Some(period),
            });
        }
        Err(e) => warnings.push(format!("cost_error: {e}")),
    }

    if !warnings.is_empty() {
        snap.details = Some(json!({ "warnings": warnings }));
    }
    snap
}

/// Queries Claude subscription OAuth usage via `GET https://api.anthropic.com/api/oauth/usage`.
pub async fn fetch_oauth(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let method = "GET api.anthropic.com/api/oauth/usage";
    let token = match resolve_claude_oauth_token(account) {
        Ok(t) => t,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::ClaudeOauth,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let resp = match client
        .get(CLAUDE_OAUTH_USAGE_URL)
        .bearer_auth(&token)
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("Accept", "application/json")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::ClaudeOauth,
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
                ProviderKind::ClaudeOauth,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::ClaudeOauth,
        account.effective_label(),
        method,
        now,
    );

    for window_key in [
        "five_hour",
        "seven_day",
        "seven_day_sonnet",
        "seven_day_opus",
        "iguana_necktie",
    ] {
        if let Some(w) = json.get(window_key) {
            if let Some(q) = parse_claude_window(window_key, w) {
                snap.quotas.push(q);
            }
        }
    }

    if let Some(extra) = json.get("extra_usage") {
        let used = extra.get("used_credits").and_then(value_as_f64);
        let limit = extra.get("monthly_limit").and_then(value_as_f64);
        if used.is_some() || limit.is_some() {
            snap.balances.push(BalanceInfo {
                currency: "USD_CENTS".to_string(),
                remaining: match (limit, used) {
                    (Some(l), Some(u)) => Some((l - u).max(0.0)),
                    _ => None,
                },
                used,
                total: limit,
                period: Some("monthly".to_string()),
            });
        }
    }

    snap
}

fn resolve_claude_oauth_token(account: &AccountConfig) -> Result<String, String> {
    if let Some(tok) = account.auth_str("token")? {
        if !tok.trim().is_empty() {
            return Ok(tok);
        }
    }
    let path = account
        .auth_str("credentials_path")?
        .unwrap_or_else(|| "~/.claude/.credentials.json".to_string());
    read_json_token(
        &path,
        &[
            &["claudeAiOauth", "accessToken"],
            &["accessToken"],
            &["access_token"],
        ],
    )
}

fn parse_claude_window(name: &str, v: &Value) -> Option<QuotaWindow> {
    let util = v.get("utilization").and_then(value_as_f64)?;
    let resets_at = v
        .get("resets_at")
        .and_then(|r| r.as_str())
        .map(ToString::to_string);
    Some(QuotaWindow {
        name: name.to_string(),
        used_percent: Some(util),
        remaining_percent: Some((100.0 - util).clamp(0.0, 100.0)),
        used: None,
        limit: None,
        unit: Some("percent".to_string()),
        resets_at,
    })
}
