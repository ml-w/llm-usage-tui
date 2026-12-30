use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Antigravity,
    Gemini,
    Openai,
    Codex,
    Anthropic,
    ClaudeOauth,
    Openrouter,
    Deepseek,
    Xai,
    Moonshot,
    Siliconflow,
    #[serde(alias = "copilot", alias = "github-copilot")]
    GithubCopilot,
    Poe,
    #[serde(alias = "custom_endpoint")]
    Custom,
}

impl std::fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl ProviderKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Gemini => "gemini",
            Self::Openai => "openai",
            Self::Codex => "codex",
            Self::Anthropic => "anthropic",
            Self::ClaudeOauth => "claude_oauth",
            Self::Openrouter => "openrouter",
            Self::Deepseek => "deepseek",
            Self::Xai => "xai",
            Self::Moonshot => "moonshot",
            Self::Siliconflow => "siliconflow",
            Self::GithubCopilot => "github_copilot",
            Self::Poe => "poe",
            Self::Custom => "custom",
        }
    }

    pub fn default_id_slug(&self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Gemini => "gemini",
            Self::Openai => "openai",
            Self::Codex => "codex",
            Self::Anthropic => "anthropic",
            Self::ClaudeOauth => "claude",
            Self::Openrouter => "openrouter",
            Self::Deepseek => "deepseek",
            Self::Xai => "xai",
            Self::Moonshot => "moonshot",
            Self::Siliconflow => "siliconflow",
            Self::GithubCopilot => "github-copilot",
            Self::Poe => "poe",
            Self::Custom => "custom-endpoint",
        }
    }

    pub fn default_account_label(&self) -> &'static str {
        match self {
            Self::Antigravity => "Antigravity",
            Self::Gemini => "Gemini CLI",
            Self::Openai => "OpenAI Admin",
            Self::Codex => "OpenAI Codex",
            Self::Anthropic => "Anthropic Admin",
            Self::ClaudeOauth => "Claude",
            Self::Openrouter => "OpenRouter",
            Self::Deepseek => "DeepSeek",
            Self::Xai => "xAI Grok",
            Self::Moonshot => "Moonshot / Kimi",
            Self::Siliconflow => "SiliconFlow",
            Self::GithubCopilot => "GitHub Copilot",
            Self::Poe => "Poe",
            Self::Custom => "Custom Endpoint",
        }
    }

    #[cfg_attr(not(feature = "tui"), allow(dead_code))]
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Antigravity => "Antigravity",
            Self::Gemini => "Gemini",
            Self::Openai => "OpenAI Admin",
            Self::Codex => "OpenAI Codex",
            Self::Anthropic => "Anthropic Admin",
            Self::ClaudeOauth => "Claude",
            Self::Openrouter => "OpenRouter",
            Self::Deepseek => "DeepSeek",
            Self::Xai => "xAI",
            Self::Moonshot => "Moonshot / Kimi",
            Self::Siliconflow => "SiliconFlow",
            Self::GithubCopilot => "GitHub Copilot",
            Self::Poe => "Poe",
            Self::Custom => "Custom Endpoint",
        }
    }

    pub fn all_info() -> Vec<ProviderInfo> {
        vec![
            ProviderInfo {
                provider: Self::Antigravity,
                method: "CLI `agy usage --json` (or cloudcode-pa fetchAvailableModels OAuth fallback)",
                required_auth: "mode=\"cli\" (default) or mode=\"oauth\" + token",
            },
            ProviderInfo {
                provider: Self::Gemini,
                method: "cloudcode-pa retrieveUserQuota (Gemini CLI/Code Assist) or GCP Monitoring API",
                required_auth: "mode=\"code_assist\" (token or credentials_path) or mode=\"cloud_monitoring\" (token + project_id)",
            },
            ProviderInfo {
                provider: Self::Openai,
                method: "GET /v1/organization/costs + /v1/organization/usage/completions",
                required_auth: "api_key (OpenAI Admin API key)",
            },
            ProviderInfo {
                provider: Self::Codex,
                method: "GET https://chatgpt.com/backend-api/wham/usage",
                required_auth: "token or auth_path (~/.codex/auth.json)",
            },
            ProviderInfo {
                provider: Self::Anthropic,
                method: "GET /v1/organizations/usage_report/messages + /v1/organizations/cost_report",
                required_auth: "api_key (Anthropic Admin API key sk-ant-admin01-...)",
            },
            ProviderInfo {
                provider: Self::ClaudeOauth,
                method: "GET https://api.anthropic.com/api/oauth/usage",
                required_auth: "token or credentials_path (~/.claude/.credentials.json)",
            },
            ProviderInfo {
                provider: Self::Openrouter,
                method: "GET https://openrouter.ai/api/v1/credits",
                required_auth: "api_key",
            },
            ProviderInfo {
                provider: Self::Deepseek,
                method: "GET https://api.deepseek.com/user/balance",
                required_auth: "api_key",
            },
            ProviderInfo {
                provider: Self::Xai,
                method: "GET https://management-api.x.ai/v1/billing/teams/{team_id}/prepaid/balance",
                required_auth: "management_key + team_id",
            },
            ProviderInfo {
                provider: Self::Moonshot,
                method: "GET /v1/users/me/balance (or api.kimi.com/coding/v1/usages)",
                required_auth: "api_key (+ optional base_url / mode)",
            },
            ProviderInfo {
                provider: Self::Siliconflow,
                method: "GET https://api.siliconflow.cn/v1/user/info",
                required_auth: "api_key",
            },
            ProviderInfo {
                provider: Self::GithubCopilot,
                method: "CLI `omp usage --provider github-copilot --json` or GET /copilot_internal/user (+ PAT billing fallback)",
                required_auth: "mode=\"omp\" (default when token omitted) or token / COPILOT_GITHUB_TOKEN (+ optional enterprise_url)",
            },
            ProviderInfo {
                provider: Self::Poe,
                method: "GET https://api.poe.com/usage/{current_balance,points_history} (+ plan total & reset date, short-form 1.25M)",
                required_auth: "api_key (env:POE_API_KEY or .config:POE_API_KEY; optional plan_total_points / reset_day / plan_reset_date)",
            },
            ProviderInfo {
                provider: Self::Custom,
                method: "User-defined GET/POST endpoint from plain-text config (`endpoints/*.conf`) with Bearer auth & custom JSON projection",
                required_auth: "config_file (plain-text) + Bearer credential in `.config` (`credential_file` / `credential_key`)",
            },
        ]
    }
}

/// Formats numbers in compact short form (e.g. `1_250_000` -> `"1.25M"`, `660_000` -> `"660K"`).
pub fn format_compact_number(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let abs = value.abs();
    let (scaled, suffix) = if abs >= 1_000_000_000.0 {
        (abs / 1_000_000_000.0, "B")
    } else if abs >= 1_000_000.0 {
        (abs / 1_000_000.0, "M")
    } else if abs >= 1_000.0 {
        (abs / 1_000.0, "K")
    } else if (abs - abs.round()).abs() < 1e-6 {
        return format!("{sign}{:.0}", abs.round());
    } else {
        return format!("{sign}{abs:.2}");
    };

    let raw = format!("{scaled:.2}");
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    format!("{sign}{trimmed}{suffix}")
}

/// Parses plain numbers or short-form strings like `"1.25M"`, `"660K"`, `"2.5B"`, `"1,250,000"`.
pub fn parse_compact_number(raw: &str) -> Option<f64> {
    let cleaned = raw.trim().replace([',', '_', ' '], "");
    if cleaned.is_empty() {
        return None;
    }
    let last = cleaned.chars().last()?;
    let (num_part, mult) = match last {
        'B' | 'b' => (&cleaned[..cleaned.len() - 1], 1_000_000_000.0),
        'M' | 'm' => (&cleaned[..cleaned.len() - 1], 1_000_000.0),
        'K' | 'k' => (&cleaned[..cleaned.len() - 1], 1_000.0),
        _ => (cleaned.as_str(), 1.0),
    };
    let val: f64 = num_part.parse().ok()?;
    val.is_finite().then_some(val * mult)
}

/// Converts an ISO-8601 / RFC-3339 date (`YYYY-MM-DD` or `YYYY-MM-DDTHH:MM:SSZ`) to UTC Unix seconds.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn rfc3339_to_unix(s: &str) -> Option<i64> {
    let t = s.trim();
    if t.len() < 10 {
        return None;
    }
    let year: i64 = t.get(0..4)?.parse().ok()?;
    if t.as_bytes().get(4) != Some(&b'-') || t.as_bytes().get(7) != Some(&b'-') {
        return None;
    }
    let month: u32 = t.get(5..7)?.parse().ok()?;
    let day: u32 = t.get(8..10)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let (hour, min, sec) = if t.len() >= 19 && matches!(t.as_bytes().get(10), Some(b'T' | b' ')) {
        let h: i64 = t.get(11..13)?.parse().ok()?;
        let m: i64 = t.get(14..16)?.parse().ok()?;
        let sc: i64 = t.get(17..19)?.parse().ok()?;
        (h, m, sc)
    } else {
        (0, 0, 0)
    };

    let days = civil_to_days(year, month, day);
    Some(days * 86_400 + hour * 3_600 + min * 60 + sec)
}

/// Howard Hinnant's civil-to-days algorithm (days relative to 1970-01-01).
pub fn civil_to_days(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + i64::from(doe) - 719_468
}

/// Formats a compact countdown duration (`6d 22h`, `3h 59m`, `42m`, `18s`) modeled on `omp /usage`.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn format_duration_secs(secs: i64) -> String {
    if secs <= 0 {
        return "now".to_string();
    }
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    if days > 0 {
        if hours > 0 {
            format!("{days}d {hours}h")
        } else {
            format!("{days}d")
        }
    } else if hours > 0 {
        if mins > 0 {
            format!("{hours}h {mins}m")
        } else {
            format!("{hours}h")
        }
    } else if mins > 0 {
        format!("{mins}m")
    } else {
        format!("{secs}s")
    }
}

#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn format_reset_countdown(resets_at: &str, now_unix: i64) -> Option<String> {
    let target = rfc3339_to_unix(resets_at)?;
    Some(format_duration_secs(target - now_unix))
}

#[derive(Debug, Serialize)]
pub struct ProviderInfo {
    pub provider: ProviderKind,
    pub method: &'static str,
    pub required_auth: &'static str,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BalanceInfo {
    pub currency: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_input_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requests: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryStatus {
    Ok,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageSnapshot {
    pub account_id: String,
    pub provider: ProviderKind,
    pub label: String,
    pub method: String,
    pub status: QueryStatus,
    pub fetched_at: String,
    pub cached: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quotas: Vec<QuotaWindow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub balances: Vec<BalanceInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<TokenUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Sanitized provider-specific summary or user-shaped custom JSON (never contains credentials).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl UsageSnapshot {
    pub fn ok(
        account_id: String,
        provider: ProviderKind,
        label: String,
        method: impl Into<String>,
        fetched_at: String,
    ) -> Self {
        Self {
            account_id,
            provider,
            label,
            method: method.into(),
            status: QueryStatus::Ok,
            fetched_at,
            cached: false,
            plan: None,
            quotas: Vec::new(),
            balances: Vec::new(),
            tokens: None,
            error: None,
            details: None,
        }
    }

    pub fn err(
        account_id: String,
        provider: ProviderKind,
        label: String,
        method: impl Into<String>,
        fetched_at: String,
        error: impl Into<String>,
    ) -> Self {
        Self {
            account_id,
            provider,
            label,
            method: method.into(),
            status: QueryStatus::Error,
            fetched_at,
            cached: false,
            plan: None,
            quotas: Vec::new(),
            balances: Vec::new(),
            tokens: None,
            error: Some(error.into()),
            details: None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AccountSummary {
    pub id: String,
    pub provider: ProviderKind,
    pub label: String,
    pub enabled: bool,
    pub cache_ttl_secs: u64,
    pub auth_keys: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct AggregatedUsageResponse {
    pub queried_at: String,
    pub total_accounts: usize,
    pub ok_count: usize,
    pub error_count: usize,
    pub accounts: Vec<UsageSnapshot>,
}

/// Suggests a unique `(account_id, display_label)` pair pre-populated for a given provider.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub fn suggest_unique_id_and_label(
    provider: ProviderKind,
    existing_ids: &[String],
) -> (String, String) {
    let base_id = provider.default_id_slug();
    let base_lbl = provider.default_account_label();
    if !existing_ids.iter().any(|x| x.eq_ignore_ascii_case(base_id)) {
        return (base_id.to_string(), base_lbl.to_string());
    }
    for idx in 2..=99 {
        let cand_id = format!("{base_id}-{idx}");
        if !existing_ids
            .iter()
            .any(|x| x.eq_ignore_ascii_case(&cand_id))
        {
            return (cand_id, format!("{base_lbl} {idx}"));
        }
    }
    (format!("{base_id}-new"), format!("{base_lbl} New"))
}

/// Derives a clean `(endpoint_id, display_label)` from a user-entered URL hostname.
pub fn derive_slug_and_label_from_url(url: &str) -> Option<(String, String)> {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("http://"))?;
    let host_port = rest.split(['/', '?', '#']).next()?;
    let host = host_port.split(':').next()?.trim().to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host.chars().all(|c| c.is_ascii_digit() || c == '.')
    {
        return None;
    }

    let generic_prefixes = ["api", "www", "gateway", "llm", "proxy", "usage", "v1"];
    let generic_tlds = [
        "com", "ai", "io", "org", "net", "xyz", "dev", "app", "cloud", "co", "hk", "edu", "cn",
    ];
    let parts: Vec<&str> = host
        .split('.')
        .filter(|seg| !seg.is_empty() && *seg != "example")
        .collect();
    if parts.is_empty() {
        return None;
    }
    let meaningful: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|seg| !generic_prefixes.contains(seg) && !generic_tlds.contains(seg))
        .collect();
    let chosen = if !meaningful.is_empty() {
        meaningful
    } else {
        vec![parts[0]]
    };

    let slug: String = chosen
        .join("-")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_string();
    if slug.len() < 2 {
        return None;
    }

    let label = slug
        .split('-')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ");

    Some((slug, label))
}
