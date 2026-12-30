# Providers & Accounts

`llm-usage-server` supports **14 built-in provider adapters** with multiple accounts per provider.

## Automatic Name & Provider Label Pre-Population

- **TUI Add Account (`[a]`)**: Cycling `Provider` (`←` / `→`) automatically pre-populates a clean human-readable **Provider Label** (e.g., `Antigravity`, `Poe`, `GitHub Copilot`, `Moonshot / Kimi`), a unique **Account ID** (`antigravity`, `poe`, `poe-2` if `poe` already exists), and recommended `Auth Key` / `Auth Value` templates.
- **TUI Custom Endpoint Studio (`[c]`)**: Pre-populates `custom-endpoint` / `Custom Endpoint` immediately and auto-derives clean IDs and labels from the hostname as soon as you type an `Endpoint URL`.
- **Hand-Edited `accounts.toml`**: Omitting `label` automatically displays the provider's canonical name (e.g., `GitHub Copilot` or `Poe (work)`).

## Provider Reference

| Provider ID | Default Label | Upstream Query Method | Auth Keys (`[accounts.auth]`) |
|---|---|---|---|
| `antigravity` | `Antigravity` | `agy usage --json` CLI (or `cloudcode-pa` OAuth) | `mode = "cli"`, optional `binary`, `home_dir` |
| `gemini` | `Gemini CLI` | `cloudcode-pa` `retrieveUserQuota` or GCP Monitoring | `token` or `credentials_path` (+ `project_id`) |
| `codex` | `OpenAI Codex` | `GET chatgpt.com/backend-api/wham/usage` | `token` or `auth_path` (`~/.codex/auth.json`) |
| `claude_oauth` | `Claude` | `GET api.anthropic.com/api/oauth/usage` | `token` or `credentials_path` (`~/.claude/.credentials.json`) |
| `github_copilot` | `GitHub Copilot` | `omp usage --provider github-copilot --json` or `/copilot_internal/user` | `mode = "omp"` (default) or `token` |
| `poe` | `Poe` | `GET api.poe.com/usage/{current_balance,points_history}` | `api_key`, optional `plan_total_points = "1.25M"`, `reset_day` |
| `openai` | `OpenAI Admin` | `GET api.openai.com/v1/organization/{costs,usage/completions}` | `api_key` (OpenAI Admin key), `lookback_days` |
| `anthropic` | `Anthropic Admin` | `GET api.anthropic.com/v1/organizations/{usage_report/messages,cost_report}` | `api_key` (Anthropic Admin key), `lookback_days` |
| `openrouter` | `OpenRouter` | `GET openrouter.ai/api/v1/credits` | `api_key` |
| `deepseek` | `DeepSeek` | `GET api.deepseek.com/user/balance` | `api_key` |
| `xai` | `xAI Grok` | `GET management-api.x.ai/v1/billing/teams/{team_id}/prepaid/balance` | `management_key` + `team_id` |
| `moonshot` | `Moonshot / Kimi` | `GET api.moonshot.{ai,cn}/v1/users/me/balance` or `kimi_coding` | `api_key`, optional `base_url`, `mode` |
| `siliconflow` | `SiliconFlow` | `GET api.siliconflow.cn/v1/user/info` | `api_key` |
| `custom` | `Custom Endpoint` | Plain-text `endpoints/<id>.conf` (`GET` / `POST`) | `config_file`, `credential_file = ".config"`, `credential_key` |

## Poe Plan Total Points (`1.25M` Short-Form) & Reset Dates

Poe's public `/usage/current_balance` endpoint returns `current_point_balance` and optional plan headers/fields. You can also set or override your plan cap and monthly renewal day either in `[s]` Preferences (`Providers & API` tab) or in `accounts.toml`:

```toml
[[accounts]]
id = "poe"
provider = "poe"
label = "Poe Creator"
cache_ttl_secs = 120

[accounts.auth]
api_key = ".config:POE_API_KEY"   # or "env:POE_API_KEY"
plan_total_points = "1.25M"       # Accepts short-form ("1.25M", "1M", "660K") or integer
reset_day = 15                    # Monthly billing renewal day (1..31) or `plan_reset_date`
```
