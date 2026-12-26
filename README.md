```text
  ██╗     ██╗     ███╗   ███╗      ██╗   ██╗███████╗ █████╗  ██████╗ ███████╗
  ██║     ██║     ████╗ ████║      ██║   ██║██╔════╝██╔══██╗██╔════╝ ██╔════╝
  ██║     ██║     ██╔████╔██║█████╗██║   ██║███████╗███████║██║  ███╗█████╗  
  ██║     ██║     ██║╚██╔╝██║╚════╝██║   ██║╚════██║██╔══██║██║   ██║██╔══╝  
  ███████╗███████╗██║ ╚═╝ ██║      ╚██████╔╝███████║██║  ██║╚██████╔╝███████╗
  ╚══════╝╚══════╝╚═╝     ╚═╝       ╚═════╝ ╚══════╝╚═╝  ╚═╝ ╚═════╝ ╚══════╝
   ┌───────────────────────────────────────────────────────────────────────┐
   │  Ultra-Lightweight Rust Quota, Rate-Limit & Balance Telemetry Server  │
   │  Antigravity (agy) · Gemini · OpenAI · Codex · Claude · 12 Providers  │
   └───────────────────────────────────────────────────────────────────────┘
```

# llm-usage-server

[![CI](docs/assets/badges/ci.svg)](.github/workflows/ci.yml)
[![Release](docs/assets/badges/release.svg)](.github/workflows/release.yml)
[![Rust 2021](docs/assets/badges/rust.svg)](Cargo.toml)
[![Providers: 12](docs/assets/badges/providers.svg)](docs/PROVIDERS.md)
[![TLS: rustls](docs/assets/badges/tls.svg)](Cargo.toml)
[![TUI: ratatui](docs/assets/badges/tui.svg)](src/tui.rs)
[![License: MIT](docs/assets/badges/license.svg)](LICENSE)

<!-- When pushed to GitHub, you can also swap docs/assets/badges/ci.svg with:
     https://github.com/<OWNER>/<REPO>/actions/workflows/ci.yml/badge.svg -->

An ultra-lightweight Rust HTTP server and optional `ratatui` Terminal UI (TUI) for querying live model quotas, subscription rate-limit windows, token usage, and prepaid balances across **12 LLM providers** and unlimited accounts.

## Table of Contents

- [Highlights](#highlights)
- [Screenshots](#screenshots)
- [Supported Providers](#supported-providers)
- [Project Layout](#project-layout)
- [Quick Start](#quick-start)
- [Terminal UI (TUI)](#terminal-ui-tui)
- [HTTP Server & REST API](#http-server--rest-api)
- [Continuous Integration & Releases](#continuous-integration--releases)
- [Background Daemon Deployment](#background-daemon-deployment)
- [Further Documentation & License](#further-documentation--license)

## Highlights

- **Tiny dependency tree**: 6 core crates (`axum`, `reqwest` with pure-Rust `rustls-tls`, `tokio`, `serde`, `serde_json`, `toml`) plus 2 optional crates (`ratatui`, `crossterm`) behind the default `tui` feature flag.
- **No database, no OpenSSL**: Account state lives in a single human-readable `accounts.toml` updated atomically via temp-file rename; timestamps use a zero-dependency UTC RFC-3339 implementation.
- **Provider-accurate usage methods**: Queries each provider's real quota or billing endpoint—such as `agy usage --json` for **Google Antigravity**, `cloudcode-pa` `retrieveUserQuota` or GCP Cloud Monitoring for **Gemini**, `wham/usage` for **Codex**, Admin Usage/Cost APIs for **OpenAI** & **Anthropic**, OAuth quota windows for **Claude**, internal quota snapshots for **GitHub Copilot**, and native balance endpoints for **OpenRouter**, **DeepSeek**, **xAI**, **Moonshot/Kimi**, and **SiliconFlow**.
- **Concurrent fan-out & per-account TTL cache**: Queries all enabled accounts in parallel using `tokio::task::JoinSet` while respecting per-account `cache_ttl_secs` so strict upstream endpoints are never rate-limited.
- **Multi-account & runtime management**: Monitor multiple accounts per provider and add or delete accounts dynamically via the TUI (`[a]` / `[d]`) or REST API (`POST /api/accounts`, `DELETE /api/accounts/{id}`).

## Screenshots

### Main Split Dashboard (`llm-usage-server tui`)

![Main TUI Dashboard](docs/assets/tui_dashboard.png)

### Interactive Add / Update Account Modal (`[a]`)

![Add Account Modal](docs/assets/tui_add_account_modal.png)

## Supported Providers

| Provider ID | Category | Upstream Query Method | Required Auth |
|---|---|---|---|
| `antigravity` | Agent / CLI Quota | `agy usage --json` CLI (or `cloudcode-pa` `fetchAvailableModels`) | `mode = "cli"` (or `mode = "oauth"` + `token`) |
| `gemini` | CLI Quota / GCP Metrics | `cloudcode-pa` `retrieveUserQuota` or GCP `monitoring.googleapis.com` | `token` or `credentials_path` (+ `project_id` for GCP) |
| `codex` | Subscription Quota | `GET chatgpt.com/backend-api/wham/usage` | `token` or `auth_path` (`~/.codex/auth.json`) |
| `claude_oauth` | Subscription Quota | `GET api.anthropic.com/api/oauth/usage` | `token` or `credentials_path` (`~/.claude/.credentials.json`) |
| `github_copilot` | Subscription Quota | `omp usage --provider github-copilot --json` or `GET /copilot_internal/user` (+ PAT billing fallback) | `mode = "omp"` (default) or `token` / `COPILOT_GITHUB_TOKEN` |
| `poe` | Points & History | `GET api.poe.com/usage/{current_balance,points_history}` (or `omp` mode) | `api_key` (`env:POE_API_KEY` or `.config:POE_API_KEY`) |
| `openai` | Org Admin Spend & Tokens | `GET api.openai.com/v1/organization/{costs,usage/completions}` | `api_key` (OpenAI Admin key) |
| `anthropic` | Org Admin Spend & Tokens | `GET api.anthropic.com/v1/organizations/{usage_report/messages,cost_report}` | `api_key` (Anthropic Admin key) |
| `openrouter` | Prepaid Credits | `GET openrouter.ai/api/v1/credits` | `api_key` |
| `deepseek` | Prepaid Balance | `GET api.deepseek.com/user/balance` | `api_key` |
| `xai` | Prepaid Team Balance | `GET management-api.x.ai/v1/billing/teams/{team_id}/prepaid/balance` | `management_key` + `team_id` |
| `moonshot` | Balance / Coding Quota | `GET api.moonshot.{ai,cn}/v1/users/me/balance` or `api.kimi.com/coding/v1/usages` | `api_key` (+ optional `base_url`, `mode`) |
| `siliconflow` | Prepaid Balance | `GET api.siliconflow.cn/v1/user/info` | `api_key` |
| `custom` | User-Defined Endpoint | Plain-text `endpoints/<id>.conf` (`GET` / `POST`) | Bearer token in `.config` (`credential_file` + `credential_key`) |

## Project Layout

```text
st45-LLM-Usage-Server/
├── .github/workflows/
│   ├── ci.yml               # Format, Clippy, Linux/macOS/Windows matrix tests & live HTTP smoke test
│   └── release.yml          # Cross-platform tagged release builds (static Linux musl, macOS, Windows)
├── Cargo.toml               # Crate manifest (size-optimized release profile + optional `tui` feature)
├── LICENSE                  # MIT License
├── README.md                # Project overview, screenshots, CLI/TUI guide, REST API, CI & deployment
├── accounts.example.toml    # Annotated configuration template for all 12 providers
├── docs/
│   ├── PROVIDERS.md         # Per-provider auth fields, local CLI credential paths, and caveats
│   ├── EXTENDING.md         # 3-step guide to adding new providers or custom auth flows
│   └── assets/              # Embedded TUI screenshots and offline-ready SVG status badges
├── scripts/
│   ├── build.sh             # Sync-safe release builder (keeps Cargo target/ in /tmp, outputs ./bin/)
│   └── run.sh               # Auto-builds if needed and launches server or TUI
└── src/
    ├── main.rs              # CLI entry point + Axum HTTP server routes & auth guard
    ├── tui.rs               # Optional ratatui + crossterm terminal dashboard (local & remote modes)
    ├── models.rs            # Unified UsageSnapshot, QuotaWindow, BalanceInfo, TokenUsage schemas
    ├── config.rs            # TOML loader, `env:VAR_NAME` secret resolver, atomic file persistence
    ├── cache.rs             # Thread-safe in-memory per-account TTL snapshot cache
    └── providers/           # 12 async provider usage/quota/balance adapters
```

## Quick Start

### 1. Install Rust (if not already installed)

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

### 2. Build Safely Inside Synology Drive

Running plain `cargo build` inside a cloud-synced folder writes hundreds of megabytes of intermediate `.rlib` artifacts into `./target/`. Use `./scripts/build.sh` instead—it directs `CARGO_TARGET_DIR` to `/tmp/llm-usage-server-target` and copies only the stripped release binary into `./bin/llm-usage-server` (ignored by `.gitignore`):

```bash
# Default build (HTTP server + lightweight TUI):
./scripts/build.sh

# Optional: ultra-minimal headless server only (omits ratatui & crossterm):
./scripts/build.sh --no-default-features
```

### 3. Configure Accounts

Copy the template and enable the accounts you want to track:

```bash
cp accounts.example.toml accounts.toml
```

Reference secrets via `env:VAR_NAME` so plaintext tokens never sit inside cloud-synced files:

```toml
[[accounts]]
id = "agy-personal"
provider = "antigravity"
label = "Antigravity Personal"
cache_ttl_secs = 60
[accounts.auth]
mode = "cli"
binary = "agy"

[[accounts]]
id = "deepseek-main"
provider = "deepseek"
label = "DeepSeek"
cache_ttl_secs = 120
[accounts.auth]
api_key = "env:DEEPSEEK_API_KEY"
```

## Terminal UI (TUI)

Launch the `ratatui` dashboard either directly against your local `accounts.toml` or attached to a running `llm-usage-server` instance over HTTP:

```bash
# Standalone local mode (reads & updates accounts.toml directly):
./scripts/run.sh tui

# Remote mode (attaches to a running local or LAN/NAS server):
./scripts/run.sh tui --server http://127.0.0.1:8787
```

| Key | Action |
|---|---|
| `j` / `k` or `↓` / `↑` | Navigate across configured accounts |
| `r` | Refresh accounts (respects server TTL cache in `--server` mode) |
| `R` | Force live upstream refresh (`?refresh=true`) |
| `a` | Open **Add / Update Account** modal (`←`/`→` switches provider & pre-fills auth defaults) |
| `Tab` | Toggle `omp /usage` **Overview** cards vs **Details** report (in Dashboard view) |
| `v` | Switch between **`omp /usage` Dashboard** and **Classic Split Table** view |
| `s` or `,` | Open interactive **Preferences** engine (`Theme`, `Display`, `Daemon & Graph`, `Providers`, `/` search) |
| `g` | Cycle **Daemon Time-Paired Usage Graph** window (`6h` -> `24h` -> `7d` -> `30d`) |
| `c` | Open interactive **Construct Custom Endpoint** wizard (`endpoints/<id>.conf` + `.config` Bearer + custom Return JSON) |
| `d` | Delete selected account (with confirmation dialog) |
| `f` | Cycle provider filter (`ALL` -> `antigravity` -> `gemini` -> ...) |
| `q` or `Esc` | Quit TUI (or close active modal) |

## Custom Endpoints (Plain-Text Config + `.config` Bearer)

Construct a customized usage/quota endpoint interactively—backed by a plain-text `key = value` config file (`endpoints/<id>.conf`) and an `Authorization: Bearer <token>` credential stored in `.config`:

```bash
# Option A: Interactive CLI wizard (works in both TUI and headless builds)
./scripts/run.sh custom-endpoint

# Option B: Interactive TUI modal — press `c` inside the dashboard
./scripts/run.sh tui
```

1. **Plain-text endpoint file (`endpoints/<id>.conf`)**: Defines `url`, `method` (`GET`/`POST`), `credential_file = .config`, `credential_key`, `currency`, optional `header.<Name>` headers, and optional JSON response dot-paths (`remaining_path`, `used_path`, `total_path`, `quota_remaining_percent_path`, `input_tokens_path`, `output_tokens_path`). Omitted paths fall back to automatic JSON field detection.
2. **User-decided returned JSON**: Shape the exact JSON returned in `raw` and `GET /api/custom/{id}` via `response_fields = key:dot.path, path2`, `json.<key> = <dot.path>`, typed `response_template = {"plan":"${data.plan}"}`, `response_root`, or `response_json`.
3. **Bearer credential file (`.config`)**: Gitignored plain-text `KEY=token` file (created with `0600` permissions) supplying the `Authorization: Bearer <token>` header. Any provider auth field also accepts `.config:KEY_NAME`.

## Interactive Preferences & Time-Paired Usage Daemon

- **Interactive Preferences (`./scripts/run.sh config` or `s` / `,` in TUI)**: Live-previewed `omp`-modeled themes (`omp-dark`, `omp-light`, `tokyo-night`, `catppuccin`, `nord`, `monochrome`), custom `#RRGGBB` accent hex, symbol sets (`unicode`, `blocks`, `ascii`), short-form numbers (`1.25M`), and Poe plan total / reset-day overrides persisted to `ui_settings.toml`.
- **Time-Paired Usage Daemon (`./scripts/run.sh daemon --interval 300`)**: Records timestamped quota & balance samples to `usage_history.jsonl` with live heartbeat in `usage_daemon.json` (`./scripts/run.sh daemon status`), automatically enabling the multi-row eighth-block (`▁..█`) time-series graph widget in the TUI.

## HTTP Server & REST API

```bash
./scripts/run.sh
# Listening on http://127.0.0.1:8787 by default
```

### Environment Variables

| Variable | Default | Description |
|---|---|---|
| `USAGE_LISTEN_ADDR` | `127.0.0.1:8787` | TCP `host:port` bind address (use `0.0.0.0:8787` for LAN access) |
| `USAGE_CONFIG_PATH` | `accounts.toml` | Path to the TOML account configuration file |
| `SERVER_API_KEY` | *(unset)* | Optional shared secret requiring `Authorization: Bearer <key>` or `X-API-Key: <key>` on `/api/accounts*` and `/api/usage*` |

### Endpoints

| Method & Route | Description |
|---|---|
| `GET /health` | Unauthenticated liveness probe (`status`, `accounts_configured`, `providers_supported`) |
| `GET /api/providers` | Lists all 12 supported providers, upstream methods, and required auth keys |
| `GET /api/accounts` | Lists configured account metadata (never exposes secret values) |
| `POST /api/accounts` | Creates or updates an account at runtime and persists atomically to `accounts.toml` |
| `POST /api/custom-endpoints` | Constructs a plain-text `endpoints/<id>.conf` endpoint + `.config` Bearer entry at runtime |
| `DELETE /api/accounts/{id}` | Deletes an account by `id` and invalidates its cache entry |
| `GET /api/usage` | Queries all enabled accounts concurrently (`?provider=`, `?refresh=true`, `?include_disabled=true`) |
| `GET /api/usage/{id}` | Queries a single account by `id` (`?refresh=true`) |
| `GET /api/custom/{id}` | Returns only the user-shaped JSON payload for a `custom` endpoint (`?refresh=true`) |
| `GET /api/history` | Returns active daemon heartbeat + time-paired usage samples (`?account_id=`, `?hours=`) |

#### Example: Add an Account Dynamically

```bash
curl -X POST http://127.0.0.1:8787/api/accounts \
  -H "Content-Type: application/json" \
  -d '{
    "id": "agy-work",
    "provider": "antigravity",
    "label": "Antigravity Work",
    "cache_ttl_secs": 60,
    "auth": {
      "mode": "cli",
      "home_dir": "/Users/lwong/.agy-profiles/work"
    }
  }'
```

## Continuous Integration & Releases

Two GitHub Actions pipelines are pre-configured in `.github/workflows/`:

1. **Continuous Integration ([`.github/workflows/ci.yml`](.github/workflows/ci.yml))**:
   - **Lint Gate**: Enforces `cargo fmt --all -- --check` and strict `cargo clippy --all-targets -- -D warnings` on both default (`tui`) and headless (`--no-default-features`) builds.
   - **Cross-OS Matrix**: Runs unit tests and release builds across **Ubuntu Linux**, **macOS**, and **Windows** for both feature sets, verifying `--version` and `--help`.
   - **Live HTTP Smoke Test**: Boots the compiled server against `accounts.example.toml`, verifies `GET /health` and `GET /api/providers`, and publishes the stripped release binary byte size to the GitHub Actions job summary.
2. **Release Pipeline ([`.github/workflows/release.yml`](.github/workflows/release.yml))**:
   - Triggered on semantic version tags (`v*.*.*`) or manual `workflow_dispatch`.
   - Builds and packages SHA-256 checksummed binaries for `x86_64-unknown-linux-musl` (static binary ideal for Synology NAS / Docker scratch containers), `aarch64-apple-darwin` (Apple Silicon), `x86_64-apple-darwin`, and `x86_64-pc-windows-msvc`.

## Background Daemon Deployment

### macOS (`launchd`)

Save as `~/Library/LaunchAgents/com.local.llm-usage-server.plist` (placing the compiled binary in `~/.local/bin/llm-usage-server` avoids macOS CloudStorage file-provider prompts for background daemons):

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.local.llm-usage-server</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/lwong/.local/bin/llm-usage-server</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>USAGE_LISTEN_ADDR</key>
    <string>127.0.0.1:8787</string>
    <key>USAGE_CONFIG_PATH</key>
    <string>/Users/lwong/.config/llm-usage-server/accounts.toml</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
</dict>
</plist>
```

Load via `launchctl load ~/Library/LaunchAgents/com.local.llm-usage-server.plist`, then attach anytime with `./scripts/run.sh tui --server http://127.0.0.1:8787`.

## Further Documentation & License

- [Provider Configuration & Auth Reference (`docs/PROVIDERS.md`)](docs/PROVIDERS.md)
- [Extending with New Providers (`docs/EXTENDING.md`)](docs/EXTENDING.md)
- Licensed under the [MIT License](LICENSE).
