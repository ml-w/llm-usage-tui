use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Clear, Paragraph, Row, Table, TableState, Wrap,
};
use ratatui::{Frame, Terminal};
use reqwest::Client;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::config::{load_config, save_config, AccountConfig, UpsertAccountRequest};
use crate::custom_config::{
    default_credential_key_for_id, parse_return_json_input, persist_custom_endpoint_bundle,
    CustomEndpointSpec,
};
use crate::dashboard::{
    append_daemon_graph_widget, draw_omp_dashboard, draw_prefs_modal, format_number_pref,
    format_reset_pref, PoeOverrideUpdate, PrefsControl, PrefsModalState, PREFS_TABS,
};
use crate::history::{
    append_snapshots_to_history, daemon_state_file_for, history_file_for, load_history_samples,
    read_active_daemon, DaemonHeartbeat, HistoryApiResponse, UsageSample,
};
use crate::models::{
    derive_slug_and_label_from_url, format_duration_secs, suggest_unique_id_and_label,
    ProviderKind, QueryStatus, UsageSnapshot,
};
use crate::providers::custom::{
    build_effective_spec, flatten_json_paths, probe_custom_endpoint, shape_returned_json,
};
use crate::providers::{fetch_account_usage, now_rfc3339, now_unix_secs};
use crate::ui_config::tui_theme::{
    render_meter_spans, resolve_viewport_layout, ResolvedTheme, ViewportLayout,
};
use crate::ui_config::{cycle_meter_style_name, load_ui_settings, save_ui_settings, UiSettings};

const ALL_PROVIDERS: &[ProviderKind] = &[
    ProviderKind::Antigravity,
    ProviderKind::Gemini,
    ProviderKind::Openai,
    ProviderKind::Codex,
    ProviderKind::Anthropic,
    ProviderKind::ClaudeOauth,
    ProviderKind::Openrouter,
    ProviderKind::Deepseek,
    ProviderKind::Xai,
    ProviderKind::Moonshot,
    ProviderKind::Siliconflow,
    ProviderKind::GithubCopilot,
    ProviderKind::Poe,
    ProviderKind::Custom,
];

const HTTP_METHODS: &[&str] = &["GET", "POST"];
const STUDIO_TABS: &[&str] = &[
    "1. Connection & Auth",
    "2. Metric Paths",
    "3. Return JSON Picker",
];
const RETURN_MODES: &[(&str, &str)] = &[
    ("picked_fields", "Selected Fields (Interactive Checklist)"),
    ("subtree_root", "Subtree Root (`response_root` dot-path)"),
    ("template", "Typed JSON Template (`response_template`)"),
    ("full_json", "Full Sanitized Upstream JSON"),
];

#[derive(Clone)]
pub enum TuiSource {
    Local {
        config_path: PathBuf,
    },
    Remote {
        base_url: String,
        api_key: Option<String>,
        local_settings_anchor: PathBuf,
    },
}

impl TuiSource {
    fn display_label(&self) -> String {
        match self {
            Self::Local { config_path } => format!("LOCAL ({})", config_path.display()),
            Self::Remote { base_url, .. } => format!("REMOTE ({base_url})"),
        }
    }

    fn settings_anchor(&self) -> &Path {
        match self {
            Self::Local { config_path } => config_path.as_path(),
            Self::Remote {
                local_settings_anchor,
                ..
            } => local_settings_anchor.as_path(),
        }
    }

    fn base_dir(&self) -> Option<PathBuf> {
        self.settings_anchor()
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
    }
}

struct LoadedPayload {
    snapshots: Vec<UsageSnapshot>,
    queried_at: String,
    samples: Vec<UsageSample>,
    daemon: Option<DaemonHeartbeat>,
    daemon_active: bool,
}

enum BgMessage {
    SnapshotsLoaded(Result<LoadedPayload, String>),
    AccountMutated(Result<String, String>),
    CustomProbed(Result<(Value, u128), String>),
}

#[derive(Default)]
struct AddAccountForm {
    active_field: usize,
    id: String,
    id_touched: bool,
    provider_idx: usize,
    label: String,
    label_touched: bool,
    auth_key: String,
    auth_value: String,
    cache_ttl: String,
    existing_ids: Vec<String>,
    is_editing: bool,
    error: Option<String>,
}

impl AddAccountForm {
    fn new_prepopulated(
        existing_ids: Vec<String>,
        preferred_provider: Option<ProviderKind>,
    ) -> Self {
        let provider_idx = preferred_provider
            .and_then(|p| ALL_PROVIDERS.iter().position(|x| *x == p))
            .unwrap_or(0);
        let mut form = Self {
            active_field: 1,
            id: String::new(),
            id_touched: false,
            provider_idx,
            label: String::new(),
            label_touched: false,
            auth_key: String::new(),
            auth_value: String::new(),
            cache_ttl: "120".to_string(),
            existing_ids,
            is_editing: false,
            error: None,
        };
        form.apply_provider_defaults();
        form
    }

    fn from_existing_account(acc: &AccountConfig, existing_ids: Vec<String>) -> Self {
        let provider_idx = ALL_PROVIDERS
            .iter()
            .position(|x| *x == acc.provider)
            .unwrap_or(0);
        let (auth_key, auth_value) = acc
            .auth
            .iter()
            .next()
            .map(|(k, v)| {
                let s = v
                    .as_str()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| v.to_string());
                (k.clone(), s)
            })
            .unwrap_or_else(|| ("api_key".to_string(), String::new()));

        Self {
            active_field: 2,
            id: acc.id.clone(),
            id_touched: true,
            provider_idx,
            label: acc.effective_label(),
            label_touched: true,
            auth_key,
            auth_value,
            cache_ttl: acc.cache_ttl_secs.to_string(),
            existing_ids,
            is_editing: true,
            error: None,
        }
    }

    fn provider(&self) -> ProviderKind {
        ALL_PROVIDERS[self.provider_idx]
    }

    fn apply_provider_defaults(&mut self) {
        let (key, val) = match self.provider() {
            ProviderKind::Antigravity => ("mode", "cli"),
            ProviderKind::Gemini => ("token", "env:GEMINI_OAUTH_TOKEN"),
            ProviderKind::Openai => ("api_key", "env:OPENAI_ADMIN_KEY"),
            ProviderKind::Codex => ("token", "env:CODEX_ACCESS_TOKEN"),
            ProviderKind::Anthropic => ("api_key", "env:ANTHROPIC_ADMIN_KEY"),
            ProviderKind::ClaudeOauth => ("token", "env:CLAUDE_OAUTH_TOKEN"),
            ProviderKind::Openrouter => ("api_key", "env:OPENROUTER_API_KEY"),
            ProviderKind::Deepseek => ("api_key", "env:DEEPSEEK_API_KEY"),
            ProviderKind::Xai => ("management_key", "env:XAI_MANAGEMENT_KEY"),
            ProviderKind::Moonshot => ("api_key", "env:MOONSHOT_API_KEY"),
            ProviderKind::Siliconflow => ("api_key", "env:SILICONFLOW_API_KEY"),
            ProviderKind::GithubCopilot => ("mode", "omp"),
            ProviderKind::Poe => ("api_key", ".config:POE_API_KEY"),
            ProviderKind::Custom => ("config_file", "endpoints/custom-endpoint.conf"),
        };
        self.auth_key = key.to_string();
        self.auth_value = val.to_string();

        let (sug_id, sug_lbl) = suggest_unique_id_and_label(self.provider(), &self.existing_ids);
        if !self.id_touched {
            self.id = sug_id;
        }
        if !self.label_touched {
            self.label = sug_lbl;
        }
    }

    fn active_buf_mut(&mut self) -> Option<&mut String> {
        match self.active_field {
            0 => {
                self.id_touched = true;
                Some(&mut self.id)
            }
            2 => {
                self.label_touched = true;
                Some(&mut self.label)
            }
            3 => Some(&mut self.auth_key),
            4 => Some(&mut self.auth_value),
            5 => Some(&mut self.cache_ttl),
            _ => None,
        }
    }

    fn build_request(&self) -> Result<UpsertAccountRequest, String> {
        let id = self.id.trim().to_string();
        if id.is_empty() {
            return Err("Account ID is required".to_string());
        }
        let ttl: u64 = self
            .cache_ttl
            .trim()
            .parse()
            .map_err(|_| "Cache TTL must be a positive integer".to_string())?;
        let mut auth = BTreeMap::new();
        let k = self.auth_key.trim();
        let v = self.auth_value.trim();
        if !k.is_empty() && !v.is_empty() {
            auth.insert(k.to_string(), Value::String(v.to_string()));
        }
        let label = if self.label.trim().is_empty() {
            self.provider().default_account_label().to_string()
        } else {
            self.label.trim().to_string()
        };
        Ok(UpsertAccountRequest {
            id,
            provider: self.provider(),
            label,
            enabled: true,
            cache_ttl_secs: ttl,
            auth,
        })
    }
}

#[derive(Clone)]
struct JsonFieldChoice {
    enabled: bool,
    alias: String,
    path: String,
    sample: String,
}

enum PickerInlineEdit {
    None,
    RenameAlias { idx: usize, buf: String },
    AddCustomField { buf: String },
}

/// 3-Tab Interactive Custom Endpoint Studio (`1. Connection & Auth`, `2. Metric Paths`,
/// `3. Return JSON Picker`) with automatic URL-based ID/Label pre-population, live HTTP probe
/// (`Ctrl+T`), and fine-grained TUI selection of returned JSON fields.
struct CustomEndpointForm {
    studio_tab: usize,
    active_field: usize,
    id: String,
    id_touched: bool,
    label: String,
    label_touched: bool,
    url: String,
    method_idx: usize,
    custom_header: String,
    endpoint_file: String,
    endpoint_file_touched: bool,
    credential_file: String,
    credential_key: String,
    credential_key_touched: bool,
    bearer_token: String,
    cache_ttl: String,
    plan_path: String,
    remaining_path: String,
    used_path: String,
    total_path: String,
    currency: String,
    quota_name: String,
    quota_pct_path: String,
    quota_reset_path: String,
    input_tokens_path: String,
    output_tokens_path: String,
    requests_path: String,
    return_mode_idx: usize,
    field_choices: Vec<JsonFieldChoice>,
    picker_cursor: usize,
    picker_edit: PickerInlineEdit,
    response_root: String,
    response_template: String,
    probed_json: Option<Value>,
    probe_status: Option<String>,
    probing: bool,
    existing_ids: Vec<String>,
    error: Option<String>,
}

#[derive(Clone)]
struct CustomEndpointSubmission {
    spec: CustomEndpointSpec,
    endpoint_file: String,
    bearer_token: Option<String>,
}

impl CustomEndpointForm {
    fn new_prepopulated(existing_ids: Vec<String>) -> Self {
        let (sug_id, sug_lbl) = suggest_unique_id_and_label(ProviderKind::Custom, &existing_ids);
        let cred_key = default_credential_key_for_id(&sug_id);
        let ep_file = format!("endpoints/{sug_id}.conf");
        let default_scheme = concat!("https", "://");
        Self {
            studio_tab: 0,
            active_field: 1,
            id: sug_id,
            id_touched: false,
            label: sug_lbl,
            label_touched: false,
            url: default_scheme.to_string(),
            method_idx: 0,
            custom_header: String::new(),
            endpoint_file: ep_file,
            endpoint_file_touched: false,
            credential_file: ".config".to_string(),
            credential_key: cred_key,
            credential_key_touched: false,
            bearer_token: String::new(),
            cache_ttl: "120".to_string(),
            plan_path: String::new(),
            remaining_path: String::new(),
            used_path: String::new(),
            total_path: String::new(),
            currency: "USD".to_string(),
            quota_name: String::new(),
            quota_pct_path: String::new(),
            quota_reset_path: String::new(),
            input_tokens_path: String::new(),
            output_tokens_path: String::new(),
            requests_path: String::new(),
            return_mode_idx: 0,
            field_choices: default_seed_field_choices(),
            picker_cursor: 0,
            picker_edit: PickerInlineEdit::None,
            response_root: "data".to_string(),
            response_template:
                r#"{"endpoint":"{id}","plan":"${data.plan}","remaining":"${data.remaining_credits}"}"#
                    .to_string(),
            probed_json: None,
            probe_status: None,
            probing: false,
            existing_ids,
            error: None,
        }
    }

    fn from_existing_custom(
        acc: &AccountConfig,
        latest_details: Option<&Value>,
        existing_ids: Vec<String>,
    ) -> Self {
        let spec = build_effective_spec(acc)
            .map(|(s, _)| s)
            .unwrap_or_else(|_| CustomEndpointSpec {
                id: acc.id.clone(),
                label: acc.effective_label(),
                ..CustomEndpointSpec::new_defaults()
            });
        let ep_file = acc
            .auth_raw_str("config_file")
            .ok()
            .flatten()
            .unwrap_or_else(|| format!("endpoints/{}.conf", acc.id));
        let method_idx = if spec.method.eq_ignore_ascii_case("POST") {
            1
        } else {
            0
        };
        let custom_header = spec
            .headers
            .iter()
            .next()
            .map(|(k, v)| format!("{k}: {v}"))
            .unwrap_or_default();

        let mut return_mode_idx = 3;
        let mut field_choices = Vec::new();

        if spec
            .response_template
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return_mode_idx = 2;
        } else if spec
            .response_fields
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || !spec.json_projections.is_empty()
        {
            return_mode_idx = 0;
            if let Some(rf) = spec.response_fields.as_deref() {
                for item in rf.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let (alias, path) = if let Some((a, p)) = item.split_once(':') {
                        (a.trim().to_string(), p.trim().to_string())
                    } else {
                        let leaf = item.rsplit('.').next().unwrap_or(item).to_string();
                        (leaf, item.to_string())
                    };
                    field_choices.push(JsonFieldChoice {
                        enabled: true,
                        alias,
                        path,
                        sample: "(configured)".to_string(),
                    });
                }
            }
            for (alias, path) in &spec.json_projections {
                field_choices.push(JsonFieldChoice {
                    enabled: true,
                    alias: alias.clone(),
                    path: path.clone(),
                    sample: "(configured)".to_string(),
                });
            }
        } else if spec
            .response_root
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return_mode_idx = 1;
        }

        if let Some(det) = latest_details {
            for (path, sample) in flatten_json_paths(det) {
                if let Some(existing) = field_choices
                    .iter_mut()
                    .find(|c| c.path == path || c.alias == path)
                {
                    existing.sample = sample;
                } else {
                    let alias = path.rsplit('.').next().unwrap_or(&path).to_string();
                    field_choices.push(JsonFieldChoice {
                        enabled: return_mode_idx != 0,
                        alias,
                        path,
                        sample,
                    });
                }
            }
        }
        if field_choices.is_empty() {
            field_choices = default_seed_field_choices();
        }

        let probe_status = latest_details.map(|_| {
            "Loaded fields from latest snapshot (press Ctrl+T to live-probe upstream)".to_string()
        });

        Self {
            studio_tab: 0,
            active_field: 0,
            id: acc.id.clone(),
            id_touched: true,
            label: if !spec.label.trim().is_empty() {
                spec.label.clone()
            } else {
                acc.effective_label()
            },
            label_touched: true,
            url: spec.url.clone(),
            method_idx,
            custom_header,
            endpoint_file: ep_file,
            endpoint_file_touched: true,
            credential_file: spec.credential_file.clone(),
            credential_key: spec.credential_key.clone(),
            credential_key_touched: true,
            bearer_token: String::new(),
            cache_ttl: spec.cache_ttl_secs.to_string(),
            plan_path: spec.plan_path.unwrap_or_default(),
            remaining_path: spec.remaining_path.unwrap_or_default(),
            used_path: spec.used_path.unwrap_or_default(),
            total_path: spec.total_path.unwrap_or_default(),
            currency: spec.currency,
            quota_name: spec.quota_name.unwrap_or_default(),
            quota_pct_path: spec.quota_remaining_percent_path.unwrap_or_default(),
            quota_reset_path: spec.quota_resets_at_path.unwrap_or_default(),
            input_tokens_path: spec.input_tokens_path.unwrap_or_default(),
            output_tokens_path: spec.output_tokens_path.unwrap_or_default(),
            requests_path: spec.requests_path.unwrap_or_default(),
            return_mode_idx,
            field_choices,
            picker_cursor: 0,
            picker_edit: PickerInlineEdit::None,
            response_root: spec.response_root.unwrap_or_else(|| "data".to_string()),
            response_template: spec.response_template.unwrap_or_else(|| {
                r#"{"endpoint":"{id}","plan":"${data.plan}","remaining":"${data.remaining_credits}"}"#
                    .to_string()
            }),
            probed_json: latest_details.cloned(),
            probe_status,
            probing: false,
            existing_ids,
            error: None,
        }
    }

    fn tab_field_count(&self) -> usize {
        match self.studio_tab {
            0 => 12,
            1 => 12,
            _ => 3,
        }
    }

    fn method(&self) -> &'static str {
        HTTP_METHODS[self.method_idx]
    }

    fn return_mode(&self) -> &'static str {
        RETURN_MODES[self.return_mode_idx].0
    }

    fn sync_from_url(&mut self) {
        if let Some((base_slug, base_label)) = derive_slug_and_label_from_url(&self.url) {
            if !self.id_touched {
                let unique = if !self
                    .existing_ids
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(&base_slug))
                {
                    base_slug
                } else {
                    format!("{base_slug}-2")
                };
                self.id = unique;
                self.sync_derived_defaults();
            }
            if !self.label_touched {
                self.label = base_label;
            }
        }
    }

    fn sync_derived_defaults(&mut self) {
        let trimmed = self.id.trim();
        if !self.endpoint_file_touched {
            if trimmed.is_empty() {
                self.endpoint_file = "endpoints/custom-endpoint.conf".to_string();
            } else {
                self.endpoint_file = format!("endpoints/{trimmed}.conf");
            }
        }
        if !self.credential_key_touched {
            self.credential_key = default_credential_key_for_id(trimmed);
        }
    }

    fn ingest_probed_json(&mut self, val: Value, elapsed_ms: u128) {
        let flat = flatten_json_paths(&val);
        let count = flat.len();
        let prev_enabled: BTreeMap<String, String> = self
            .field_choices
            .iter()
            .filter(|c| c.enabled)
            .map(|c| (c.path.clone(), c.alias.clone()))
            .collect();

        let mut next_choices = Vec::new();
        for (idx, (path, sample)) in flat.into_iter().enumerate() {
            let default_alias = path.rsplit('.').next().unwrap_or(&path).to_string();
            let (enabled, alias) = if let Some(al) = prev_enabled.get(&path) {
                (true, al.clone())
            } else {
                (idx < 5, default_alias)
            };
            next_choices.push(JsonFieldChoice {
                enabled,
                alias,
                path,
                sample,
            });
        }
        if !next_choices.is_empty() {
            self.field_choices = next_choices;
            self.picker_cursor = 0;
            self.return_mode_idx = 0;
        }
        self.probed_json = Some(val);
        self.probing = false;
        self.error = None;
        self.probe_status = Some(format!(
            "200 OK in {elapsed_ms}ms — discovered {count} JSON paths (toggle with [Space] in Tab 3)"
        ));
    }

    fn active_buf_mut(&mut self) -> Option<&mut String> {
        match (self.studio_tab, self.active_field) {
            (0, 1) => Some(&mut self.url),
            (0, 2) => {
                self.id_touched = true;
                Some(&mut self.id)
            }
            (0, 3) => {
                self.label_touched = true;
                Some(&mut self.label)
            }
            (0, 5) => Some(&mut self.custom_header),
            (0, 6) => {
                self.endpoint_file_touched = true;
                Some(&mut self.endpoint_file)
            }
            (0, 7) => Some(&mut self.credential_file),
            (0, 8) => {
                self.credential_key_touched = true;
                Some(&mut self.credential_key)
            }
            (0, 9) => Some(&mut self.bearer_token),
            (0, 10) => Some(&mut self.cache_ttl),
            (1, 1) => Some(&mut self.plan_path),
            (1, 2) => Some(&mut self.remaining_path),
            (1, 3) => Some(&mut self.used_path),
            (1, 4) => Some(&mut self.total_path),
            (1, 5) => Some(&mut self.currency),
            (1, 6) => Some(&mut self.quota_name),
            (1, 7) => Some(&mut self.quota_pct_path),
            (1, 8) => Some(&mut self.quota_reset_path),
            (1, 9) => Some(&mut self.input_tokens_path),
            (1, 10) => Some(&mut self.output_tokens_path),
            (1, 11) => Some(&mut self.requests_path),
            (2, 2) if self.return_mode() == "subtree_root" => Some(&mut self.response_root),
            (2, 2) if self.return_mode() == "template" => Some(&mut self.response_template),
            _ => None,
        }
    }

    fn build_spec_draft(&self) -> Result<CustomEndpointSpec, String> {
        let id = self.id.trim().to_string();
        if id.is_empty() {
            return Err("Endpoint ID is required".to_string());
        }
        let ttl: u64 = self
            .cache_ttl
            .trim()
            .parse()
            .map_err(|_| "Cache TTL must be a positive integer".to_string())?;
        let credential_file = if self.credential_file.trim().is_empty() {
            ".config".to_string()
        } else {
            self.credential_file.trim().to_string()
        };
        let credential_key = if self.credential_key.trim().is_empty() {
            default_credential_key_for_id(&id)
        } else {
            self.credential_key.trim().to_string()
        };

        let mut headers = BTreeMap::new();
        if let Some((hk, hv)) = self.custom_header.split_once(':') {
            if !hk.trim().is_empty() && !hv.trim().is_empty() {
                headers.insert(hk.trim().to_string(), hv.trim().to_string());
            }
        }

        let mut response_fields = None;
        let mut response_root = None;
        let mut response_template = None;

        match self.return_mode() {
            "picked_fields" => {
                let picked: Vec<String> = self
                    .field_choices
                    .iter()
                    .filter(|c| c.enabled && !c.path.trim().is_empty())
                    .map(|c| {
                        let leaf = c.path.rsplit('.').next().unwrap_or(&c.path);
                        if c.alias.trim().is_empty() || c.alias.trim() == leaf {
                            c.path.trim().to_string()
                        } else {
                            format!("{}:{}", c.alias.trim(), c.path.trim())
                        }
                    })
                    .collect();
                if !picked.is_empty() {
                    response_fields = Some(picked.join(", "));
                }
            }
            "subtree_root" => {
                if !self.response_root.trim().is_empty() {
                    response_root = Some(self.response_root.trim().to_string());
                }
            }
            "template" => {
                let (rf, rt) = parse_return_json_input(&self.response_template);
                response_fields = rf;
                response_template = rt;
            }
            _ => {}
        }

        let non_empty = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_string());

        Ok(CustomEndpointSpec {
            id,
            label: if self.label.trim().is_empty() {
                ProviderKind::Custom.default_account_label().to_string()
            } else {
                self.label.trim().to_string()
            },
            url: self.url.trim().to_string(),
            method: self.method().to_string(),
            headers,
            credential_file,
            credential_key,
            currency: if self.currency.trim().is_empty() {
                "USD".to_string()
            } else {
                self.currency.trim().to_string()
            },
            plan_path: non_empty(&self.plan_path),
            remaining_path: non_empty(&self.remaining_path),
            used_path: non_empty(&self.used_path),
            total_path: non_empty(&self.total_path),
            quota_name: non_empty(&self.quota_name),
            quota_remaining_percent_path: non_empty(&self.quota_pct_path),
            quota_resets_at_path: non_empty(&self.quota_reset_path),
            input_tokens_path: non_empty(&self.input_tokens_path),
            output_tokens_path: non_empty(&self.output_tokens_path),
            requests_path: non_empty(&self.requests_path),
            response_fields,
            response_root,
            response_template,
            cache_ttl_secs: ttl,
            ..CustomEndpointSpec::new_defaults()
        })
    }

    fn build_submission(&self) -> Result<CustomEndpointSubmission, String> {
        let spec = self.build_spec_draft()?;
        spec.validate()?;
        let endpoint_file = if self.endpoint_file.trim().is_empty() {
            format!("endpoints/{}.conf", spec.id)
        } else {
            self.endpoint_file.trim().to_string()
        };
        let bearer_token =
            (!self.bearer_token.trim().is_empty()).then(|| self.bearer_token.trim().to_string());

        Ok(CustomEndpointSubmission {
            spec,
            endpoint_file,
            bearer_token,
        })
    }

    fn live_return_preview(&self) -> String {
        let Ok(spec) = self.build_spec_draft() else {
            return "{}".to_string();
        };
        let sample_source = self.probed_json.clone().unwrap_or_else(|| {
            json!({
                "status": "ok",
                "trace_id": "tr_99182",
                "data": {
                    "plan": "Enterprise",
                    "remaining_credits": 384.5,
                    "used_credits": 115.5,
                    "quota": {
                        "remaining_percent": 76.9,
                        "resets_at": "2027-01-01T00:00:00Z"
                    },
                    "tokens": { "requests": 1420 }
                }
            })
        });
        let shaped = shape_returned_json(&spec, &sample_source);
        serde_json::to_string_pretty(&shaped).unwrap_or_else(|_| shaped.to_string())
    }
}

fn default_seed_field_choices() -> Vec<JsonFieldChoice> {
    vec![
        JsonFieldChoice {
            enabled: true,
            alias: "plan".to_string(),
            path: "data.plan".to_string(),
            sample: "\"Enterprise\"".to_string(),
        },
        JsonFieldChoice {
            enabled: true,
            alias: "remaining_usd".to_string(),
            path: "data.remaining_credits".to_string(),
            sample: "384.5".to_string(),
        },
        JsonFieldChoice {
            enabled: true,
            alias: "reset_utc".to_string(),
            path: "data.quota.resets_at".to_string(),
            sample: "\"2027-01-01T00:00:00Z\"".to_string(),
        },
        JsonFieldChoice {
            enabled: true,
            alias: "requests".to_string(),
            path: "data.tokens.requests".to_string(),
            sample: "1420".to_string(),
        },
        JsonFieldChoice {
            enabled: false,
            alias: "used_credits".to_string(),
            path: "data.used_credits".to_string(),
            sample: "115.5".to_string(),
        },
        JsonFieldChoice {
            enabled: false,
            alias: "trace_id".to_string(),
            path: "trace_id".to_string(),
            sample: "\"tr_99182\"".to_string(),
        },
    ]
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Dashboard { detail_tab: bool },
    Classic,
}

enum Modal {
    None,
    AddAccount(AddAccountForm),
    BuildCustom(Box<CustomEndpointForm>),
    Prefs(PrefsModalState),
    ConfirmDelete { account_id: String },
}

struct App {
    source: TuiSource,
    http: Client,
    ui_settings: UiSettings,
    view_mode: ViewMode,
    dashboard_scroll: usize,
    snapshots: Vec<UsageSnapshot>,
    samples: Vec<UsageSample>,
    daemon: Option<DaemonHeartbeat>,
    daemon_active: bool,
    table_state: TableState,
    filter_provider: Option<usize>,
    loading: bool,
    last_updated: String,
    last_fetched_instant: Option<Instant>,
    status_notice: String,
    modal: Modal,
    last_refresh_at: Instant,
    tx: mpsc::UnboundedSender<BgMessage>,
}

impl App {
    fn new(
        source: TuiSource,
        http: Client,
        tx: mpsc::UnboundedSender<BgMessage>,
        open_prefs_on_start: bool,
    ) -> Self {
        let ui_settings = load_ui_settings(source.settings_anchor());
        let view_mode = if ui_settings.default_view == "classic" {
            ViewMode::Classic
        } else {
            ViewMode::Dashboard { detail_tab: false }
        };
        let initial_modal = if open_prefs_on_start {
            let local_cfg = match &source {
                TuiSource::Local { config_path } => load_config(config_path).ok(),
                _ => None,
            };
            Modal::Prefs(PrefsModalState::new(local_cfg.as_ref()))
        } else {
            Modal::None
        };

        let mut table_state = TableState::default();
        table_state.select(Some(0));
        Self {
            source,
            http,
            ui_settings,
            view_mode,
            dashboard_scroll: 0,
            snapshots: Vec::new(),
            samples: Vec::new(),
            daemon: None,
            daemon_active: false,
            table_state,
            filter_provider: None,
            loading: true,
            last_updated: "—".to_string(),
            last_fetched_instant: None,
            status_notice: "Fetching usage across accounts...".to_string(),
            modal: initial_modal,
            last_refresh_at: Instant::now(),
            tx,
        }
    }

    fn theme(&self) -> ResolvedTheme {
        ResolvedTheme::from_settings(&self.ui_settings)
    }

    fn existing_account_ids(&self) -> Vec<String> {
        if let TuiSource::Local { config_path } = &self.source {
            if let Ok(cfg) = load_config(config_path) {
                return cfg.accounts.into_iter().map(|a| a.id).collect();
            }
        }
        self.snapshots
            .iter()
            .map(|s| s.account_id.clone())
            .collect()
    }

    fn checked_ago_label(&self) -> String {
        match self.last_fetched_instant {
            Some(inst) => format!(
                "checked {} ago",
                format_duration_secs(inst.elapsed().as_secs() as i64)
            ),
            None => "waiting…".to_string(),
        }
    }

    fn visible_snapshots(&self) -> Vec<&UsageSnapshot> {
        match self.filter_provider {
            None => self.snapshots.iter().collect(),
            Some(idx) => {
                let target = ALL_PROVIDERS[idx];
                self.snapshots
                    .iter()
                    .filter(|s| s.provider == target)
                    .collect()
            }
        }
    }

    fn selected_snapshot(&self) -> Option<&UsageSnapshot> {
        let visible = self.visible_snapshots();
        let idx = self.table_state.selected()?;
        visible.get(idx).copied()
    }

    fn clamp_selection(&mut self) {
        let len = self.visible_snapshots().len();
        if len == 0 {
            self.table_state.select(None);
        } else {
            let cur = self.table_state.selected().unwrap_or(0);
            self.table_state.select(Some(cur.min(len - 1)));
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let len = self.visible_snapshots().len();
        if len == 0 {
            self.table_state.select(None);
            return;
        }
        let cur = self.table_state.selected().unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(len as isize) as usize;
        self.table_state.select(Some(next));
    }

    fn cycle_filter(&mut self) {
        self.filter_provider = match self.filter_provider {
            None => Some(0),
            Some(i) if i + 1 < ALL_PROVIDERS.len() => Some(i + 1),
            Some(_) => None,
        };
        self.clamp_selection();
    }

    fn cycle_meter_style(&mut self) {
        self.ui_settings.meter_style =
            cycle_meter_style_name(&self.ui_settings.meter_style).to_string();
        self.persist_settings();
        self.status_notice = format!("Usage meter -> `{}`", self.ui_settings.meter_style);
    }

    fn cycle_graph_window(&mut self) {
        self.ui_settings.graph_window_hours = match self.ui_settings.graph_window_hours {
            6 => 24,
            24 => 168,
            168 => 720,
            _ => 6,
        };
        self.persist_settings();
        self.status_notice = format!(
            "Graph window -> {}h{}",
            self.ui_settings.graph_window_hours,
            if self.daemon_active || !self.samples.is_empty() {
                ""
            } else {
                " (start `./scripts/run.sh daemon` to record time-paired series)"
            }
        );
    }

    fn open_prefs(&mut self) {
        let cfg_opt = match &self.source {
            TuiSource::Local { config_path } => load_config(config_path).ok(),
            _ => None,
        };
        self.modal = Modal::Prefs(PrefsModalState::new(cfg_opt.as_ref()));
    }

    fn open_edit_selected(&mut self) {
        let ids = self.existing_account_ids();
        let Some(sel) = self.selected_snapshot().cloned() else {
            self.modal = Modal::AddAccount(AddAccountForm::new_prepopulated(ids, None));
            return;
        };
        if let TuiSource::Local { config_path } = &self.source {
            if let Ok(cfg) = load_config(config_path) {
                if let Some(acc) = cfg.accounts.iter().find(|a| a.id == sel.account_id) {
                    if acc.provider == ProviderKind::Custom {
                        self.modal =
                            Modal::BuildCustom(Box::new(CustomEndpointForm::from_existing_custom(
                                acc,
                                sel.details.as_ref(),
                                ids,
                            )));
                    } else {
                        self.modal =
                            Modal::AddAccount(AddAccountForm::from_existing_account(acc, ids));
                    }
                    return;
                }
            }
        }
        self.modal = Modal::AddAccount(AddAccountForm::new_prepopulated(ids, Some(sel.provider)));
    }

    fn trigger_custom_probe(&mut self) {
        let Modal::BuildCustom(form) = &mut self.modal else {
            return;
        };
        let spec = match form.build_spec_draft() {
            Ok(s) => s,
            Err(e) => {
                form.error = Some(e);
                return;
            }
        };
        let https_prefix = concat!("https", "://");
        let http_prefix = concat!("http", "://");
        if !spec.url.starts_with(https_prefix) && !spec.url.starts_with(http_prefix) {
            form.error = Some("Enter a full Endpoint URL to probe".to_string());
            return;
        }
        form.probing = true;
        form.error = None;
        form.probe_status = Some(format!("Probing {} {}...", spec.method, spec.url));
        let inline_tok =
            (!form.bearer_token.trim().is_empty()).then(|| form.bearer_token.trim().to_string());
        let http = self.http.clone();
        let base_dir = self.source.base_dir();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let res =
                probe_custom_endpoint(&http, &spec, inline_tok.as_deref(), base_dir.as_deref())
                    .await;
            let _ = tx.send(BgMessage::CustomProbed(res));
        });
    }

    fn persist_settings(&mut self) {
        if let Err(e) = save_ui_settings(self.source.settings_anchor(), &self.ui_settings) {
            self.status_notice = format!("Settings save error: {e}");
        }
    }

    fn apply_poe_override(&mut self, upd: PoeOverrideUpdate) {
        if let TuiSource::Local { config_path } = &self.source {
            if let Ok(mut cfg) = load_config(config_path) {
                if let Some(poe_acc) = cfg
                    .accounts
                    .iter_mut()
                    .find(|a| a.provider == ProviderKind::Poe)
                {
                    match upd.plan_total_points {
                        Some(pts) => {
                            poe_acc
                                .auth
                                .insert("plan_total_points".to_string(), toml::Value::String(pts));
                        }
                        None => {
                            poe_acc.auth.remove("plan_total_points");
                        }
                    }
                    match upd.reset_day {
                        Some(day) => {
                            if let Ok(n) = day.parse::<i64>() {
                                poe_acc
                                    .auth
                                    .insert("reset_day".to_string(), toml::Value::Integer(n));
                            }
                        }
                        None => {
                            poe_acc.auth.remove("reset_day");
                        }
                    }
                    let _ = save_config(config_path, &cfg);
                    self.trigger_refresh(true);
                }
            }
        }
    }

    fn trigger_refresh(&mut self, force_refresh: bool) {
        self.loading = true;
        self.last_refresh_at = Instant::now();
        self.status_notice = if force_refresh {
            "Force-refreshing all accounts...".to_string()
        } else {
            "Refreshing usage...".to_string()
        };

        let source = self.source.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        let record_always = self.ui_settings.daemon_record == "always";
        tokio::spawn(async move {
            let res = fetch_all_snapshots(&source, &http, force_refresh, record_always).await;
            let _ = tx.send(BgMessage::SnapshotsLoaded(res));
        });
    }

    fn submit_add_account(&mut self, req: UpsertAccountRequest) {
        let source = self.source.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        self.status_notice = format!("Saving account `{}`...", req.id);
        tokio::spawn(async move {
            let res = upsert_account_via_source(&source, &http, req).await;
            let _ = tx.send(BgMessage::AccountMutated(res));
        });
    }

    fn submit_custom_endpoint(&mut self, sub: CustomEndpointSubmission) {
        let source = self.source.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        self.status_notice = format!(
            "Saving custom endpoint `{}` ({})...",
            sub.spec.id, sub.endpoint_file
        );
        tokio::spawn(async move {
            let res = create_custom_endpoint_via_source(&source, &http, sub).await;
            let _ = tx.send(BgMessage::AccountMutated(res));
        });
    }

    fn submit_delete_account(&mut self, id: String) {
        let source = self.source.clone();
        let http = self.http.clone();
        let tx = self.tx.clone();
        self.status_notice = format!("Deleting account `{id}`...");
        tokio::spawn(async move {
            let res = delete_account_via_source(&source, &http, &id).await;
            let _ = tx.send(BgMessage::AccountMutated(res));
        });
    }
}

pub async fn run_tui(
    source: TuiSource,
    http: Client,
    open_prefs_on_start: bool,
) -> Result<(), String> {
    enable_raw_mode().map_err(|e| format!("failed to enable raw mode: {e}"))?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)
        .map_err(|e| format!("failed to enter alternate screen: {e}"))?;

    let backend = CrosstermBackend::new(stdout);
    let mut terminal =
        Terminal::new(backend).map_err(|e| format!("failed to create terminal: {e}"))?;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = App::new(source, http, tx, open_prefs_on_start);
    app.trigger_refresh(false);

    let loop_res = run_event_loop(&mut terminal, &mut app, &mut rx).await;

    let _ = disable_raw_mode();
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen);
    let _ = terminal.show_cursor();
    loop_res
}

async fn run_event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    rx: &mut mpsc::UnboundedReceiver<BgMessage>,
) -> Result<(), String> {
    loop {
        while let Ok(msg) = rx.try_recv() {
            match msg {
                BgMessage::SnapshotsLoaded(Ok(payload)) => {
                    app.snapshots = payload.snapshots;
                    app.last_updated = payload.queried_at;
                    app.last_fetched_instant = Some(Instant::now());
                    app.samples = payload.samples;
                    app.daemon = payload.daemon;
                    app.daemon_active = payload.daemon_active;
                    app.loading = false;
                    app.status_notice = format!("Updated {} account(s)", app.snapshots.len());
                    app.clamp_selection();
                }
                BgMessage::SnapshotsLoaded(Err(e)) => {
                    app.loading = false;
                    app.status_notice = format!("Refresh error: {e}");
                }
                BgMessage::AccountMutated(Ok(msg)) => {
                    app.status_notice = msg;
                    app.trigger_refresh(true);
                }
                BgMessage::AccountMutated(Err(e)) => {
                    app.status_notice = format!("Account error: {e}");
                }
                BgMessage::CustomProbed(res) => {
                    if let Modal::BuildCustom(form) = &mut app.modal {
                        match res {
                            Ok((json_val, ms)) => form.ingest_probed_json(json_val, ms),
                            Err(e) => {
                                form.probing = false;
                                form.error = Some(e);
                            }
                        }
                    }
                }
            }
        }

        let refresh_interval = app.ui_settings.auto_refresh_secs.max(10);
        if !app.loading && app.last_refresh_at.elapsed() >= Duration::from_secs(refresh_interval) {
            app.trigger_refresh(false);
        }

        terminal
            .draw(|f| draw_ui(f, app))
            .map_err(|e| format!("terminal draw failed: {e}"))?;

        if event::poll(Duration::from_millis(100)).map_err(|e| format!("event poll failed: {e}"))? {
            if let Event::Key(key) = event::read().map_err(|e| format!("event read failed: {e}"))? {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                if handle_key(app, key.code, key.modifiers) {
                    return Ok(());
                }
            }
        }
    }
}

fn handle_key(app: &mut App, code: KeyCode, modifiers: KeyModifiers) -> bool {
    match &mut app.modal {
        Modal::None => match code {
            KeyCode::Char('q') => return true,
            KeyCode::Esc => {
                if let ViewMode::Dashboard { detail_tab: true } = app.view_mode {
                    app.view_mode = ViewMode::Dashboard { detail_tab: false };
                    app.dashboard_scroll = 0;
                } else {
                    return true;
                }
            }
            KeyCode::Tab => {
                if let ViewMode::Dashboard { detail_tab } = app.view_mode {
                    app.view_mode = ViewMode::Dashboard {
                        detail_tab: !detail_tab,
                    };
                    app.dashboard_scroll = 0;
                }
            }
            KeyCode::Char('v') => {
                app.view_mode = match app.view_mode {
                    ViewMode::Dashboard { .. } => ViewMode::Classic,
                    ViewMode::Classic => ViewMode::Dashboard { detail_tab: false },
                };
                app.dashboard_scroll = 0;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                app.move_selection(1);
                if matches!(app.view_mode, ViewMode::Dashboard { .. }) {
                    app.dashboard_scroll = app.dashboard_scroll.saturating_add(1);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                app.move_selection(-1);
                if matches!(app.view_mode, ViewMode::Dashboard { .. }) {
                    app.dashboard_scroll = app.dashboard_scroll.saturating_sub(1);
                }
            }
            KeyCode::PageDown => {
                app.dashboard_scroll = app.dashboard_scroll.saturating_add(8);
            }
            KeyCode::PageUp => {
                app.dashboard_scroll = app.dashboard_scroll.saturating_sub(8);
            }
            KeyCode::Char('r') => app.trigger_refresh(false),
            KeyCode::Char('R') => app.trigger_refresh(true),
            KeyCode::Char('f') => app.cycle_filter(),
            KeyCode::Char('m') => app.cycle_meter_style(),
            KeyCode::Char('g') => app.cycle_graph_window(),
            KeyCode::Char('s') | KeyCode::Char(',') => app.open_prefs(),
            KeyCode::Char('a') => {
                let ids = app.existing_account_ids();
                app.modal = Modal::AddAccount(AddAccountForm::new_prepopulated(ids, None));
            }
            KeyCode::Char('c') => {
                let ids = app.existing_account_ids();
                app.modal = Modal::BuildCustom(Box::new(CustomEndpointForm::new_prepopulated(ids)));
            }
            KeyCode::Char('e') => app.open_edit_selected(),
            KeyCode::Char('d') => {
                if let Some(sel) = app.selected_snapshot() {
                    app.modal = Modal::ConfirmDelete {
                        account_id: sel.account_id.clone(),
                    };
                }
            }
            _ => {}
        },
        Modal::Prefs(prefs) => {
            let mut close_prefs = false;
            let mut save_needed = false;
            let mut poe_upd: Option<PoeOverrideUpdate> = None;

            match &mut prefs.control {
                PrefsControl::Menu {
                    options, cursor, ..
                } => match code {
                    KeyCode::Esc => {
                        prefs.revert_menu_preview(&mut app.ui_settings);
                        prefs.control = PrefsControl::None;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        *cursor = if *cursor == 0 {
                            options.len() - 1
                        } else {
                            *cursor - 1
                        };
                        prefs.apply_menu_preview(&mut app.ui_settings);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        *cursor = (*cursor + 1) % options.len();
                        prefs.apply_menu_preview(&mut app.ui_settings);
                    }
                    KeyCode::Enter => {
                        prefs.apply_menu_preview(&mut app.ui_settings);
                        prefs.control = PrefsControl::None;
                        save_needed = true;
                    }
                    _ => {}
                },
                PrefsControl::Editor { buffer, .. } => match code {
                    KeyCode::Esc => prefs.control = PrefsControl::None,
                    KeyCode::Backspace => {
                        buffer.pop();
                    }
                    KeyCode::Char(c) => {
                        buffer.push(c);
                    }
                    KeyCode::Enter => {
                        poe_upd = prefs.commit_editor(&mut app.ui_settings);
                        save_needed = true;
                    }
                    _ => {}
                },
                PrefsControl::Search { query } => match code {
                    KeyCode::Esc => {
                        prefs.search_query.clear();
                        prefs.control = PrefsControl::None;
                        prefs.row_idx = 0;
                    }
                    KeyCode::Backspace => {
                        query.pop();
                        prefs.search_query = query.clone();
                        prefs.row_idx = 0;
                    }
                    KeyCode::Enter | KeyCode::Down => {
                        prefs.search_query = query.clone();
                        prefs.control = PrefsControl::None;
                        prefs.row_idx = 0;
                    }
                    KeyCode::Char(c) => {
                        query.push(c);
                        prefs.search_query = query.clone();
                        prefs.row_idx = 0;
                    }
                    _ => {}
                },
                PrefsControl::None => match code {
                    KeyCode::Esc | KeyCode::Char('q') => {
                        if !prefs.search_query.is_empty() {
                            prefs.search_query.clear();
                            prefs.row_idx = 0;
                        } else {
                            close_prefs = true;
                        }
                    }
                    KeyCode::Char('/') => {
                        prefs.control = PrefsControl::Search {
                            query: prefs.search_query.clone(),
                        };
                    }
                    KeyCode::Left | KeyCode::Char('[') => {
                        prefs.search_query.clear();
                        prefs.tab = if prefs.tab == 0 {
                            PREFS_TABS.len() - 1
                        } else {
                            prefs.tab - 1
                        };
                        prefs.row_idx = 0;
                    }
                    KeyCode::Right | KeyCode::Char(']') | KeyCode::Tab => {
                        prefs.search_query.clear();
                        prefs.tab = (prefs.tab + 1) % PREFS_TABS.len();
                        prefs.row_idx = 0;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        let len = prefs.items(&app.ui_settings).len();
                        if len > 0 {
                            prefs.row_idx = if prefs.row_idx == 0 {
                                len - 1
                            } else {
                                prefs.row_idx - 1
                            };
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        let len = prefs.items(&app.ui_settings).len();
                        if len > 0 {
                            prefs.row_idx = (prefs.row_idx + 1) % len;
                        }
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        poe_upd = prefs.open_control_for_selected(&mut app.ui_settings);
                        if matches!(prefs.control, PrefsControl::None) {
                            save_needed = true;
                        }
                    }
                    _ => {}
                },
            }

            if save_needed {
                app.persist_settings();
            }
            if let Some(upd) = poe_upd {
                app.apply_poe_override(upd);
            }
            if close_prefs {
                app.modal = Modal::None;
            }
        }
        Modal::ConfirmDelete { account_id } => {
            let id = account_id.clone();
            match code {
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                    app.modal = Modal::None;
                    app.submit_delete_account(id);
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    app.modal = Modal::None;
                }
                _ => {}
            }
        }
        Modal::AddAccount(form) => match code {
            KeyCode::Esc => app.modal = Modal::None,
            KeyCode::Tab | KeyCode::Down => form.active_field = (form.active_field + 1) % 6,
            KeyCode::BackTab | KeyCode::Up => {
                form.active_field = if form.active_field == 0 {
                    5
                } else {
                    form.active_field - 1
                };
            }
            KeyCode::Left if form.active_field == 1 => {
                form.provider_idx = if form.provider_idx == 0 {
                    ALL_PROVIDERS.len() - 1
                } else {
                    form.provider_idx - 1
                };
                form.apply_provider_defaults();
            }
            KeyCode::Right if form.active_field == 1 => {
                form.provider_idx = (form.provider_idx + 1) % ALL_PROVIDERS.len();
                form.apply_provider_defaults();
            }
            KeyCode::Backspace => {
                if let Some(buf) = form.active_buf_mut() {
                    buf.pop();
                }
            }
            KeyCode::Char(c) => {
                if let Some(buf) = form.active_buf_mut() {
                    buf.push(c);
                }
            }
            KeyCode::Enter => match form.build_request() {
                Ok(req) => {
                    app.modal = Modal::None;
                    app.submit_add_account(req);
                }
                Err(e) => form.error = Some(e),
            },
            _ => {}
        },
        Modal::BuildCustom(_) => {
            handle_custom_studio_key(app, code, modifiers);
        }
    }
    false
}

fn handle_custom_studio_key(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
    let mut do_probe = false;
    let mut do_submit: Option<CustomEndpointSubmission> = None;
    let mut do_close = false;

    if let Modal::BuildCustom(form) = &mut app.modal {
        match &mut form.picker_edit {
            PickerInlineEdit::RenameAlias { idx, buf } => {
                match code {
                    KeyCode::Esc => form.picker_edit = PickerInlineEdit::None,
                    KeyCode::Backspace => {
                        buf.pop();
                    }
                    KeyCode::Char(c) if !c.is_control() => {
                        buf.push(c);
                    }
                    KeyCode::Enter => {
                        let new_alias = buf.trim().to_string();
                        let target = *idx;
                        if let Some(choice) = form.field_choices.get_mut(target) {
                            if !new_alias.is_empty() {
                                choice.alias = new_alias;
                                choice.enabled = true;
                            }
                        }
                        form.picker_edit = PickerInlineEdit::None;
                    }
                    _ => {}
                }
                return;
            }
            PickerInlineEdit::AddCustomField { buf } => {
                match code {
                    KeyCode::Esc => form.picker_edit = PickerInlineEdit::None,
                    KeyCode::Backspace => {
                        buf.pop();
                    }
                    KeyCode::Char(c) if !c.is_control() => {
                        buf.push(c);
                    }
                    KeyCode::Enter => {
                        let raw = buf.trim().to_string();
                        if !raw.is_empty() {
                            let (alias, path) = if let Some((a, p)) = raw.split_once(':') {
                                (a.trim().to_string(), p.trim().to_string())
                            } else {
                                let leaf = raw.rsplit('.').next().unwrap_or(&raw).to_string();
                                (leaf, raw)
                            };
                            form.field_choices.push(JsonFieldChoice {
                                enabled: true,
                                alias,
                                path,
                                sample: "(custom)".to_string(),
                            });
                            form.picker_cursor = form.field_choices.len().saturating_sub(1);
                        }
                        form.picker_edit = PickerInlineEdit::None;
                    }
                    _ => {}
                }
                return;
            }
            PickerInlineEdit::None => {}
        }

        if modifiers.contains(KeyModifiers::CONTROL) {
            match code {
                KeyCode::Char('t') | KeyCode::Char('T') => {
                    do_probe = true;
                }
                KeyCode::Char('s') | KeyCode::Char('S') => match form.build_submission() {
                    Ok(sub) => do_submit = Some(sub),
                    Err(e) => form.error = Some(e),
                },
                KeyCode::Right => {
                    form.studio_tab = (form.studio_tab + 1) % STUDIO_TABS.len();
                    form.active_field = 0;
                    return;
                }
                KeyCode::Left => {
                    form.studio_tab = if form.studio_tab == 0 {
                        STUDIO_TABS.len() - 1
                    } else {
                        form.studio_tab - 1
                    };
                    form.active_field = 0;
                    return;
                }
                _ => {}
            }
        }

        match code {
            KeyCode::F(1) => {
                form.studio_tab = 0;
                form.active_field = 0;
                return;
            }
            KeyCode::F(2) => {
                form.studio_tab = 1;
                form.active_field = 0;
                return;
            }
            KeyCode::F(3) => {
                form.studio_tab = 2;
                form.active_field = 0;
                return;
            }
            _ => {}
        }

        if !do_probe && do_submit.is_none() {
            let in_checklist = form.studio_tab == 2
                && form.active_field == 2
                && form.return_mode() == "picked_fields";

            match code {
                KeyCode::Esc => do_close = true,
                KeyCode::Left if form.active_field == 0 => {
                    form.studio_tab = if form.studio_tab == 0 {
                        STUDIO_TABS.len() - 1
                    } else {
                        form.studio_tab - 1
                    };
                }
                KeyCode::Right if form.active_field == 0 => {
                    form.studio_tab = (form.studio_tab + 1) % STUDIO_TABS.len();
                }
                KeyCode::Left | KeyCode::Right
                    if form.studio_tab == 0 && form.active_field == 4 =>
                {
                    form.method_idx = (form.method_idx + 1) % HTTP_METHODS.len();
                }
                KeyCode::Left if form.studio_tab == 2 && form.active_field == 1 => {
                    form.return_mode_idx = if form.return_mode_idx == 0 {
                        RETURN_MODES.len() - 1
                    } else {
                        form.return_mode_idx - 1
                    };
                }
                KeyCode::Right if form.studio_tab == 2 && form.active_field == 1 => {
                    form.return_mode_idx = (form.return_mode_idx + 1) % RETURN_MODES.len();
                }
                KeyCode::Up if in_checklist && form.picker_cursor > 0 => {
                    form.picker_cursor -= 1;
                }
                KeyCode::Down
                    if in_checklist && form.picker_cursor + 1 < form.field_choices.len() =>
                {
                    form.picker_cursor += 1;
                }
                KeyCode::Char('k') if in_checklist && form.picker_cursor > 0 => {
                    form.picker_cursor -= 1;
                }
                KeyCode::Char('j')
                    if in_checklist && form.picker_cursor + 1 < form.field_choices.len() =>
                {
                    form.picker_cursor += 1;
                }
                KeyCode::Char(' ') if in_checklist => {
                    if let Some(item) = form.field_choices.get_mut(form.picker_cursor) {
                        item.enabled = !item.enabled;
                    }
                }
                KeyCode::Char('a') if in_checklist => {
                    let any_off = form.field_choices.iter().any(|c| !c.enabled);
                    for c in &mut form.field_choices {
                        c.enabled = any_off;
                    }
                }
                KeyCode::Char('r') if in_checklist => {
                    if let Some(item) = form.field_choices.get(form.picker_cursor) {
                        form.picker_edit = PickerInlineEdit::RenameAlias {
                            idx: form.picker_cursor,
                            buf: item.alias.clone(),
                        };
                    }
                }
                KeyCode::Char('n') if in_checklist => {
                    form.picker_edit = PickerInlineEdit::AddCustomField { buf: String::new() };
                }
                KeyCode::Char('1') if in_checklist => {
                    if let Some(item) = form.field_choices.get(form.picker_cursor) {
                        form.remaining_path = item.path.clone();
                        form.probe_status =
                            Some(format!("Bound `{}` -> Balance Remaining Path", item.path));
                    }
                }
                KeyCode::Char('2') if in_checklist => {
                    if let Some(item) = form.field_choices.get(form.picker_cursor) {
                        form.quota_pct_path = item.path.clone();
                        form.probe_status =
                            Some(format!("Bound `{}` -> Quota Remaining % Path", item.path));
                    }
                }
                KeyCode::Char('3') if in_checklist => {
                    if let Some(item) = form.field_choices.get(form.picker_cursor) {
                        form.quota_reset_path = item.path.clone();
                        form.probe_status = Some(format!(
                            "Bound `{}` -> Quota Reset Timestamp Path",
                            item.path
                        ));
                    }
                }
                KeyCode::Tab | KeyCode::Down => {
                    let count = form.tab_field_count();
                    form.active_field = (form.active_field + 1) % count;
                }
                KeyCode::BackTab | KeyCode::Up => {
                    let count = form.tab_field_count();
                    form.active_field = if form.active_field == 0 {
                        count - 1
                    } else {
                        form.active_field - 1
                    };
                }
                KeyCode::Backspace => {
                    let was_url = form.studio_tab == 0 && form.active_field == 1;
                    let was_id = form.studio_tab == 0 && form.active_field == 2;
                    if let Some(buf) = form.active_buf_mut() {
                        buf.pop();
                    }
                    if was_url {
                        form.sync_from_url();
                    } else if was_id {
                        form.sync_derived_defaults();
                    }
                }
                KeyCode::Char(c) => {
                    let was_url = form.studio_tab == 0 && form.active_field == 1;
                    let was_id = form.studio_tab == 0 && form.active_field == 2;
                    if let Some(buf) = form.active_buf_mut() {
                        buf.push(c);
                    }
                    if was_url {
                        form.sync_from_url();
                    } else if was_id {
                        form.sync_derived_defaults();
                    }
                }
                KeyCode::Enter => {
                    if form.studio_tab == 0 && form.active_field == 11 {
                        do_probe = true;
                    } else {
                        match form.build_submission() {
                            Ok(sub) => do_submit = Some(sub),
                            Err(e) => form.error = Some(e),
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if do_close {
        app.modal = Modal::None;
    } else if do_probe {
        app.trigger_custom_probe();
    } else if let Some(sub) = do_submit {
        app.modal = Modal::None;
        app.submit_custom_endpoint(sub);
    }
}

fn draw_ui(f: &mut Frame, app: &mut App) {
    let theme = app.theme();
    let vlayout = resolve_viewport_layout(&app.ui_settings, f.area());

    match app.view_mode {
        ViewMode::Dashboard { detail_tab } => {
            let checked_ago = app.checked_ago_label();
            let sel_idx = app.table_state.selected().unwrap_or(0);
            draw_omp_dashboard(
                f,
                f.area(),
                &app.snapshots,
                &app.samples,
                app.daemon.as_ref(),
                app.daemon_active,
                &app.ui_settings,
                &theme,
                detail_tab,
                app.dashboard_scroll,
                sel_idx,
                app.loading,
                &checked_ago,
                &app.status_notice,
            );
        }
        ViewMode::Classic => {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(8),
                    Constraint::Length(2),
                ])
                .split(vlayout.viewport);

            draw_header(f, chunks[0], app, &theme, &vlayout);

            let body = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Percentage(58),
                    Constraint::Length(vlayout.split_gap),
                    Constraint::Min(28),
                ])
                .split(chunks[1]);

            draw_accounts_table(f, body[0], app, &theme, &vlayout);
            draw_detail_panel(f, body[2], app, &theme, &vlayout);
            draw_footer(f, chunks[2], app, &theme);
        }
    }

    match &app.modal {
        Modal::None => {}
        Modal::AddAccount(form) => draw_add_modal(f, form, &theme, &vlayout),
        Modal::BuildCustom(form) => draw_custom_modal(f, form, &theme, &vlayout),
        Modal::Prefs(prefs) => draw_prefs_modal(f, prefs, &app.ui_settings, &theme),
        Modal::ConfirmDelete { account_id } => draw_delete_modal(f, account_id, &theme, &vlayout),
    }
}

fn draw_header(
    f: &mut Frame,
    area: Rect,
    app: &App,
    theme: &ResolvedTheme,
    vlayout: &ViewportLayout,
) {
    let ok_count = app
        .snapshots
        .iter()
        .filter(|s| matches!(s.status, QueryStatus::Ok))
        .count();
    let err_count = app.snapshots.len().saturating_sub(ok_count);
    let filter_txt = match app.filter_provider {
        None => "ALL".to_string(),
        Some(i) => ALL_PROVIDERS[i].as_str().to_string(),
    };
    let spinner = if app.loading { " [SYNCING]" } else { "" };

    let line = Line::from(vec![
        Span::styled(
            " LLM USAGE ",
            Style::default()
                .fg(theme.badge_fg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {}  ", app.source.display_label()),
            Style::default().fg(theme.text),
        ),
        Span::styled(
            format!("OK:{ok_count} "),
            Style::default()
                .fg(theme.success)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("ERR:{err_count} "),
            Style::default()
                .fg(if err_count > 0 {
                    theme.error
                } else {
                    theme.dim
                })
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" Meter:{} ", app.ui_settings.meter_style),
            Style::default().fg(theme.border_accent),
        ),
        Span::styled(
            format!(" Filter:{filter_txt}"),
            Style::default().fg(theme.warning),
        ),
        Span::styled(spinner, Style::default().fg(theme.border_accent)),
        Span::styled(
            format!("  Updated: {}", app.last_updated),
            Style::default().fg(theme.dim),
        ),
    ]);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .padding(vlayout.header_pad)
        .border_style(Style::default().fg(theme.border_muted));
    f.render_widget(Paragraph::new(line).block(block), area);
}

fn draw_accounts_table(
    f: &mut Frame,
    area: Rect,
    app: &mut App,
    theme: &ResolvedTheme,
    vlayout: &ViewportLayout,
) {
    let now_secs = now_unix_secs();
    let settings = app.ui_settings.clone();
    let visible = app.visible_snapshots();
    let header = Row::new([
        "Account",
        "Provider",
        "Status",
        "Usage / Balance",
        "Reset / Period",
    ])
    .style(
        Style::default()
            .fg(theme.border_accent)
            .add_modifier(Modifier::BOLD),
    )
    .bottom_margin(1);

    let rows: Vec<Row> = visible
        .iter()
        .map(|snap| {
            let (status_txt, status_color) = match snap.status {
                QueryStatus::Ok => (if snap.cached { "OK*" } else { "OK" }, theme.success),
                QueryStatus::Error => ("ERR", theme.error),
            };
            let metric = summarize_metric_line(snap, &settings, theme);
            let reset = summarize_reset(snap, &settings, now_secs);
            Row::new(vec![
                Cell::from(snap.label.clone()).style(Style::default().fg(theme.text)),
                Cell::from(snap.provider.as_str().to_string())
                    .style(Style::default().fg(theme.muted)),
                Cell::from(status_txt).style(
                    Style::default()
                        .fg(status_color)
                        .add_modifier(Modifier::BOLD),
                ),
                Cell::from(metric),
                Cell::from(reset).style(Style::default().fg(theme.dim)),
            ])
        })
        .collect();

    let widths = [
        Constraint::Percentage(22),
        Constraint::Percentage(16),
        Constraint::Length(7),
        Constraint::Percentage(37),
        Constraint::Percentage(18),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(
            Block::default()
                .title(Span::styled(
                    " Accounts & Quotas ",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .padding(vlayout.panel_pad)
                .border_style(Style::default().fg(theme.border)),
        )
        .row_highlight_style(
            Style::default()
                .bg(theme.selected_bg)
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol(theme.cursor);

    f.render_stateful_widget(table, area, &mut app.table_state);
}

fn draw_detail_panel(
    f: &mut Frame,
    area: Rect,
    app: &App,
    theme: &ResolvedTheme,
    vlayout: &ViewportLayout,
) {
    let now_secs = now_unix_secs();
    let mut lines: Vec<Line> = Vec::new();
    if let Some(snap) = app.selected_snapshot() {
        lines.push(Line::from(vec![
            Span::styled("ID: ", Style::default().fg(theme.dim)),
            Span::styled(
                snap.account_id.clone(),
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled("Provider: ", Style::default().fg(theme.dim)),
            Span::styled(
                snap.provider.display_name(),
                Style::default().fg(theme.border_accent),
            ),
        ]));
        if let Some(plan) = &snap.plan {
            lines.push(Line::from(vec![
                Span::styled("Plan: ", Style::default().fg(theme.dim)),
                Span::styled(plan.clone(), Style::default().fg(theme.accent)),
            ]));
        }
        lines.push(Line::from(vec![
            Span::styled("Method: ", Style::default().fg(theme.dim)),
            Span::styled(snap.method.clone(), Style::default().fg(theme.muted)),
        ]));
        lines.push(Line::from(vec![
            Span::styled("Fetched: ", Style::default().fg(theme.dim)),
            Span::styled(
                format!(
                    "{}{}",
                    snap.fetched_at,
                    if snap.cached { " (cached)" } else { "" }
                ),
                Style::default().fg(theme.muted),
            ),
        ]));
        lines.push(Line::raw(""));

        if let Some(err) = &snap.error {
            lines.push(Line::from(Span::styled(
                "Error:",
                Style::default()
                    .fg(theme.error)
                    .add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(Span::styled(
                err.clone(),
                Style::default().fg(theme.error),
            )));
        }

        if !snap.quotas.is_empty() {
            lines.push(Line::from(Span::styled(
                "Quota Windows:",
                Style::default()
                    .fg(theme.border_accent)
                    .add_modifier(Modifier::BOLD),
            )));
            for q in &snap.quotas {
                let rem = q.remaining_percent.unwrap_or(0.0);
                let color = if rem > 40.0 {
                    theme.success
                } else if rem > 15.0 {
                    theme.warning
                } else {
                    theme.error
                };
                let short_name: String = q.name.chars().take(18).collect();
                let mut q_spans = vec![Span::styled(
                    format!("  {short_name:<18} "),
                    Style::default().fg(theme.text),
                )];
                q_spans.extend(render_meter_spans(
                    (rem / 100.0).clamp(0.0, 1.0),
                    ((100.0 - rem) / 100.0).clamp(0.0, 1.0),
                    10,
                    &app.ui_settings.meter_style,
                    theme,
                    true,
                ));
                q_spans.push(Span::styled(
                    format!(" {:>5.1}% left", rem),
                    Style::default().fg(color),
                ));
                lines.push(Line::from(q_spans));
                if let Some(reset) = &q.resets_at {
                    lines.push(Line::from(Span::styled(
                        format!(
                            "    resets: {}",
                            format_reset_pref(reset, &app.ui_settings, now_secs)
                        ),
                        Style::default().fg(theme.dim),
                    )));
                }
            }
            lines.push(Line::raw(""));
        }

        if !snap.balances.is_empty() {
            lines.push(Line::from(Span::styled(
                "Balances / Spend:",
                Style::default()
                    .fg(theme.border_accent)
                    .add_modifier(Modifier::BOLD),
            )));
            for b in &snap.balances {
                let is_usd = b.currency.eq_ignore_ascii_case("USD");
                let compact = app.ui_settings.compact_numbers && !is_usd;
                let mut parts = Vec::new();
                if let Some(r) = b.remaining {
                    parts.push(format!(
                        "rem {} {}",
                        format_number_pref(r, compact, 2),
                        b.currency
                    ));
                }
                if let Some(u) = b.used {
                    parts.push(format!(
                        "used {} {}",
                        format_number_pref(u, compact, 2),
                        b.currency
                    ));
                }
                if let Some(t) = b.total {
                    parts.push(format!(
                        "total {} {}",
                        format_number_pref(t, compact, 2),
                        b.currency
                    ));
                }
                if let Some(p) = &b.period {
                    parts.push(format!("({p})"));
                }
                lines.push(Line::from(Span::styled(
                    format!("  {} {}", theme.dot, parts.join(" | ")),
                    Style::default().fg(theme.text),
                )));
            }
            lines.push(Line::raw(""));
        }

        if let Some(tok) = &snap.tokens {
            lines.push(Line::from(Span::styled(
                "Token Usage:",
                Style::default()
                    .fg(theme.border_accent)
                    .add_modifier(Modifier::BOLD),
            )));
            let in_fmt =
                format_number_pref(tok.input_tokens as f64, app.ui_settings.compact_numbers, 0);
            let out_fmt =
                format_number_pref(tok.output_tokens as f64, app.ui_settings.compact_numbers, 0);
            lines.push(Line::from(Span::styled(
                format!("  In: {in_fmt}   Out: {out_fmt}"),
                Style::default().fg(theme.text),
            )));
            if let Some(reqs) = tok.requests {
                lines.push(Line::from(Span::styled(
                    format!("  Requests: {reqs}"),
                    Style::default().fg(theme.muted),
                )));
            }
            lines.push(Line::raw(""));
        }

        if matches!(snap.provider, ProviderKind::Custom) {
            if let Some(details) = &snap.details {
                lines.push(Line::from(Span::styled(
                    "Returned Custom JSON ([e] to edit fields):",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )));
                if let Ok(pretty) = serde_json::to_string_pretty(details) {
                    for jline in pretty.lines().take(10) {
                        lines.push(Line::from(Span::styled(
                            format!("  {jline}"),
                            Style::default().fg(theme.muted),
                        )));
                    }
                }
                lines.push(Line::raw(""));
            }
        }

        if app.daemon_active || !app.samples.is_empty() {
            let single = vec![snap.clone()];
            append_daemon_graph_widget(
                &mut lines,
                &single,
                &app.samples,
                0,
                &app.ui_settings,
                theme,
                app.daemon_active,
                now_secs,
                area.width.saturating_sub(6) as usize,
            );
        }
    } else {
        lines.push(Line::from(Span::styled(
            "No accounts configured yet.",
            Style::default().fg(theme.warning),
        )));
        lines.push(Line::from(Span::styled(
            "Press [a] to add a provider, [c] for custom endpoint studio, or [s] for settings.",
            Style::default().fg(theme.muted),
        )));
    }

    let panel = Paragraph::new(lines)
        .block(
            Block::default()
                .title(Span::styled(
                    " Details ",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .padding(vlayout.panel_pad)
                .border_style(Style::default().fg(theme.border_muted)),
        )
        .wrap(Wrap { trim: false });
    f.render_widget(panel, area);
}

fn draw_footer(f: &mut Frame, area: Rect, app: &App, theme: &ResolvedTheme) {
    let keys = Line::from(vec![
        Span::styled(" [j/k]", Style::default().fg(theme.border_accent)),
        Span::styled(" Nav  ", Style::default().fg(theme.text)),
        Span::styled("[v]", Style::default().fg(theme.accent)),
        Span::styled(" Dashboard  ", Style::default().fg(theme.text)),
        Span::styled("[m]", Style::default().fg(theme.accent)),
        Span::styled(" Meter  ", Style::default().fg(theme.text)),
        Span::styled("[s]", Style::default().fg(theme.accent)),
        Span::styled(" Prefs  ", Style::default().fg(theme.text)),
        Span::styled("[a/e]", Style::default().fg(theme.success)),
        Span::styled(" Add/Edit  ", Style::default().fg(theme.text)),
        Span::styled("[c]", Style::default().fg(theme.border_accent)),
        Span::styled(" Endpoint Studio  ", Style::default().fg(theme.text)),
        Span::styled("[g]", Style::default().fg(theme.success)),
        Span::styled(" Graph  ", Style::default().fg(theme.text)),
        Span::styled("[d]", Style::default().fg(theme.error)),
        Span::styled(" Del  ", Style::default().fg(theme.text)),
        Span::styled("[r/R]", Style::default().fg(theme.border_accent)),
        Span::styled(" Sync  ", Style::default().fg(theme.text)),
        Span::styled("[q]", Style::default().fg(theme.error)),
        Span::styled(" Quit", Style::default().fg(theme.text)),
    ]);
    let status = Line::from(Span::styled(
        format!(" {}", app.status_notice),
        Style::default().fg(theme.dim),
    ));
    f.render_widget(Paragraph::new(vec![keys, status]), area);
}

fn draw_add_modal(
    f: &mut Frame,
    form: &AddAccountForm,
    theme: &ResolvedTheme,
    vlayout: &ViewportLayout,
) {
    let popup = centered_rect(68, 66, f.area());
    f.render_widget(Clear, popup);

    let field_row = |idx: usize, title: &str, value: String, auto_tag: bool| {
        let active = form.active_field == idx;
        let prefix = if active { theme.cursor } else { "  " };
        let style = if active {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let mut spans = vec![
            Span::styled(format!("{prefix}{title:<15}: "), style),
            Span::styled(
                value,
                if active {
                    Style::default().fg(theme.border_accent)
                } else {
                    Style::default().fg(theme.muted)
                },
            ),
        ];
        if auto_tag {
            spans.push(Span::styled(
                "  (auto-filled)",
                Style::default().fg(theme.dim),
            ));
        }
        Line::from(spans)
    };

    let mut lines = vec![
        field_row(0, "Account ID", form.id.clone(), !form.id_touched),
        field_row(
            1,
            "Provider",
            format!(
                "◀ {} ({}) ▶",
                form.provider().display_name(),
                form.provider().as_str()
            ),
            false,
        ),
        field_row(
            2,
            "Provider Label",
            form.label.clone(),
            !form.label_touched,
        ),
        field_row(3, "Auth Key", form.auth_key.clone(), false),
        field_row(4, "Auth Value", form.auth_value.clone(), false),
        field_row(5, "Cache TTL (s)", form.cache_ttl.clone(), false),
        Line::raw(""),
        Line::from(Span::styled(
            "  Switching Provider (←/→) auto-populates unique Account ID, Label, and Auth defaults.",
            Style::default().fg(theme.dim),
        )),
        Line::from(Span::styled(
            "  [Tab/↑↓] Field   [←/→] Change Provider   [Enter] Save Account   [Esc] Cancel",
            Style::default().fg(theme.border_accent),
        )),
    ];

    if let Some(err) = &form.error {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!("  Error: {err}"),
            Style::default()
                .fg(theme.error)
                .add_modifier(Modifier::BOLD),
        )));
    }

    let title = if form.is_editing {
        " Edit Provider Account "
    } else {
        " Add Provider Account (Auto-Prepopulated) "
    };

    let modal = Paragraph::new(lines)
        .block(
            Block::default()
                .title(Span::styled(
                    title,
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .padding(vlayout.modal_pad)
                .border_style(Style::default().fg(theme.success)),
        )
        .wrap(Wrap { trim: false });
    f.render_widget(modal, popup);
}

fn draw_custom_modal(
    f: &mut Frame,
    form: &CustomEndpointForm,
    theme: &ResolvedTheme,
    vlayout: &ViewportLayout,
) {
    let popup = centered_rect(84, 88, f.area());
    f.render_widget(Clear, popup);

    let mut lines: Vec<Line> = Vec::new();

    let tab_focused = form.active_field == 0;
    let mut tab_spans = vec![Span::styled(
        if tab_focused { theme.cursor } else { "  " },
        Style::default().fg(theme.accent),
    )];
    for (idx, name) in STUDIO_TABS.iter().enumerate() {
        let active = form.studio_tab == idx;
        let st = if active {
            Style::default()
                .fg(theme.badge_fg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.muted)
        };
        tab_spans.push(Span::styled(format!(" {name} "), st));
        tab_spans.push(Span::raw("  "));
    }
    tab_spans.push(Span::styled(
        "[←/→ or F1-F3]",
        Style::default().fg(theme.dim),
    ));
    lines.push(Line::from(tab_spans));
    lines.push(Line::raw(""));

    let field_row = |idx: usize, title: &str, value: String, note: Option<&str>| {
        let active = form.active_field == idx;
        let prefix = if active { theme.cursor } else { "  " };
        let style = if active {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let mut spans = vec![
            Span::styled(format!("{prefix}{title:<16}: "), style),
            Span::styled(
                value,
                if active {
                    Style::default().fg(theme.border_accent)
                } else {
                    Style::default().fg(theme.muted)
                },
            ),
        ];
        if let Some(n) = note {
            spans.push(Span::styled(
                format!("  {n}"),
                Style::default().fg(theme.dim),
            ));
        }
        Line::from(spans)
    };

    match form.studio_tab {
        0 => {
            let masked_token = if form.bearer_token.is_empty() {
                "(reads existing key from .config)".to_string()
            } else {
                "•".repeat(form.bearer_token.chars().count().min(32))
            };
            lines.push(field_row(
                1,
                "Endpoint URL",
                form.url.clone(),
                Some("(auto-populates ID & Label)"),
            ));
            lines.push(field_row(
                2,
                "Endpoint ID",
                form.id.clone(),
                (!form.id_touched).then_some("(auto)"),
            ));
            lines.push(field_row(
                3,
                "Provider Label",
                form.label.clone(),
                (!form.label_touched).then_some("(auto)"),
            ));
            lines.push(field_row(
                4,
                "HTTP Method",
                format!("◀ {} ▶", form.method()),
                None,
            ));
            lines.push(field_row(
                5,
                "Custom Header",
                if form.custom_header.is_empty() && form.active_field != 5 {
                    "(optional `X-Org: my-team`)".to_string()
                } else {
                    form.custom_header.clone()
                },
                None,
            ));
            lines.push(field_row(
                6,
                "Plain Config",
                form.endpoint_file.clone(),
                None,
            ));
            lines.push(field_row(
                7,
                ".config File",
                form.credential_file.clone(),
                None,
            ));
            lines.push(field_row(
                8,
                ".config Key",
                form.credential_key.clone(),
                None,
            ));
            lines.push(field_row(9, "Bearer Token", masked_token, None));
            lines.push(field_row(10, "Cache TTL (s)", form.cache_ttl.clone(), None));

            let btn_active = form.active_field == 11;
            let btn_label = if form.probing {
                " [ Probing live endpoint... ] "
            } else {
                " [ Test & Discover Live JSON Fields (Enter / Ctrl+T) ] "
            };
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    btn_label,
                    if btn_active {
                        Style::default()
                            .fg(theme.badge_fg)
                            .bg(theme.success)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                            .fg(theme.success)
                            .add_modifier(Modifier::BOLD)
                    },
                ),
            ]));
        }
        1 => {
            let auto_or = |val: &str, idx: usize| {
                if val.is_empty() && form.active_field != idx {
                    "(auto-detect)".to_string()
                } else {
                    val.to_string()
                }
            };
            lines.push(field_row(
                1,
                "Plan Name Path",
                auto_or(&form.plan_path, 1),
                None,
            ));
            lines.push(field_row(
                2,
                "Balance Rem Path",
                auto_or(&form.remaining_path, 2),
                None,
            ));
            lines.push(field_row(
                3,
                "Balance Used",
                auto_or(&form.used_path, 3),
                None,
            ));
            lines.push(field_row(
                4,
                "Balance Total",
                auto_or(&form.total_path, 4),
                None,
            ));
            lines.push(field_row(5, "Currency / Unit", form.currency.clone(), None));
            lines.push(field_row(
                6,
                "Quota Label",
                if form.quota_name.is_empty() && form.active_field != 6 {
                    "(default: Quota)".to_string()
                } else {
                    form.quota_name.clone()
                },
                None,
            ));
            lines.push(field_row(
                7,
                "Quota Rem % Path",
                auto_or(&form.quota_pct_path, 7),
                None,
            ));
            lines.push(field_row(
                8,
                "Quota Reset Path",
                auto_or(&form.quota_reset_path, 8),
                None,
            ));
            lines.push(field_row(
                9,
                "Input Tok Path",
                auto_or(&form.input_tokens_path, 9),
                None,
            ));
            lines.push(field_row(
                10,
                "Output Tok Path",
                auto_or(&form.output_tokens_path, 10),
                None,
            ));
            lines.push(field_row(
                11,
                "Requests Path",
                auto_or(&form.requests_path, 11),
                None,
            ));
        }
        _ => {
            lines.push(field_row(
                1,
                "Return Mode",
                format!("◀ {} ▶", RETURN_MODES[form.return_mode_idx].1),
                None,
            ));
            lines.push(Line::raw(""));

            match form.return_mode() {
                "picked_fields" => {
                    let list_focused = form.active_field == 2;
                    let hdr_col = if list_focused {
                        theme.accent
                    } else {
                        theme.dim
                    };
                    lines.push(Line::from(Span::styled(
                        "  Fine-Grained Returned JSON Fields ([Space] toggle · [r] rename key · [n] add · [1/2/3] bind metric):",
                        Style::default().fg(hdr_col),
                    )));

                    for (idx, item) in form.field_choices.iter().take(8).enumerate() {
                        let sel = list_focused && form.picker_cursor == idx;
                        let check = if item.enabled { "[✓]" } else { "[ ]" };
                        let check_col = if item.enabled {
                            theme.success
                        } else {
                            theme.dim
                        };
                        let row_bg = if sel {
                            Style::default().bg(theme.selected_bg)
                        } else {
                            Style::default()
                        };
                        lines.push(Line::from(vec![
                            Span::styled(
                                if sel {
                                    format!("  {}", theme.cursor)
                                } else {
                                    "    ".to_string()
                                },
                                row_bg.fg(theme.accent),
                            ),
                            Span::styled(format!("{check} "), row_bg.fg(check_col)),
                            Span::styled(
                                format!("{:<15}", item.alias),
                                row_bg.fg(theme.text).add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(
                                format!(" <- {:<26}", item.path),
                                row_bg.fg(theme.border_accent),
                            ),
                            Span::styled(format!(" {}", item.sample), row_bg.fg(theme.dim)),
                        ]));
                    }

                    match &form.picker_edit {
                        PickerInlineEdit::RenameAlias { buf, .. } => {
                            lines.push(Line::from(vec![
                                Span::styled(
                                    "    Rename output key: ",
                                    Style::default().fg(theme.accent),
                                ),
                                Span::styled(
                                    format!("{buf}▏"),
                                    Style::default()
                                        .fg(theme.border_accent)
                                        .add_modifier(Modifier::BOLD),
                                ),
                            ]));
                        }
                        PickerInlineEdit::AddCustomField { buf } => {
                            lines.push(Line::from(vec![
                                Span::styled(
                                    "    Add `alias:dot.path`: ",
                                    Style::default().fg(theme.accent),
                                ),
                                Span::styled(
                                    format!("{buf}▏"),
                                    Style::default()
                                        .fg(theme.border_accent)
                                        .add_modifier(Modifier::BOLD),
                                ),
                            ]));
                        }
                        PickerInlineEdit::None => {}
                    }
                }
                "subtree_root" => {
                    lines.push(field_row(
                        2,
                        "Subtree Dot-Path",
                        form.response_root.clone(),
                        Some("(returns only this JSON subtree)"),
                    ));
                }
                "template" => {
                    lines.push(field_row(
                        2,
                        "JSON Template",
                        form.response_template.clone(),
                        None,
                    ));
                }
                _ => {
                    lines.push(Line::from(Span::styled(
                        "  Returns the complete upstream JSON response (with sensitive secret keys redacted).",
                        Style::default().fg(theme.muted),
                    )));
                }
            }

            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled(
                "  Live Returned JSON Preview (`GET /api/custom/{id}` & TUI Inspector):",
                Style::default()
                    .fg(theme.border_accent)
                    .add_modifier(Modifier::BOLD),
            )));
            for pline in form.live_return_preview().lines().take(7) {
                lines.push(Line::from(Span::styled(
                    format!("    {pline}"),
                    Style::default().fg(theme.muted),
                )));
            }
        }
    }

    if let Some(status) = &form.probe_status {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!("  {} {status}", theme.dot),
            Style::default().fg(theme.success),
        )));
    }
    if let Some(err) = &form.error {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!("  Error: {err}"),
            Style::default()
                .fg(theme.error)
                .add_modifier(Modifier::BOLD),
        )));
    }

    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "  [F1-F3 / ←→ on Tab] Switch Studio Pane   [Ctrl+T] Live Probe JSON   [Enter / Ctrl+S] Save   [Esc] Close",
        Style::default().fg(theme.accent),
    )));

    let modal = Paragraph::new(lines)
        .block(
            Block::default()
                .title(Span::styled(
                    " Custom Endpoint Studio (Plain-Text .conf · .config Bearer · Fine-Grained Return JSON) ",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .padding(vlayout.modal_pad)
                .border_style(Style::default().fg(theme.border_accent)),
        )
        .wrap(Wrap { trim: false });
    f.render_widget(modal, popup);
}

fn draw_delete_modal(
    f: &mut Frame,
    account_id: &str,
    theme: &ResolvedTheme,
    vlayout: &ViewportLayout,
) {
    let popup = centered_rect(50, 26, f.area());
    f.render_widget(Clear, popup);
    let text = vec![
        Line::from(Span::styled(
            format!("Delete account `{account_id}`?"),
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "[y / Enter] Confirm    [n / Esc] Cancel",
            Style::default().fg(theme.error),
        )),
    ];
    let modal = Paragraph::new(text).block(
        Block::default()
            .title(Span::styled(
                " Confirm Delete ",
                Style::default()
                    .fg(theme.error)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .padding(vlayout.modal_pad)
            .border_style(Style::default().fg(theme.error)),
    );
    f.render_widget(modal, popup);
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

fn primary_quota(snap: &UsageSnapshot) -> Option<&crate::models::QuotaWindow> {
    snap.quotas
        .iter()
        .filter(|q| q.remaining_percent.is_some())
        .min_by(|a, b| {
            a.remaining_percent
                .unwrap_or(100.0)
                .partial_cmp(&b.remaining_percent.unwrap_or(100.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .or_else(|| snap.quotas.first())
}

fn summarize_metric_line(
    snap: &UsageSnapshot,
    settings: &UiSettings,
    theme: &ResolvedTheme,
) -> Line<'static> {
    if snap.provider == ProviderKind::Poe {
        if let Some(b) = snap.balances.first() {
            if let (Some(rem), Some(tot)) = (b.remaining, b.total) {
                if tot > 0.0 {
                    let rem_frac = (rem / tot).clamp(0.0, 1.0);
                    let mut spans = render_meter_spans(
                        rem_frac,
                        1.0 - rem_frac,
                        8,
                        &settings.meter_style,
                        theme,
                        false,
                    );
                    spans.push(Span::styled(
                        format!(
                            " {}/{} pts",
                            format_number_pref(rem, settings.compact_numbers, 0),
                            format_number_pref(tot, settings.compact_numbers, 0)
                        ),
                        Style::default().fg(theme.text),
                    ));
                    return Line::from(spans);
                }
            }
            if let Some(rem) = b.remaining {
                return Line::from(Span::styled(
                    format!(
                        "{} pts left",
                        format_number_pref(rem, settings.compact_numbers, 0)
                    ),
                    Style::default().fg(theme.text),
                ));
            }
        }
    }

    if let Some(q) = primary_quota(snap) {
        if let Some(rem) = q.remaining_percent {
            let rem_frac = (rem / 100.0).clamp(0.0, 1.0);
            let mut spans = render_meter_spans(
                rem_frac,
                1.0 - rem_frac,
                9,
                &settings.meter_style,
                theme,
                true,
            );
            spans.push(Span::styled(
                format!(" {:>4.0}% left", rem),
                Style::default().fg(theme.text),
            ));
            return Line::from(spans);
        }
        if let (Some(u), Some(l)) = (q.used, q.limit) {
            return Line::from(Span::styled(
                format!(
                    "{}/{}",
                    format_number_pref(u, settings.compact_numbers, 0),
                    format_number_pref(l, settings.compact_numbers, 0)
                ),
                Style::default().fg(theme.text),
            ));
        }
    }
    if let Some(b) = snap.balances.first() {
        let is_usd = b.currency.eq_ignore_ascii_case("USD");
        let compact = settings.compact_numbers && !is_usd;
        if let Some(rem) = b.remaining {
            return Line::from(Span::styled(
                format!("{} {} rem", format_number_pref(rem, compact, 2), b.currency),
                Style::default().fg(theme.text),
            ));
        }
        if let Some(used) = b.used {
            return Line::from(Span::styled(
                format!(
                    "{} {} spent",
                    format_number_pref(used, compact, 2),
                    b.currency
                ),
                Style::default().fg(theme.text),
            ));
        }
    }
    if let Some(t) = &snap.tokens {
        if let Some(reqs) = t.requests {
            return Line::from(Span::styled(
                format!("{reqs} reqs"),
                Style::default().fg(theme.text),
            ));
        }
        return Line::from(Span::styled(
            format!(
                "{} tok",
                format_number_pref(
                    (t.input_tokens + t.output_tokens) as f64,
                    settings.compact_numbers,
                    0
                )
            ),
            Style::default().fg(theme.text),
        ));
    }
    if snap.error.is_some() {
        return Line::from(Span::styled("failed", Style::default().fg(theme.error)));
    }
    Line::from(Span::styled("—", Style::default().fg(theme.dim)))
}

fn summarize_reset(snap: &UsageSnapshot, settings: &UiSettings, now_secs: i64) -> String {
    if let Some(q) = primary_quota(snap) {
        if let Some(r) = &q.resets_at {
            return format_reset_pref(r, settings, now_secs);
        }
    }
    if let Some(b) = snap.balances.first() {
        if let Some(p) = &b.period {
            if p.contains('-') && p.len() >= 10 {
                return format_reset_pref(p, settings, now_secs);
            }
            return p.clone();
        }
    }
    "—".to_string()
}

async fn fetch_all_snapshots(
    source: &TuiSource,
    http: &Client,
    force_refresh: bool,
    record_always: bool,
) -> Result<LoadedPayload, String> {
    let now_secs = now_unix_secs();
    let since_30d = now_secs - (30 * 86_400);

    match source {
        TuiSource::Local { config_path } => {
            let cfg = load_config(config_path)?;
            let accounts: Vec<AccountConfig> =
                cfg.accounts.into_iter().filter(|a| a.enabled).collect();
            let mut set = JoinSet::new();
            for (idx, acc) in accounts.into_iter().enumerate() {
                let c = http.clone();
                set.spawn(async move { (idx, fetch_account_usage(&c, &acc).await) });
            }
            let mut items = Vec::new();
            while let Some(res) = set.join_next().await {
                if let Ok(item) = res {
                    items.push(item);
                }
            }
            items.sort_by_key(|(idx, _)| *idx);
            let snaps: Vec<UsageSnapshot> = items.into_iter().map(|(_, s)| s).collect();

            let hist_path = history_file_for(config_path);
            let state_path = daemon_state_file_for(config_path);
            if record_always {
                let _ = append_snapshots_to_history(&hist_path, &snaps, now_secs);
            }
            let daemon = read_active_daemon(&state_path, now_secs);
            let daemon_active = daemon.is_some();
            let samples = load_history_samples(&hist_path, since_30d, None);

            Ok(LoadedPayload {
                snapshots: snaps,
                queried_at: now_rfc3339(),
                samples,
                daemon,
                daemon_active,
            })
        }
        TuiSource::Remote {
            base_url, api_key, ..
        } => {
            let base = base_url.trim_end_matches('/');
            let usage_url = format!("{base}/api/usage?refresh={force_refresh}");
            let hist_url = format!("{base}/api/history?hours=720");

            let mut u_req = http.get(&usage_url);
            let mut h_req = http.get(&hist_url);
            if let Some(key) = api_key {
                u_req = u_req.bearer_auth(key);
                h_req = h_req.bearer_auth(key);
            }

            let (u_res, h_res) = tokio::join!(u_req.send(), h_req.send());

            let resp = u_res.map_err(|e| format!("GET {usage_url} failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("HTTP {}", resp.status().as_u16()));
            }
            let body: Value = resp
                .json()
                .await
                .map_err(|e| format!("invalid JSON from server: {e}"))?;
            let queried_at = body
                .get("queried_at")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(now_rfc3339);
            let snaps: Vec<UsageSnapshot> =
                serde_json::from_value(body.get("accounts").cloned().unwrap_or_else(|| json!([])))
                    .map_err(|e| format!("failed to decode accounts: {e}"))?;

            let (samples, daemon, daemon_active) = match h_res {
                Ok(hr) if hr.status().is_success() => match hr.json::<HistoryApiResponse>().await {
                    Ok(h) => (h.samples, h.daemon, h.daemon_active),
                    Err(_) => (Vec::new(), None, false),
                },
                _ => (Vec::new(), None, false),
            };

            Ok(LoadedPayload {
                snapshots: snaps,
                queried_at,
                samples,
                daemon,
                daemon_active,
            })
        }
    }
}

async fn upsert_account_via_source(
    source: &TuiSource,
    http: &Client,
    req: UpsertAccountRequest,
) -> Result<String, String> {
    match source {
        TuiSource::Local { config_path } => {
            let account = req.into_account_config()?;
            let id = account.id.clone();
            let mut cfg = load_config(config_path)?;
            if let Some(existing) = cfg.accounts.iter_mut().find(|a| a.id == id) {
                *existing = account;
            } else {
                cfg.accounts.push(account);
            }
            save_config(config_path, &cfg)?;
            Ok(format!("Saved account `{id}`"))
        }
        TuiSource::Remote {
            base_url, api_key, ..
        } => {
            let id = req.id.clone();
            let payload = json!({
                "id": req.id,
                "provider": req.provider,
                "label": req.label,
                "enabled": req.enabled,
                "cache_ttl_secs": req.cache_ttl_secs,
                "auth": req.auth,
            });
            let url = format!("{}/api/accounts", base_url.trim_end_matches('/'));
            let mut builder = http.post(&url).json(&payload);
            if let Some(key) = api_key {
                builder = builder.bearer_auth(key);
            }
            let resp = builder
                .send()
                .await
                .map_err(|e| format!("POST {url} failed: {e}"))?;
            if !resp.status().is_success() {
                let status = resp.status().as_u16();
                let txt = resp.text().await.unwrap_or_default();
                return Err(format!("HTTP {status}: {txt}"));
            }
            Ok(format!("Saved account `{id}` on remote server"))
        }
    }
}

async fn create_custom_endpoint_via_source(
    source: &TuiSource,
    http: &Client,
    sub: CustomEndpointSubmission,
) -> Result<String, String> {
    match source {
        TuiSource::Local { config_path } => {
            let (ep_path, _) = persist_custom_endpoint_bundle(
                config_path,
                &sub.spec,
                &sub.endpoint_file,
                sub.bearer_token.as_deref(),
            )?;
            Ok(format!(
                "Saved custom endpoint `{}` -> {}",
                sub.spec.id,
                ep_path.display()
            ))
        }
        TuiSource::Remote {
            base_url, api_key, ..
        } => {
            let payload = json!({
                "id": sub.spec.id,
                "label": sub.spec.label,
                "url": sub.spec.url,
                "method": sub.spec.method,
                "headers": sub.spec.headers,
                "endpoint_file": sub.endpoint_file,
                "credential_file": sub.spec.credential_file,
                "credential_key": sub.spec.credential_key,
                "bearer_token": sub.bearer_token,
                "currency": sub.spec.currency,
                "plan_path": sub.spec.plan_path,
                "remaining_path": sub.spec.remaining_path,
                "used_path": sub.spec.used_path,
                "total_path": sub.spec.total_path,
                "quota_name": sub.spec.quota_name,
                "quota_remaining_percent_path": sub.spec.quota_remaining_percent_path,
                "quota_resets_at_path": sub.spec.quota_resets_at_path,
                "input_tokens_path": sub.spec.input_tokens_path,
                "output_tokens_path": sub.spec.output_tokens_path,
                "requests_path": sub.spec.requests_path,
                "response_fields": sub.spec.response_fields,
                "response_root": sub.spec.response_root,
                "response_template": sub.spec.response_template,
                "cache_ttl_secs": sub.spec.cache_ttl_secs,
            });
            let url = format!("{}/api/custom-endpoints", base_url.trim_end_matches('/'));
            let mut builder = http.post(&url).json(&payload);
            if let Some(key) = api_key {
                builder = builder.bearer_auth(key);
            }
            let resp = builder
                .send()
                .await
                .map_err(|e| format!("POST {url} failed: {e}"))?;
            if !resp.status().is_success() {
                let status = resp.status().as_u16();
                let txt = resp.text().await.unwrap_or_default();
                return Err(format!("HTTP {status}: {txt}"));
            }
            Ok(format!(
                "Saved custom endpoint `{}` on remote server",
                sub.spec.id
            ))
        }
    }
}

async fn delete_account_via_source(
    source: &TuiSource,
    http: &Client,
    id: &str,
) -> Result<String, String> {
    match source {
        TuiSource::Local { config_path } => {
            let mut cfg = load_config(config_path)?;
            let before = cfg.accounts.len();
            cfg.accounts.retain(|a| a.id != id);
            if cfg.accounts.len() == before {
                return Err(format!("account `{id}` not found"));
            }
            save_config(config_path, &cfg)?;
            Ok(format!("Deleted account `{id}`"))
        }
        TuiSource::Remote {
            base_url, api_key, ..
        } => {
            let url = format!("{}/api/accounts/{id}", base_url.trim_end_matches('/'));
            let mut builder = http.delete(&url);
            if let Some(key) = api_key {
                builder = builder.bearer_auth(key);
            }
            let resp = builder
                .send()
                .await
                .map_err(|e| format!("DELETE {url} failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("HTTP {}", resp.status().as_u16()));
            }
            Ok(format!("Deleted account `{id}` on remote server"))
        }
    }
}
