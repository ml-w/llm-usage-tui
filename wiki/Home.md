# llm-usage-server Wiki

Welcome to the **`llm-usage-server`** (`llm-usage-tui`) documentation wiki.

## Navigation

1. **[TUI & Usage Guide](TUI-and-Usage-Guide.md)** — `omp /usage` Dashboard, Split Table view, 6 usage meter styles (`[m]`), viewport/frame padding presets, Interactive Preferences (`[s]`), Daemon Time-Paired Graph (`[g]`), and visual gallery.
2. **[Custom Endpoint Studio](Custom-Endpoints.md)** — Interactive 3-tab TUI Studio (`[c]` / `[e]`), plain-text `endpoints/<id>.conf`, `.config` Bearer credentials, live JSON field probing (`Ctrl+T`), and fine-grained Returned JSON selection.
3. **[Providers & Accounts](Providers-and-Accounts.md)** — Per-provider setup across all 14 supported providers, automatic Account ID & Provider Label pre-population, and Poe short-form (`1.25M`) plan cap & reset dates.
4. **[REST API & Deployment](REST-API-and-Deployment.md)** — HTTP endpoints, TUI-controlled API field filtering, headless `daemon` recorder, macOS `launchd` service, and GitHub Actions CI/Release pipelines.

## Architecture & Project Layout

- **Zero database, pure-Rust TLS**: Uses 6 core crates (`axum`, `reqwest` with `rustls-tls`, `tokio`, `serde`, `serde_json`, `toml`) plus optional `ratatui` + `crossterm` behind the default `tui` feature.
- **Atomic plain-text & TOML state**:
  - `accounts.toml` — Enabled provider accounts (`env:VAR` or `.config:KEY` secret indirection)
  - `ui_settings.toml` — Theme, usage meter format, viewport padding, daemon cadence, and API return filters
  - `endpoints/*.conf` + `.config` — Plain-text custom endpoints and `0600` Bearer credential store
  - `usage_history.jsonl` + `usage_daemon.json` — Time-paired usage samples and active daemon heartbeat

```text
llm-usage-tui/
├── Cargo.toml               # Crate manifest (optional `tui` feature)
├── accounts.example.toml    # Configuration template for all 14 providers
├── .config.example          # Plain-text `KEY=token` Bearer store template
├── endpoints/               # Plain-text `endpoints/<id>.conf` custom endpoints
├── scripts/
│   ├── build.sh             # Cloud-sync-safe builder (CARGO_TARGET_DIR in /tmp, outputs ./bin/)
│   └── run.sh               # Auto-rebuilds when src/ changes and launches server, daemon, or TUI
├── wiki/                    # Full usage, TUI, custom endpoint, provider, and API wiki pages
└── src/
    ├── main.rs              # CLI (`tui`, `config`, `daemon`, `custom-endpoint`) + Axum HTTP server
    ├── dashboard.rs         # `omp /usage` multi-card dashboard, daemon graph & `prefs` UI
    ├── tui.rs               # Split-table TUI, auto-prepopulated modals & Custom Endpoint Studio
    ├── ui_config.rs         # `ui_settings.toml`, 6 themes, 6 meter renderers & viewport padding
    ├── history.rs           # Time-paired JSONL history, eighth-block bars & 52-week calendar
    ├── custom_config.rs     # Plain-text `.conf` parser, `.config` Bearer store & CLI wizard
    ├── models.rs            # Unified schemas, short-form `1.25M` formatter & URL/provider labels
    └── providers/           # 14 async provider usage/quota/balance adapters
```

## Sync-Safe Building

To avoid writing hundreds of megabytes of intermediate Rust build artifacts inside cloud-synced folders (Synology Drive, iCloud, Dropbox), always build or run via `./scripts/`:

```bash
# Default build (HTTP server + daemon + TUI):
./scripts/build.sh

# Ultra-minimal headless server & daemon only (omits ratatui & crossterm):
./scripts/build.sh --no-default-features
```
