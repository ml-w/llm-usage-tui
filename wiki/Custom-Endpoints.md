# Custom Endpoint Studio

`llm-usage-server` lets you monitor any internal LiteLLM proxy, OpenWebUI gateway, university cluster, or third-party REST billing endpoint without writing Rust code—backed by a plain-text `endpoints/<id>.conf` file, `.config` Bearer authentication, and fine-grained TUI control over the returned JSON.

## Launching the Custom Endpoint Builder

- **TUI 3-Tab Studio (New Endpoint)**: Press **`c`** inside `./scripts/run.sh tui`.
- **TUI 3-Tab Studio (Edit Existing)**: Select any custom endpoint and press **`e`**.
- **Headless CLI Wizard**: Run `./scripts/run.sh custom-endpoint`.

## 3-Tab TUI Studio Workflow

Switch between the three Studio panes using **`F1` / `F2` / `F3`**, **`Ctrl+←` / `Ctrl+→`**, or **`←` / `→`** on the top tab bar:

### 1. Connection & Auth (`F1`)
- **Automatic URL Pre-Population**: Type or paste your **Endpoint URL** (for example `api.together.xyz/v1/usage`) and the Studio automatically pre-populates `Endpoint ID` (`together`), `Provider Label` (`Together`), `Plain Config` (`endpoints/together.conf`), and `.config Key` (`TOGETHER_BEARER_TOKEN`) until you manually customize them.
- **`.config` Bearer Token**: Enters or references `Authorization: Bearer <token>` inside your gitignored `.config` file (`0600` permissions).
- **Live Probe (`Ctrl+T` or `[ Test & Discover Live JSON Fields ]`)**: Sends a live authenticated test request, measures latency, and extracts every non-sensitive JSON dot-path into Tab 3.

### 2. Metric Paths (`F2`)
- Map custom dot-paths for `Plan Name`, `Balance Remaining`, `Balance Used`, `Balance Total`, `Currency`, `Quota Label`, `Quota Remaining %`, `Quota Reset Timestamp`, `Input/Output Tokens`, and `Requests`.
- Any field left blank uses smart automatic field detection.

### 3. Return JSON Picker (`F3`)
Fine-grained TUI control over the exact JSON payload exposed in the TUI Details pane and returned by `GET /api/custom/{id}`:

- **`Selected Fields` (Interactive Checklist)**:
  - **`Space`**: Check `[✓]` or uncheck `[ ]` individual discovered JSON paths.
  - **`r`**: Rename the output JSON key alias inline (e.g., `data.remaining_credits` -> `remaining_usd`).
  - **`n`**: Add a custom `alias:dot.path` projection rule.
  - **`a`**: Select or deselect all fields.
  - **`1` / `2` / `3`**: Bind the highlighted JSON path directly to `Balance Remaining` (`1`), `Quota Remaining %` (`2`), or `Quota Reset` (`3`).
- **`Subtree Root`**: Return a specific nested object (`response_root = data`).
- **`Typed JSON Template`**: Return a custom JSON structure (`response_template = {"service":"{id}","left":"${data.remaining_credits}"}`) preserving native JSON numbers/booleans.
- **`Full Sanitized JSON`**: Return the entire upstream JSON object with secret-looking keys redacted.
- **Live Returned JSON Preview**: Shows the exact shaped JSON output at the bottom of the Studio before saving.

## Plain-Text Config Format (`endpoints/<id>.conf`)

See [`endpoints/custom.example.conf`](../endpoints/custom.example.conf) for an annotated template supporting `credential_file`, `credential_key`, `header.<Name>`, metric dot-paths, `response_fields`, `json.<out_key>`, `response_template`, and `response_root`.
