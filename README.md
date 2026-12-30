# llm-usage-server

[![CI](docs/assets/badges/ci.svg)](.github/workflows/ci.yml)
[![Release](docs/assets/badges/release.svg)](.github/workflows/release.yml)
[![Rust 2021](docs/assets/badges/rust.svg)](Cargo.toml)
[![Providers: 14](docs/assets/badges/providers.svg)](wiki/Providers-and-Accounts.md)
[![TLS: rustls](docs/assets/badges/tls.svg)](Cargo.toml)
[![TUI: ratatui](docs/assets/badges/tui.svg)](wiki/TUI-and-Usage-Guide.md)
[![License: MIT](LICENSE)](LICENSE)

An ultra-lightweight Rust HTTP server, time-series usage daemon, and `ratatui` Terminal UI for monitoring live quotas, subscription rate-limit windows, token spend, and prepaid/point balances across **14 LLM providers**.

![omp /usage Dashboard & Daemon Time-Paired Graph](docs/assets/omp_usage_dashboard.png)

## Key Capabilities

- **`omp /usage` Dashboard & Split Table**: Multi-column provider cards, collapsed `● untouched:` idle accounts, 52-week `M..S` Activity Calendar, and `[v]` split-table inspector with fine-tuned viewport & rounded frame paddings.
- **6 Live Usage Meter Formats (`[m]`)**: Switch on the fly between **Segmented Battery Pills** (`▰▰▰▰▱▱`), **Braille Sub-Pixel Wave** (`⣿⣿⣿⣿⡇···`), **Truecolor Spectrum** (`██▉░`), **Fader & Needle** (`┠━━━━◈──┨`), **Ring Pie + Rail** (`◕ ━━━──`), and **Classic Block** (`████░░`).
- **Interactive Preferences (`[s]` / `config`)**: Live-previewed themes (`omp-dark`, `omp-light`, `tokyo-night`, `catppuccin`, `nord`, `monochrome`), `#RRGGBB` accent hex, viewport padding density, short-form (`1.25M`) numbers, and TUI-controlled `/api/usage` return switches.
- **Custom Endpoint Studio (`[c]` / `[e]`)**: Plain-text `endpoints/<id>.conf` + `.config` Bearer auth, URL-based label pre-population, live JSON field probing (`Ctrl+T`), and an interactive checklist deciding the exact JSON returned.
- **Time-Paired Usage Daemon (`daemon` / `[g]`)**: Headless/server JSONL history recorder powering eighth-block (`▁..█`) time-series graphs across `6h`, `24h`, `7d`, and `30d` windows.

## Quick Start

```bash
# 1. Configure accounts (supports env:VAR and .config:KEY secret references)
cp accounts.example.toml accounts.toml

# 2. Launch the TUI dashboard (auto-builds stripped release binary into ./bin/)
./scripts/run.sh tui

# 3. Optional: start background time-series recorder or HTTP API server (:8787)
./scripts/run.sh daemon --interval 300
./scripts/run.sh
```

## Supported Providers

**Subscriptions & Quotas**: Google Antigravity (`agy`) · Gemini CLI / Vertex AI · OpenAI Codex · Claude OAuth · GitHub Copilot (`omp` / token) · Poe (`1.25M` short-form & plan reset dates)

**Org Spend & Prepaid Balances**: OpenAI Admin · Anthropic Admin · OpenRouter · DeepSeek · xAI Grok · Moonshot / Kimi · SiliconFlow · **Custom Endpoints** (`endpoints/*.conf`)

## Wiki & Documentation

Detailed usage guides, keyboard shortcuts, configuration schemas, and deployment instructions live in the **[Wiki](wiki/Home.md)**:

| Guide | Topics Covered |
|---|---|
| **[Wiki Home](wiki/Home.md)** | Architecture overview, project layout, and sync-safe builds |
| **[TUI & Usage Guide](wiki/TUI-and-Usage-Guide.md)** | Views, all 6 usage meter formats, padding presets, keybindings, Preferences & screenshots |
| **[Custom Endpoint Studio](wiki/Custom-Endpoints.md)** | Plain-text `.conf` schema, `.config` Bearer auth, live JSON probing & Returned JSON Picker |
| **[Providers & Accounts](wiki/Providers-and-Accounts.md)** | All 14 providers, automatic label pre-population, Poe `1.25M`/reset settings & auth keys |
| **[REST API & Deployment](wiki/REST-API-and-Deployment.md)** | HTTP routes, TUI-driven API return filters, `daemon` CLI, `launchd`, and CI/Releases |

## License

Released under the [MIT License](LICENSE).
