mod cache;
mod config;
mod custom_config;
#[cfg(feature = "tui")]
mod dashboard;
mod history;
mod models;
mod providers;
#[cfg(feature = "tui")]
mod tui;
mod ui_config;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tokio::task::JoinSet;

use crate::cache::UsageCache;
use crate::config::{load_config, save_config, AccountConfig, ConfigFile, UpsertAccountRequest};
use crate::custom_config::{
    default_credential_key_for_id, persist_custom_endpoint_bundle, run_interactive_cli_builder,
    CustomEndpointSpec,
};
use crate::history::{
    append_snapshots_to_history, clear_daemon_heartbeat, daemon_state_file_for, history_file_for,
    load_history_samples, read_active_daemon, write_daemon_heartbeat, DaemonHeartbeat,
    HistoryApiResponse,
};
use crate::models::{
    AccountSummary, AggregatedUsageResponse, ProviderInfo, ProviderKind, QueryStatus, UsageSnapshot,
};
use crate::providers::{fetch_account_usage, now_rfc3339, now_unix_secs, unix_to_rfc3339};
use crate::ui_config::{apply_api_return_preferences, load_ui_settings};

struct AppState {
    config_path: PathBuf,
    config: RwLock<ConfigFile>,
    cache: UsageCache,
    http: Client,
    server_api_key: Option<String>,
}

type ApiError = (StatusCode, Json<Value>);

fn err_response(status: StatusCode, msg: impl Into<String>) -> ApiError {
    (status, Json(json!({ "error": msg.into() })))
}

fn authorize(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    let Some(expected) = state.server_api_key.as_deref() else {
        return Ok(());
    };
    let provided = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .or_else(|| headers.get("x-api-key").and_then(|v| v.to_str().ok()));

    if provided == Some(expected) {
        Ok(())
    } else {
        Err(err_response(
            StatusCode::UNAUTHORIZED,
            "missing or invalid Bearer / X-API-Key token",
        ))
    }
}

#[derive(Debug, Deserialize)]
struct UsageQueryParams {
    provider: Option<ProviderKind>,
    #[serde(default)]
    refresh: bool,
    #[serde(default)]
    include_disabled: bool,
}

#[derive(Debug, Deserialize)]
struct SingleUsageParams {
    #[serde(default)]
    refresh: bool,
}

#[derive(Debug, Deserialize)]
struct HistoryQueryParams {
    account_id: Option<String>,
    hours: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct CreateCustomEndpointRequest {
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    endpoint_file: Option<String>,
    #[serde(default)]
    credential_file: Option<String>,
    #[serde(default)]
    credential_key: Option<String>,
    #[serde(default)]
    bearer_token: Option<String>,
    #[serde(default)]
    currency: Option<String>,
    #[serde(default)]
    period: Option<String>,
    #[serde(default)]
    plan_path: Option<String>,
    #[serde(default)]
    remaining_path: Option<String>,
    #[serde(default)]
    used_path: Option<String>,
    #[serde(default)]
    total_path: Option<String>,
    #[serde(default)]
    quota_name: Option<String>,
    #[serde(default)]
    quota_remaining_percent_path: Option<String>,
    #[serde(default)]
    quota_used_percent_path: Option<String>,
    #[serde(default)]
    quota_resets_at_path: Option<String>,
    #[serde(default)]
    input_tokens_path: Option<String>,
    #[serde(default)]
    output_tokens_path: Option<String>,
    #[serde(default)]
    requests_path: Option<String>,
    #[serde(default)]
    response_fields: Option<String>,
    #[serde(default)]
    json_projections: BTreeMap<String, String>,
    #[serde(default)]
    response_template: Option<String>,
    #[serde(default)]
    response_root: Option<String>,
    #[serde(default)]
    response_json: Option<String>,
    #[serde(default)]
    cache_ttl_secs: Option<u64>,
}

fn print_help() {
    println!(
        "llm-usage-server v{}\n\
         Ultra-lightweight Rust HTTP server, time-series daemon & TUI for LLM provider usage.\n\n\
         USAGE:\n\
         \x20 llm-usage-server                         Start HTTP API server (+ background history recorder)\n\
         \x20 llm-usage-server tui [--server <URL>]    Launch interactive omp `/usage` dashboard & TUI\n\
         \x20 llm-usage-server config                  Open interactive Preferences (theme, display, daemon)\n\
         \x20 llm-usage-server daemon [--interval <s>] Run headless time-paired usage recording daemon\n\
         \x20 llm-usage-server daemon status           Inspect active recording daemon & sample count\n\
         \x20 llm-usage-server custom-endpoint         Interactive plain-text custom endpoint wizard\n\
         \x20 llm-usage-server --version | -V          Print version\n\
         \x20 llm-usage-server --help | -h             Print this help\n\n\
         ENVIRONMENT:\n\
         \x20 USAGE_LISTEN_ADDR   Bind address (default: 127.0.0.1:8787)\n\
         \x20 USAGE_CONFIG_PATH   TOML config path (default: accounts.toml)\n\
         \x20 SERVER_API_KEY      Optional Bearer / X-API-Key token",
        env!("CARGO_PKG_VERSION")
    );
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(first) = args.first().map(String::as_str) {
        match first {
            "--version" | "-V" => {
                println!("llm-usage-server {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                print_help();
                return;
            }
            _ => {}
        }
    }

    let config_path = PathBuf::from(
        std::env::var("USAGE_CONFIG_PATH").unwrap_or_else(|_| "accounts.toml".to_string()),
    );
    let ui_settings = load_ui_settings(&config_path);

    if args.first().map(String::as_str).is_some_and(|a| {
        matches!(
            a,
            "custom-endpoint" | "--custom-endpoint" | "add-custom" | "init-endpoint"
        )
    }) {
        if let Err(e) = run_interactive_cli_builder(&config_path) {
            eprintln!("Custom endpoint setup error: {e}");
            std::process::exit(1);
        }
        return;
    }

    let server_api_key = std::env::var("SERVER_API_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty());

    let http = Client::builder()
        .user_agent("llm-usage-server/0.1")
        .timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(4)
        .build()
        .expect("failed to initialize HTTP client");

    // Dedicated `daemon` subcommand for headless time-paired usage recording
    if args.first().map(String::as_str) == Some("daemon") {
        run_daemon_cli(
            &args[1..],
            &config_path,
            http,
            ui_settings.daemon_interval_secs,
        )
        .await;
        return;
    }

    let is_config_cmd = args
        .first()
        .map(String::as_str)
        .is_some_and(|a| matches!(a, "config" | "settings" | "prefs"));
    let is_tui_cmd = is_config_cmd
        || args
            .first()
            .map(String::as_str)
            .is_some_and(|a| a == "tui" || a == "--tui");

    if is_tui_cmd {
        #[cfg(feature = "tui")]
        {
            let remote_url = args
                .windows(2)
                .find(|w| w[0] == "--server")
                .map(|w| w[1].clone());
            let open_prefs =
                is_config_cmd || args.iter().any(|a| a == "--config" || a == "--prefs");
            let source = match remote_url {
                Some(base_url) => tui::TuiSource::Remote {
                    base_url,
                    api_key: server_api_key,
                    local_settings_anchor: config_path,
                },
                None => tui::TuiSource::Local { config_path },
            };
            if let Err(e) = tui::run_tui(source, http, open_prefs).await {
                eprintln!("TUI error: {e}");
                std::process::exit(1);
            }
            return;
        }
        #[cfg(not(feature = "tui"))]
        {
            let _ = is_config_cmd;
            eprintln!(
                "This binary was built without the `tui` feature. Rebuild with default features enabled."
            );
            std::process::exit(1);
        }
    }

    let listen_addr: SocketAddr = std::env::var("USAGE_LISTEN_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:8787".to_string())
        .parse()
        .expect("USAGE_LISTEN_ADDR must be a valid host:port");

    let cfg = load_config(&config_path).unwrap_or_else(|e| {
        eprintln!("Failed to load config {}: {e}", config_path.display());
        std::process::exit(1);
    });

    let account_count = cfg.accounts.len();
    let state = Arc::new(AppState {
        config_path: config_path.clone(),
        config: RwLock::new(cfg),
        cache: UsageCache::default(),
        http,
        server_api_key,
    });

    // Spawn background time-paired history recorder alongside HTTP server unless disabled
    let disable_rec = std::env::var("USAGE_DISABLE_RECORDER")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        || ui_settings.daemon_record == "off";
    let state_file = daemon_state_file_for(&config_path);
    if !disable_rec {
        spawn_server_recorder(Arc::clone(&state), ui_settings.daemon_interval_secs.max(30));
    }

    let app = Router::new()
        .route("/health", get(health))
        .route("/api/providers", get(list_providers))
        .route("/api/accounts", get(list_accounts).post(upsert_account))
        .route("/api/accounts/{id}", delete(delete_account))
        .route("/api/custom-endpoints", post(create_custom_endpoint))
        .route("/api/custom/{id}", get(query_custom_json))
        .route("/api/history", get(query_history))
        .route("/api/usage", get(query_all_usage))
        .route("/api/usage/{id}", get(query_single_usage))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(listen_addr)
        .await
        .expect("failed to bind TCP listener");

    eprintln!(
        "llm-usage-server listening on http://{listen_addr} ({account_count} accounts from {})",
        config_path.display()
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("server exited with error");

    if !disable_rec {
        clear_daemon_heartbeat(&state_file);
    }
}

async fn run_daemon_cli(
    sub_args: &[String],
    config_path: &std::path::Path,
    http: Client,
    default_interval: u64,
) {
    let state_path = daemon_state_file_for(config_path);
    let hist_path = history_file_for(config_path);
    let now_secs = now_unix_secs();

    if sub_args.first().map(String::as_str) == Some("status") {
        let samples = load_history_samples(&hist_path, now_secs - 30 * 86_400, None);
        if let Some(hb) = read_active_daemon(&state_path, now_secs) {
            println!(
                "Daemon ACTIVE (pid {}, mode `{}`, interval {}s, last sample {})",
                hb.pid,
                hb.mode,
                hb.interval_secs,
                unix_to_rfc3339(hb.last_sample_at)
            );
        } else {
            println!(
                "Daemon INACTIVE (no fresh heartbeat in {})",
                state_path.display()
            );
        }
        println!(
            "Recorded samples (last 30d): {} in {}",
            samples.len(),
            hist_path.display()
        );
        return;
    }

    let once = sub_args.iter().any(|a| a == "once" || a == "--once");
    let interval_secs = sub_args
        .windows(2)
        .find(|w| w[0] == "--interval" || w[0] == "-i")
        .and_then(|w| w[1].parse::<u64>().ok())
        .unwrap_or(default_interval)
        .max(15);

    let started_at = now_unix_secs();
    let mut total_recorded = 0u64;
    eprintln!(
        "llm-usage-server recording daemon started (interval={interval_secs}s, history={})",
        hist_path.display()
    );

    loop {
        let ts = now_unix_secs();
        if let Ok(cfg) = load_config(config_path) {
            let enabled: Vec<AccountConfig> =
                cfg.accounts.into_iter().filter(|a| a.enabled).collect();
            let mut set = JoinSet::new();
            for acc in enabled {
                let c = http.clone();
                set.spawn(async move { fetch_account_usage(&c, &acc).await });
            }
            let mut snaps = Vec::new();
            while let Some(Ok(s)) = set.join_next().await {
                snaps.push(s);
            }
            if let Ok(written) = append_snapshots_to_history(&hist_path, &snaps, ts) {
                total_recorded += written as u64;
            }
        }

        let hb = DaemonHeartbeat {
            pid: std::process::id(),
            started_at,
            last_sample_at: ts,
            interval_secs,
            samples_recorded: total_recorded,
            mode: "daemon".to_string(),
        };
        let _ = write_daemon_heartbeat(&state_path, &hb);

        if once {
            break;
        }

        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(interval_secs)) => {}
            _ = tokio::signal::ctrl_c() => {
                eprintln!("Stopping usage recording daemon...");
                break;
            }
        }
    }

    if !once {
        clear_daemon_heartbeat(&state_path);
    }
}

fn spawn_server_recorder(state: Arc<AppState>, interval_secs: u64) {
    tokio::spawn(async move {
        let started_at = now_unix_secs();
        let hist_path = history_file_for(&state.config_path);
        let state_path = daemon_state_file_for(&state.config_path);
        let mut total_recorded = 0u64;

        loop {
            let ts = now_unix_secs();
            let accounts: Vec<AccountConfig> = {
                let cfg = state.config.read().await;
                cfg.accounts.iter().filter(|a| a.enabled).cloned().collect()
            };
            let mut set = JoinSet::new();
            for acc in accounts {
                let st = Arc::clone(&state);
                set.spawn(async move { fetch_or_cached(&st, &acc, false).await });
            }
            let mut snaps = Vec::new();
            while let Some(Ok(s)) = set.join_next().await {
                snaps.push(s);
            }
            if let Ok(w) = append_snapshots_to_history(&hist_path, &snaps, ts) {
                total_recorded += w as u64;
            }
            let hb = DaemonHeartbeat {
                pid: std::process::id(),
                started_at,
                last_sample_at: ts,
                interval_secs,
                samples_recorded: total_recorded,
                mode: "http-server".to_string(),
            };
            let _ = write_daemon_heartbeat(&state_path, &hb);
            tokio::time::sleep(Duration::from_secs(interval_secs)).await;
        }
    });
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    eprintln!("Shutting down llm-usage-server...");
}

async fn health(State(state): State<Arc<AppState>>) -> Json<Value> {
    let count = state.config.read().await.accounts.len();
    let state_path = daemon_state_file_for(&state.config_path);
    let daemon = read_active_daemon(&state_path, now_unix_secs());
    Json(json!({
        "status": "ok",
        "accounts_configured": count,
        "providers_supported": ProviderKind::all_info().len(),
        "daemon_active": daemon.is_some(),
        "daemon": daemon,
    }))
}

async fn list_providers() -> Json<Vec<ProviderInfo>> {
    Json(ProviderKind::all_info())
}

async fn list_accounts(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<AccountSummary>>, ApiError> {
    authorize(&state, &headers)?;
    let cfg = state.config.read().await;
    Ok(Json(
        cfg.accounts.iter().map(AccountConfig::summary).collect(),
    ))
}

async fn upsert_account(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<UpsertAccountRequest>,
) -> Result<(StatusCode, Json<AccountSummary>), ApiError> {
    authorize(&state, &headers)?;
    let mut account = req
        .into_account_config()
        .map_err(|e| err_response(StatusCode::BAD_REQUEST, e))?;
    account.base_dir = state
        .config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(std::path::Path::to_path_buf);

    let summary = account.summary();
    let id = account.id.clone();

    let mut cfg = state.config.write().await;
    let created = if let Some(existing) = cfg.accounts.iter_mut().find(|a| a.id == id) {
        *existing = account;
        false
    } else {
        cfg.accounts.push(account);
        true
    };
    save_config(&state.config_path, &cfg)
        .map_err(|e| err_response(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    drop(cfg);

    state.cache.invalidate(&id).await;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(summary)))
}

async fn create_custom_endpoint(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CreateCustomEndpointRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    authorize(&state, &headers)?;
    let id = req.id.trim().to_string();
    let endpoint_file = req
        .endpoint_file
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("endpoints/{id}.conf"));
    let credential_file = req
        .credential_file
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| ".config".to_string());
    let credential_key = req
        .credential_key
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_credential_key_for_id(&id));

    let spec = CustomEndpointSpec {
        id: id.clone(),
        label: req.label,
        url: req.url,
        method: req.method.unwrap_or_else(|| "GET".to_string()),
        body: req.body,
        headers: req.headers,
        credential_file: credential_file.clone(),
        credential_key: credential_key.clone(),
        currency: req.currency.unwrap_or_else(|| "USD".to_string()),
        period: req.period,
        plan_path: req.plan_path,
        remaining_path: req.remaining_path,
        used_path: req.used_path,
        total_path: req.total_path,
        quota_name: req.quota_name,
        quota_remaining_percent_path: req.quota_remaining_percent_path,
        quota_used_percent_path: req.quota_used_percent_path,
        quota_resets_at_path: req.quota_resets_at_path,
        input_tokens_path: req.input_tokens_path,
        output_tokens_path: req.output_tokens_path,
        requests_path: req.requests_path,
        response_fields: req.response_fields,
        json_projections: req.json_projections,
        response_template: req.response_template,
        response_root: req.response_root,
        response_json: req.response_json,
        cache_ttl_secs: req.cache_ttl_secs.unwrap_or(120),
        ..CustomEndpointSpec::new_defaults()
    };

    spec.validate()
        .map_err(|e| err_response(StatusCode::BAD_REQUEST, e))?;

    persist_custom_endpoint_bundle(
        &state.config_path,
        &spec,
        &endpoint_file,
        req.bearer_token.as_deref(),
    )
    .map_err(|e| err_response(StatusCode::INTERNAL_SERVER_ERROR, e))?;

    let refreshed_cfg = load_config(&state.config_path)
        .map_err(|e| err_response(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    *state.config.write().await = refreshed_cfg;
    state.cache.invalidate(&id).await;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "provider": ProviderKind::Custom,
            "endpoint_file": endpoint_file,
            "credential_file": credential_file,
            "credential_key": credential_key,
        })),
    ))
}

/// Returns ONLY the user-decided JSON content shaped by the custom endpoint (`response_template`,
/// `response_fields`, `json.<key>`, `response_root`, or `response_json`).
async fn query_custom_json(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(params): Query<SingleUsageParams>,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    let account = {
        let cfg = state.config.read().await;
        cfg.accounts
            .iter()
            .find(|a| a.id == id && a.provider == ProviderKind::Custom)
            .cloned()
    }
    .ok_or_else(|| {
        err_response(
            StatusCode::NOT_FOUND,
            format!("custom endpoint account `{id}` not found"),
        )
    })?;

    let snap = fetch_or_cached(&state, &account, params.refresh).await;
    if matches!(snap.status, QueryStatus::Error) {
        return Err(err_response(
            StatusCode::BAD_GATEWAY,
            snap.error
                .unwrap_or_else(|| "custom endpoint query failed".to_string()),
        ));
    }

    Ok(Json(snap.details.unwrap_or_else(|| json!({}))))
}

async fn query_history(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HistoryQueryParams>,
) -> Result<Json<HistoryApiResponse>, ApiError> {
    authorize(&state, &headers)?;
    let now_ts = now_unix_secs();
    let hours = params.hours.unwrap_or(24).clamp(1, 24 * 365);
    let since_ts = now_ts - (hours as i64 * 3_600);
    let hist_path = history_file_for(&state.config_path);
    let state_path = daemon_state_file_for(&state.config_path);

    let daemon = read_active_daemon(&state_path, now_ts);
    let daemon_active = daemon.is_some();
    let samples = load_history_samples(&hist_path, since_ts, params.account_id.as_deref());

    Ok(Json(HistoryApiResponse {
        daemon_active,
        daemon,
        since_ts,
        now_ts,
        samples,
    }))
}

async fn delete_account(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    authorize(&state, &headers)?;
    let mut cfg = state.config.write().await;
    let before = cfg.accounts.len();
    cfg.accounts.retain(|a| a.id != id);
    if cfg.accounts.len() == before {
        return Err(err_response(
            StatusCode::NOT_FOUND,
            format!("account `{id}` not found"),
        ));
    }
    save_config(&state.config_path, &cfg)
        .map_err(|e| err_response(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    drop(cfg);

    state.cache.invalidate(&id).await;
    Ok(Json(json!({ "deleted": id })))
}

async fn query_all_usage(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<UsageQueryParams>,
) -> Result<Json<AggregatedUsageResponse>, ApiError> {
    authorize(&state, &headers)?;
    let accounts: Vec<AccountConfig> = {
        let cfg = state.config.read().await;
        cfg.accounts
            .iter()
            .filter(|a| params.include_disabled || a.enabled)
            .filter(|a| match params.provider {
                Some(p) => p == a.provider,
                None => true,
            })
            .cloned()
            .collect()
    };

    let mut join_set = JoinSet::new();
    for (idx, acc) in accounts.into_iter().enumerate() {
        let st = Arc::clone(&state);
        let refresh = params.refresh;
        join_set.spawn(async move { (idx, fetch_or_cached(&st, &acc, refresh).await) });
    }

    let mut results = Vec::new();
    while let Some(joined) = join_set.join_next().await {
        if let Ok(item) = joined {
            results.push(item);
        }
    }
    results.sort_by_key(|(idx, _)| *idx);

    let live_ui = load_ui_settings(&state.config_path);
    let snapshots: Vec<UsageSnapshot> = results
        .into_iter()
        .map(|(_, mut s)| {
            apply_api_return_preferences(&mut s, &live_ui);
            s
        })
        .collect();
    let ok_count = snapshots
        .iter()
        .filter(|s| matches!(s.status, QueryStatus::Ok))
        .count();
    let error_count = snapshots.len() - ok_count;

    Ok(Json(AggregatedUsageResponse {
        queried_at: now_rfc3339(),
        total_accounts: snapshots.len(),
        ok_count,
        error_count,
        accounts: snapshots,
    }))
}

async fn query_single_usage(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(params): Query<SingleUsageParams>,
) -> Result<Json<UsageSnapshot>, ApiError> {
    authorize(&state, &headers)?;
    let account = {
        let cfg = state.config.read().await;
        cfg.accounts.iter().find(|a| a.id == id).cloned()
    }
    .ok_or_else(|| err_response(StatusCode::NOT_FOUND, format!("account `{id}` not found")))?;

    let mut snap = fetch_or_cached(&state, &account, params.refresh).await;
    let live_ui = load_ui_settings(&state.config_path);
    apply_api_return_preferences(&mut snap, &live_ui);
    Ok(Json(snap))
}

async fn fetch_or_cached(
    state: &AppState,
    account: &AccountConfig,
    force_refresh: bool,
) -> UsageSnapshot {
    if !force_refresh {
        if let Some(cached) = state.cache.get(&account.id).await {
            return cached;
        }
    }
    let snapshot = fetch_account_usage(&state.http, account).await;
    if matches!(snapshot.status, QueryStatus::Ok) {
        state
            .cache
            .put(account.id.clone(), snapshot.clone(), account.cache_ttl_secs)
            .await;
    }
    snapshot
}
