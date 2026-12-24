use std::path::{Path, PathBuf};

use reqwest::Client;
use serde_json::{Map, Value};

use crate::config::AccountConfig;
use crate::custom_config::{
    read_bearer_from_dot_config, resolve_candidate_path, CustomEndpointSpec,
};
use crate::models::{BalanceInfo, ProviderKind, QuotaWindow, TokenUsage, UsageSnapshot};
use crate::providers::{parse_json_response, unix_to_rfc3339, value_as_f64};

/// Queries a user-defined custom HTTP/HTTPS usage endpoint configured via plain-text config
/// and authenticated with an `Authorization: Bearer <token>` credential resolved from `.config`.
pub async fn fetch(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let (spec, endpoint_dir) = match build_effective_spec(account) {
        Ok(pair) => pair,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Custom,
                account.effective_label(),
                "CUSTOM endpoint (config error)",
                now,
                e,
            );
        }
    };

    let method_upper = spec.method.trim().to_ascii_uppercase();
    let method_desc = format!("{method_upper} {}", spec.url.trim());

    if let Err(e) = spec.validate() {
        return UsageSnapshot::err(
            account.id.clone(),
            ProviderKind::Custom,
            spec_label(account, &spec),
            &method_desc,
            now,
            e,
        );
    }

    let token = match resolve_custom_bearer(account, &spec, endpoint_dir.as_deref()) {
        Ok(t) => t,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Custom,
                spec_label(account, &spec),
                &method_desc,
                now,
                e,
            );
        }
    };

    let mut req = match method_upper.as_str() {
        "POST" => client.post(spec.url.trim()),
        _ => client.get(spec.url.trim()),
    };
    req = req.bearer_auth(&token);

    for (hk, hv) in &spec.headers {
        req = req.header(hk.as_str(), hv.as_str());
    }

    if method_upper == "POST" {
        if let Some(body) = spec.body.as_deref().filter(|s| !s.trim().is_empty()) {
            req = req
                .header("content-type", "application/json")
                .body(body.to_string());
        }
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Custom,
                spec_label(account, &spec),
                &method_desc,
                now,
                format!("custom endpoint request failed: {e}"),
            );
        }
    };

    let json = match parse_json_response(resp).await {
        Ok(v) => v,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::Custom,
                spec_label(account, &spec),
                &method_desc,
                now,
                e,
            );
        }
    };

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::Custom,
        spec_label(account, &spec),
        method_desc,
        now,
    );

    populate_snapshot_from_json(&mut snap, &spec, &json);
    snap
}

fn spec_label(account: &AccountConfig, spec: &CustomEndpointSpec) -> String {
    if !account.label.trim().is_empty() && account.label != account.id {
        account.label.clone()
    } else if !spec.label.trim().is_empty() {
        spec.label.clone()
    } else {
        account.effective_label()
    }
}

fn build_effective_spec(
    account: &AccountConfig,
) -> Result<(CustomEndpointSpec, Option<PathBuf>), String> {
    let mut base_dirs: Vec<&Path> = Vec::new();
    if let Some(b) = account.base_dir.as_deref() {
        base_dirs.push(b);
    }
    base_dirs.push(Path::new("."));

    let mut endpoint_dir: Option<PathBuf> = None;
    let mut spec = if let Some(cfg_file) = account.auth_raw_str("config_file")? {
        let resolved = resolve_candidate_path(&cfg_file, &base_dirs);
        endpoint_dir = resolved.parent().map(Path::to_path_buf);
        CustomEndpointSpec::load_from_file(&resolved)?
    } else {
        let default_rel = format!("endpoints/{}.conf", account.id);
        let candidate = resolve_candidate_path(&default_rel, &base_dirs);
        if candidate.exists() {
            endpoint_dir = candidate.parent().map(Path::to_path_buf);
            CustomEndpointSpec::load_from_file(&candidate)?
        } else {
            CustomEndpointSpec {
                id: account.id.clone(),
                label: account.effective_label(),
                cache_ttl_secs: account.cache_ttl_secs,
                ..CustomEndpointSpec::default()
            }
        }
    };

    if spec.id.trim().is_empty() {
        spec.id = account.id.clone();
    }

    // Inline `[accounts.auth]` keys override or supplement the plain-text config file.
    if let Some(v) = account
        .auth_raw_str("url")?
        .or(account.auth_raw_str("endpoint")?)
    {
        spec.url = v;
    }
    if let Some(v) = account.auth_raw_str("method")? {
        spec.method = v.to_ascii_uppercase();
    }
    if let Some(v) = account.auth_raw_str("body")? {
        spec.body = Some(v);
    }
    if let Some(v) = account.auth_raw_str("credential_file")? {
        spec.credential_file = v;
    }
    if let Some(v) = account
        .auth_raw_str("credential_key")?
        .or(account.auth_raw_str("bearer_key")?)
    {
        spec.credential_key = v;
    }
    if let Some(v) = account.auth_raw_str("currency")? {
        spec.currency = v;
    }
    if let Some(v) = account.auth_raw_str("period")? {
        spec.period = Some(v);
    }
    if let Some(v) = account.auth_raw_str("plan_path")? {
        spec.plan_path = Some(v);
    }
    if let Some(v) = account
        .auth_raw_str("remaining_path")?
        .or(account.auth_raw_str("balance_path")?)
    {
        spec.remaining_path = Some(v);
    }
    if let Some(v) = account.auth_raw_str("used_path")? {
        spec.used_path = Some(v);
    }
    if let Some(v) = account.auth_raw_str("total_path")? {
        spec.total_path = Some(v);
    }
    if let Some(v) = account.auth_raw_str("quota_name")? {
        spec.quota_name = Some(v);
    }
    if let Some(v) = account.auth_raw_str("quota_remaining_percent_path")? {
        spec.quota_remaining_percent_path = Some(v);
    }
    if let Some(v) = account.auth_raw_str("quota_used_percent_path")? {
        spec.quota_used_percent_path = Some(v);
    }
    if let Some(v) = account.auth_raw_str("quota_used_path")? {
        spec.quota_used_path = Some(v);
    }
    if let Some(v) = account.auth_raw_str("quota_limit_path")? {
        spec.quota_limit_path = Some(v);
    }
    if let Some(v) = account.auth_raw_str("quota_unit")? {
        spec.quota_unit = Some(v);
    }
    if let Some(v) = account.auth_raw_str("quota_resets_at_path")? {
        spec.quota_resets_at_path = Some(v);
    }
    if let Some(v) = account.auth_raw_str("input_tokens_path")? {
        spec.input_tokens_path = Some(v);
    }
    if let Some(v) = account.auth_raw_str("output_tokens_path")? {
        spec.output_tokens_path = Some(v);
    }
    if let Some(v) = account.auth_raw_str("cached_input_tokens_path")? {
        spec.cached_input_tokens_path = Some(v);
    }
    if let Some(v) = account.auth_raw_str("requests_path")? {
        spec.requests_path = Some(v);
    }

    for (k, v) in &account.auth {
        if let Some(hdr) = k.strip_prefix("header.") {
            if let Some(s) = v.as_str() {
                spec.headers.insert(hdr.to_string(), s.to_string());
            }
        }
    }

    Ok((spec, endpoint_dir))
}

fn resolve_custom_bearer(
    account: &AccountConfig,
    spec: &CustomEndpointSpec,
    endpoint_dir: Option<&Path>,
) -> Result<String, String> {
    // 1. Direct auth.bearer_token / auth.token (supports `.config:KEY`, `.config`, and `env:VAR`)
    if let Some(tok) = account
        .auth_str("bearer_token")?
        .or(account.auth_str("token")?)
        .filter(|s| !s.trim().is_empty())
    {
        return Ok(tok);
    }

    // 2. Plain-text `.config` file specified by `credential_file` + `credential_key`
    let mut base_dirs: Vec<&Path> = Vec::new();
    if let Some(b) = account.base_dir.as_deref() {
        base_dirs.push(b);
    }
    if let Some(ed) = endpoint_dir {
        base_dirs.push(ed);
    }
    base_dirs.push(Path::new("."));

    let dot_config = resolve_candidate_path(&spec.credential_file, &base_dirs);
    read_bearer_from_dot_config(&dot_config, &spec.credential_key)
}

/// Navigates a JSON value using dot-separated paths (supports array indices like `data.items.0.val`
/// or `data.items[0].val`).
pub fn extract_json_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut cur = root;
    for raw_seg in trimmed.split('.') {
        if raw_seg.is_empty() {
            continue;
        }
        if let Some((field, idx_part)) = raw_seg.split_once('[') {
            if !field.is_empty() {
                cur = cur.get(field)?;
            }
            let idx_str = idx_part.trim_end_matches(']');
            let idx: usize = idx_str.parse().ok()?;
            cur = cur.get(idx)?;
        } else if let Ok(idx) = raw_seg.parse::<usize>() {
            cur = if cur.is_array() {
                cur.get(idx)?
            } else {
                cur.get(raw_seg)?
            };
        } else {
            cur = cur.get(raw_seg)?;
        }
    }
    Some(cur)
}

fn first_f64_at(root: &Value, candidates: &[&str]) -> Option<f64> {
    for p in candidates {
        if let Some(n) = extract_json_path(root, p).and_then(value_as_f64) {
            return Some(n);
        }
    }
    None
}

fn first_u64_at(root: &Value, candidates: &[&str]) -> Option<u64> {
    first_f64_at(root, candidates).and_then(|v| {
        if v >= 0.0 {
            Some(v.round() as u64)
        } else {
            None
        }
    })
}

fn first_str_at(root: &Value, candidates: &[&str]) -> Option<String> {
    for p in candidates {
        if let Some(v) = extract_json_path(root, p) {
            if let Some(s) = v.as_str().filter(|s| !s.trim().is_empty()) {
                return Some(s.to_string());
            }
            if let Some(secs) = v.as_i64().filter(|&n| n > 1_000_000_000) {
                return Some(unix_to_rfc3339(secs));
            }
        }
    }
    None
}

fn populate_snapshot_from_json(snap: &mut UsageSnapshot, spec: &CustomEndpointSpec, json: &Value) {
    // 1. Plan
    snap.plan = spec
        .plan_path
        .as_deref()
        .and_then(|p| first_str_at(json, &[p]))
        .or_else(|| first_str_at(json, &["plan", "tier", "data.plan", "data.tier"]));

    // 2. Balance / Spend
    let has_explicit_balance =
        spec.remaining_path.is_some() || spec.used_path.is_some() || spec.total_path.is_some();

    let (mut remaining, used, total) = if has_explicit_balance {
        (
            spec.remaining_path
                .as_deref()
                .and_then(|p| extract_json_path(json, p))
                .and_then(value_as_f64),
            spec.used_path
                .as_deref()
                .and_then(|p| extract_json_path(json, p))
                .and_then(value_as_f64),
            spec.total_path
                .as_deref()
                .and_then(|p| extract_json_path(json, p))
                .and_then(value_as_f64),
        )
    } else {
        (
            first_f64_at(
                json,
                &[
                    "remaining",
                    "balance",
                    "available",
                    "total_available",
                    "credits",
                    "data.remaining",
                    "data.balance",
                    "data.total_available",
                    "info.remaining_budget",
                ],
            ),
            first_f64_at(
                json,
                &[
                    "used",
                    "spend",
                    "total_usage",
                    "data.used",
                    "data.total_usage",
                    "info.spend",
                ],
            ),
            first_f64_at(
                json,
                &[
                    "total",
                    "limit",
                    "max_budget",
                    "total_credits",
                    "data.total_credits",
                    "data.limit",
                    "info.max_budget",
                ],
            ),
        )
    };

    if remaining.is_none() {
        if let (Some(t), Some(u)) = (total, used) {
            remaining = Some((t - u).max(0.0));
        }
    }

    if remaining.is_some() || used.is_some() || total.is_some() {
        snap.balances.push(BalanceInfo {
            currency: if spec.currency.trim().is_empty() {
                "USD".to_string()
            } else {
                spec.currency.trim().to_string()
            },
            remaining,
            used,
            total,
            period: spec.period.clone(),
        });
    }

    // 3. Quota Window
    let has_explicit_quota = spec.quota_remaining_percent_path.is_some()
        || spec.quota_used_percent_path.is_some()
        || (spec.quota_used_path.is_some() && spec.quota_limit_path.is_some());

    let q_used_raw = spec
        .quota_used_path
        .as_deref()
        .and_then(|p| extract_json_path(json, p))
        .and_then(value_as_f64);
    let q_limit_raw = spec
        .quota_limit_path
        .as_deref()
        .and_then(|p| extract_json_path(json, p))
        .and_then(value_as_f64);

    let mut used_pct = if has_explicit_quota {
        spec.quota_used_percent_path
            .as_deref()
            .and_then(|p| extract_json_path(json, p))
            .and_then(value_as_f64)
    } else {
        first_f64_at(
            json,
            &["used_percent", "quota.used_percent", "data.used_percent"],
        )
    };

    let mut rem_pct = if has_explicit_quota {
        spec.quota_remaining_percent_path
            .as_deref()
            .and_then(|p| extract_json_path(json, p))
            .and_then(value_as_f64)
    } else {
        first_f64_at(
            json,
            &[
                "remaining_percent",
                "quota.remaining_percent",
                "data.remaining_percent",
            ],
        )
    };

    if used_pct.is_none() && rem_pct.is_none() {
        if let (Some(u), Some(l)) = (q_used_raw, q_limit_raw) {
            if l > 0.0 {
                let up = ((u / l) * 100.0).clamp(0.0, 100.0);
                used_pct = Some(up);
                rem_pct = Some((100.0 - up).clamp(0.0, 100.0));
            }
        }
    } else if rem_pct.is_none() {
        if let Some(up) = used_pct {
            rem_pct = Some((100.0 - up).clamp(0.0, 100.0));
        }
    } else if used_pct.is_none() {
        if let Some(rp) = rem_pct {
            used_pct = Some((100.0 - rp).clamp(0.0, 100.0));
        }
    }

    if used_pct.is_some() || rem_pct.is_some() || q_used_raw.is_some() {
        let resets_at = spec
            .quota_resets_at_path
            .as_deref()
            .and_then(|p| first_str_at(json, &[p]))
            .or_else(|| {
                first_str_at(
                    json,
                    &["resets_at", "reset_at", "quota.resets_at", "data.resets_at"],
                )
            });

        snap.quotas.push(QuotaWindow {
            name: spec
                .quota_name
                .clone()
                .unwrap_or_else(|| "Custom Quota".to_string()),
            used_percent: used_pct,
            remaining_percent: rem_pct,
            used: q_used_raw,
            limit: q_limit_raw,
            unit: spec
                .quota_unit
                .clone()
                .or_else(|| Some("percent".to_string())),
            resets_at,
        });
    }

    // 4. Token Usage
    let has_explicit_tokens = spec.input_tokens_path.is_some()
        || spec.output_tokens_path.is_some()
        || spec.requests_path.is_some();

    let (in_tok, out_tok, cached_tok, reqs) = if has_explicit_tokens {
        (
            spec.input_tokens_path
                .as_deref()
                .and_then(|p| first_u64_at(json, &[p])),
            spec.output_tokens_path
                .as_deref()
                .and_then(|p| first_u64_at(json, &[p])),
            spec.cached_input_tokens_path
                .as_deref()
                .and_then(|p| first_u64_at(json, &[p])),
            spec.requests_path
                .as_deref()
                .and_then(|p| first_u64_at(json, &[p])),
        )
    } else {
        (
            first_u64_at(
                json,
                &[
                    "input_tokens",
                    "prompt_tokens",
                    "tokens.input_tokens",
                    "usage.prompt_tokens",
                    "usage.input_tokens",
                ],
            ),
            first_u64_at(
                json,
                &[
                    "output_tokens",
                    "completion_tokens",
                    "tokens.output_tokens",
                    "usage.completion_tokens",
                    "usage.output_tokens",
                ],
            ),
            first_u64_at(json, &["cached_input_tokens", "tokens.cached_input_tokens"]),
            first_u64_at(json, &["requests", "total_requests", "usage.requests"]),
        )
    };

    if in_tok.is_some() || out_tok.is_some() || reqs.is_some() {
        snap.tokens = Some(TokenUsage {
            input_tokens: in_tok.unwrap_or(0),
            output_tokens: out_tok.unwrap_or(0),
            cached_input_tokens: cached_tok,
            requests: reqs,
            period: spec.period.clone(),
        });
    }

    snap.details = Some(sanitize_json(json, 0));
}

fn is_sensitive_key(k: &str) -> bool {
    let lower = k.to_ascii_lowercase();
    lower.contains("token") && !lower.contains("tokens") && !lower.ends_with("_token_count")
        || lower.contains("secret")
        || lower.contains("password")
        || lower.contains("api_key")
        || lower.contains("apikey")
        || lower == "authorization"
        || lower == "bearer"
}

fn sanitize_json(v: &Value, depth: usize) -> Value {
    if depth > 4 {
        return Value::String("...".to_string());
    }
    match v {
        Value::Object(map) => {
            let mut clean = Map::new();
            for (k, child) in map.iter().take(24) {
                if is_sensitive_key(k) {
                    clean.insert(k.clone(), Value::String("[REDACTED]".to_string()));
                } else {
                    clean.insert(k.clone(), sanitize_json(child, depth + 1));
                }
            }
            Value::Object(clean)
        }
        Value::Array(arr) => Value::Array(
            arr.iter()
                .take(10)
                .map(|item| sanitize_json(item, depth + 1))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom_config::upsert_dot_config_credential;
    use crate::models::QueryStatus;
    use crate::providers::fetch_account_usage;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::get;
    use axum::{Json, Router};
    use serde_json::json;

    #[test]
    fn extracts_nested_dot_and_array_paths() {
        let payload = json!({
            "data": {
                "wallets": [
                    { "currency": "USD", "remaining": "84.25", "used": 15.75 }
                ],
                "quota": { "remaining_percent": 72.5 }
            }
        });
        assert_eq!(
            extract_json_path(&payload, "data.wallets[0].remaining").and_then(value_as_f64),
            Some(84.25)
        );
        assert_eq!(
            extract_json_path(&payload, "data.wallets.0.used").and_then(value_as_f64),
            Some(15.75)
        );
        assert_eq!(
            extract_json_path(&payload, "data.quota.remaining_percent").and_then(value_as_f64),
            Some(72.5)
        );
    }

    #[tokio::test]
    async fn custom_endpoint_sends_bearer_from_dot_config_and_parses_plain_text_spec() {
        let app = Router::new().route(
            "/v1/custom-usage",
            get(|headers: HeaderMap| async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth != "Bearer sk-dotconfig-live-bearer-999" {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({ "error": "invalid bearer" })),
                    );
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "plan": "Enterprise Gateway",
                        "wallet": { "left": 240.5, "spent": 59.5, "cap": 300.0 },
                        "rate": { "pct_left": 80.0, "resets": "2026-12-31T00:00:00Z" },
                        "stats": { "in_tok": 120_000, "out_tok": 34_000, "reqs": 95 },
                        "access_token": "should-never-leak"
                    })),
                )
            }),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp_dir =
            std::env::temp_dir().join(format!("llm_usage_custom_e2e_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(tmp_dir.join("endpoints")).unwrap();

        let dot_cfg = tmp_dir.join(".config");
        upsert_dot_config_credential(
            &dot_cfg,
            "CUSTOM_PROXY_TOKEN",
            Some("sk-dotconfig-live-bearer-999"),
        )
        .unwrap();

        let plain_conf = format!(
            "id = lab-proxy\n\
             label = Lab Custom Proxy\n\
             url = http://{addr}/v1/custom-usage\n\
             method = GET\n\
             credential_file = .config\n\
             credential_key = CUSTOM_PROXY_TOKEN\n\
             currency = USD\n\
             plan_path = plan\n\
             remaining_path = wallet.left\n\
             used_path = wallet.spent\n\
             total_path = wallet.cap\n\
             quota_name = Gateway Window\n\
             quota_remaining_percent_path = rate.pct_left\n\
             quota_resets_at_path = rate.resets\n\
             input_tokens_path = stats.in_tok\n\
             output_tokens_path = stats.out_tok\n\
             requests_path = stats.reqs\n"
        );
        std::fs::write(tmp_dir.join("endpoints/lab-proxy.conf"), plain_conf).unwrap();

        let mut auth = std::collections::BTreeMap::new();
        auth.insert(
            "config_file".to_string(),
            toml::Value::String("endpoints/lab-proxy.conf".to_string()),
        );
        let account = AccountConfig {
            id: "lab-proxy".to_string(),
            provider: ProviderKind::Custom,
            label: String::new(),
            enabled: true,
            cache_ttl_secs: 60,
            auth,
            base_dir: Some(tmp_dir.clone()),
        };

        let client = Client::new();
        let snap = fetch_account_usage(&client, &account).await;
        assert!(
            matches!(snap.status, QueryStatus::Ok),
            "error: {:?}",
            snap.error
        );
        assert_eq!(snap.label, "Lab Custom Proxy");
        assert_eq!(snap.plan.as_deref(), Some("Enterprise Gateway"));
        assert_eq!(snap.balances[0].remaining, Some(240.5));
        assert_eq!(snap.balances[0].used, Some(59.5));
        assert_eq!(snap.balances[0].total, Some(300.0));
        assert_eq!(snap.quotas[0].remaining_percent, Some(80.0));
        assert_eq!(snap.quotas[0].used_percent, Some(20.0));
        assert_eq!(snap.tokens.as_ref().unwrap().input_tokens, 120_000);
        assert_eq!(snap.tokens.as_ref().unwrap().requests, Some(95));
        assert_eq!(
            snap.details
                .as_ref()
                .and_then(|d| d.get("access_token"))
                .and_then(|v| v.as_str()),
            Some("[REDACTED]")
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
