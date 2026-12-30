# HANDOFF — `llm-usage-server` (`ml-w/llm-usage-tui`)

- **Local Path**: `/Users/lwong/Library/CloudStorage/SynologyDrive-Source/llm_provider_check`
- **GitHub Remote**: `https://github.com/ml-w/llm-usage-tui.git`
- **Last Updated**: `2026-12-26`
- **Active Branch**: `dashboard-and-prefs` (branched from `custom-endpoint`)

## 1. What Is Built

An ultra-lightweight single-binary Rust HTTP server, time-series recording daemon, and `ratatui` terminal dashboard querying live quotas, rate-limit windows, token usage, and prepaid/point balances across **14 LLM providers** and unlimited accounts per provider.

### Key Features on `dashboard-and-prefs`

1. **Poe Plan Total Points (`1.25M` Short-Form) & Plan Reset Dates (`src/providers/poe.rs`, `src/models.rs`)**:
   - Reads plan total points and plan reset timestamps from API JSON fields (`plan_total_points`, `allotted_points`, `allottedPointBalance`, `reset_time`, `messagePointResetTime`), HTTP rate-limit/plan headers, optional `subscription_url`, or `[accounts.auth]` / Preferences overrides (`plan_total_points = "1.25M"`, `plan_tier`, `plan_reset_date`, `reset_day = 1..31`, `reset_cycle = "daily"|"monthly"`).
   - Formats large balances and caps in compact short form (`1.25M`, `660K`, `Points (1M/1.25M)`).
2. **Interactive Configuration Framework (`src/ui_config.rs`, `src/dashboard.rs`)**:
   - Modeled on `omp`'s (`oh-my-pi`) `prefs` and `ThemeService` interactive engine (`ui_settings.toml`).
   - Open via **`s`** or **`,`** inside the TUI, or launch directly via `./scripts/run.sh config`.
   - Four tabs (`Theme`, `Display`, `Daemon & Graph`, `Providers`) with `/` live search filter, live-previewed theme picker (`omp-dark`, `omp-light`, `tokyo-night`, `catppuccin`, `nord`, `monochrome` with `Esc` revert), custom `#RRGGBB` accent hex editor, symbol presets (`unicode`, `blocks`, `ascii`), color-blind safe ramp, and Poe `1.25M` / reset-day overrides.
3. **`omp /usage` Dashboard View (`src/dashboard.rs`, `src/tui.rs`)**:
   - Adopts `omp`'s `/usage` layout: boxed `Usage` / `Usage · Details` header with `checked Ns ago` freshness, responsive multi-column provider cards, colored status dots (`●`), inline/stacked quota bars with allowance & countdown (`6d 22h`), collapsed `● untouched:` idle line (`0.5%` threshold), width-fitted 52-week `M..S` Activity Calendar with 4-step accent luma heat ramp, and `Tab` / `v` view switching (`Overview` / `Details` / `Classic Split Table`).
4. **Daemon Time-Paired Usage Graph Widget (`src/history.rs`, `src/dashboard.rs`, `src/main.rs`)**:
   - Dedicated headless recorder (`./scripts/run.sh daemon [--interval <s>]`, `./scripts/run.sh daemon status`) plus automatic server background recorder writing time-paired observations to `usage_history.jsonl` and live heartbeat to `usage_daemon.json` (served via `GET /api/history`).
   - When an active daemon or recorded time-paired samples exist, renders a multi-row eighth-block (`▁..█`) time-series bar chart with `┄` threshold marks and `[g]` lookback window cycling (`6h` / `24h` / `7d` / `30d`).
5. **Custom Endpoint User-Decided Returned JSON (`src/custom_config.rs`, `src/providers/custom.rs`, `src/main.rs`)**:
   - Plain-text `endpoints/<id>.conf` + `.config` Bearer credential support user-defined JSON output via `response_fields` (`out_key:dot.path, path2`), `json.<out_key> = <dot.path>`, typed `response_template` (`"${dot.path}"` JSON value injection + `{id}`/`{label}` interpolation), `response_root`, or `response_json`.
   - Exposed in `snapshot.raw`, interactive TUI `[c]` (`Return JSON` field) & CLI wizard (`./scripts/run.sh custom-endpoint`), and dedicated raw JSON route `GET /api/custom/{id}`.

## 2. Quick Commands

```bash
cd "/Users/lwong/Library/CloudStorage/SynologyDrive-Source/llm_provider_check"

# Launch omp-style Usage Dashboard TUI (auto-rebuilds stripped binary if src/ changed):
./scripts/run.sh tui

# Open interactive Preferences (Theme, Display, Daemon & Graph, Poe overrides):
./scripts/run.sh config

# Run time-paired usage recording daemon (or check status):
./scripts/run.sh daemon --interval 300
./scripts/run.sh daemon status

# Interactive CLI custom endpoint constructor (with custom returned JSON):
./scripts/run.sh custom-endpoint
```
