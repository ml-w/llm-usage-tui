use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::config::{load_config, save_config, AccountConfig};
use crate::models::ProviderKind;

/// Plain-text specification for a user-customized LLM usage/quota HTTP endpoint.
///
/// Stored as a simple line-oriented `key = value` plain-text file (e.g. `endpoints/<id>.conf`),
/// while Bearer credentials are stored separately in `.config`.
/// Also lets the user decide the exact JSON content returned via `response_fields`,
/// `json.<out_key> = <dot.path>`, `response_template`, `response_root`, or `response_json`.
#[derive(Debug, Clone, Default)]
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
    /// Comma-separated projection (`out_key:dot.path, dot.path2`) deciding which JSON fields are returned.
    pub response_fields: Option<String>,
    /// Per-field `json.<out_key> = <dot.path>` projections from the plain-text config.
    pub json_projections: BTreeMap<String, String>,
    /// Custom JSON template (`{"credits": "${wallet.left}", "service": "{id}"}`) deciding returned JSON shape.
    pub response_template: Option<String>,
    /// Dot-path subtree to return as JSON content (`data.usage`).
    pub response_root: Option<String>,
    /// Optional literal JSON payload decided by user (overrides/mocks upstream body when set).
    pub response_json: Option<String>,
    pub cache_ttl_secs: u64,
}

impl CustomEndpointSpec {
    pub fn new_defaults() -> Self {
        Self {
            method: "GET".to_string(),
            credential_file: ".config".to_string(),
            credential_key: "BEARER_TOKEN".to_string(),
            currency: "USD".to_string(),
            cache_ttl_secs: 120,
            ..Self::default()
        }
    }

    /// Parses a plain-text `key = value` endpoint configuration string.
    pub fn from_plain_text(input: &str) -> Result<Self, String> {
        let mut spec = Self::new_defaults();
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

            if let Some(out_key) = key
                .strip_prefix("json.")
                .or_else(|| key.strip_prefix("JSON."))
            {
                let clean_out = out_key.trim();
                if !clean_out.is_empty() {
                    spec.json_projections.insert(clean_out.to_string(), val);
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
                "response_fields" | "return_fields" | "json_fields" => {
                    spec.response_fields = Some(val);
                }
                "response_template" | "return_template" | "json_template" => {
                    spec.response_template = Some(val);
                }
                "response_root" | "return_root" | "json_root" => {
                    spec.response_root = Some(val);
                }
                "response_json" | "static_json" | "return_json" => {
                    spec.response_json = Some(val);
                }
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
        let has_static_json = self
            .response_json
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let url = self.url.trim();
        if !has_static_json && !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err("endpoint `url` must start with `https://` or `http://`".to_string());
        }
        let method = if self.method.trim().is_empty() {
            "GET".to_string()
        } else {
            self.method.trim().to_ascii_uppercase()
        };
        if method != "GET" && method != "POST" {
            return Err("endpoint `method` must be `GET` or `POST`".to_string());
        }
        if let Some(tpl) = self
            .response_template
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            serde_json::from_str::<serde_json::Value>(tpl).map_err(|e| {
                format!("`response_template` must be valid JSON (use \"${{dot.path}}\" placeholders): {e}")
            })?;
        }
        if let Some(raw_json) = self
            .response_json
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            serde_json::from_str::<serde_json::Value>(raw_json)
                .map_err(|e| format!("`response_json` must be valid JSON: {e}"))?;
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
        if !self.url.trim().is_empty() {
            out.push_str(&format!("url = {}\n", self.url.trim()));
        }
        let method = if self.method.trim().is_empty() {
            "GET".to_string()
        } else {
            self.method.trim().to_ascii_uppercase()
        };
        out.push_str(&format!("method = {method}\n"));
        if let Some(body) = self.body.as_deref().filter(|s| !s.trim().is_empty()) {
            out.push_str(&format!("body = {}\n", body.trim()));
        }
        out.push_str(&format!(
            "credential_file = {}\n",
            if self.credential_file.trim().is_empty() {
                ".config"
            } else {
                self.credential_file.trim()
            }
        ));
        out.push_str(&format!(
            "credential_key = {}\n",
            if self.credential_key.trim().is_empty() {
                "BEARER_TOKEN"
            } else {
                self.credential_key.trim()
            }
        ));
        out.push_str(&format!(
            "currency = {}\n",
            if self.currency.trim().is_empty() {
                "USD"
            } else {
                self.currency.trim()
            }
        ));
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

        let has_return_shaping = self.response_fields.is_some()
            || !self.json_projections.is_empty()
            || self.response_template.is_some()
            || self.response_root.is_some()
            || self.response_json.is_some();
        if has_return_shaping {
            out.push_str(
                "\n# Custom JSON content returned (`GET /api/custom/{id}` & snapshot `details`)\n",
            );
            if let Some(rf) = self
                .response_fields
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                out.push_str(&format!("response_fields = {}\n", rf.trim()));
            }
            for (jk, jv) in &self.json_projections {
                out.push_str(&format!("json.{jk} = {}\n", jv.trim()));
            }
            if let Some(rt) = self
                .response_template
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                out.push_str(&format!("response_template = {}\n", rt.trim()));
            }
            if let Some(rr) = self
                .response_root
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                out.push_str(&format!("response_root = {}\n", rr.trim()));
            }
            if let Some(rj) = self
                .response_json
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                out.push_str(&format!("response_json = {}\n", rj.trim()));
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
            if let Some(rf) = &self.response_fields {
                auth.insert(
                    "response_fields".to_string(),
                    toml::Value::String(rf.clone()),
                );
            }
            if let Some(rt) = &self.response_template {
                auth.insert(
                    "response_template".to_string(),
                    toml::Value::String(rt.clone()),
                );
            }
            if let Some(rr) = &self.response_root {
                auth.insert("response_root".to_string(), toml::Value::String(rr.clone()));
            }
            if let Some(rj) = &self.response_json {
                auth.insert("response_json".to_string(), toml::Value::String(rj.clone()));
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

pub fn run_interactive_cli_builder(accounts_config_path: &Path) -> Result<(), String> {
    println!("┌──────────────────────────────────────────────────────────────────┐");
    println!("│  Interactive Custom Endpoint Constructor (Plain-Text + .config)  │");
    println!("└──────────────────────────────────────────────────────────────────┘");
    println!(
        "Target accounts config: {}\n",
        accounts_config_path.display()
    );

    let url = loop {
        let val = prompt_line(
            "1. Endpoint URL (http:// or https://)",
            Some("https://api.together.xyz/v1/usage"),
        )?;
        if val.starts_with("https://") || val.starts_with("http://") {
            break val;
        }
        println!("     URL must begin with `https://` or `http://`.");
    };

    let (auto_id, auto_label) = crate::models::derive_slug_and_label_from_url(&url)
        .unwrap_or_else(|| ("custom-endpoint".to_string(), "Custom Endpoint".to_string()));

    let id = loop {
        let val = prompt_line("2. Endpoint ID (auto-suggested from URL)", Some(&auto_id))?;
        if !val.is_empty()
            && val
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            break val;
        }
        println!("     Please use only letters, digits, `-`, or `_`.");
    };

    let label = prompt_line("3. Provider Display Label", Some(&auto_label))?;

    let method = loop {
        let val = prompt_line("4. HTTP Method (GET or POST)", Some("GET"))?.to_ascii_uppercase();
        if val == "GET" || val == "POST" {
            break val;
        }
        println!("     Supported methods: GET, POST.");
    };

    let body = if method == "POST" {
        let b = prompt_line("   Optional JSON POST body (leave blank for empty)", None)?;
        (!b.is_empty()).then_some(b)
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
    let return_spec = prompt_line(
        "13. Returned JSON content (`key:dot.path, ...` OR `{\"k\":\"${dot.path}\"}`, blank = full sanitized JSON)",
        None,
    )?;
    let ttl_raw = prompt_line("14. Cache TTL in seconds", Some("120"))?;
    let cache_ttl_secs = ttl_raw.parse::<u64>().unwrap_or(120);

    let (response_fields, response_template) = parse_return_json_input(&return_spec);

    let spec = CustomEndpointSpec {
        id,
        label,
        url,
        method,
        body,
        credential_file,
        credential_key,
        currency,
        remaining_path: (!remaining_path.is_empty()).then_some(remaining_path),
        used_path: (!used_path.is_empty()).then_some(used_path),
        quota_remaining_percent_path: (!quota_pct_path.is_empty()).then_some(quota_pct_path),
        response_fields,
        response_template,
        cache_ttl_secs,
        ..CustomEndpointSpec::new_defaults()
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

/// Splits a single interactive user input into either `response_template` (if it starts with `{` or `[`)
/// or `response_fields` (`key:dot.path, path2`).
pub fn parse_return_json_input(raw: &str) -> (Option<String>, Option<String>) {
    let t = raw.trim();
    if t.is_empty() {
        (None, None)
    } else if t.starts_with('{') || t.starts_with('[') {
        (None, Some(t.to_string()))
    } else {
        (Some(t.to_string()), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_plain_text_endpoint_spec_with_custom_json_projection() {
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
            response_fields = budget_left:info.remaining_budget, tier:info.plan
            json.team = meta.team_name
            cache_ttl_secs = 90
        "#;

        let parsed = CustomEndpointSpec::from_plain_text(txt).expect("valid plain text");
        parsed.validate().expect("passes validation");
        assert_eq!(parsed.id, "lab-litellm");
        assert_eq!(parsed.method, "GET");
        assert_eq!(
            parsed.response_fields.as_deref(),
            Some("budget_left:info.remaining_budget, tier:info.plan")
        );
        assert_eq!(
            parsed.json_projections.get("team").map(String::as_str),
            Some("meta.team_name")
        );

        let serialized = parsed.to_plain_text();
        let reparsed =
            CustomEndpointSpec::from_plain_text(&serialized).expect("re-parses serialized text");
        assert_eq!(reparsed.response_fields, parsed.response_fields);
        assert_eq!(reparsed.json_projections, parsed.json_projections);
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
