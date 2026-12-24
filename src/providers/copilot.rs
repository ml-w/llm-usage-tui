use std::path::PathBuf;
use std::time::Duration;

use reqwest::Client;
use serde_json::{json, Value};
use tokio::process::Command;
use tokio::time::timeout;

use crate::config::AccountConfig;
use crate::models::{BalanceInfo, ProviderKind, QuotaWindow, UsageSnapshot};
use crate::providers::{parse_json_response, unix_to_rfc3339, value_as_f64};

const COPILOT_CLI_USER_AGENT: &str = "copilot/1.0.82";
const GITHUB_API_VERSION: &str = "2022-11-28";

/// Queries GitHub Copilot usage & quota limits, modeled on `omp usage`:
/// 1. `mode = "omp"` (or automatic fallback when `token` is omitted): executes
///    `omp usage --provider github-copilot --json` against stored `omp` logins.
/// 2. Direct token mode (`token` / `api_key` or local `~/.config/github-copilot/*.json`):
///    queries `GET {api_base}/copilot_internal/user` (supporting `token_based_billing` AI Credits
///    and Premium Requests) with fallback to GitHub's REST billing endpoint
///    `GET {api_base}/users/{username}/settings/billing/premium_request/usage` for PATs.
pub async fn fetch(client: &Client, account: &AccountConfig, now: String) -> UsageSnapshot {
    let explicit_mode = account
        .auth_str("mode")
        .ok()
        .flatten()
        .map(|s| s.to_ascii_lowercase());

    let explicit_token = account
        .auth_str("token")
        .ok()
        .flatten()
        .or_else(|| account.auth_str("api_key").ok().flatten())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("COPILOT_GITHUB_TOKEN")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });

    if explicit_mode.as_deref() == Some("omp") {
        return fetch_via_omp_cli(account, ProviderKind::GithubCopilot, "github-copilot", now)
            .await;
    }

    if let Some(token) = explicit_token.or_else(discover_local_copilot_file_token) {
        return fetch_with_github_token(client, account, &token, now).await;
    }

    // No token configured directly: delegate to `omp usage --provider github-copilot --json`
    fetch_via_omp_cli(account, ProviderKind::GithubCopilot, "github-copilot", now).await
}

pub fn resolve_omp_binary(configured: Option<&str>) -> String {
    if let Some(c) = configured.filter(|s| !s.trim().is_empty()) {
        let expanded = AccountConfig::expand_tilde(c);
        if c.contains('/') {
            return expanded.to_string_lossy().into_owned();
        }
    }
    let bin_name = configured.filter(|s| !s.trim().is_empty()).unwrap_or("omp");
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(bin_name);
            if cand.is_file() {
                return cand.to_string_lossy().into_owned();
            }
        }
    }
    for fixed in ["/opt/homebrew/bin/omp", "/usr/local/bin/omp"] {
        let p = PathBuf::from(fixed);
        if p.is_file() {
            return fixed.to_string();
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        for rel in [".bun/bin/omp", ".local/bin/omp"] {
            let cand = PathBuf::from(&home).join(rel);
            if cand.is_file() {
                return cand.to_string_lossy().into_owned();
            }
        }
    }
    bin_name.to_string()
}

pub async fn fetch_via_omp_cli(
    account: &AccountConfig,
    provider_kind: ProviderKind,
    omp_provider_id: &str,
    now: String,
) -> UsageSnapshot {
    let method = format!("omp usage --provider {omp_provider_id} --json");
    let configured_bin = account.auth_str("binary").ok().flatten();
    let binary = resolve_omp_binary(configured_bin.as_deref());
    let timeout_secs = account.auth_u64("timeout_secs", 30);

    let mut cmd = Command::new(&binary);
    cmd.args(["usage", "--provider", omp_provider_id, "--json"]);
    if let Ok(Some(ext)) = account.auth_str("omp_extension") {
        if !ext.trim().is_empty() {
            cmd.args(["-e", ext.trim()]);
        }
    }
    if let Ok(Some(home_dir)) = account.auth_str("home_dir") {
        cmd.env("HOME", AccountConfig::expand_tilde(&home_dir));
    }

    let output = match timeout(Duration::from_secs(timeout_secs), cmd.output()).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => {
            return UsageSnapshot::err(
                account.id.clone(),
                provider_kind,
                account.effective_label(),
                &method,
                now,
                format!("failed to execute `{binary}`: {e}"),
            );
        }
        Err(_) => {
            return UsageSnapshot::err(
                account.id.clone(),
                provider_kind,
                account.effective_label(),
                &method,
                now,
                format!("`{method}` timed out after {timeout_secs}s"),
            );
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if !output.status.success() && stdout.trim().is_empty() {
        let msg = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            format!("`{binary}` exited with {}", output.status)
        };
        return UsageSnapshot::err(
            account.id.clone(),
            provider_kind,
            account.effective_label(),
            &method,
            now,
            msg,
        );
    }

    let parsed: Value = match serde_json::from_str(stdout.trim()) {
        Ok(v) => v,
        Err(e) => {
            let detail = if !stderr.trim().is_empty() {
                stderr.trim().to_string()
            } else {
                format!("failed to parse JSON from `{method}`: {e}")
            };
            return UsageSnapshot::err(
                account.id.clone(),
                provider_kind,
                account.effective_label(),
                &method,
                now,
                detail,
            );
        }
    };

    let filter = account.auth_str("account_filter").ok().flatten();
    parse_omp_usage_json(
        account.id.clone(),
        account.effective_label(),
        provider_kind,
        &method,
        now,
        &parsed,
        filter.as_deref(),
    )
}

/// Parses `omp usage --json` output (`{ generatedAt, reports: [ { provider, limits, metadata } ] }`).
pub fn parse_omp_usage_json(
    account_id: String,
    label: String,
    provider_kind: ProviderKind,
    method: &str,
    now: String,
    payload: &Value,
    account_filter: Option<&str>,
) -> UsageSnapshot {
    let Some(reports) = payload.get("reports").and_then(|v| v.as_array()) else {
        return UsageSnapshot::err(
            account_id,
            provider_kind,
            label,
            method,
            now,
            "missing `reports` array in `omp usage --json` output",
        );
    };

    let matching_report = reports.iter().find(|r| {
        let Some(needle) = account_filter.map(str::trim).filter(|s| !s.is_empty()) else {
            return true;
        };
        let meta = r.get("metadata");
        let acc = meta
            .and_then(|m| m.get("accountId"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let email = meta
            .and_then(|m| m.get("email"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        acc.eq_ignore_ascii_case(needle) || email.eq_ignore_ascii_case(needle)
    });

    let Some(report) = matching_report else {
        let hint = if payload
            .get("accountsWithoutUsage")
            .and_then(|v| v.as_array())
            .is_some_and(|a| !a.is_empty())
        {
            "account found in `omp`, but upstream usage report was unavailable"
        } else {
            "no authenticated account report returned by `omp usage` (run `omp` and `/login` or set `auth.token`)"
        };
        return UsageSnapshot::err(account_id, provider_kind, label, method, now, hint);
    };

    let mut snap = UsageSnapshot::ok(account_id, provider_kind, label, method, now);
    let meta = report.get("metadata");

    snap.plan = meta
        .and_then(|m| m.get("plan").or_else(|| m.get("tier")))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    let fallback_reset = meta
        .and_then(|m| m.get("quotaResetDate"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    if let Some(limits) = report.get("limits").and_then(|v| v.as_array()) {
        for lim in limits {
            let lim_label = lim
                .get("label")
                .or_else(|| lim.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("Quota")
                .to_string();

            if snap.plan.is_none() {
                snap.plan = lim
                    .get("scope")
                    .and_then(|s| s.get("tier"))
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
            }

            let amount = lim.get("amount").unwrap_or(&Value::Null);
            let unit = amount
                .get("unit")
                .and_then(|v| v.as_str())
                .unwrap_or("requests");
            let used = amount.get("used").and_then(value_as_f64);
            let max_limit = amount.get("limit").and_then(value_as_f64);
            let remaining = amount.get("remaining").and_then(value_as_f64);

            let is_unlimited = lim
                .get("notes")
                .and_then(|v| v.as_array())
                .is_some_and(|arr| {
                    arr.iter().any(|n| {
                        n.as_str()
                            .is_some_and(|s| s.eq_ignore_ascii_case("unlimited"))
                    })
                });

            let rem_pct = if is_unlimited {
                Some(100.0)
            } else {
                amount
                    .get("remainingFraction")
                    .and_then(value_as_f64)
                    .map(|f| (f * 100.0).clamp(0.0, 100.0))
                    .or_else(|| match (remaining, max_limit) {
                        (Some(r), Some(l)) if l > 0.0 => Some(((r / l) * 100.0).clamp(0.0, 100.0)),
                        _ => None,
                    })
            };

            let used_pct = if is_unlimited {
                Some(0.0)
            } else {
                amount
                    .get("usedFraction")
                    .and_then(value_as_f64)
                    .map(|f| (f * 100.0).clamp(0.0, 100.0))
                    .or_else(|| rem_pct.map(|r| (100.0 - r).clamp(0.0, 100.0)))
            };

            let resets_at = lim
                .get("window")
                .and_then(|w| w.get("resetsAt"))
                .and_then(|v| {
                    v.as_i64()
                        .map(|ms| {
                            if ms > 10_000_000_000 {
                                unix_to_rfc3339(ms / 1000)
                            } else {
                                unix_to_rfc3339(ms)
                            }
                        })
                        .or_else(|| v.as_str().map(ToString::to_string))
                })
                .or_else(|| fallback_reset.clone());

            if unit.eq_ignore_ascii_case("usd") && rem_pct.is_none() {
                snap.balances.push(BalanceInfo {
                    currency: "USD".to_string(),
                    remaining,
                    used,
                    total: max_limit,
                    period: lim
                        .get("window")
                        .and_then(|w| w.get("label"))
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string),
                });
            } else {
                snap.quotas.push(QuotaWindow {
                    name: lim_label,
                    used_percent: used_pct,
                    remaining_percent: rem_pct,
                    used,
                    limit: max_limit,
                    unit: Some(unit.to_string()),
                    resets_at,
                });
            }
        }
    }

    snap.details = meta.cloned();
    snap
}

/// Normalizes public GitHub or GitHub Enterprise base URLs following `omp`'s `githubApiBaseUrlFor`.
pub fn github_api_base_url_for(api_base: Option<&str>, enterprise_url: Option<&str>) -> String {
    if let Some(base) = api_base.map(str::trim).filter(|s| !s.is_empty()) {
        if !base.contains("githubcopilot.com") {
            return base.trim_end_matches('/').to_string();
        }
    }
    let Some(ent) = enterprise_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return "https://api.github.com".to_string();
    };
    if ent.starts_with("http://") || ent.starts_with("https://") {
        let trimmed = ent.trim_end_matches('/');
        if let Some(host) = trimmed
            .strip_prefix("https://")
            .or_else(|| trimmed.strip_prefix("http://"))
        {
            if !host.starts_with("api.") && !host.contains('/') {
                return format!("https://api.{host}");
            }
        }
        return trimmed.to_string();
    }
    if ent.starts_with("api.") {
        format!("https://{}", ent.trim_end_matches('/'))
    } else {
        format!("https://api.{}", ent.trim_end_matches('/'))
    }
}

fn discover_local_copilot_file_token() -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    let cfg_dir = PathBuf::from(home).join(".config").join("github-copilot");
    for file_name in ["apps.json", "hosts.json"] {
        let path = cfg_dir.join(file_name);
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(json) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if let Some(obj) = json.as_object() {
            for (_host, entry) in obj {
                if let Some(tok) = entry
                    .get("oauth_token")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                {
                    return Some(tok.to_string());
                }
            }
        }
    }
    None
}

async fn fetch_with_github_token(
    client: &Client,
    account: &AccountConfig,
    token: &str,
    now: String,
) -> UsageSnapshot {
    let api_base = github_api_base_url_for(
        account.auth_str("api_base").ok().flatten().as_deref(),
        account.auth_str("enterprise_url").ok().flatten().as_deref(),
    );

    // 1. Try Copilot internal quota endpoint (`GET {api_base}/copilot_internal/user`)
    let internal_url = format!("{api_base}/copilot_internal/user");
    let internal_res = client
        .get(&internal_url)
        .bearer_auth(token)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .header("User-Agent", COPILOT_CLI_USER_AGENT)
        .send()
        .await;

    let internal_err = match internal_res {
        Ok(resp) => match parse_json_response(resp).await {
            Ok(json) => {
                let mut snap = UsageSnapshot::ok(
                    account.id.clone(),
                    ProviderKind::GithubCopilot,
                    account.effective_label(),
                    format!("GET {internal_url}"),
                    now,
                );
                populate_from_copilot_internal(&mut snap, &json);
                return snap;
            }
            Err(e) => e,
        },
        Err(e) => format!("request failed: {e}"),
    };

    // 2. Fallback for GitHub PATs (following `omp`'s `fetchBillingUsage`):
    //    Resolve username (`/user` or `auth.username`) -> `/users/{user}/settings/billing/premium_request/usage`
    let username = match account.auth_str("username").ok().flatten() {
        Some(u) if !u.trim().is_empty() => Some(u.trim().to_string()),
        _ => resolve_github_username(client, &api_base, token).await.ok(),
    };

    if let Some(user) = username {
        let billing_url = format!("{api_base}/users/{user}/settings/billing/premium_request/usage");
        if let Ok(resp) = client
            .get(&billing_url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", COPILOT_CLI_USER_AGENT)
            .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
            .send()
            .await
        {
            if let Ok(billing_json) = parse_json_response(resp).await {
                let mut snap = UsageSnapshot::ok(
                    account.id.clone(),
                    ProviderKind::GithubCopilot,
                    account.effective_label(),
                    format!("GET {billing_url}"),
                    now,
                );
                populate_from_billing_usage(&mut snap, &billing_json);
                return snap;
            }
        }
    }

    UsageSnapshot::err(
        account.id.clone(),
        ProviderKind::GithubCopilot,
        account.effective_label(),
        format!("GET {internal_url}"),
        now,
        internal_err,
    )
}

async fn resolve_github_username(
    client: &Client,
    api_base: &str,
    token: &str,
) -> Result<String, String> {
    let resp = client
        .get(format!("{api_base}/user"))
        .bearer_auth(token)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", COPILOT_CLI_USER_AGENT)
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
        .send()
        .await
        .map_err(|e| format!("GET /user failed: {e}"))?;
    let json = parse_json_response(resp).await?;
    json.get("login")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| "missing `login` in GitHub /user response".to_string())
}

fn read_copilot_token_billing(data: &Value) -> bool {
    let root_flag = data.get("token_based_billing").and_then(|v| v.as_bool());
    let prem_flag = data
        .get("quota_snapshots")
        .and_then(|s| s.get("premium_interactions"))
        .and_then(|p| p.get("token_based_billing"))
        .and_then(|v| v.as_bool());
    root_flag == Some(true) || prem_flag == Some(true)
}

pub fn populate_from_copilot_internal(snap: &mut UsageSnapshot, json: &Value) {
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

    let account_credits_mode = read_copilot_token_billing(json);
    let mut overage_total = 0.0_f64;

    if let Some(snapshots) = json.get("quota_snapshots").and_then(|v| v.as_object()) {
        // Ordered priority matching `omp`'s `normalizeQuotaSnapshots`:
        // 1. `premium_interactions` ("Premium Requests" or "AI Credits")
        // 2. `chat` (when non-unlimited, or if no other finite quota exists)
        // 3. `completions` (when non-unlimited)
        // 4. Any additional custom snapshot keys
        let known_order = [
            (
                "premium_interactions",
                "Premium Requests",
                "AI Credits",
                true,
            ),
            ("chat", "Chat Requests", "Chat AI Credits", false),
            ("completions", "Completions", "Completion AI Credits", false),
        ];

        for (key, req_label, cred_label, always_include) in known_order {
            let Some(info) = snapshots.get(key) else {
                continue;
            };
            let unlimited = info
                .get("unlimited")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if unlimited && !always_include {
                continue;
            }
            let is_credits = if key == "premium_interactions" {
                account_credits_mode
            } else {
                info.get("token_based_billing")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            };
            if let Some(over) = info.get("overage_count").and_then(value_as_f64) {
                overage_total += over;
            }
            if let Some(q) = build_copilot_quota_window(
                if is_credits { cred_label } else { req_label },
                info,
                is_credits,
                reset_date.clone(),
            ) {
                snap.quotas.push(q);
            }
        }

        // If `premium_interactions` was absent and all known buckets were unlimited, show Chat/Completions as unlimited
        if snap.quotas.is_empty() {
            for (quota_name, info) in snapshots {
                let is_credits = info
                    .get("token_based_billing")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if let Some(q) =
                    build_copilot_quota_window(quota_name, info, is_credits, reset_date.clone())
                {
                    snap.quotas.push(q);
                }
            }
        }
    }

    snap.details = Some(json!({
        "copilot_plan": snap.plan,
        "token_based_billing": account_credits_mode,
        "quota_reset_date": reset_date,
        "overage_count": overage_total,
    }));
}

fn build_copilot_quota_window(
    label: &str,
    info: &Value,
    is_credits: bool,
    resets_at: Option<String>,
) -> Option<QuotaWindow> {
    let unlimited = info
        .get("unlimited")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let entitlement = info.get("entitlement").and_then(value_as_f64);
    let remaining = info
        .get("remaining")
        .or_else(|| info.get("quota_remaining"))
        .and_then(value_as_f64);
    let pct_remaining = if unlimited {
        Some(100.0)
    } else {
        info.get("percent_remaining")
            .and_then(value_as_f64)
            .map(|p| p.clamp(0.0, 100.0))
            .or_else(|| match (remaining, entitlement) {
                (Some(r), Some(e)) if e > 0.0 => Some(((r / e) * 100.0).clamp(0.0, 100.0)),
                _ => None,
            })
    };

    if pct_remaining.is_none() && entitlement.is_none() && !unlimited {
        return None;
    }

    let used = if unlimited {
        None
    } else {
        match (entitlement, remaining) {
            (Some(e), Some(r)) => Some((e - r).max(0.0)),
            _ => None,
        }
    };

    let unit = if unlimited {
        "unlimited"
    } else if is_credits {
        "credits"
    } else {
        "requests"
    };

    Some(QuotaWindow {
        name: label.to_string(),
        used_percent: pct_remaining.map(|p| (100.0 - p).clamp(0.0, 100.0)),
        remaining_percent: pct_remaining,
        used,
        limit: if unlimited { None } else { entitlement },
        unit: Some(unit.to_string()),
        resets_at,
    })
}

pub fn populate_from_billing_usage(snap: &mut UsageSnapshot, data: &Value) {
    let period = data.get("timePeriod").and_then(|tp| {
        let year = tp.get("year").and_then(|v| v.as_i64())?;
        if let Some(month) = tp.get("month").and_then(|v| v.as_i64()) {
            Some(format!("{year:04}-{month:02}"))
        } else {
            Some(format!("{year:04}"))
        }
    });

    if let Some(items) = data.get("usageItems").and_then(|v| v.as_array()) {
        let premium_items: Vec<&Value> = items
            .iter()
            .filter(|item| {
                item.get("sku")
                    .and_then(|v| v.as_str())
                    .is_some_and(|sku| sku.contains("Premium"))
            })
            .collect();

        let is_credits = premium_items
            .iter()
            .find_map(|item| item.get("unitType").and_then(|v| v.as_str()))
            .is_some_and(|u| u.to_ascii_uppercase().contains("CREDIT"));

        let total_used: f64 = premium_items
            .iter()
            .filter_map(|item| item.get("grossQuantity").and_then(value_as_f64))
            .sum();
        let total_limit: f64 = premium_items
            .iter()
            .filter_map(|item| item.get("limit").and_then(value_as_f64))
            .sum();

        let (used_pct, rem_pct, limit_opt) = if total_limit > 0.0 {
            let up = ((total_used / total_limit) * 100.0).clamp(0.0, 100.0);
            (
                Some(up),
                Some((100.0 - up).clamp(0.0, 100.0)),
                Some(total_limit),
            )
        } else {
            (None, None, None)
        };

        snap.quotas.push(QuotaWindow {
            name: if is_credits {
                "AI Credits".to_string()
            } else {
                "Premium Requests".to_string()
            },
            used_percent: used_pct,
            remaining_percent: rem_pct,
            used: Some(total_used),
            limit: limit_opt,
            unit: Some(if is_credits { "credits" } else { "requests" }.to_string()),
            resets_at: period.clone(),
        });
    }

    snap.details = Some(json!({
        "user": data.get("user"),
        "period": period,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::QueryStatus;

    #[test]
    fn parses_omp_usage_json_for_copilot_ai_credits_and_requests() {
        let omp_payload = json!({
            "generatedAt": 1_798_140_000_000_i64,
            "reports": [
                {
                    "provider": "github-copilot",
                    "fetchedAt": 1_798_140_000_000_i64,
                    "metadata": {
                        "accountId": "ml-w",
                        "plan": "individual_pro",
                        "quotaResetDate": "2027-01-01",
                        "tokenBasedBilling": true
                    },
                    "limits": [
                        {
                            "id": "copilot:premium",
                            "label": "AI Credits",
                            "scope": {
                                "provider": "github-copilot",
                                "accountId": "ml-w",
                                "tier": "individual_pro",
                                "windowId": "monthly"
                            },
                            "window": {
                                "id": "monthly",
                                "label": "Monthly",
                                "resetsAt": 1_798_761_600_000_i64
                            },
                            "amount": {
                                "used": 45.0,
                                "limit": 300.0,
                                "remaining": 255.0,
                                "usedFraction": 0.15,
                                "remainingFraction": 0.85,
                                "unit": "credits"
                            },
                            "status": "ok"
                        }
                    ]
                }
            ]
        });

        let snap = parse_omp_usage_json(
            "copilot-main".to_string(),
            "GitHub Copilot".to_string(),
            ProviderKind::GithubCopilot,
            "omp usage --provider github-copilot --json",
            "2026-12-25T00:00:00Z".to_string(),
            &omp_payload,
            None,
        );
        assert!(matches!(snap.status, QueryStatus::Ok));
        assert_eq!(snap.plan.as_deref(), Some("individual_pro"));
        assert_eq!(snap.quotas.len(), 1);
        assert_eq!(snap.quotas[0].name, "AI Credits");
        assert_eq!(snap.quotas[0].remaining_percent, Some(85.0));
        assert_eq!(snap.quotas[0].used, Some(45.0));
        assert_eq!(snap.quotas[0].limit, Some(300.0));
        assert_eq!(snap.quotas[0].unit.as_deref(), Some("credits"));
        assert_eq!(
            snap.quotas[0].resets_at.as_deref(),
            Some("2027-01-01T00:00:00Z")
        );
    }

    #[test]
    fn parses_copilot_internal_token_based_billing_and_skips_redundant_unlimited() {
        let raw = json!({
            "copilot_plan": "individual_pro",
            "quota_reset_date": "2027-01-01",
            "token_based_billing": true,
            "quota_snapshots": {
                "premium_interactions": {
                    "entitlement": 300,
                    "remaining": 210,
                    "percent_remaining": 70.0,
                    "unlimited": false,
                    "overage_count": 0,
                    "token_based_billing": true
                },
                "chat": {
                    "entitlement": 0,
                    "remaining": 0,
                    "percent_remaining": 100.0,
                    "unlimited": true
                },
                "completions": {
                    "entitlement": 0,
                    "remaining": 0,
                    "percent_remaining": 100.0,
                    "unlimited": true
                }
            }
        });

        let mut snap = UsageSnapshot::ok(
            "copilot".to_string(),
            ProviderKind::GithubCopilot,
            "Copilot".to_string(),
            "GET https://api.github.com/copilot_internal/user",
            "2026-12-25T00:00:00Z".to_string(),
        );
        populate_from_copilot_internal(&mut snap, &raw);
        assert_eq!(snap.quotas.len(), 1);
        assert_eq!(snap.quotas[0].name, "AI Credits");
        assert_eq!(snap.quotas[0].remaining_percent, Some(70.0));
        assert_eq!(snap.quotas[0].used, Some(90.0));
    }
}
