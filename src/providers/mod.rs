pub mod anthropic;
pub mod antigravity;
pub mod balances;
pub mod copilot;
pub mod gemini;
pub mod openai;
pub mod poe;

use crate::config::AccountConfig;
use crate::models::{ProviderKind, UsageSnapshot};
use reqwest::Client;
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

/// Dispatches a usage query to the correct provider adapter.
/// To add a new provider:
/// 1. Add a variant to `ProviderKind` in `src/models.rs`.
/// 2. Implement an async `fetch(client, account, now)` function in `src/providers/`.
/// 3. Wire it into this `match` arm.
pub async fn fetch_account_usage(client: &Client, account: &AccountConfig) -> UsageSnapshot {
    let now = now_rfc3339();
    match account.provider {
        ProviderKind::Antigravity => antigravity::fetch(client, account, now).await,
        ProviderKind::Gemini => gemini::fetch(client, account, now).await,
        ProviderKind::Openai => openai::fetch_admin(client, account, now).await,
        ProviderKind::Codex => openai::fetch_codex(client, account, now).await,
        ProviderKind::Anthropic => anthropic::fetch_admin(client, account, now).await,
        ProviderKind::ClaudeOauth => anthropic::fetch_oauth(client, account, now).await,
        ProviderKind::Openrouter => balances::fetch_openrouter(client, account, now).await,
        ProviderKind::Deepseek => balances::fetch_deepseek(client, account, now).await,
        ProviderKind::Xai => balances::fetch_xai(client, account, now).await,
        ProviderKind::Moonshot => balances::fetch_moonshot(client, account, now).await,
        ProviderKind::Siliconflow => balances::fetch_siliconflow(client, account, now).await,
        ProviderKind::GithubCopilot => copilot::fetch(client, account, now).await,
        ProviderKind::Poe => poe::fetch(client, account, now).await,
    }
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn now_rfc3339() -> String {
    unix_to_rfc3339(now_unix_secs())
}

/// Zero-dependency UTC RFC-3339 formatter using Howard Hinnant's civil-from-days algorithm.
pub fn unix_to_rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

pub fn truncate_err(body: &str) -> String {
    let clean = body.trim().replace('\n', " ");
    if clean.chars().count() > 240 {
        let head: String = clean.chars().take(240).collect();
        format!("{head}...")
    } else {
        clean
    }
}

pub async fn parse_json_response(resp: reqwest::Response) -> Result<Value, String> {
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|e| format!("failed reading response body: {e}"))?;
    if !status.is_success() {
        return Err(format!("HTTP {}: {}", status.as_u16(), truncate_err(&text)));
    }
    serde_json::from_str(&text).map_err(|e| format!("invalid JSON response: {e}"))
}

pub fn value_as_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .or_else(|| v.as_u64().map(|n| n as f64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
}

pub fn read_json_token(path: &str, candidate_paths: &[&[&str]]) -> Result<String, String> {
    let expanded = AccountConfig::expand_tilde(path);
    let text = std::fs::read_to_string(&expanded)
        .map_err(|e| format!("failed reading {}: {e}", expanded.display()))?;
    let json: Value = serde_json::from_str(&text)
        .map_err(|e| format!("failed parsing {}: {e}", expanded.display()))?;

    for keys in candidate_paths {
        let mut cur = &json;
        let mut ok = true;
        for key in *keys {
            if let Some(next) = cur.get(*key) {
                cur = next;
            } else {
                ok = false;
                break;
            }
        }
        if ok {
            if let Some(tok) = cur.as_str().filter(|s| !s.trim().is_empty()) {
                return Ok(tok.to_string());
            }
        }
    }
    Err(format!("no access token found in {}", expanded.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_rfc3339_epochs_accurately() {
        assert_eq!(unix_to_rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(unix_to_rfc3339(1_798_109_322), "2026-12-24T10:48:42Z");
    }

    #[test]
    fn parses_numeric_and_string_json_values() {
        assert_eq!(value_as_f64(&json!(42.5)), Some(42.5));
        assert_eq!(value_as_f64(&json!("128.50")), Some(128.50));
        assert_eq!(value_as_f64(&json!(100)), Some(100.0));
        assert_eq!(value_as_f64(&json!("invalid")), None);
    }

    #[test]
    fn provider_catalog_covers_all_13_variants() {
        assert_eq!(ProviderKind::all_info().len(), 13);
    }
}
