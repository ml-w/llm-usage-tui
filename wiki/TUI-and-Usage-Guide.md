# TUI & Usage Guide

Launch the interactive terminal interface either directly against your local `accounts.toml` or attached to a remote `llm-usage-server` instance:

```bash
# Standalone local mode
./scripts/run.sh tui

# Open Interactive Preferences directly
./scripts/run.sh config

# Remote client mode (attach to LAN / NAS server on 127.0.0.1:8787)
./scripts/run.sh tui --server 127.0.0.1:8787
```

## Visual Tour

### 1. `omp /usage` Dashboard & Daemon Time-Paired Graph
![omp /usage Dashboard](../docs/assets/omp_usage_dashboard.png)

### 2. Interactive Preferences — Live Themes, Meters & Viewport Padding (`[s]`)
![Interactive Preferences](../docs/assets/interactive_preferences.png)

### 3. 3-Tab Custom Endpoint Studio & Return JSON Picker (`[c]` / `[e]`)
![Custom Endpoint Studio](../docs/assets/custom_endpoint_builder.png)

### 4. Classic Split Table — Auto-Prepopulated Labels & Returned Custom JSON (`[v]`)
![Split Table View](../docs/assets/split_table_custom_json.png)

## Keyboard Shortcuts

| Key | Action |
|---|---|
| `↑` / `↓` or `j` / `k` | Navigate accounts or scroll the dashboard |
| `PgUp` / `PgDn` | Fast-scroll the `omp /usage` dashboard |
| `Tab` | Switch between **Overview** cards and **Details** report in Dashboard view |
| `v` | Toggle between **`omp /usage` Dashboard** and **Classic Split Table** view |
| `m` | Cycle **Usage Meter Format** live (`segmented` -> `braille` -> `gradient` -> `slider` -> `arc` -> `classic`) |
| `g` | Cycle **Daemon Time-Paired Usage Graph** lookback window (`6h` -> `24h` -> `7d` -> `30d`) |
| `s` or `,` | Open **Interactive Preferences** (`Appearance`, `Display`, `Daemon & Graph`, `Providers & API`, `/` search) |
| `a` | Open **Add Provider Account** modal (`←`/`→` switches provider and auto-populates ID, Label & Auth) |
| `c` | Open **3-Tab Custom Endpoint Studio** (`Connection & Auth`, `Metric Paths`, `Return JSON Picker`) |
| `e` | **Edit selected account or custom endpoint** (pre-loads saved `.conf` and discovered JSON fields) |
| `d` | Delete selected account (with confirmation prompt) |
| `f` | Cycle provider filter (`ALL` -> `antigravity` -> `gemini` -> ...) |
| `r` / `R` | Refresh usage (`R` bypasses cache and forces live upstream fetch) |
| `q` or `Esc` | Quit TUI, close modal, or revert unconfirmed live preview |

## Usage Meter Formats (`[m]`)

Press **`m`** at any time (or choose `Appearance -> Usage Meter Format` in `[s]` Preferences) to switch how quota bars render across both Dashboard cards and Split Table rows:

| Style ID | Visual Sample | Description |
|---|---|---|
| `segmented` | `▰▰▰▰▰▰▱▱▱▱` | Tactile battery cells colored individually across a green -> amber -> red heat ramp |
| `braille` | `⣿⣿⣿⣿⡇·····` | 8-dot Braille sub-pixel equalizer with 4x horizontal resolution per terminal cell |
| `gradient` | `██████▊░░░` | Continuous 24-bit RGB spectrum with 1/8th fractional Unicode edge blocks |
| `slider` | `┠━━━━━◈──┨` | Minimalist audio-fader rail with a highlighted needle thumb at the exact quota position |
| `arc` | `◕ ━━━━━───` | Circular Unicode pie/quadrant ring (`○ ◔ ◑ ◕ ●`) paired with a compact micro-rail |
| `classic` | `██████░░░░` | Traditional `omp` solid block meter (falls back to `[######----]` in `ascii` symbol mode) |

## Viewport & Frame Paddings

Fine-tune outer terminal margins and rounded inner frame padding under `Preferences -> Display -> Viewport & Frame Padding`:

- **`compact`**: Full-bleed outer viewport with 1-column inner frame inset—ideal for narrow tmux panes.
- **`comfortable` *(default)***: Balanced outer breathing margin, rounded `╭─╮╰─╯` borders, split-pane gutters, and 2-column horizontal / 1-row vertical inner padding.
- **`spacious`**: Wide gallery outer margins and 3-column inner card/modal padding for ultra-wide monitors.
