# Supported Providers & Authentication Reference

`llm-usage-server` queries each provider using its real quota, subscription window, admin spend, or prepaid wallet surface rather than estimating tokens from proxy logs.

All string fields inside `[accounts.auth]` support `env:VAR_NAME` indirection (for example, `api_key = "env:OPENROUTER_API_KEY"`), resolving the secret from the server/TUI process environment at query time.

## Summary Matrix

| `provider` ID | Category | Upstream Query Method | Default Auth Key(s) |
|---|---|---|---|
| `antigravity` | Agent / CLI Quota | `agy usage --json` CLI (or `cloudcode-pa` `fetchAvailableModels`) | `mode = "cli"` (or `mode = "oauth"` + `token`) |
| `gemini` | CLI Quota / GCP Metrics | `cloudcode-pa` `retrieveUserQuota` or GCP `monitoring.googleapis.com` | `token` or `credentials_path` (+ `project_id` for GCP) |
| `codex` | Subscription Quota | `GET chatgpt.com/backend-api/wham/usage` | `token` or `auth_path` |
| `claude_oauth` | Subscription Quota | `GET api.anthropic.com/api/oauth/usage` | `token` or `credentials_path` |
| `github_copilot` | Subscription Quota | `GET api.github.com/copilot_internal/user` | `token` (+ optional `api_base`) |
| `openai` | Org Admin Spend & Tokens | `GET api.openai.com/v1/organization/{costs,usage/completions}` | `api_key` (OpenAI Admin key) |
| `anthropic` | Org Admin Spend & Tokens | `GET api.anthropic.com/v1/organizations/{usage_report/messages,cost_report}` | `api_key` (Anthropic Admin key) |
| `openrouter` | Prepaid Credits | `GET openrouter.ai/api/v1/credits` | `api_key` |
| `deepseek` | Prepaid Balance | `GET api.deepseek.com/user/balance` | `api_key` |
| `xai` | Prepaid Team Balance | `GET management-api.x.ai/v1/billing/teams/{team_id}/prepaid/balance` | `management_key` + `team_id` |
| `moonshot` | Balance / Coding Quota | `GET api.moonshot.{ai,cn}/v1/users/me/balance` or `api.kimi.com/coding/v1/usages` | `api_key` (+ optional `base_url`, `mode`) |
| `siliconflow` | Prepaid Balance | `GET api.siliconflow.cn/v1/user/info` | `api_key` |

## 1. Agent & Subscription Quota Providers

### Google Antigravity (`antigravity`)

Antigravity exposes model-group quotas (5-hour and weekly windows across Gemini and partner model groups) and AI Credits directly through the official `agy` CLI.

- **Mode A — Official CLI (`mode = "cli"`, recommended default)**:
  Invokes `agy usage --json` asynchronously with a configurable timeout.
  - `binary` *(optional)*: Path to the `agy` executable (defaults to `"agy"` on `PATH`).
  - `home_dir` / `xdg_config_home` *(optional)*: Overrides `HOME` or `XDG_CONFIG_HOME` for the child process so you can isolate and monitor multiple signed-in Antigravity accounts simultaneously on one machine.
  - `timeout_secs` *(optional, integer)*: Process timeout in seconds (default `20`).
  - *Note*: `agy usage` meters personal/workspace subscription quotas and AI Credits; sessions signed in purely with a raw Google AI Studio `GEMINI_API_KEY` are not metered by `agy usage`.
- **Mode B — Direct OAuth (`mode = "oauth"`)**:
  Calls `POST https://cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels` with a Bearer OAuth access token (`token`, plus optional `project_id`), extracting per-model `remainingFraction` and `resetTime`.

```toml
[[accounts]]
id = "agy-personal"
provider = "antigravity"
label = "Antigravity Personal"
cache_ttl_secs = 60
[accounts.auth]
mode = "cli"
binary = "agy"
```

### Google Gemini (`gemini`)

Supports two distinct official usage surfaces depending on how you use Gemini:

- **Mode A — Gemini CLI / Code Assist OAuth (`mode = "code_assist"`, default)**:
  Calls `POST https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota` to read live per-model quota buckets (`remainingFraction` and `resetTime`).
  - `token` *(optional)*: OAuth Bearer access token (`env:GEMINI_OAUTH_TOKEN`).
  - `credentials_path` *(optional)*: Path to a JSON credentials file containing `access_token` (defaults to `~/.gemini/oauth_creds.json` if `token` is omitted).
  - `project_id` *(optional)*: Cloud project ID bound to Code Assist.
- **Mode B — Google Cloud Monitoring (`mode = "cloud_monitoring"`)**:
  Queries `GET https://monitoring.googleapis.com/v3/projects/{project_id}/timeSeries` for `generativelanguage.googleapis.com` and `aiplatform.googleapis.com` API request counts.
  - `token` *(required)*: GCP OAuth access token with `monitoring.timeSeries.list` permission (e.g., from `gcloud auth print-access-token`).
  - `project_id` *(required)*: GCP Project ID.
  - `lookback_hours` *(optional, integer)*: Window in hours (default `24`).
  - `metric_type` *(optional)*: Defaults to `"serviceruntime.googleapis.com/api/request_count"`.

### OpenAI Codex / ChatGPT (`codex`)

Reads live ChatGPT Plus/Pro/Team Codex rate-limit windows (`primary_window`, `secondary_window`) and remaining credits from `GET https://chatgpt.com/backend-api/wham/usage`.
- `token` *(optional)*: ChatGPT Bearer access token.
- `auth_path` *(optional)*: JSON auth file created by Codex CLI (defaults to `~/.codex/auth.json` when `token` is omitted; reads `tokens.access_token`).
- `chatgpt_account_id` *(optional)*: Workspace/Team ID sent via `ChatGPT-Account-Id` header.

### Claude Subscription OAuth (`claude_oauth`)

Reads 5-hour (`five_hour`), 7-day (`seven_day`, `seven_day_sonnet`, `seven_day_opus`), and monthly `extra_usage` utilization from `GET https://api.anthropic.com/api/oauth/usage` with header `anthropic-beta: oauth-2025-04-20`.
- `token` *(optional)*: OAuth Bearer access token.
- `credentials_path` *(optional)*: Defaults to `~/.claude/.credentials.json` (reads `claudeAiOauth.accessToken`).
- **Rate-limit note**: Anthropic strictly rate-limits `/api/oauth/usage` per access token. Keep `cache_ttl_secs = 300` (5 minutes) or higher.

### GitHub Copilot (`github_copilot`)

Reads plan SKU and monthly quota snapshots (`premium_interactions`, `chat`, `completions`) from `GET {api_base}/copilot_internal/user`.
- `token` *(required)*: GitHub OAuth / Copilot token with user scope.
- `api_base` *(optional)*: Defaults to `"https://api.github.com"`; override with `"https://api.<your-ghe-host>"` for GitHub Enterprise.

## 2. Organization Admin Usage & Cost Providers

### OpenAI Organization (`openai`)

Queries both `GET https://api.openai.com/v1/organization/costs` (USD spend) and `GET https://api.openai.com/v1/organization/usage/completions` (input, output, cached input tokens, and model request counts) concurrently.
- `api_key` *(required)*: **OpenAI Admin API key** (`sk-admin-...`), created under Organization Settings -> Admin Keys. Standard project API keys do not have permission to read organization billing/usage endpoints.
- `lookback_days` *(optional, integer)*: Aggregation window in days (`1..=180`, default `30`).

### Anthropic Organization (`anthropic`)

Queries both `GET https://api.anthropic.com/v1/organizations/usage_report/messages` and `GET https://api.anthropic.com/v1/organizations/cost_report` concurrently using `anthropic-version: 2023-06-01`.
- `api_key` *(required)*: **Anthropic Admin API key** (`sk-ant-admin01-...`), created under Organization Settings -> Admin Keys.
- `lookback_days` *(optional, integer)*: Aggregation window in days (`1..=90`, default `30`).

## 3. Prepaid Wallet & Balance Providers

### OpenRouter (`openrouter`)
Calls `GET https://openrouter.ai/api/v1/credits` with `Authorization: Bearer <api_key>`, computing remaining USD credits from `total_credits - total_usage`.
- `api_key` *(required)*: OpenRouter API key (or provisioning key).

### DeepSeek (`deepseek`)
Calls `GET https://api.deepseek.com/user/balance` without consuming model tokens, returning all currency balances (`USD` / `CNY`) and `is_available`.
- `api_key` *(required)*: DeepSeek API key.

### xAI / Grok (`xai`)
Calls `GET https://management-api.x.ai/v1/billing/teams/{team_id}/prepaid/balance` using the xAI Management API.
- `management_key` *(required)*: xAI Management API key from `console.x.ai`.
- `team_id` *(required)*: xAI Team ID.

### Moonshot / Kimi (`moonshot`)
Supports both pay-as-you-go wallet balance and Kimi Coding membership quota:
- **Wallet Balance (`mode = "balance"`, default)**: Calls `GET {base_url}/v1/users/me/balance`.
  - `api_key` *(required)*: Moonshot API key.
  - `base_url` *(optional)*: `"https://api.moonshot.ai"` (default, USD) or `"https://api.moonshot.cn"` (China mainland, CNY).
- **Kimi Coding (`mode = "kimi_coding"`)**: Calls `GET https://api.kimi.com/coding/v1/usages` using `api_key`, returning request quota usage and reset time.

### SiliconFlow (`siliconflow`)
Calls `GET https://api.siliconflow.cn/v1/user/info`, reporting `totalBalance` (CNY) along with `chargeBalance` and promotional `balance` in `details`.
- `api_key` *(required)*: SiliconFlow API key.

## 13. Custom Endpoint (`provider = "custom"`)

Monitor any self-hosted or third-party LLM gateway (LiteLLM, One-API / New-API, vLLM proxy, lab billing server, or OpenAI-compatible router) using a plain-text endpoint config file and a Bearer credential specified through `.config`.

### Interactive Construction

- **CLI Wizard**: `./scripts/run.sh custom-endpoint` (prompts for URL, method, `.config` Bearer key/token, plain-text file path, and optional JSON dot-paths).
- **TUI Builder**: Launch `./scripts/run.sh tui` and press **`c`** to open the interactive **Construct Custom Endpoint** modal.
- **REST API**: `POST /api/custom-endpoints` with JSON (`id`, `label`, `url`, `method`, `endpoint_file`, `credential_file`, `credential_key`, `bearer_token`, and optional `*_path` fields).

### Plain-Text Endpoint Config (`endpoints/<id>.conf`)

```ini
id = lab-gateway
label = Lab LiteLLM Gateway
url = https://gateway.example.com/v1/usage
method = GET
credential_file = .config
credential_key = LAB_GATEWAY_BEARER_TOKEN
currency = USD
remaining_path = info.remaining_budget
used_path = info.spend
total_path = info.max_budget
quota_remaining_percent_path = quota.remaining_percent
cache_ttl_secs = 120
```

*(Any valid `endpoints/*.conf` file—excluding `*.example.conf`—is also auto-discovered at startup even if not yet listed in `accounts.toml`.)*

### Bearer Credential in `.config`

Store your Bearer credentials in `.config` (gitignored, written with `0600` permissions on Unix):

```ini
LAB_GATEWAY_BEARER_TOKEN=sk-your-bearer-token
```

Every request sends `Authorization: Bearer <token>`. You can also reference `.config:KEY_NAME` in any provider's `[accounts.auth]` block.

## 14. Poe (`provider = "poe"`) & `omp`-Backed GitHub Copilot (`provider = "github_copilot"`)

- **Poe (`poe`)**: Queries `GET https://api.poe.com/usage/current_balance` (`current_point_balance` in `POINTS`) and `GET https://api.poe.com/usage/points_history?limit=50` concurrently with `Authorization: Bearer <POE_API_KEY>` (via `env:POE_API_KEY`, `.config:POE_API_KEY`, or `mode = "omp"` with an `omp` extension). Set optional `point_limit = 1000000` in `[accounts.auth]` to also display a percentage quota bar.
- **GitHub Copilot (`github_copilot` / `copilot`)**:
  - **`mode = "omp"` (default in TUI when `token` is omitted)**: Executes `omp usage --provider github-copilot --json` (`/opt/homebrew/bin/omp` or `PATH`) to reuse your authenticated `omp` Copilot login directly (supports optional `account_filter` for multi-account `omp` pools).
  - **Direct Token / PAT mode (`token` or `COPILOT_GITHUB_TOKEN` or `~/.config/github-copilot/*.json`)**: Follows `omp`'s dual-endpoint protocol—queries `GET /copilot_internal/user` (handling both `token_based_billing` **AI Credits** and **Premium Requests**), falling back to `GET /users/{username}/settings/billing/premium_request/usage` for fine-grained GitHub PATs.
