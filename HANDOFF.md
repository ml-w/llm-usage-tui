# HANDOFF — `llm-usage-server` (`ml-w/llm-usage-tui`)

- **Local Path**: `/Users/lwong/Library/CloudStorage/SynologyDrive-Source/llm_provider_check`
- **GitHub Remote**: `https://github.com/ml-w/llm-usage-tui.git`
- **Last Updated**: `2026-12-26`
- **Branches**:
  - `main`: 13 built-in providers (including **Poe**, **`omp`-backed GitHub Copilot**, and fixed **Antigravity** `.command.data.groups[].buckets[]` parser), TUI layout polish, auto-rebuild `scripts/run.sh`, and Rust 1.101.0 Clippy/rustfmt-clean CI.
  - `custom-endpoint` *(active branch)*: Everything on `main` plus the **14th `custom` provider**—interactive CLI & TUI builders, plain-text `endpoints/<id>.conf` definitions, and `.config` Bearer credential resolution.

## 1. What Is Built

An ultra-lightweight single-binary Rust HTTP server and `ratatui` terminal dashboard querying live quotas, rate-limit windows, token usage, and prepaid/point balances across **14 LLM providers** and unlimited accounts per provider.

### Key Updates Completed

1. **CI & Lint Cleanliness (`main` & `custom-endpoint`)**:
   - Fixed all Rust 1.101.0 `clippy -D warnings` lints (`unnecessary_unwrap` in `anthropic.rs` / `openai.rs`, `dead_code` in headless `--no-default-features` mode, `doc_lazy_continuation`), formatted with `rustfmt`, upgraded GitHub Actions `checkout` / `upload-artifact` to `@v7`, and set `core.filemode = false` in `.git/config` so Synology Drive `0700` sync modes do not dirty the working tree.
2. **Antigravity CLI Envelope Fix (`src/providers/antigravity.rs`)**:
   - Unwraps `agy usage --json`'s `.command.data.groups[].buckets[]` envelope into all four labeled quota windows (`Gemini · Weekly`, `Gemini · 5h`, `Claude/GPT · Weekly`, `Claude/GPT · 5h`) with `remaining_fraction` and `reset_time`, plus fallbacks for TSV `response`, `agy -p "/usage" --output-format json`, and `~/.local/bin/agy` discovery.
   - Main TUI table displays the most constrained (lowest remaining %) window and fixes `Status` column header width; `scripts/run.sh` automatically rebuilds whenever `src/` or `Cargo.toml` is newer than `./bin/llm-usage-server`.
3. **Poe Provider (`src/providers/poe.rs`, `provider = "poe"`)**:
   - Queries `GET https://api.poe.com/usage/current_balance` (`POINTS`) and `GET /usage/points_history?limit=50` concurrently with `Authorization: Bearer <POE_API_KEY>` (`env:POE_API_KEY` or `.config:POE_API_KEY`), with optional `point_limit` `%` bar and `mode = "omp"` extension delegation.
4. **`omp`-Referenced GitHub Copilot (`src/providers/copilot.rs`, `provider = "github_copilot"`)**:
   - Defaults to `mode = "omp"` (`omp usage --provider github-copilot --json`) to reuse authenticated `omp` Copilot logins with zero token copy-pasting.
   - Direct token mode follows `omp`'s dual-endpoint protocol: `GET /copilot_internal/user` (`User-Agent: copilot/1.0.82`, supporting `token_based_billing` **AI Credits** and **Premium Requests**) with automatic fallback to `GET /users/{username}/settings/billing/premium_request/usage` for fine-grained GitHub PATs.
5. **Custom Endpoint Branch (`custom-endpoint`: `src/custom_config.rs`, `src/providers/custom.rs`)**:
   - **Plain-text endpoint configs (`endpoints/<id>.conf`)**: Line-oriented `key = value` files (auto-discovered at startup) specifying `url`, `method` (`GET`/`POST`), optional `header.<Name>` headers, and JSON dot-paths (with automatic field detection when omitted).
   - **Bearer credential via `.config`**: Gitignored plain-text `.config` file (`0600` permissions) supplying `Authorization: Bearer <token>`; `.config:KEY_NAME` also works across any provider's `[accounts.auth]`.
   - **Interactive construction**:
     - TUI modal: press **`c`** inside `./scripts/run.sh tui`.
     - CLI wizard: run `./scripts/run.sh custom-endpoint`.
     - REST API: `POST /api/custom-endpoints`.

## 2. Quick Commands

```bash
cd "/Users/lwong/Library/CloudStorage/SynologyDrive-Source/llm_provider_check"

# Launch TUI (auto-builds stripped release binary via CARGO_TARGET_DIR=/tmp/...):
./scripts/run.sh tui

# Interactive CLI custom endpoint constructor:
./scripts/run.sh custom-endpoint

# Run full test & lint suite:
CARGO_TARGET_DIR=/tmp/llm-usage-server-target cargo test
CARGO_TARGET_DIR=/tmp/llm-usage-server-target cargo clippy --all-targets -- -D warnings
CARGO_TARGET_DIR=/tmp/llm-usage-server-target cargo clippy --no-default-features --all-targets -- -D warnings
```
