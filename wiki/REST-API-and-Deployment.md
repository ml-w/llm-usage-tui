# REST API & Deployment

## HTTP Server & TUI-Controlled Return Filtering

Start the HTTP API server (listens on `127.0.0.1:8787` by default and automatically records background time-series samples):

```bash
./scripts/run.sh
```

### TUI-Based Fine-Grained `/api/usage` Control

Open `./scripts/run.sh config` (or press **`s`** in the TUI -> **`Providers & API`** tab) to toggle which sections are returned by `GET /api/usage` and `GET /api/usage/{id}` in real time (saved to `ui_settings.toml`, applied without restarting the server):

- `Return Quota Windows` (`api_include_quotas`)
- `Return Balances & Spend` (`api_include_balances`)
- `Return Token & Request Counts` (`api_include_tokens`)
- `Return Provider/Custom Details JSON` (`api_include_details`)

For per-field JSON shaping on custom endpoints, use `GET /api/custom/{id}` together with **Custom Endpoint Studio (`[c]` / `[e]` -> Tab 3 `Return JSON Picker`)**.

### HTTP Endpoints

| Method & Route | Description |
|---|---|
| `GET /health` | Liveness probe (`status`, `accounts_configured`, `providers_supported`, `daemon_active`) |
| `GET /api/providers` | Lists all 14 providers, query methods, and required auth fields |
| `GET /api/accounts` | Lists configured account summaries (never exposes secret values) |
| `POST /api/accounts` | Creates or updates an account and persists atomically to `accounts.toml` |
| `POST /api/custom-endpoints` | Creates or updates a plain-text `endpoints/<id>.conf` + `.config` Bearer entry |
| `DELETE /api/accounts/{id}` | Deletes an account and invalidates its TTL cache |
| `GET /api/usage` | Concurrent fan-out across enabled accounts (`?provider=`, `?refresh=true`, `?include_disabled=true`) |
| `GET /api/usage/{id}` | Queries a single account (`?refresh=true`) |
| `GET /api/custom/{id}` | Returns **only** the user-selected JSON fields/template for a `custom` endpoint (`?refresh=true`) |
| `GET /api/history` | Returns active daemon heartbeat + time-paired JSONL samples (`?account_id=`, `?hours=`) |

### Environment Variables

| Variable | Default | Description |
|---|---|---|
| `USAGE_LISTEN_ADDR` | `127.0.0.1:8787` | TCP `host:port` bind address |
| `USAGE_CONFIG_PATH` | `accounts.toml` | Path to TOML account configuration file |
| `SERVER_API_KEY` | *(unset)* | Optional `Authorization: Bearer <key>` or `X-API-Key: <key>` guard on `/api/*` |

## Headless Time-Paired Usage Daemon

If you run the TUI in standalone local mode without the HTTP server, run the lightweight recording daemon in the background to populate `usage_history.jsonl` and enable the TUI's **Time-Paired Usage Graph** widget:

```bash
./scripts/run.sh daemon --interval 300
./scripts/run.sh daemon status
```

## Continuous Integration & Releases

- **CI ([`.github/workflows/ci.yml`](../.github/workflows/ci.yml))**: `cargo fmt --check`, strict `cargo clippy -- -D warnings` (both `tui` and `--no-default-features`), Ubuntu/macOS/Windows test matrix, and live `/health` + `/api/providers` smoke test.
- **Releases ([`.github/workflows/release.yml`](../.github/workflows/release.yml))**: Tagged `v*.*.*` builds for static Linux `musl`, Apple Silicon & Intel macOS, and Windows with SHA-256 checksums.
