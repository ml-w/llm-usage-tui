use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::config::{load_config, save_config, AccountConfig};
use crate::models::ProviderKind;

/// Plain-text specification for a user-customized LLM usage/quota HTTP endpoint.
///
/// Stored as a simple line-oriented `key = value` plain-text file (e.g. `endpoints/<id>.conf`),
/// while Bearer credentials are stored separately in `.config` so endpoint definitions can be
/// versioned or shared without leaking secrets.
#[derive(Debug, Clone)]
pub struct CustomEndpointSpec {
    pub id: String,
    pub label: String,
    pub url: String,
    pub method: String,
    pub body: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub credential_file: String,
    pub credential_key: String,
    pub currency: String,
    pub period: Option<String>,
    pub plan_path: Option<String>,
    pub remaining_path: Option<String>,
    pub used_path: Option<String>,
    pub total_path: Option<String>,
    pub quota_name: Option<String>,
    pub quota_remaining_percent_path: Option<String>,
    pub quota_used_percent_path: Option<String>,
    pub quota_used_path: Option<String>,
    pub quota_limit_path: Option<String>,
    pub quota_unit: Option<String>,
    pub quota_resets_at_path: Option<String>,
    pub input_tokens_path: Option<String>,
    pub output_tokens_path: Option<String>,
    pub cached_input_tokens_path: Option<String>,
    pub requests_path: Option<String>,
    pub cache_ttl_secs: u64,
}

impl Default for CustomEndpointSpec {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            url: String::new(),
            method: "GET".to_string(),
            body: None,
            headers: BTreeMap::new(),
            credential_file: ".config".to_string(),
            credential_key: "BEARER_TOKEN".to_string(),
            currency: "USD".to_string(),
            period: None,
            plan_path: None,
            remaining_path: None,
            used_path: None,
            total_path: None,
            quota_name: None,
            quota_remaining_percent_path: None,
            quota_used_percent_path: None,
            quota_used_path: None,
            quota_limit_path: None,
            quota_unit: None,
            quota_resets_at_path: None,
            input_tokens_path: None,
            output_tokens_path: None,
            cached_input_tokens_path: None,
            requests_path: None,
            cache_ttl_secs: 120,
        }
    }
}

impl CustomEndpointSpec {
    /// Parses a plain-text `key = value` endpoint configuration string.
    pub fn from_plain_text(input: &str) -> Result<Self, String> {
        let mut spec = Self::default();
        for (line_no, raw_line) in input.lines().enumerate() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
                continue;
            }
            let Some((raw_key, raw_val)) = trimmed.split_once('=') else {
                return Err(format!(
                    "line {}: expected `key = value`, found `{trimmed}`",
                    line_no + 1
                ));
            };
            let key = raw_key.trim();
            let val = unquote(raw_val.trim());
            if val.is_empty() {
                continue;
            }

            if let Some(hdr_name) = key
                .strip_prefix("header.")
                .or_else(|| key.strip_prefix("HEADER."))
            {
                let clean_hdr = hdr_name.trim();
                if !clean_hdr.is_empty() {
                    spec.headers.insert(clean_hdr.to_string(), val);
                }
                continue;
            }

            match key.to_ascii_lowercase().as_str() {
                "id" => spec.id = val,
                "label" | "name" => spec.label = val,
                "url" | "endpoint" => spec.url = val,
                "method" | "http_method" => spec.method = val.to_ascii_uppercase(),
                "body" | "request_body" => spec.body = Some(val),
                "credential_file" | "bearer_config" | "config" => spec.credential_file = val,
                "credential_key" | "bearer_key" | "token_key" => spec.credential_key = val,
                "currency" => spec.currency = val,
                "period" => spec.period = Some(val),
                "plan_path" => spec.plan_path = Some(val),
                "remaining_path" | "balance_path" => spec.remaining_path = Some(val),
                "used_path" | "spend_path" => spec.used_path = Some(val),
                "total_path" | "limit_path" => spec.total_path = Some(val),
                "quota_name" => spec.quota_name = Some(val),
                "quota_remaining_percent_path" | "remaining_percent_path" => {
                    spec.quota_remaining_percent_path = Some(val);
                }
                "quota_used_percent_path" | "used_percent_path" => {
                    spec.quota_used_percent_path = Some(val);
                }
                "quota_used_path" => spec.quota_used_path = Some(val),
                "quota_limit_path" => spec.quota_limit_path = Some(val),
                "quota_unit" => spec.quota_unit = Some(val),
                "quota_resets_at_path" | "resets_at_path" => spec.quota_resets_at_path = Some(val),
                "input_tokens_path" => spec.input_tokens_path = Some(val),
                "output_tokens_path" => spec.output_tokens_path = Some(val),
                "cached_input_tokens_path" => spec.cached_input_tokens_path = Some(val),
                "requests_path" => spec.requests_path = Some(val),
                "cache_ttl_secs" | "cache_ttl" => {
                    spec.cache_ttl_secs = val.parse::<u64>().map_err(|_| {
                        format!(
                            "line {}: `cache_ttl_secs` must be a positive integer",
                            line_no + 1
                        )
                    })?;
                }
                _ => {}
            }
        }
        Ok(spec)
    }

    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let content = std::fs::read_to_string(path).map_err(|e| {
            format!(
                "failed reading custom endpoint config {}: {e}",
                path.display()
            )
        })?;
        let mut spec = Self::from_plain_text(&content)?;
        if spec.id.trim().is_empty() {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                spec.id = stem.to_string();
            }
        }
        Ok(spec)
    }

    pub fn validate(&self) -> Result<(), String> {
        let id = self.id.trim();
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err("endpoint `id` must be non-empty and use only [A-Za-z0-9_-]".to_string());
        }
        let url = self.url.trim();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err("endpoint `url` must start with `https://` or `http://`".to_string());
        }
        let method = self.method.trim().to_ascii_uppercase();
        if method != "GET" && method != "POST" {
            return Err("endpoint `method` must be `GET` or `POST`".to_string());
        }
        Ok(())
    }

    /// Serializes the endpoint specification to a clean, human-editable plain-text config file.
    pub fn to_plain_text(&self) -> String {
        let mut out = String::new();
        out.push_str("# Plain-text Custom Endpoint Configuration\n");
        out.push_str("# Bearer token is read from `credential_file` under `credential_key`.\n\n");
        out.push_str(&format!("id = {}\n", self.id.trim()));
        if !self.label.trim().is_empty() {
            out.push_str(&format!("label = {}\n", self.label.trim()));
        }
        out.push_str(&format!("url = {}\n", self.url.trim()));
        out.push_str(&format!(
            "method = {}\n",
            self.method.trim().to_ascii_uppercase()
        ));
        if let Some(body) = self.body.as_deref().filter(|s| !s.trim().is_empty()) {
            out.push_str(&format!("body = {}\n", body.trim()));
        }
        out.push_str(&format!(
            "credential_file = {}\n",
            self.credential_file.trim()
        ));
        out.push_str(&format!(
            "credential_key = {}\n",
            self.credential_key.trim()
        ));
        out.push_str(&format!("currency = {}\n", self.currency.trim()));
        out.push_str(&format!("cache_ttl_secs = {}\n", self.cache_ttl_secs));

        for (hk, hv) in &self.headers {
            out.push_str(&format!("header.{hk} = {hv}\n"));
        }

        let opt_fields: &[(&str, &Option<String>)] = &[
            ("period", &self.period),
            ("plan_path", &self.plan_path),
            ("remaining_path", &self.remaining_path),
            ("used_path", &self.used_path),
            ("total_path", &self.total_path),
            ("quota_name", &self.quota_name),
            (
                "quota_remaining_percent_path",
                &self.quota_remaining_percent_path,
            ),
            ("quota_used_percent_path", &self.quota_used_percent_path),
            ("quota_used_path", &self.quota_used_path),
            ("quota_limit_path", &self.quota_limit_path),
            ("quota_unit", &self.quota_unit),
            ("quota_resets_at_path", &self.quota_resets_at_path),
            ("input_tokens_path", &self.input_tokens_path),
            ("output_tokens_path", &self.output_tokens_path),
            ("cached_input_tokens_path", &self.cached_input_tokens_path),
            ("requests_path", &self.requests_path),
        ];

        let mut wrote_mapping_header = false;
        for (name, val) in opt_fields {
            if let Some(v) = val.as_deref().filter(|s| !s.trim().is_empty()) {
                if !wrote_mapping_header {
                    out.push_str("\n# JSON response field mappings (dot-paths)\n");
                    wrote_mapping_header = true;
                }
                out.push_str(&format!("{name} = {}\n", v.trim()));
            }
        }
        out
    }

    pub fn save_to_file(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("failed creating directory {}: {e}", parent.display()))?;
            }
        }
        std::fs::write(path, self.to_plain_text())
            .map_err(|e| format!("failed writing {}: {e}", path.display()))
    }

    pub fn to_account_config(&self, config_file_rel: Option<&str>) -> AccountConfig {
        let mut auth = BTreeMap::new();
        if let Some(cf) = config_file_rel.filter(|s| !s.trim().is_empty()) {
            auth.insert(
                "config_file".to_string(),
                toml::Value::String(cf.to_string()),
            );
        } else {
            auth.insert("url".to_string(), toml::Value::String(self.url.clone()));
            auth.insert(
                "method".to_string(),
                toml::Value::String(self.method.clone()),
            );
            if let Some(b) = &self.body {
                auth.insert("body".to_string(), toml::Value::String(b.clone()));
            }
            if !self.currency.trim().is_empty() {
                auth.insert(
                    "currency".to_string(),
                    toml::Value::String(self.currency.clone()),
                );
            }
            if let Some(rp) = &self.remaining_path {
                auth.insert(
                    "remaining_path".to_string(),
                    toml::Value::String(rp.clone()),
                );
            }
            if let Some(up) = &self.used_path {
                auth.insert("used_path".to_string(), toml::Value::String(up.clone()));
            }
            if let Some(tp) = &self.total_path {
                auth.insert("total_path".to_string(), toml::Value::String(tp.clone()));
            }
            if let Some(qp) = &self.quota_remaining_percent_path {
                auth.insert(
                    "quota_remaining_percent_path".to_string(),
                    toml::Value::String(qp.clone()),
                );
            }
        }
        auth.insert(
            "credential_file".to_string(),
            toml::Value::String(self.credential_file.clone()),
        );
        auth.insert(
            "credential_key".to_string(),
            toml::Value::String(self.credential_key.clone()),
        );

        AccountConfig {
            id: self.id.trim().to_string(),
            provider: ProviderKind::Custom,
            label: if self.label.trim().is_empty() {
                self.id.trim().to_string()
            } else {
                self.label.trim().to_string()
            },
            enabled: true,
            cache_ttl_secs: self.cache_ttl_secs,
            auth,
            base_dir: None,
        }
    }
}

pub fn unquote(s: &str) -> String {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

/// Resolves a file path relative to candidate base directories, expanding `~/`.
pub fn resolve_candidate_path(raw: &str, base_dirs: &[&Path]) -> PathBuf {
    let expanded = AccountConfig::expand_tilde(raw);
    if expanded.is_absolute() || expanded.exists() {
        return expanded;
    }
    for base in base_dirs {
        let candidate = base.join(&expanded);
        if candidate.exists() {
            return candidate;
        }
    }
    if raw == ".config" {
        if let Ok(home) = std::env::var("HOME") {
            let user_cfg = PathBuf::from(home)
                .join(".config")
                .join("llm-usage-server")
                .join(".config");
            if user_cfg.exists() {
                return user_cfg;
            }
        }
    }
    if let Some(first_base) = base_dirs.first() {
        first_base.join(expanded)
    } else {
        expanded
    }
}

/// Reads a Bearer token from a plain-text `.config` file.
///
/// Supports:
/// - `KEY = value` / `KEY=value` / `export KEY="value"` lines with `#` comments
/// - `env:VAR_NAME` indirection inside `.config` values
/// - Single-line raw token files (when `credential_key` is `"BEARER_TOKEN"` or empty)
pub fn read_bearer_from_dot_config(
    dot_config_path: &Path,
    credential_key: &str,
) -> Result<String, String> {
    let content = std::fs::read_to_string(dot_config_path).map_err(|e| {
        format!(
            "failed reading bearer credential file {}: {e}",
            dot_config_path.display()
        )
    })?;

    let target_key = if credential_key.trim().is_empty() {
        "BEARER_TOKEN"
    } else {
        credential_key.trim()
    };

    let mut raw_token_lines = Vec::new();
    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        let stripped = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
        if let Some((k, v)) = stripped.split_once('=') {
            if k.trim() == target_key {
                let val = unquote(v.trim());
                return resolve_token_value(&val, target_key, dot_config_path);
            }
        } else {
            raw_token_lines.push(stripped.to_string());
        }
    }

    if raw_token_lines.len() == 1
        && (target_key.eq_ignore_ascii_case("BEARER_TOKEN") || target_key == "*")
    {
        let val = unquote(&raw_token_lines[0]);
        return resolve_token_value(&val, target_key, dot_config_path);
    }

    Err(format!(
        "bearer credential key `{target_key}` not found in {}",
        dot_config_path.display()
    ))
}

fn resolve_token_value(raw: &str, key: &str, path: &Path) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "replace_with_your_bearer_token" {
        return Err(format!(
            "bearer credential `{key}` in {} is empty or still set to placeholder",
            path.display()
        ));
    }
    if let Some(var_name) = trimmed.strip_prefix("env:") {
        std::env::var(var_name).map_err(|_| {
            format!(
                "environment variable `{var_name}` (referenced by `{key}` in {}) is not set",
                path.display()
            )
        })
    } else {
        Ok(trimmed.to_string())
    }
}

/// Inserts or updates `KEY = value` inside a plain-text `.config` file with owner-only (`0600`)
/// permissions on Unix. If `token_value` is `None`, ensures `.config` exists with a placeholder
/// line if `key` is not already present.
pub fn upsert_dot_config_credential(
    dot_config_path: &Path,
    key: &str,
    token_value: Option<&str>,
) -> Result<(), String> {
    let clean_key = key.trim();
    if clean_key.is_empty() {
        return Err("credential key cannot be empty".to_string());
    }
    if let Some(parent) = dot_config_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed creating {}: {e}", parent.display()))?;
        }
    }

    let existing = if dot_config_path.exists() {
        std::fs::read_to_string(dot_config_path)
            .map_err(|e| format!("failed reading {}: {e}", dot_config_path.display()))?
    } else {
        "# Plain-text Bearer credentials (.config) — keep this file gitignored\n".to_string()
    };

    let mut found = false;
    let mut lines: Vec<String> = Vec::new();
    for line in existing.lines() {
        let trimmed = line.trim();
        let stripped = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
        if !trimmed.starts_with('#') && !trimmed.starts_with(';') {
            if let Some((k, _)) = stripped.split_once('=') {
                if k.trim() == clean_key {
                    found = true;
                    if let Some(new_val) = token_value.filter(|s| !s.trim().is_empty()) {
                        lines.push(format!("{clean_key}={}", new_val.trim()));
                    } else {
                        lines.push(line.to_string());
                    }
                    continue;
                }
            }
        }
        lines.push(line.to_string());
    }

    if !found {
        let val_to_write = token_value
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("replace_with_your_bearer_token");
        lines.push(format!("{clean_key}={}", val_to_write.trim()));
    }

    let mut output = lines.join("\n");
    output.push('\n');
    std::fs::write(dot_config_path, output)
        .map_err(|e| format!("failed writing {}: {e}", dot_config_path.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dot_config_path, std::fs::Permissions::from_mode(0o600));
    }

    Ok(())
}

/// Persists a `CustomEndpointSpec` to its plain-text endpoint config file, ensures `.config`
/// holds the Bearer credential key, and registers/updates the account in `accounts.toml`.
pub fn persist_custom_endpoint_bundle(
    accounts_config_path: &Path,
    spec: &CustomEndpointSpec,
    endpoint_file_rel: &str,
    bearer_token: Option<&str>,
) -> Result<(PathBuf, PathBuf), String> {
    spec.validate()?;
    let base_dir = accounts_config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let endpoint_path = {
        let expanded = AccountConfig::expand_tilde(endpoint_file_rel);
        if expanded.is_absolute() {
            expanded
        } else {
            base_dir.join(expanded)
        }
    };
    spec.save_to_file(&endpoint_path)?;

    let dot_config_path = {
        let expanded = AccountConfig::expand_tilde(&spec.credential_file);
        if expanded.is_absolute() {
            expanded
        } else {
            base_dir.join(expanded)
        }
    };
    upsert_dot_config_credential(&dot_config_path, &spec.credential_key, bearer_token)?;

    let mut cfg = load_config(accounts_config_path)?;
    let account = spec.to_account_config(Some(endpoint_file_rel));
    if let Some(existing) = cfg.accounts.iter_mut().find(|a| a.id == account.id) {
        *existing = account;
    } else {
        cfg.accounts.push(account);
    }
    save_config(accounts_config_path, &cfg)?;

    Ok((endpoint_path, dot_config_path))
}

fn prompt_line(label: &str, default: Option<&str>) -> Result<String, String> {
    let mut stdout = io::stdout();
    match default {
        Some(d) if !d.is_empty() => print!("  {label} [{d}]: "),
        _ => print!("  {label}: "),
    }
    stdout
        .flush()
        .map_err(|e| format!("stdout flush failed: {e}"))?;

    let mut buf = String::new();
    let bytes = io::stdin()
        .read_line(&mut buf)
        .map_err(|e| format!("stdin read failed: {e}"))?;
    if bytes == 0 && buf.is_empty() {
        return Err("interactive input aborted (EOF)".to_string());
    }
    let trimmed = buf.trim();
    if trimmed.is_empty() {
        Ok(default.unwrap_or("").to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

pub fn default_credential_key_for_id(id: &str) -> String {
    let sanitized: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches('_');
    if trimmed.is_empty() {
        "BEARER_TOKEN".to_string()
    } else {
        format!("{trimmed}_BEARER_TOKEN")
    }
}

/// Interactive CLI wizard (`llm-usage-server custom-endpoint`) to construct a plain-text
/// customized endpoint configuration and `.config` Bearer credential entry.
pub fn run_interactive_cli_builder(accounts_config_path: &Path) -> Result<(), String> {
    println!("┌──────────────────────────────────────────────────────────────────┐");
    println!("│  Interactive Custom Endpoint Constructor (Plain-Text + .config)  │");
    println!("└──────────────────────────────────────────────────────────────────┘");
    println!(
        "Target accounts config: {}\n",
        accounts_config_path.display()
    );

    let id = loop {
        let val = prompt_line("1. Endpoint ID (e.g. lab-gateway)", Some("custom-llm"))?;
        if !val.is_empty()
            && val
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            break val;
        }
        println!("     Please use only letters, digits, `-`, or `_`.");
    };

    let label = prompt_line("2. Display Label", Some(&id))?;

    let url = loop {
        let val = prompt_line(
            "3. Endpoint URL (http:// or https://)",
            Some("https://api.example.com/v1/usage"),
        )?;
        if val.starts_with("https://") || val.starts_with("http://") {
            break val;
        }
        println!("     URL must begin with `https://` or `http://`.");
    };

    let method = loop {
        let val = prompt_line("4. HTTP Method (GET or POST)", Some("GET"))?.to_ascii_uppercase();
        if val == "GET" || val == "POST" {
            break val;
        }
        println!("     Supported methods: GET, POST.");
    };

    let body = if method == "POST" {
        let b = prompt_line("   Optional JSON POST body (leave blank for empty)", None)?;
        if b.is_empty() {
            None
        } else {
            Some(b)
        }
    } else {
        None
    };

    let default_endpoint_file = format!("endpoints/{id}.conf");
    let endpoint_file = prompt_line(
        "5. Plain-text endpoint config file",
        Some(&default_endpoint_file),
    )?;

    let credential_file = prompt_line("6. Bearer credential file (.config)", Some(".config"))?;
    let suggested_key = default_credential_key_for_id(&id);
    let credential_key = prompt_line(
        "7. Bearer credential key inside .config",
        Some(&suggested_key),
    )?;
    let bearer_token = prompt_line(
        "8. Bearer token value (leave blank to edit .config manually)",
        None,
    )?;

    let currency = prompt_line("9. Currency / Unit label", Some("USD"))?;
    let remaining_path = prompt_line(
        "10. JSON dot-path for remaining balance (blank = auto-detect)",
        None,
    )?;
    let used_path = prompt_line(
        "11. JSON dot-path for used spend (blank = auto-detect)",
        None,
    )?;
    let quota_pct_path = prompt_line(
        "12. JSON dot-path for remaining quota % (blank = auto-detect)",
        None,
    )?;
    let ttl_raw = prompt_line("13. Cache TTL in seconds", Some("120"))?;
    let cache_ttl_secs = ttl_raw.parse::<u64>().unwrap_or(120);

    let spec = CustomEndpointSpec {
        id,
        label,
        url,
        method,
        body,
        headers: BTreeMap::new(),
        credential_file,
        credential_key,
        currency,
        remaining_path: (!remaining_path.is_empty()).then_some(remaining_path),
        used_path: (!used_path.is_empty()).then_some(used_path),
        quota_remaining_percent_path: (!quota_pct_path.is_empty()).then_some(quota_pct_path),
        cache_ttl_secs,
        ..CustomEndpointSpec::default()
    };

    let token_opt = (!bearer_token.trim().is_empty()).then_some(bearer_token.as_str());
    let (saved_endpoint, saved_dot_config) =
        persist_custom_endpoint_bundle(accounts_config_path, &spec, &endpoint_file, token_opt)?;

    println!(
        "\nSaved plain-text endpoint config -> {}",
        saved_endpoint.display()
    );
    println!(
        "Configured Bearer key `{}` in -> {}",
        spec.credential_key,
        saved_dot_config.display()
    );
    println!(
        "Registered account `{}` (provider = \"custom\") in -> {}",
        spec.id,
        accounts_config_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_plain_text_endpoint_spec() {
        let txt = r#"
            # Example custom LLM gateway
            id = lab-litellm
            label = CUHK LiteLLM Proxy
            url = https://litellm.example.org/user/info
            method = get
            credential_file = .config
            credential_key = LITELLM_BEARER_TOKEN
            header.X-Team = research
            currency = USD
            remaining_path = info.remaining_budget
            used_path = info.spend
            total_path = info.max_budget
            quota_remaining_percent_path = quota.remaining_pct
            cache_ttl_secs = 90
        "#;

        let parsed = CustomEndpointSpec::from_plain_text(txt).expect("valid plain text");
        parsed.validate().expect("passes validation");
        assert_eq!(parsed.id, "lab-litellm");
        assert_eq!(parsed.method, "GET");
        assert_eq!(parsed.credential_file, ".config");
        assert_eq!(parsed.credential_key, "LITELLM_BEARER_TOKEN");
        assert_eq!(
            parsed.headers.get("X-Team").map(String::as_str),
            Some("research")
        );
        assert_eq!(
            parsed.remaining_path.as_deref(),
            Some("info.remaining_budget")
        );

        let serialized = parsed.to_plain_text();
        let reparsed =
            CustomEndpointSpec::from_plain_text(&serialized).expect("re-parses serialized text");
        assert_eq!(reparsed.id, parsed.id);
        assert_eq!(reparsed.url, parsed.url);
        assert_eq!(reparsed.credential_key, parsed.credential_key);
        assert_eq!(reparsed.remaining_path, parsed.remaining_path);
        assert_eq!(reparsed.cache_ttl_secs, 90);
    }

    #[test]
    fn reads_and_updates_bearer_token_in_dot_config() {
        let tmp_dir =
            std::env::temp_dir().join(format!("llm_usage_dot_cfg_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let cfg_path = tmp_dir.join(".config");

        upsert_dot_config_credential(&cfg_path, "GATEWAY_A_TOKEN", Some("sk-secret-alpha-123"))
            .unwrap();
        upsert_dot_config_credential(&cfg_path, "GATEWAY_B_TOKEN", Some("sk-secret-beta-456"))
            .unwrap();

        assert_eq!(
            read_bearer_from_dot_config(&cfg_path, "GATEWAY_A_TOKEN").unwrap(),
            "sk-secret-alpha-123"
        );
        assert_eq!(
            read_bearer_from_dot_config(&cfg_path, "GATEWAY_B_TOKEN").unwrap(),
            "sk-secret-beta-456"
        );

        // Update existing key without clobbering sibling keys
        upsert_dot_config_credential(&cfg_path, "GATEWAY_A_TOKEN", Some("sk-rotated-789")).unwrap();
        assert_eq!(
            read_bearer_from_dot_config(&cfg_path, "GATEWAY_A_TOKEN").unwrap(),
            "sk-rotated-789"
        );
        assert_eq!(
            read_bearer_from_dot_config(&cfg_path, "GATEWAY_B_TOKEN").unwrap(),
            "sk-secret-beta-456"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
