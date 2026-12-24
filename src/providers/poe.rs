use std::collections::BTreeMap;

use reqwest::Client;
use serde_json::{json, Value};

use crate::config::AccountConfig;
use crate::models::{BalanceInfo, ProviderKind, QuotaWindow, TokenUsage, UsageSnapshot};
use crate::providers::copilot::fetch_via_omp_cli;
use crate::providers::{parse_json_response, value_as_f64};

const DEFAULT_POE_BASE_URL: &str = "https://api.poe.com";

/// Queries Poe point balance and recent 30-day usage history via Poe's Usage API:
/// - `GET {base_url}/usage/current_balance` (`current_point_balance`)
/// - `GET {base_url}/usage/points_history?limit={history_limit}` (`data[].cost_points`, `cost_usd`, `bot_name`)
///
/// Also supports `mode = "omp"` to delegate to `omp usage --provider poe --json` when an `omp` extension is loaded.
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

    let bal_fut = async {
        let resp = client
            .get(&balance_url)
            .bearer_auth(&api_key)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| format!("current_balance request failed: {e}"))?;
        parse_json_response(resp).await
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

    let (bal_res, hist_res) = tokio::join!(bal_fut, hist_fut);

    let bal_json = match bal_res {
        Ok(v) => v,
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

    let point_limit = account
        .auth
        .get("point_limit")
        .and_then(|v| {
            v.as_float()
                .or_else(|| v.as_integer().map(|i| i as f64))
                .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
        })
        .filter(|&l| l > 0.0);

    populate_poe_snapshot(&mut snap, &bal_json, hist_res.ok().as_ref(), point_limit);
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

pub fn populate_poe_snapshot(
    snap: &mut UsageSnapshot,
    bal_json: &Value,
    hist_json: Option<&Value>,
    point_limit: Option<f64>,
) {
    let remaining_points = bal_json
        .get("current_point_balance")
        .or_else(|| bal_json.get("balance"))
        .and_then(value_as_f64);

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

    if remaining_points.is_some() || recent_points_used.is_some() {
        snap.balances.push(BalanceInfo {
            currency: "POINTS".to_string(),
            remaining: remaining_points,
            used: recent_points_used,
            total: point_limit,
            period: recent_points_used.map(|_| "recent_history".to_string()),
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

    // Optional percentage bar when the user specifies their monthly/daily `point_limit`
    if let (Some(rem), Some(limit)) = (remaining_points, point_limit) {
        if limit > 0.0 {
            let rem_pct = ((rem / limit) * 100.0).clamp(0.0, 100.0);
            snap.quotas.push(QuotaWindow {
                name: "Poe Points".to_string(),
                used_percent: Some((100.0 - rem_pct).clamp(0.0, 100.0)),
                remaining_percent: Some(rem_pct),
                used: Some((limit - rem).max(0.0)),
                limit: Some(limit),
                unit: Some("points".to_string()),
                resets_at: None,
            });
        }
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

    #[tokio::test]
    async fn queries_poe_current_balance_and_points_history() {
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
                        Json(json!({ "current_point_balance": 750_000 })),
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
        auth.insert("point_limit".to_string(), toml::Value::Integer(1_000_000));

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
        assert_eq!(snap.balances[0].remaining, Some(750_000.0));
        assert_eq!(snap.balances[0].used, Some(1000.0));
        assert_eq!(snap.quotas.len(), 1);
        assert_eq!(snap.quotas[0].remaining_percent, Some(75.0));
        assert_eq!(snap.tokens.as_ref().unwrap().requests, Some(2));
    }
}
