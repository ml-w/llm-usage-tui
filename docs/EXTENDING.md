# Adding Accounts & Extending Providers

## 1. Adding Multiple Accounts (Zero Code Changes)

Every entry in `accounts.toml` has its own unique `id` and independent `cache_ttl_secs`, so you can monitor as many accounts per provider as you want (for example, personal + lab OpenRouter keys, multiple DeepSeek wallets, or separate Antigravity profiles via `home_dir`):

1. **Via TUI**: Launch `./scripts/run.sh tui`, press **`a`**, choose the provider with **`←` / `→`**, enter a unique `Account ID` and `env:VAR_NAME` (or credential path), and press **`Enter`**.
2. **Via REST API**: `POST /api/accounts` with JSON (`id`, `provider`, `label`, `cache_ttl_secs`, `auth`). Changes are persisted atomically to `accounts.toml`.
3. **Via `accounts.toml`**: Append another `[[accounts]]` block and restart (or run `tui` in local mode).

## 2. Adding a New Provider Adapter (3 Small Steps)

Provider adapters are stateless async functions returning a normalized `UsageSnapshot` (which never panics or aborts sibling queries—upstream failures return `UsageSnapshot::err(...)`).

### Step 1 — Register the enum variant in `src/models.rs`

Add your variant to `ProviderKind`, `ProviderKind::as_str()`, and `ProviderKind::all_info()`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    // ...
    TogetherAi,
}
```

### Step 2 — Implement the async fetcher in `src/providers/`

Add a function (in `src/providers/balances.rs` or a new `src/providers/together.rs` module) and wire it into `fetch_account_usage` in `src/providers/mod.rs`:

```rust
pub async fn fetch_together(
    client: &reqwest::Client,
    account: &AccountConfig,
    now: String,
) -> UsageSnapshot {
    let method = "GET api.together.xyz/v1/credits";
    let api_key = match account.require_auth_str("api_key") {
        Ok(k) => k,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::TogetherAi,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let resp = match client
        .get("https://api.together.xyz/v1/credits")
        .bearer_auth(&api_key)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::TogetherAi,
                account.effective_label(),
                method,
                now,
                format!("request failed: {e}"),
            );
        }
    };

    let json = match crate::providers::parse_json_response(resp).await {
        Ok(v) => v,
        Err(e) => {
            return UsageSnapshot::err(
                account.id.clone(),
                ProviderKind::TogetherAi,
                account.effective_label(),
                method,
                now,
                e,
            );
        }
    };

    let mut snap = UsageSnapshot::ok(
        account.id.clone(),
        ProviderKind::TogetherAi,
        account.effective_label(),
        method,
        now,
    );
    snap.balances.push(BalanceInfo {
        currency: "USD".to_string(),
        remaining: json.get("balance").and_then(crate::providers::value_as_f64),
        used: None,
        total: None,
        period: None,
    });
    snap
}
```

### Step 3 — Expose in the TUI selector (`src/tui.rs`)

Append `ProviderKind::TogetherAi` to `ALL_PROVIDERS` and add its default auth key/value suggestion in `AddAccountForm::apply_provider_defaults()` inside `src/tui.rs`. Rebuild with `./scripts/build.sh`.
