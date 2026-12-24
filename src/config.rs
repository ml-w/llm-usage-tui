use crate::models::{AccountSummary, ProviderKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
    /// String values prefixed with `env:` resolve from the named environment variable.
    #[serde(default)]
    pub auth: BTreeMap<String, toml::Value>,
}

impl AccountConfig {
    pub fn effective_label(&self) -> String {
        if self.label.trim().is_empty() {
            self.id.clone()
        } else {
            self.label.clone()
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

    /// Reads an auth string field and resolves `env:VAR_NAME` references.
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
        } else {
            Ok(Some(raw.to_string()))
        }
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
    if !path.exists() {
        return Ok(ConfigFile::default());
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    toml::from_str(&text).map_err(|e| format!("failed to parse {}: {e}", path.display()))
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
