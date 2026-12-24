use crate::config::AccountConfig;
use crate::models::{ProviderKind, QuotaWindow, UsageSnapshot};
use crate::providers::{parse_json_response, value_as_f64};
use reqwest::Client;

/// Queries GitHub Copilot quota via `GET {api_base}/copilot_internal/user`.
pub async fn fetch(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let api_base = account
        .auth_str("api_base")
        .ok()
        .flatten()
        .unwrap_or_else(|| "https://api.github.com".to_string());
    let url = format!("{}/copilot_internal/user", api_base.trim_end_matches('/'));
    let method = format!("GET {url}");

    let token = match account.require_auth_str("token") {
        Ok(t) => t,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::GithubCopilot,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let resp = match client
        .get(&url)
        .bearer_auth(&token)
        .header("Accept", "application/json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::GithubCopilot,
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
                ProviderKind::GithubCopilot,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::GithubCopilot,
        account.effective_label(),
        method,
        now,
    );

    snap.plan = json
        .get("copilot_plan")
        .or_else(|| json.get("access_type_sku"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    let reset_date = json
        .get("quota_reset_date_utc")
        .or_else(|| json.get("quota_reset_date"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    if let Some(snapshots) = json.get("quota_snapshots").and_then(|v| v.as_object()) {
        for (quota_name, info) in snapshots {
            let unlimited = info
                .get("unlimited")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let entitlement = info.get("entitlement").and_then(value_as_f64);
            let remaining = info.get("remaining").and_then(value_as_f64);
            let pct_remaining = info
                .get("percent_remaining")
                .and_then(value_as_f64)
                .or_else(|| match (remaining, entitlement) {
                    (Some(r), Some(e)) if e > 0.0 => Some((r / e * 100.0).clamp(0.0, 100.0)),
                    _ => None,
                });

            let used = match (entitlement, remaining) {
                (Some(e), Some(r)) => Some((e - r).max(0.0)),
                _ => None,
            };

            snap.quotas.push(QuotaWindow {
                name: quota_name.clone(),
                used_percent: if unlimited {
                    Some(0.0)
                } else {
                    pct_remaining.map(|p| (100.0 - p).clamp(0.0, 100.0))
                },
                remaining_percent: if unlimited {
                    Some(100.0)
                } else {
                    pct_remaining
                },
                used,
                limit: entitlement,
                unit: Some(if unlimited { "unlimited" } else { "requests" }.to_string()),
                resets_at: reset_date.clone(),
            });
        }
    }

    snap
}
