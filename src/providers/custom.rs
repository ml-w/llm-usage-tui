use std::path::{Path, PathBuf};

use reqwest::Client;
use serde_json::{Map, Value};

use crate::config::AccountConfig;
use crate::custom_config::{
    read_bearer_from_dot_config, resolve_candidate_path, CustomEndpointSpec,
};
use crate::models::{BalanceInfo, ProviderKind, QuotaWindow, TokenUsage, UsageSnapshot};
use crate::providers::{parse_json_response, unix_to_rfc3339, value_as_f64};

/// Queries a user-defined custom HTTP/HTTPS usage endpoint configured via plain-text config,
/// authenticated with `Authorization: Bearer <token>` from `.config`, and shapes the returned
/// JSON content according to user-configured `response_template`, `response_fields`, `json.<key>`,
/// `response_root`, or `response_json`.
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

    let method_upper = if spec.method.trim().is_empty() {
        "GET".to_string()
    } else {
        spec.method.trim().to_ascii_uppercase()
    };
    let method_desc = if spec.url.trim().is_empty() {
        "STATIC custom JSON".to_string()
    } else {
        format!("{method_upper} {}", spec.url.trim())
    };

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

    // Optional literal `response_json` override when `url` is empty (or static payload mode)
    let json: Value = if spec.url.trim().is_empty() {
        match spec
            .response_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
        {
            Some(v) => v,
            None => {
                return UsageSnapshot::err(
                    account.id.clone(),
                    ProviderKind::Custom,
                    spec_label(account, &spec),
                    &method_desc,
                    now,
                    "missing `url` or valid `response_json`",
                );
            }
        }
    } else {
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

        match parse_json_response(resp).await {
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

pub fn build_effective_spec(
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
                ..CustomEndpointSpec::new_defaults()
            }
        }
    };

    if spec.id.trim().is_empty() {
        spec.id = account.id.clone();
    }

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
    if let Some(v) = account.auth_raw_str("response_fields")? {
        spec.response_fields = Some(v);
    }
    if let Some(v) = account.auth_raw_str("response_template")? {
        spec.response_template = Some(v);
    }
    if let Some(v) = account.auth_raw_str("response_root")? {
        spec.response_root = Some(v);
    }
    if let Some(v) = account.auth_raw_str("response_json")? {
        spec.response_json = Some(v);
    }

    for (k, v) in &account.auth {
        if let Some(hdr) = k.strip_prefix("header.") {
            if let Some(s) = v.as_str() {
                spec.headers.insert(hdr.to_string(), s.to_string());
            }
        } else if let Some(jk) = k.strip_prefix("json.") {
            if let Some(s) = v.as_str() {
                spec.json_projections.insert(jk.to_string(), s.to_string());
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
    if let Some(tok) = account
        .auth_str("bearer_token")?
        .or(account.auth_str("token")?)
        .filter(|s| !s.trim().is_empty())
    {
        return Ok(tok);
    }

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

pub fn extract_json_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "$" || trimmed == "." {
        return Some(root);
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
    first_f64_at(root, candidates).and_then(|v| (v >= 0.0).then(|| v.round() as u64))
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

/// Constructs the user-decided JSON content returned for a custom endpoint (`GET /api/custom/{id}`
/// and `UsageSnapshot.details`).
///
/// Precedence:
/// 1. `response_json` (explicit user-provided JSON literal when URL is also set)
/// 2. `response_template` (JSON template substituting `"${dot.path}"` with typed JSON values)
/// 3. `response_fields` (`key:dot.path, path2`) + `json.<key> = <dot.path>` projections
/// 4. `response_root` (subtree at `dot.path`)
/// 5. Sanitized upstream JSON
pub fn shape_returned_json(spec: &CustomEndpointSpec, raw_json: &Value) -> Value {
    if !spec.url.trim().is_empty() {
        if let Some(explicit) = spec
            .response_json
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
        {
            return render_template_node(&explicit, raw_json, spec);
        }
    }

    if let Some(tpl_str) = spec
        .response_template
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        if let Ok(tpl_val) = serde_json::from_str::<Value>(tpl_str) {
            return render_template_node(&tpl_val, raw_json, spec);
        }
    }

    let has_fields = spec
        .response_fields
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || !spec.json_projections.is_empty();

    if has_fields {
        let mut out = Map::new();
        if let Some(rf) = spec.response_fields.as_deref() {
            for entry in rf.split(',') {
                let item = entry.trim();
                if item.is_empty() {
                    continue;
                }
                let (out_key, path) = if let Some((k, p)) = item.split_once(':') {
                    (k.trim(), p.trim())
                } else {
                    let leaf = item.rsplit('.').next().unwrap_or(item).trim();
                    (leaf, item)
                };
                if out_key.is_empty() || path.is_empty() {
                    continue;
                }
                let val = extract_json_path(raw_json, path)
                    .map(|v| sanitize_json(v, 0))
                    .unwrap_or(Value::Null);
                out.insert(out_key.to_string(), val);
            }
        }
        for (out_key, expr) in &spec.json_projections {
            let trimmed = expr.trim();
            let val = if trimmed.contains("${") || trimmed.contains("{id}") {
                interpolate_string(trimmed, raw_json, spec)
            } else {
                extract_json_path(raw_json, trimmed)
                    .map(|v| sanitize_json(v, 0))
                    .unwrap_or(Value::Null)
            };
            out.insert(out_key.clone(), val);
        }
        return Value::Object(out);
    }

    if let Some(root_path) = spec
        .response_root
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        return extract_json_path(raw_json, root_path)
            .map(|v| sanitize_json(v, 0))
            .unwrap_or(Value::Null);
    }

    sanitize_json(raw_json, 0)
}

fn render_template_node(node: &Value, raw_json: &Value, spec: &CustomEndpointSpec) -> Value {
    match node {
        Value::String(s) => interpolate_string(s, raw_json, spec),
        Value::Array(arr) => Value::Array(
            arr.iter()
                .map(|item| render_template_node(item, raw_json, spec))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(k.clone(), render_template_node(v, raw_json, spec));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn interpolate_string(s: &str, raw_json: &Value, spec: &CustomEndpointSpec) -> Value {
    // Exact single placeholder `"${dot.path}"` preserves native JSON type (number/bool/object/array)
    if let Some(inner) = s.strip_prefix("${").and_then(|rest| rest.strip_suffix('}')) {
        if !inner.contains("${") {
            let key = inner.trim();
            if key == "id" {
                return Value::String(spec.id.clone());
            }
            if key == "label" {
                return Value::String(spec.label.clone());
            }
            return extract_json_path(raw_json, key)
                .map(|v| sanitize_json(v, 0))
                .unwrap_or(Value::Null);
        }
    }

    let mut result = s.replace("{id}", &spec.id).replace("{label}", &spec.label);
    while let Some(start) = result.find("${") {
        let Some(end_rel) = result[start + 2..].find('}') else {
            break;
        };
        let end = start + 2 + end_rel;
        let path = result[start + 2..end].trim();
        let replacement = match extract_json_path(raw_json, path) {
            Some(Value::String(st)) => st.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        };
        result.replace_range(start..=end, &replacement);
    }
    Value::String(result)
}

fn populate_snapshot_from_json(snap: &mut UsageSnapshot, spec: &CustomEndpointSpec, json: &Value) {
    snap.plan = spec
        .plan_path
        .as_deref()
        .and_then(|p| first_str_at(json, &[p]))
        .or_else(|| first_str_at(json, &["plan", "tier", "data.plan", "data.tier"]));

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

    snap.details = Some(shape_returned_json(spec, json));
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

/// Flattens a JSON payload into `(dot_path, preview_text)` pairs for the TUI interactive
/// Return JSON Field Picker, skipping sensitive credential keys.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn flatten_json_paths(root: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    flatten_json_rec(root, "", 0, &mut out);
    out
}

#[cfg_attr(not(feature = "tui"), allow(dead_code))]
fn flatten_json_rec(v: &Value, prefix: &str, depth: usize, out: &mut Vec<(String, String)>) {
    if out.len() >= 48 || depth > 5 {
        return;
    }
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                if is_sensitive_key(k) {
                    continue;
                }
                let next = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                match child {
                    Value::Object(_) => flatten_json_rec(child, &next, depth + 1, out),
                    Value::Array(arr) => {
                        let preview = format!("[array len={}]", arr.len());
                        out.push((next.clone(), preview));
                        if let Some(first) = arr.first() {
                            flatten_json_rec(first, &format!("{next}.0"), depth + 1, out);
                        }
                    }
                    scalar => {
                        let txt: String = scalar.to_string().chars().take(36).collect();
                        out.push((next, txt));
                    }
                }
            }
        }
        Value::Array(arr) => {
            for (idx, child) in arr.iter().take(4).enumerate() {
                let next = if prefix.is_empty() {
                    idx.to_string()
                } else {
                    format!("{prefix}.{idx}")
                };
                flatten_json_rec(child, &next, depth + 1, out);
            }
        }
        scalar => {
            if !prefix.is_empty() {
                let txt: String = scalar.to_string().chars().take(36).collect();
                out.push((prefix.to_string(), txt));
            }
        }
    }
}

/// Executes a live test request from the TUI Custom Endpoint Studio (`Ctrl+T` / `Test & Discover`),
/// returning `(sanitized_upstream_json, elapsed_ms)`.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub async fn probe_custom_endpoint(
    client: &Client,
    spec: &CustomEndpointSpec,
    inline_token: Option<&str>,
    base_dir: Option<&Path>,
) -> Result<(Value, u128), String> {
    let started = std::time::Instant::now();
    if spec.url.trim().is_empty() {
        let v = spec
            .response_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .ok_or_else(|| "Enter an Endpoint URL first".to_string())?;
        return Ok((sanitize_json(&v, 0), started.elapsed().as_millis()));
    }

    let token = if let Some(tok) = inline_token.map(str::trim).filter(|s| !s.is_empty()) {
        tok.to_string()
    } else {
        let cred_file = if spec.credential_file.trim().is_empty() {
            ".config"
        } else {
            spec.credential_file.trim()
        };
        let cred_key = if spec.credential_key.trim().is_empty() {
            "BEARER_TOKEN"
        } else {
            spec.credential_key.trim()
        };
        let mut bases: Vec<&Path> = Vec::new();
        if let Some(b) = base_dir {
            bases.push(b);
        }
        bases.push(Path::new("."));
        let dot_path = resolve_candidate_path(cred_file, &bases);
        read_bearer_from_dot_config(&dot_path, cred_key)?
    };

    let method_upper = if spec.method.trim().is_empty() {
        "GET".to_string()
    } else {
        spec.method.trim().to_ascii_uppercase()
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
    let resp = req
        .send()
        .await
        .map_err(|e| format!("probe request failed: {e}"))?;
    let parsed = parse_json_response(resp).await?;
    Ok((sanitize_json(&parsed, 0), started.elapsed().as_millis()))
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
    fn shapes_user_decided_json_via_fields_and_templates() {
        let upstream = json!({
            "plan": "Pro Lab",
            "wallet": { "left": 182.75, "cap": 250.0 },
            "rate": { "pct_left": 73.1 },
            "internal_noise": [1, 2, 3]
        });

        let mut field_spec = CustomEndpointSpec::new_defaults();
        field_spec.id = "gw".to_string();
        field_spec.response_fields = Some("credits_left:wallet.left, plan".to_string());
        field_spec
            .json_projections
            .insert("pct".to_string(), "rate.pct_left".to_string());

        let shaped = shape_returned_json(&field_spec, &upstream);
        assert_eq!(
            shaped,
            json!({
                "credits_left": 182.75,
                "plan": "Pro Lab",
                "pct": 73.1
            })
        );

        let mut tpl_spec = CustomEndpointSpec::new_defaults();
        tpl_spec.id = "gw".to_string();
        tpl_spec.response_template = Some(
            r#"{"endpoint":"{id}","remaining":"${wallet.left}","summary":"${plan} (${rate.pct_left}%)"}"#
                .to_string(),
        );
        let tpl_shaped = shape_returned_json(&tpl_spec, &upstream);
        assert_eq!(
            tpl_shaped,
            json!({
                "endpoint": "gw",
                "remaining": 182.75,
                "summary": "Pro Lab (73.1%)"
            })
        );
    }

    #[tokio::test]
    async fn custom_endpoint_sends_bearer_from_dot_config_and_returns_user_decided_json() {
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
                        "unwanted_debug_blob": "ignored"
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
             requests_path = stats.reqs\n\
             response_fields = tier:plan, usd_left:wallet.left, pct_left:rate.pct_left\n"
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
        assert_eq!(
            snap.details,
            Some(json!({
                "tier": "Enterprise Gateway",
                "usd_left": 240.5,
                "pct_left": 80.0
            }))
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn flattens_json_paths_and_derives_provider_labels() {
        let sample = json!({
            "api_key": "secret-should-be-skipped",
            "data": {
                "plan": "Pro",
                "remaining_credits": 92.5,
                "quota": { "remaining_percent": 80.0 }
            }
        });
        let paths = flatten_json_paths(&sample);
        assert!(paths.iter().all(|(k, _)| !k.contains("api_key")));
        assert!(paths.iter().any(|(k, _)| k == "data.plan"));
        assert!(paths.iter().any(|(k, _)| k == "data.remaining_credits"));

        assert_eq!(
            crate::models::derive_slug_and_label_from_url("https://api.together.xyz/v1/usage"),
            Some(("together".to_string(), "Together".to_string()))
        );
        let existing = vec!["poe".to_string()];
        assert_eq!(
            crate::models::suggest_unique_id_and_label(
                crate::models::ProviderKind::Poe,
                &existing,
            ),
            ("poe-2".to_string(), "Poe 2".to_string())
        );
    }
}
