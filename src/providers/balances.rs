use crate::config::AccountConfig;
use crate::models::{BalanceInfo, ProviderKind, QuotaWindow, UsageSnapshot};
use crate::providers::{parse_json_response, value_as_f64};
use reqwest::Client;
use serde_json::json;

/// OpenRouter credits: `GET https://openrouter.ai/api/v1/credits`
pub async fn fetch_openrouter(
    client: &Client,
    account: &AccountConfig,
    now: String,
) -> UsageSnapshot {
    let method = "GET openrouter.ai/api/v1/credits";
    let api_key = match account.require_auth_str("api_key") {
        Ok(k) => k,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Openrouter,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let resp = match client
        .get("https://openrouter.ai/api/v1/credits")
        .bearer_auth(&api_key)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Openrouter,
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
                ProviderKind::Openrouter,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let data = json.get("data").unwrap_or(&json);
    let total = data.get("total_credits").and_then(value_as_f64);
    let used = data.get("total_usage").and_then(value_as_f64);
    let remaining = match (total, used) {
        (Some(t), Some(u)) => Some(((t - u) * 10_000.0).round() / 10_000.0),
        _ => None,
    };

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Openrouter,
        account.effective_label(),
        method,
        now,
    );
    snap.balances.push(BalanceInfo {
        currency: "USD".to_string(),
        remaining,
        used,
        total,
        period: None,
    });
    snap
}

/// DeepSeek balance: `GET https://api.deepseek.com/user/balance`
pub async fn fetch_deepseek(
    client: &Client,
    account: &AccountConfig,
    now: String,
) -> UsageSnapshot {
    let method = "GET api.deepseek.com/user/balance";
    let api_key = match account.require_auth_str("api_key") {
        Ok(k) => k,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Deepseek,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let resp = match client
        .get("https://api.deepseek.com/user/balance")
        .bearer_auth(&api_key)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Deepseek,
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
                ProviderKind::Deepseek,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Deepseek,
        account.effective_label(),
        method,
        now,
    );

    if let Some(infos) = json.get("balance_infos").and_then(|v| v.as_array()) {
        for info in infos {
            let currency = info
                .get("currency")
                .and_then(|v| v.as_str())
                .unwrap_or("USD")
                .to_string();
            let total = info.get("total_balance").and_then(value_as_f64);
            snap.balances.push(BalanceInfo {
                currency,
                remaining: total,
                used: None,
                total,
                period: None,
            });
        }
    }
    snap.details = Some(json!({
        "is_available": json.get("is_available").and_then(|v| v.as_bool()),
    }));
    snap
}

/// xAI / Grok Management API prepaid balance:
/// `GET https://management-api.x.ai/v1/billing/teams/{team_id}/prepaid/balance`
pub async fn fetch_xai(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let method = "GET management-api.x.ai/v1/billing/teams/{team_id}/prepaid/balance";
    let key = match account.require_auth_str("management_key") {
        Ok(k) => k,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Xai,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };
    let team_id = match account.require_auth_str("team_id") {
        Ok(t) => t,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Xai,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let url = format!("https://management-api.x.ai/v1/billing/teams/{team_id}/prepaid/balance");
    let resp = match client.get(&url).bearer_auth(&key).send().await {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Xai,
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
                ProviderKind::Xai,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Xai,
        account.effective_label(),
        method,
        now,
    );

    // xAI returns total/remaining balance either in cents (`val` / `total`) or USD fields.
    let remaining_usd = json
        .get("total")
        .and_then(|t| t.get("val"))
        .and_then(value_as_f64)
        .map(|cents| cents / 100.0)
        .or_else(|| json.get("balance").and_then(value_as_f64))
        .or_else(|| json.get("remaining_balance").and_then(value_as_f64));

    snap.balances.push(BalanceInfo {
        currency: "USD".to_string(),
        remaining: remaining_usd,
        used: None,
        total: None,
        period: None,
    });
    snap.details = Some(json);
    snap
}

/// Moonshot / Kimi:
/// - `mode = "balance"` (default): `GET {base_url}/v1/users/me/balance` (`https://api.moonshot.ai` or `https://api.moonshot.cn`)
/// - `mode = "kimi_coding"`: `GET https://api.kimi.com/coding/v1/usages`
pub async fn fetch_moonshot(
    client: &Client,
    account: &AccountConfig,
    now: String,
) -> UsageSnapshot {
    let mode = account
        .auth_str("mode")
        .ok()
        .flatten()
        .unwrap_or_else(|| "balance".to_string());
    let api_key = match account.require_auth_str("api_key") {
        Ok(k) => k,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Moonshot,
                account.effective_label(),
                "moonshot",
                now,
                e,
            );
        }
    };

    if mode == "kimi_coding" {
        let method = "GET api.kimi.com/coding/v1/usages";
        let resp = match client
            .get("https://api.kimi.com/coding/v1/usages")
            .bearer_auth(&api_key)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                return UsageSnapshot::err(
                    account.id.clone(),
                    ProviderKind::Moonshot,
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
                    ProviderKind::Moonshot,
                    account.effective_label(),
                    method,
                    now,
                    e,
                );
            }
        };
        let mut snap = UsageSnapshot::ok(
            account.id.clone(),
            ProviderKind::Moonshot,
            account.effective_label(),
            method,
            now,
        );
        if let Some(usage) = json.get("usage") {
            let used = usage.get("used").and_then(value_as_f64);
            let limit = usage.get("limit").and_then(value_as_f64);
            let used_pct = match (used, limit) {
                (Some(u), Some(l)) if l > 0.0 => Some((u / l * 100.0).clamp(0.0, 100.0)),
                _ => None,
            };
            snap.quotas.push(QuotaWindow {
                name: "kimi_coding".to_string(),
                used_percent: used_pct,
                remaining_percent: used_pct.map(|u| (100.0 - u).clamp(0.0, 100.0)),
                used,
                limit,
                unit: Some("requests".to_string()),
                resets_at: usage
                    .get("resetTime")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
            });
        }
        snap.details = Some(json);
        return snap;
    }

    let base = account
        .auth_str("base_url")
        .ok()
        .flatten()
        .unwrap_or_else(|| "https://api.moonshot.ai".to_string());
    let url = format!("{}/v1/users/me/balance", base.trim_end_matches('/'));
    let method = format!("GET {url}");

    let resp = match client.get(&url).bearer_auth(&api_key).send().await {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Moonshot,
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
                ProviderKind::Moonshot,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let data = json.get("data").unwrap_or(&json);
    let available = data.get("available_balance").and_then(value_as_f64);
    let currency = if base.contains(".cn") { "CNY" } else { "USD" };

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Moonshot,
        account.effective_label(),
        method,
        now,
    );
    snap.balances.push(BalanceInfo {
        currency: currency.to_string(),
        remaining: available,
        used: None,
        total: available,
        period: None,
    });
    snap.details = Some(json!({
        "cash_balance": data.get("cash_balance").and_then(value_as_f64),
        "voucher_balance": data.get("voucher_balance").and_then(value_as_f64),
    }));
    snap
}

/// SiliconFlow balance: `GET https://api.siliconflow.cn/v1/user/info`
pub async fn fetch_siliconflow(
    client: &Client,
    account: &AccountConfig,
    now: String,
) -> UsageSnapshot {
    let method = "GET api.siliconflow.cn/v1/user/info";
    let api_key = match account.require_auth_str("api_key") {
        Ok(k) => k,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Siliconflow,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let resp = match client
        .get("https://api.siliconflow.cn/v1/user/info")
        .bearer_auth(&api_key)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Siliconflow,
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
                ProviderKind::Siliconflow,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let data = json.get("data").unwrap_or(&json);
    let total_balance = data.get("totalBalance").and_then(value_as_f64);
    let charge_balance = data.get("chargeBalance").and_then(value_as_f64);
    let gift_balance = data.get("balance").and_then(value_as_f64);

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Siliconflow,
        account.effective_label(),
        method,
        now,
    );
    snap.balances.push(BalanceInfo {
        currency: "CNY".to_string(),
        remaining: total_balance,
        used: None,
        total: total_balance,
        period: None,
    });
    snap.details = Some(json!({
        "status": data.get("status").and_then(|v| v.as_str()),
        "gift_balance": gift_balance,
        "charge_balance": charge_balance,
    }));
    snap
}
