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
                method: "GET https://api.poe.com/usage/{current_balance,points_history} (or `omp usage --provider poe --json`)",
                required_auth: "api_key (env:POE_API_KEY or .config:POE_API_KEY; optional point_limit)",
            },
            ProviderInfo {
                provider: Self::Custom,
                method: "User-defined GET/POST endpoint from plain-text config (`endpoints/*.conf`) with Bearer auth",
                required_auth: "config_file (plain-text) + Bearer credential in `.config` (`credential_file` / `credential_key`)",
            },
        ]
    }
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
    /// Sanitized provider-specific summary (never contains credentials/tokens).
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
