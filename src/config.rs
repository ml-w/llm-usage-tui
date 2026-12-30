use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::custom_config::{
    read_bearer_from_dot_config, resolve_candidate_path, CustomEndpointSpec,
};
use crate::models::{AccountSummary, ProviderKind};

fn default_true() -> bool {
    true
}

fn default_cache_ttl() -> u64 {
    120
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConfigFile {
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountConfig {
    pub id: String,
    pub provider: ProviderKind,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_cache_ttl")]
    pub cache_ttl_secs: u64,
    /// Provider-specific authentication & options map.
    /// String values prefixed with `env:` resolve from the named environment variable;
    /// values prefixed with `.config:` (or `.config`) resolve from the plain-text `.config` file.
    #[serde(default)]
    pub auth: BTreeMap<String, toml::Value>,
    #[serde(skip)]
    pub base_dir: Option<PathBuf>,
}

impl AccountConfig {
    pub fn effective_label(&self) -> String {
        if !self.label.trim().is_empty() {
            return self.label.clone();
        }
        let default_lbl = self.provider.default_account_label();
        let slug = self.provider.default_id_slug();
        if self.id.eq_ignore_ascii_case(slug)
            || self.id.eq_ignore_ascii_case(self.provider.as_str())
        {
            default_lbl.to_string()
        } else {
            format!("{default_lbl} ({})", self.id)
        }
    }

    pub fn summary(&self) -> AccountSummary {
        AccountSummary {
            id: self.id.clone(),
            provider: self.provider,
            label: self.effective_label(),
            enabled: self.enabled,
            cache_ttl_secs: self.cache_ttl_secs,
            auth_keys: self.auth.keys().cloned().collect(),
        }
    }

    /// Reads an auth string field verbatim without resolving `env:` or `.config:` indirection.
    pub fn auth_raw_str(&self, key: &str) -> Result<Option<String>, String> {
        let Some(val) = self.auth.get(key) else {
            return Ok(None);
        };
        let raw = val
            .as_str()
            .ok_or_else(|| format!("auth.{key} must be a string"))?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            Ok(None)
        } else {
            Ok(Some(trimmed.to_string()))
        }
    }

    /// Reads an auth string field and resolves `env:VAR_NAME` or `.config:KEY_NAME` references.
    pub fn auth_str(&self, key: &str) -> Result<Option<String>, String> {
        let Some(val) = self.auth.get(key) else {
            return Ok(None);
        };
        let raw = val
            .as_str()
            .ok_or_else(|| format!("auth.{key} must be a string"))?;
        if let Some(var_name) = raw.strip_prefix("env:") {
            let resolved = std::env::var(var_name).map_err(|_| {
                format!("environment variable `{var_name}` (for auth.{key}) is not set")
            })?;
            Ok(Some(resolved))
        } else if let Some(cfg_key) = raw
            .strip_prefix(".config:")
            .or_else(|| raw.strip_prefix("config:"))
        {
            let dot_cfg = self.resolve_dot_config_file();
            let resolved = read_bearer_from_dot_config(&dot_cfg, cfg_key.trim())?;
            Ok(Some(resolved))
        } else if raw.trim() == ".config" {
            let dot_cfg = self.resolve_dot_config_file();
            let cfg_key = self
                .auth_raw_str("credential_key")?
                .unwrap_or_else(|| "BEARER_TOKEN".to_string());
            let resolved = read_bearer_from_dot_config(&dot_cfg, &cfg_key)?;
            Ok(Some(resolved))
        } else {
            Ok(Some(raw.to_string()))
        }
    }

    fn resolve_dot_config_file(&self) -> PathBuf {
        let file_name = self
            .auth
            .get("credential_file")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(".config");
        let mut bases: Vec<&Path> = Vec::new();
        if let Some(b) = self.base_dir.as_deref() {
            bases.push(b);
        }
        bases.push(Path::new("."));
        resolve_candidate_path(file_name, &bases)
    }

    pub fn require_auth_str(&self, key: &str) -> Result<String, String> {
        self.auth_str(key)?
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("missing required auth.{key}"))
    }

    pub fn auth_u64(&self, key: &str, default: u64) -> u64 {
        self.auth
            .get(key)
            .and_then(|v| v.as_integer())
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(default)
    }

    pub fn expand_tilde(path: &str) -> PathBuf {
        if let Some(rest) = path.strip_prefix("~/") {
            if let Ok(home) = std::env::var("HOME") {
                return PathBuf::from(home).join(rest);
            }
        }
        PathBuf::from(path)
    }
}

/// Request payload for `POST /api/accounts` (accepts JSON object for `auth`).
#[derive(Debug, Deserialize)]
pub struct UpsertAccountRequest {
    pub id: String,
    pub provider: ProviderKind,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_cache_ttl")]
    pub cache_ttl_secs: u64,
    #[serde(default)]
    pub auth: BTreeMap<String, serde_json::Value>,
}

impl UpsertAccountRequest {
    pub fn into_account_config(self) -> Result<AccountConfig, String> {
        let id = self.id.trim().to_string();
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err("account `id` must be non-empty and use only [A-Za-z0-9_-]".to_string());
        }
        let mut auth = BTreeMap::new();
        for (k, v) in self.auth {
            let toml_val = json_to_toml_value(v)
                .ok_or_else(|| format!("unsupported auth value type for key `{k}`"))?;
            auth.insert(k, toml_val);
        }
        Ok(AccountConfig {
            id,
            provider: self.provider,
            label: self.label,
            enabled: self.enabled,
            cache_ttl_secs: self.cache_ttl_secs,
            auth,
            base_dir: None,
        })
    }
}

fn json_to_toml_value(v: serde_json::Value) -> Option<toml::Value> {
    match v {
        serde_json::Value::String(s) => Some(toml::Value::String(s)),
        serde_json::Value::Bool(b) => Some(toml::Value::Boolean(b)),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(toml::Value::Integer(i))
            } else {
                n.as_f64().map(toml::Value::Float)
            }
        }
        serde_json::Value::Array(arr) => {
            let converted: Option<Vec<toml::Value>> =
                arr.into_iter().map(json_to_toml_value).collect();
            converted.map(toml::Value::Array)
        }
        serde_json::Value::Object(map) => {
            let mut tbl = toml::map::Map::new();
            for (k, val) in map {
                tbl.insert(k, json_to_toml_value(val)?);
            }
            Some(toml::Value::Table(tbl))
        }
        serde_json::Value::Null => None,
    }
}

pub fn load_config(path: &Path) -> Result<ConfigFile, String> {
    let base_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();

    let mut cfg = if !path.exists() {
        ConfigFile::default()
    } else {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        toml::from_str(&text).map_err(|e| format!("failed to parse {}: {e}", path.display()))?
    };

    for acc in &mut cfg.accounts {
        acc.base_dir = Some(base_dir.clone());
    }

    // Auto-discover standalone plain-text `endpoints/*.conf` files (ignoring `*.example.conf`)
    // that are not already declared in `accounts.toml`.
    let endpoints_dir = base_dir.join("endpoints");
    if let Ok(entries) = std::fs::read_dir(&endpoints_dir) {
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|de| de.path()))
            .filter(|p| {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
                name.ends_with(".conf")
                    && !name.ends_with(".example.conf")
                    && !name.starts_with('.')
            })
            .collect();
        paths.sort();

        for ep_path in paths {
            if let Ok(spec) = CustomEndpointSpec::load_from_file(&ep_path) {
                if spec.validate().is_ok() && !cfg.accounts.iter().any(|a| a.id == spec.id.trim()) {
                    let rel = format!(
                        "endpoints/{}",
                        ep_path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or_default()
                    );
                    let mut acc = spec.to_account_config(Some(&rel));
                    acc.base_dir = Some(base_dir.clone());
                    cfg.accounts.push(acc);
                }
            }
        }
    }

    Ok(cfg)
}

/// Atomically persists the config file (write temp file + rename).
pub fn save_config(path: &Path, cfg: &ConfigFile) -> Result<(), String> {
    let serialized =
        toml::to_string_pretty(cfg).map_err(|e| format!("failed to serialize config: {e}"))?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
        }
    }
    let tmp_path = path.with_extension("toml.tmp");
    std::fs::write(&tmp_path, serialized)
        .map_err(|e| format!("failed to write {}: {e}", tmp_path.display()))?;
    std::fs::rename(&tmp_path, path)
        .map_err(|e| format!("failed to atomically replace {}: {e}", path.display()))
}
