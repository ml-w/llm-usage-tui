mod cache;
mod config;
mod models;
mod providers;
#[cfg(feature = "tui")]
mod tui;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get};
use axum::{Json, Router};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tokio::task::JoinSet;

use crate::cache::UsageCache;
use crate::config::{load_config, save_config, AccountConfig, ConfigFile, UpsertAccountRequest};
use crate::models::{
    AccountSummary, AggregatedUsageResponse, ProviderInfo, ProviderKind, QueryStatus, UsageSnapshot,
};
use crate::providers::{fetch_account_usage, now_rfc3339};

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

fn print_help() {
    println!(
        "llm-usage-server v{}\n\
         Ultra-lightweight Rust HTTP server & TUI for LLM provider usage and quotas.\n\n\
         USAGE:\n\
         \x20 llm-usage-server                        Start HTTP API server\n\
         \x20 llm-usage-server tui [--server <URL>]   Launch interactive terminal UI\n\
         \x20 llm-usage-server --version | -V         Print version\n\
         \x20 llm-usage-server --help | -h            Print this help\n\n\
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
    let server_api_key = std::env::var("SERVER_API_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty());

    let http = Client::builder()
        .user_agent("llm-usage-server/0.1")
        .timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(4)
        .build()
        .expect("failed to initialize HTTP client");

    if args
        .first()
        .map(String::as_str)
        .is_some_and(|a| a == "tui" || a == "--tui")
    {
        #[cfg(feature = "tui")]
        {
            let remote_url = args
                .windows(2)
                .find(|w| w[0] == "--server")
                .map(|w| w[1].clone());
            let source = match remote_url {
                Some(base_url) => tui::TuiSource::Remote {
                    base_url,
                    api_key: server_api_key,
                },
                None => tui::TuiSource::Local { config_path },
            };
            if let Err(e) = tui::run_tui(source, http).await {
                eprintln!("TUI error: {e}");
                std::process::exit(1);
            }
            return;
        }
        #[cfg(not(feature = "tui"))]
        {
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

    let app = Router::new()
        .route("/health", get(health))
        .route("/api/providers", get(list_providers))
        .route("/api/accounts", get(list_accounts).post(upsert_account))
        .route("/api/accounts/{id}", delete(delete_account))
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
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    eprintln!("Shutting down llm-usage-server...");
}

async fn health(State(state): State<Arc<AppState>>) -> Json<Value> {
    let count = state.config.read().await.accounts.len();
    Json(json!({
        "status": "ok",
        "accounts_configured": count,
        "providers_supported": ProviderKind::all_info().len(),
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
    let account = req
        .into_account_config()
        .map_err(|e| err_response(StatusCode::BAD_REQUEST, e))?;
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

    let snapshots: Vec<UsageSnapshot> = results.into_iter().map(|(_, s)| s).collect();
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

    Ok(Json(
        fetch_or_cached(&state, &account, params.refresh).await,
    ))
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
