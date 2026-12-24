use crate::config::AccountConfig;
use crate::models::{ProviderKind, QuotaWindow, TokenUsage, UsageSnapshot};
use crate::providers::{
    now_unix_secs, parse_json_response, read_json_token, unix_to_rfc3339, value_as_f64,
};
use reqwest::Client;
use serde_json::{json, Value};

const CODE_ASSIST_QUOTA_URL: &str =
    "https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota";

/// Queries Gemini usage via:
/// - `mode = "code_assist"` (default): Gemini CLI / Code Assist OAuth endpoint
///   `POST https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota`
///   Accepts `auth.token` or `auth.credentials_path` (defaults to `~/.gemini/oauth_creds.json`).
/// - `mode = "cloud_monitoring"`: Google Cloud Monitoring API for Gemini API / Vertex AI
///   `GET https://monitoring.googleapis.com/v3/projects/{project_id}/timeSeries`
pub async fn fetch(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let mode = account
        .auth_str("mode")
        .ok()
        .flatten()
        .unwrap_or_else(|| "code_assist".to_string());

    match mode.as_str() {
        "code_assist" => fetch_code_assist(client, account, now).await,
        "cloud_monitoring" => fetch_cloud_monitoring(client, account, now).await,
        other => UsageSnapshot::err(
            account.id.clone(),
            ProviderKind::Gemini,
            account.effective_label(),
            "gemini",
            now,
            format!(
                "unsupported gemini auth.mode `{other}` (use `code_assist` or `cloud_monitoring`)"
            ),
        ),
    }
}

async fn fetch_code_assist(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let method = "POST cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota";
    let token = match resolve_gemini_token(account) {
        Ok(t) => t,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Gemini,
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
        .post(CODE_ASSIST_QUOTA_URL)
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Gemini,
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
                ProviderKind::Gemini,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Gemini,
        account.effective_label(),
        method,
        now,
    );

    if let Some(buckets) = json.get("buckets").and_then(|v| v.as_array()) {
        for b in buckets {
            let model_id = b
                .get("modelId")
                .and_then(|v| v.as_str())
                .unwrap_or("gemini")
                .to_string();
            let token_type = b.get("tokenType").and_then(|v| v.as_str());
            let name = match token_type {
                Some(t) if !t.is_empty() => format!("{model_id} ({t})"),
                _ => model_id,
            };
            let rem_pct = b
                .get("remainingFraction")
                .and_then(value_as_f64)
                .map(|f| (f * 100.0).clamp(0.0, 100.0));
            let resets_at = b
                .get("resetTime")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);

            snap.quotas.push(QuotaWindow {
                name,
                used_percent: rem_pct.map(|r| (100.0 - r).clamp(0.0, 100.0)),
                remaining_percent: rem_pct,
                used: None,
                limit: None,
                unit: Some("percent".to_string()),
                resets_at,
            });
        }
    }

    snap
}

async fn fetch_cloud_monitoring(
    client: &Client,
    account: &AccountConfig,
    now: String,
) -> UsageSnapshot {
    let method = "GET monitoring.googleapis.com/v3/projects/{project}/timeSeries";
    let token = match account.require_auth_str("token") {
        Ok(t) => t,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Gemini,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };
    let project_id = match account.require_auth_str("project_id") {
        Ok(p) => p,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Gemini,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let lookback_hours = account.auth_u64("lookback_hours", 24).max(1);
    let end_secs = now_unix_secs();
    let start_secs = end_secs - (lookback_hours as i64 * 3_600);
    let start_iso = unix_to_rfc3339(start_secs);
    let end_iso = unix_to_rfc3339(end_secs);
    let metric = account
        .auth_str("metric_type")
        .ok()
        .flatten()
        .unwrap_or_else(|| "serviceruntime.googleapis.com/api/request_count".to_string());

    let filter = format!(
        "metric.type = \"{metric}\" AND (resource.labels.service = \"generativelanguage.googleapis.com\" OR resource.labels.service = \"aiplatform.googleapis.com\")"
    );
    let url = format!("https://monitoring.googleapis.com/v3/projects/{project_id}/timeSeries");

    let resp = match client
        .get(&url)
        .bearer_auth(&token)
        .query(&[
            ("filter", filter.as_str()),
            ("interval.startTime", start_iso.as_str()),
            ("interval.endTime", end_iso.as_str()),
            ("aggregation.alignmentPeriod", "3600s"),
            ("aggregation.perSeriesAligner", "ALIGN_SUM"),
        ])
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Gemini,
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
                ProviderKind::Gemini,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let total_requests = sum_monitoring_points(&json);
    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Gemini,
        account.effective_label(),
        method,
        now,
    );
    snap.tokens = Some(TokenUsage {
        input_tokens: 0,
        output_tokens: 0,
        cached_input_tokens: None,
        requests: Some(total_requests),
        period: Some(format!("last_{lookback_hours}h")),
    });
    snap.details = Some(json!({
        "project_id": project_id,
        "metric_type": metric,
        "series_count": json.get("timeSeries").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0),
    }));
    snap
}

fn resolve_gemini_token(account: &AccountConfig) -> Result<String, String> {
    if let Some(tok) = account.auth_str("token")? {
        if !tok.trim().is_empty() {
            return Ok(tok);
        }
    }
    let path = account
        .auth_str("credentials_path")?
        .unwrap_or_else(|| "~/.gemini/oauth_creds.json".to_string());
    read_json_token(
        &path,
        &[
            &["access_token"],
            &["accessToken"],
            &["token", "access_token"],
        ],
    )
}

fn sum_monitoring_points(json: &Value) -> u64 {
    let mut sum = 0u64;
    if let Some(series) = json.get("timeSeries").and_then(|v| v.as_array()) {
        for s in series {
            if let Some(points) = s.get("points").and_then(|v| v.as_array()) {
                for p in points {
                    if let Some(val) = p.get("value") {
                        if let Some(n) = val
                            .get("int64Value")
                            .and_then(value_as_f64)
                            .or_else(|| val.get("doubleValue").and_then(value_as_f64))
                        {
                            if n > 0.0 {
                                sum = sum.saturating_add(n as u64);
                            }
                        }
                    }
                }
            }
        }
    }
    sum
}
