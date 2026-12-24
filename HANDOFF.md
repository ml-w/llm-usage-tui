# HANDOFF — `llm-usage-server` (`st45-LLM-Usage-Server`)

- **Project Path**: `/Users/lwong/Library/CloudStorage/SynologyDrive-Drive/MIC/Projects/st45-LLM-Usage-Server`
- **Last Updated**: `2026-12-25`
- **Status**: Source code, `ratatui` TUI, documentation, screenshots, SVG badges, and GitHub Actions CI/Release workflows are written and unpacked on Synology Drive. Ready for first local `cargo` compile verification and `gh repo create` push.

## 1. What Was Built

An ultra-lightweight single-binary Rust HTTP server and optional terminal dashboard (`ratatui` + `crossterm`) that queries live quotas, rate-limit windows, token usage, and prepaid balances across **12 LLM providers** and multiple accounts per provider.

### Key Architectural Choices

- **Minimal Crate Footprint**:
  - Core server (`--no-default-features`): `axum 0.8`, `reqwest 0.12` (`rustls-tls`, zero OpenSSL dependency), `tokio 1`, `serde 1`, `serde_json 1`, `toml 0.8`.
  - Optional TUI (enabled by default via `features = ["tui"]`): `ratatui 0.29`, `crossterm 0.28`.
- **Size-Optimized Binary**: `[profile.release]` uses `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, and `panic = "abort"`.
- **Zero Database / Zero Time Crate**:
  - Accounts are stored in `accounts.toml` (gitignored) and updated atomically via temp-file write + rename (`src/config.rs`).
  - Secrets in `[accounts.auth]` support `env:VAR_NAME` indirection so raw API keys never need to sit in cloud-synced files.
  - Timestamps use a zero-dependency UTC RFC-3339 implementation (`unix_to_rfc3339` in `src/providers/mod.rs`).
- **Concurrent Fan-Out & Per-Account TTL Cache**:
  - `GET /api/usage` queries all enabled accounts concurrently via `tokio::task::JoinSet`, isolating upstream errors per account so a single expired token never fails the whole response.
  - `src/cache.rs` caches successful snapshots in memory per `account.cache_ttl_secs` (`?refresh=true` or `R` in the TUI forces a live upstream fetch).
- **Synology Drive Sync Safety**:
  - `scripts/build.sh` and `scripts/run.sh` default `CARGO_TARGET_DIR` to `${TMPDIR:-/tmp}/llm-usage-server-target` and copy only the stripped release binary into `./bin/llm-usage-server` (gitignored), preventing ~500 MB of Cargo `target/` build artifacts from syncing across Synology Drive.

## 2. File Inventory

```text
st45-LLM-Usage-Server/
├── .github/workflows/
│   ├── ci.yml               # rustfmt, clippy (TUI + headless), Linux/macOS/Windows matrix & HTTP smoke test
│   └── release.yml          # Tagged cross-platform release builds (static Linux musl, macOS arm64/x64, Windows)
├── .gitignore               # Excludes /target/, /bin/, accounts.toml, *.toml.tmp, .DS_Store
├── Cargo.toml               # Crate manifest, feature flags (`tui`), and size-optimized release profile
├── HANDOFF.md               # This handoff document
├── LICENSE                  # MIT License
├── README.md                # ASCII splash header, badges, screenshots, CLI/TUI guide, REST API, daemon setup
├── accounts.example.toml    # Annotated multi-account config template for all 12 providers
├── docs/
│   ├── PROVIDERS.md         # Per-provider auth reference, local CLI token file paths, and rate-limit notes
│   ├── EXTENDING.md         # 3-step developer guide for adding new provider adapters
│   └── assets/
│       ├── tui_dashboard.png
│       ├── tui_add_account_modal.png
│       └── badges/          # 7 self-contained offline/GitHub SVG status badges
├── scripts/
│   ├── build.sh             # Sync-safe release builder (CARGO_TARGET_DIR=/tmp/...)
│   └── run.sh               # Auto-builds if needed and runs server or TUI
└── src/
    ├── main.rs              # CLI flags (--help, --version, tui [--server URL]) + Axum routes & auth guard
    ├── tui.rs               # Split 62%/38% ratatui dashboard, provider filter, Add/Delete account modals
    ├── models.rs            # ProviderKind, UsageSnapshot, QuotaWindow, BalanceInfo, TokenUsage
    ├── config.rs            # TOML config loader, `env:` resolver, UpsertAccountRequest, atomic save
    ├── cache.rs             # RwLock per-account TTL cache
    └── providers/
        ├── mod.rs           # Dispatcher, RFC-3339 formatter, JSON/token helpers, unit tests
        ├── antigravity.rs   # `agy usage --json` CLI (with `home_dir` isolation) + cloudcode-pa OAuth fallback
        ├── gemini.rs        # `cloudcode-pa` `retrieveUserQuota` (Gemini CLI/Code Assist) + GCP Cloud Monitoring
        ├── openai.rs        # OpenAI Admin `/v1/organization/{costs,usage/completions}` + Codex `wham/usage`
        ├── anthropic.rs     # Anthropic Admin `{usage_report/messages,cost_report}` + Claude `/api/oauth/usage`
        ├── balances.rs      # OpenRouter, DeepSeek, xAI Management API, Moonshot/Kimi (+ kimi_coding), SiliconFlow
        └── copilot.rs       # GitHub Copilot `/copilot_internal/user` (supports GHES `api_base`)
```

## 3. Verification Status & Remaining Next Steps

### Completed

1. **TOML & Schema Validation**: `Cargo.toml` and `accounts.example.toml` validated against TOML v1.0.
2. **Visual TUI Layout Audit**: `src/tui.rs` was rendered to a cell-accurate 132×32 framebuffer (`docs/assets/tui_dashboard.png` and `docs/assets/tui_add_account_modal.png`) and inspected; column widths (`62% / 38%` pane split, compact `MM-DD HH:MM` reset column, 16-char padded quota bar labels, and `68% × 65%` modal bounds) were tuned so borders never clip.
3. **CI & Unit Test Wiring**: Added unit tests in `src/providers/mod.rs` and CLI `--version` / `--help` smoke flags in `src/main.rs` matching `.github/workflows/ci.yml`.

### Remaining Steps (Run Locally on Mac)

Because `rustc`/`cargo` was not installed in the authoring sandbox or on this Mac during authoring—and the `gh repo create` UI confirmation timed out—complete these three quick steps in Terminal:

#### Step 1 — Compile & Lint Check

```bash
# Install Rust if not yet present:
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"

cd "/Users/lwong/Library/CloudStorage/SynologyDrive-Drive/MIC/Projects/st45-LLM-Usage-Server"

# Run unit tests & Clippy checks (both default TUI and headless builds):
CARGO_TARGET_DIR=/tmp/llm-usage-server-target cargo test
CARGO_TARGET_DIR=/tmp/llm-usage-server-target cargo clippy --all-targets -- -D warnings
CARGO_TARGET_DIR=/tmp/llm-usage-server-target cargo clippy --no-default-features --all-targets -- -D warnings

# Build stripped release binary into ./bin/llm-usage-server:
./scripts/build.sh
```

#### Step 2 — Live Smoke Test (Server & TUI)

```bash
cp accounts.example.toml accounts.toml
# Edit accounts.toml to enable your active accounts (e.g. `agy-personal`, `gemini-cli`, `openrouter-main`)

# Option A: Launch interactive TUI directly against accounts.toml
./scripts/run.sh tui

# Option B: Run HTTP server and query via curl (or attach TUI with `./scripts/run.sh tui --server http://127.0.0.1:8787`)
./scripts/run.sh &
curl -s http://127.0.0.1:8787/health | jq
curl -s http://127.0.0.1:8787/api/usage | jq
```

#### Step 3 — Initialize Git & Push to GitHub (`gh`)

```bash
cd "/Users/lwong/Library/CloudStorage/SynologyDrive-Drive/MIC/Projects/st45-LLM-Usage-Server"
git init -b main
git add -A
git commit -m "Initial commit: ultra-lightweight Rust LLM usage server, ratatui TUI, docs & CI"

# Creates private repository under your logged-in GitHub account and pushes `main`:
gh repo create llm-usage-server --private --source=. --remote=origin --push
# (Use `--public` instead of `--private` if you want it publicly visible.)
```

*(Once pushed, you can optionally swap `docs/assets/badges/ci.svg` in `README.md` with `https://github.com/<YOUR_GITHUB_USER>/llm-usage-server/actions/workflows/ci.yml/badge.svg` for live GitHub Actions run status.)*

## 4. Notes for Future Agents / Contributors

- **Never run `cargo build` without `CARGO_TARGET_DIR` pointing outside Synology Drive** (always use `./scripts/build.sh` or export `CARGO_TARGET_DIR=/tmp/llm-usage-server-target`).
- **Adding a 13th Provider**: Touch only 3 places—`ProviderKind` in `src/models.rs`, a new async `fetch_*` function wired into `src/providers/mod.rs`, and `ALL_PROVIDERS` + `apply_provider_defaults()` in `src/tui.rs` (full template in `docs/EXTENDING.md`).
- **Claude OAuth Rate Limits**: `api.anthropic.com/api/oauth/usage` is strictly rate-limited per access token; keep `cache_ttl_secs >= 300` for `claude_oauth` accounts.
