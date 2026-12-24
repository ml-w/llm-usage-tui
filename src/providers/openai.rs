use crate::config::AccountConfig;
use crate::models::{BalanceInfo, ProviderKind, QuotaWindow, TokenUsage, UsageSnapshot};
use crate::providers::{
    now_unix_secs, parse_json_response, read_json_token, unix_to_rfc3339, value_as_f64,
};
use reqwest::Client;
use serde_json::{json, Value};

const OPENAI_COSTS_URL: &str = "https://api.openai.com/v1/organization/costs";
const OPENAI_USAGE_URL: &str = "https://api.openai.com/v1/organization/usage/completions";
const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

/// Queries OpenAI Admin Organization Costs + Completions Usage APIs.
pub async fn fetch_admin(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let method = "GET api.openai.com/v1/organization/{costs,usage/completions}";
    let api_key = match account.require_auth_str("api_key") {
        Ok(k) => k,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Openai,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let lookback_days = account.auth_u64("lookback_days", 30).clamp(1, 180);
    let end_time = now_unix_secs();
    let start_time = end_time - (lookback_days as i64 * 86_400);
    let period = format!("last_{lookback_days}d");

    let costs_fut = async {
        let resp = client
            .get(OPENAI_COSTS_URL)
            .bearer_auth(&api_key)
            .query(&[
                ("start_time", start_time.to_string()),
                ("end_time", end_time.to_string()),
                ("bucket_width", "1d".to_string()),
                ("limit", lookback_days.min(180).to_string()),
            ])
            .send()
            .await
            .map_err(|e| format!("costs request failed: {e}"))?;
        parse_json_response(resp).await
    };

    let usage_fut = async {
        let resp = client
            .get(OPENAI_USAGE_URL)
            .bearer_auth(&api_key)
            .query(&[
                ("start_time", start_time.to_string()),
                ("end_time", end_time.to_string()),
                ("bucket_width", "1d".to_string()),
                ("limit", lookback_days.min(31).to_string()),
            ])
            .send()
            .await
            .map_err(|e| format!("usage request failed: {e}"))?;
        parse_json_response(resp).await
    };

    let (costs_res, usage_res) = tokio::join!(costs_fut, usage_fut);

    if let (Err(c_err), Err(u_err)) = (&costs_res, &usage_res) {
        return UsageSnapshot::err(
            account.id.clone(),
            ProviderKind::Openai,
            account.effective_label(),
            method,
            now,
            format!("costs: {c_err}; usage: {u_err}"),
        );
    }

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Openai,
        account.effective_label(),
        method,
        now,
    );

    let mut warnings = Vec::new();
    match costs_res {
        Ok(costs_json) => {
            let mut total_usd = 0.0;
            if let Some(buckets) = costs_json.get("data").and_then(|v| v.as_array()) {
                for b in buckets {
                    if let Some(results) = b.get("results").and_then(|v| v.as_array()) {
                        for r in results {
                            if let Some(val) = r
                                .get("amount")
                                .and_then(|a| a.get("value"))
                                .and_then(value_as_f64)
                            {
                                total_usd += val;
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
                period: Some(period.clone()),
            });
        }
        Err(e) => warnings.push(format!("costs_error: {e}")),
    }

    match usage_res {
        Ok(usage_json) => {
            let mut input_tokens = 0u64;
            let mut output_tokens = 0u64;
            let mut cached_tokens = 0u64;
            let mut requests = 0u64;
            if let Some(buckets) = usage_json.get("data").and_then(|v| v.as_array()) {
                for b in buckets {
                    if let Some(results) = b.get("results").and_then(|v| v.as_array()) {
                        for r in results {
                            input_tokens +=
                                r.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                            output_tokens +=
                                r.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                            cached_tokens += r
                                .get("input_cached_tokens")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                            requests += r
                                .get("num_model_requests")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                        }
                    }
                }
            }
            snap.tokens = Some(TokenUsage {
                input_tokens,
                output_tokens,
                cached_input_tokens: Some(cached_tokens),
                requests: Some(requests),
                period: Some(period),
            });
        }
        Err(e) => warnings.push(format!("usage_error: {e}")),
    }

    if !warnings.is_empty() {
        snap.details = Some(json!({ "warnings": warnings }));
    }
    snap
}

/// Queries OpenAI Codex / ChatGPT subscription rate-limit windows via `chatgpt.com/backend-api/wham/usage`.
pub async fn fetch_codex(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let method = "GET chatgpt.com/backend-api/wham/usage";
    let token = match resolve_codex_token(account) {
        Ok(t) => t,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Codex,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let mut req = client
        .get(CODEX_USAGE_URL)
        .bearer_auth(&token)
        .header("Accept", "application/json");
    if let Ok(Some(account_id)) = account.auth_str("chatgpt_account_id") {
        req = req.header("ChatGPT-Account-Id", account_id);
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Codex,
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
                ProviderKind::Codex,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Codex,
        account.effective_label(),
        method,
        now,
    );

    snap.plan = json
        .get("plan_type")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    if let Some(rl) = json.get("rate_limit") {
        if let Some(primary) = rl.get("primary_window") {
            if let Some(w) = parse_codex_window("primary_window", primary) {
                snap.quotas.push(w);
            }
        }
        if let Some(secondary) = rl.get("secondary_window") {
            if let Some(w) = parse_codex_window("secondary_window", secondary) {
                snap.quotas.push(w);
            }
        }
    }

    if let Some(credits) = json.get("credits") {
        if let Some(balance) = credits.get("balance").and_then(value_as_f64) {
            snap.balances.push(BalanceInfo {
                currency: "CREDITS".to_string(),
                remaining: Some(balance),
                used: None,
                total: None,
                period: None,
            });
        }
    }

    snap
}

fn resolve_codex_token(account: &AccountConfig) -> Result<String, String> {
    if let Some(tok) = account.auth_str("token")? {
        if !tok.trim().is_empty() {
            return Ok(tok);
        }
    }
    let path = account
        .auth_str("auth_path")?
        .unwrap_or_else(|| "~/.codex/auth.json".to_string());
    read_json_token(
        &path,
        &[
            &["tokens", "access_token"],
            &["access_token"],
            &["OPENAI_API_KEY"],
        ],
    )
}

fn parse_codex_window(name: &str, v: &Value) -> Option<QuotaWindow> {
    let used_pct = v.get("used_percent").and_then(value_as_f64)?;
    let resets_at = v
        .get("reset_at")
        .and_then(|r| r.as_i64())
        .map(unix_to_rfc3339)
        .or_else(|| {
            v.get("reset_at")
                .and_then(|r| r.as_str())
                .map(ToString::to_string)
        });

    Some(QuotaWindow {
        name: name.to_string(),
        used_percent: Some(used_pct),
        remaining_percent: Some((100.0 - used_pct).clamp(0.0, 100.0)),
        used: None,
        limit: None,
        unit: Some("percent".to_string()),
        resets_at,
    })
}
