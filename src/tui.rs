use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, TableState, Wrap};
use ratatui::{Frame, Terminal};
use reqwest::Client;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::config::{load_config, save_config, AccountConfig, UpsertAccountRequest};
use crate::custom_config::{
    default_credential_key_for_id, persist_custom_endpoint_bundle, CustomEndpointSpec,
};
use crate::models::{ProviderKind, QueryStatus, UsageSnapshot};
use crate::providers::{fetch_account_usage, now_rfc3339};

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

#[derive(Clone)]
pub enum TuiSource {
    Local {
        config_path: PathBuf,
    },
    Remote {
        base_url: String,
        api_key: Option<String>,
    },
}

impl TuiSource {
    fn display_label(&self) -> String {
        match self {
            Self::Local { config_path } => format!("LOCAL ({})", config_path.display()),
            Self::Remote { base_url, .. } => format!("REMOTE ({base_url})"),
        }
    }
}

enum BgMessage {
    SnapshotsLoaded(Result<(Vec<UsageSnapshot>, String), String>),
    AccountMutated(Result<String, String>),
}

#[derive(Default)]
struct AddAccountForm {
    active_field: usize,
    id: String,
    provider_idx: usize,
    label: String,
    auth_key: String,
    auth_value: String,
    cache_ttl: String,
    error: Option<String>,
}

impl AddAccountForm {
    fn new() -> Self {
        let mut form = Self {
            active_field: 0,
            id: String::new(),
            provider_idx: 0,
            label: String::new(),
            auth_key: String::new(),
            auth_value: String::new(),
            cache_ttl: "120".to_string(),
            error: None,
        };
        form.apply_provider_defaults();
        form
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
            ProviderKind::Poe => ("api_key", "env:POE_API_KEY"),
            ProviderKind::Custom => ("config_file", "endpoints/custom.conf"),
        };
        self.auth_key = key.to_string();
        self.auth_value = val.to_string();
    }

    fn active_buf_mut(&mut self) -> Option<&mut String> {
        match self.active_field {
            0 => Some(&mut self.id),
            2 => Some(&mut self.label),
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
        Ok(UpsertAccountRequest {
            id,
            provider: self.provider(),
            label: self.label.trim().to_string(),
            enabled: true,
            cache_ttl_secs: ttl,
            auth,
        })
    }
}

/// Interactive TUI builder for plain-text Custom Endpoints + `.config` Bearer credentials.
struct CustomEndpointForm {
    active_field: usize,
    id: String,
    label: String,
    url: String,
    method_idx: usize,
    endpoint_file: String,
    endpoint_file_touched: bool,
    credential_file: String,
    credential_key: String,
    credential_key_touched: bool,
    bearer_token: String,
    remaining_path: String,
    quota_pct_path: String,
    currency: String,
    cache_ttl: String,
    error: Option<String>,
}

#[derive(Clone)]
struct CustomEndpointSubmission {
    spec: CustomEndpointSpec,
    endpoint_file: String,
    bearer_token: Option<String>,
}

impl CustomEndpointForm {
    const FIELD_COUNT: usize = 12;

    fn new() -> Self {
        Self {
            active_field: 0,
            id: String::new(),
            label: String::new(),
            url: "https://".to_string(),
            method_idx: 0,
            endpoint_file: "endpoints/custom.conf".to_string(),
            endpoint_file_touched: false,
            credential_file: ".config".to_string(),
            credential_key: "BEARER_TOKEN".to_string(),
            credential_key_touched: false,
            bearer_token: String::new(),
            remaining_path: String::new(),
            quota_pct_path: String::new(),
            currency: "USD".to_string(),
            cache_ttl: "120".to_string(),
            error: None,
        }
    }

    fn method(&self) -> &'static str {
        HTTP_METHODS[self.method_idx]
    }

    fn sync_derived_defaults(&mut self) {
        let trimmed = self.id.trim();
        if !self.endpoint_file_touched {
            if trimmed.is_empty() {
                self.endpoint_file = "endpoints/custom.conf".to_string();
            } else {
                self.endpoint_file = format!("endpoints/{trimmed}.conf");
            }
        }
        if !self.credential_key_touched {
            self.credential_key = default_credential_key_for_id(trimmed);
        }
    }

    fn active_buf_mut(&mut self) -> Option<&mut String> {
        match self.active_field {
            0 => Some(&mut self.id),
            1 => Some(&mut self.label),
            2 => Some(&mut self.url),
            4 => {
                self.endpoint_file_touched = true;
                Some(&mut self.endpoint_file)
            }
            5 => Some(&mut self.credential_file),
            6 => {
                self.credential_key_touched = true;
                Some(&mut self.credential_key)
            }
            7 => Some(&mut self.bearer_token),
            8 => Some(&mut self.remaining_path),
            9 => Some(&mut self.quota_pct_path),
            10 => Some(&mut self.currency),
            11 => Some(&mut self.cache_ttl),
            _ => None,
        }
    }

    fn build_submission(&self) -> Result<CustomEndpointSubmission, String> {
        let id = self.id.trim().to_string();
        if id.is_empty() {
            return Err("Endpoint ID is required".to_string());
        }
        let ttl: u64 = self
            .cache_ttl
            .trim()
            .parse()
            .map_err(|_| "Cache TTL must be a positive integer".to_string())?;
        let endpoint_file = if self.endpoint_file.trim().is_empty() {
            format!("endpoints/{id}.conf")
        } else {
            self.endpoint_file.trim().to_string()
        };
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

        let spec = CustomEndpointSpec {
            id: id.clone(),
            label: if self.label.trim().is_empty() {
                id
            } else {
                self.label.trim().to_string()
            },
            url: self.url.trim().to_string(),
            method: self.method().to_string(),
            credential_file,
            credential_key,
            currency: if self.currency.trim().is_empty() {
                "USD".to_string()
            } else {
                self.currency.trim().to_string()
            },
            remaining_path: (!self.remaining_path.trim().is_empty())
                .then(|| self.remaining_path.trim().to_string()),
            quota_remaining_percent_path: (!self.quota_pct_path.trim().is_empty())
                .then(|| self.quota_pct_path.trim().to_string()),
            cache_ttl_secs: ttl,
            ..CustomEndpointSpec::default()
        };
        spec.validate()?;

        let bearer_token =
            (!self.bearer_token.trim().is_empty()).then(|| self.bearer_token.trim().to_string());

        Ok(CustomEndpointSubmission {
            spec,
            endpoint_file,
            bearer_token,
        })
    }
}

enum Modal {
    None,
    AddAccount(AddAccountForm),
    BuildCustom(CustomEndpointForm),
    ConfirmDelete { account_id: String },
}

struct App {
    source: TuiSource,
    http: Client,
    snapshots: Vec<UsageSnapshot>,
    table_state: TableState,
    filter_provider: Option<usize>,
    loading: bool,
    last_updated: String,
    status_notice: String,
    modal: Modal,
    last_refresh_at: Instant,
    auto_refresh_secs: u64,
    tx: mpsc::UnboundedSender<BgMessage>,
}

impl App {
    fn new(source: TuiSource, http: Client, tx: mpsc::UnboundedSender<BgMessage>) -> Self {
        let mut table_state = TableState::default();
        table_state.select(Some(0));
        Self {
            source,
            http,
            snapshots: Vec::new(),
            table_state,
            filter_provider: None,
            loading: true,
            last_updated: "—".to_string(),
            status_notice: "Fetching usage across accounts...".to_string(),
            modal: Modal::None,
            last_refresh_at: Instant::now(),
            auto_refresh_secs: 60,
            tx,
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
        tokio::spawn(async move {
            let res = fetch_all_snapshots(&source, &http, force_refresh).await;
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
            "Constructing custom endpoint `{}` ({})...",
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

pub async fn run_tui(source: TuiSource, http: Client) -> Result<(), String> {
    enable_raw_mode().map_err(|e| format!("failed to enable raw mode: {e}"))?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)
        .map_err(|e| format!("failed to enter alternate screen: {e}"))?;

    let backend = CrosstermBackend::new(stdout);
    let mut terminal =
        Terminal::new(backend).map_err(|e| format!("failed to create terminal: {e}"))?;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut app = App::new(source, http, tx);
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
                BgMessage::SnapshotsLoaded(Ok((snaps, ts))) => {
                    app.snapshots = snaps;
                    app.last_updated = ts;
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
            }
        }

        if !app.loading
            && app.last_refresh_at.elapsed() >= Duration::from_secs(app.auto_refresh_secs)
        {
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
                if handle_key(app, key.code) {
                    return Ok(());
                }
            }
        }
    }
}

/// Returns `true` when the user requests to quit.
fn handle_key(app: &mut App, code: KeyCode) -> bool {
    match &mut app.modal {
        Modal::None => match code {
            KeyCode::Char('q') | KeyCode::Esc => return true,
            KeyCode::Down | KeyCode::Char('j') => app.move_selection(1),
            KeyCode::Up | KeyCode::Char('k') => app.move_selection(-1),
            KeyCode::Char('r') => app.trigger_refresh(false),
            KeyCode::Char('R') => app.trigger_refresh(true),
            KeyCode::Char('f') => app.cycle_filter(),
            KeyCode::Char('a') => app.modal = Modal::AddAccount(AddAccountForm::new()),
            KeyCode::Char('c') => app.modal = Modal::BuildCustom(CustomEndpointForm::new()),
            KeyCode::Char('d') => {
                if let Some(sel) = app.selected_snapshot() {
                    app.modal = Modal::ConfirmDelete {
                        account_id: sel.account_id.clone(),
                    };
                }
            }
            _ => {}
        },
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
        Modal::BuildCustom(form) => match code {
            KeyCode::Esc => app.modal = Modal::None,
            KeyCode::Tab | KeyCode::Down => {
                form.active_field = (form.active_field + 1) % CustomEndpointForm::FIELD_COUNT;
            }
            KeyCode::BackTab | KeyCode::Up => {
                form.active_field = if form.active_field == 0 {
                    CustomEndpointForm::FIELD_COUNT - 1
                } else {
                    form.active_field - 1
                };
            }
            KeyCode::Left | KeyCode::Right if form.active_field == 3 => {
                form.method_idx = (form.method_idx + 1) % HTTP_METHODS.len();
            }
            KeyCode::Backspace => {
                let was_id = form.active_field == 0;
                if let Some(buf) = form.active_buf_mut() {
                    buf.pop();
                }
                if was_id {
                    form.sync_derived_defaults();
                }
            }
            KeyCode::Char(c) => {
                let was_id = form.active_field == 0;
                if let Some(buf) = form.active_buf_mut() {
                    buf.push(c);
                }
                if was_id {
                    form.sync_derived_defaults();
                }
            }
            KeyCode::Enter => match form.build_submission() {
                Ok(sub) => {
                    app.modal = Modal::None;
                    app.submit_custom_endpoint(sub);
                }
                Err(e) => form.error = Some(e),
            },
            _ => {}
        },
    }
    false
}

fn draw_ui(f: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(2),
        ])
        .split(f.area());

    draw_header(f, chunks[0], app);

    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
        .split(chunks[1]);

    draw_accounts_table(f, body[0], app);
    draw_detail_panel(f, body[1], app);
    draw_footer(f, chunks[2], app);

    match &app.modal {
        Modal::None => {}
        Modal::AddAccount(form) => draw_add_modal(f, form),
        Modal::BuildCustom(form) => draw_custom_modal(f, form),
        Modal::ConfirmDelete { account_id } => draw_delete_modal(f, account_id),
    }
}

fn draw_header(f: &mut Frame, area: Rect, app: &App) {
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
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!("  {}  ", app.source.display_label())),
        Span::styled(
            format!("OK:{ok_count} "),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("ERR:{err_count} "),
            Style::default()
                .fg(if err_count > 0 {
                    Color::Red
                } else {
                    Color::DarkGray
                })
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" Filter:{filter_txt}"),
            Style::default().fg(Color::Yellow),
        ),
        Span::styled(spinner, Style::default().fg(Color::Magenta)),
        Span::styled(
            format!("  Updated: {}", app.last_updated),
            Style::default().fg(Color::DarkGray),
        ),
    ]);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));
    f.render_widget(Paragraph::new(line).block(block), area);
}

fn draw_accounts_table(f: &mut Frame, area: Rect, app: &mut App) {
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
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    )
    .bottom_margin(1);

    let rows: Vec<Row> = visible
        .iter()
        .map(|snap| {
            let (status_txt, status_color) = match snap.status {
                QueryStatus::Ok => (if snap.cached { "OK*" } else { "OK" }, Color::Green),
                QueryStatus::Error => ("ERR", Color::Red),
            };
            let metric = summarize_metric(snap);
            let reset = summarize_reset(snap);
            Row::new(vec![
                Cell::from(snap.label.clone()),
                Cell::from(snap.provider.as_str().to_string())
                    .style(Style::default().fg(Color::Gray)),
                Cell::from(status_txt).style(
                    Style::default()
                        .fg(status_color)
                        .add_modifier(Modifier::BOLD),
                ),
                Cell::from(metric),
                Cell::from(reset).style(Style::default().fg(Color::DarkGray)),
            ])
        })
        .collect();

    let widths = [
        Constraint::Percentage(21),
        Constraint::Percentage(16),
        Constraint::Length(7),
        Constraint::Percentage(35),
        Constraint::Percentage(21),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .block(
            Block::default()
                .title(" Accounts & Quotas ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Blue)),
        )
        .row_highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");

    f.render_stateful_widget(table, area, &mut app.table_state);
}

fn draw_detail_panel(f: &mut Frame, area: Rect, app: &App) {
    let mut lines: Vec<Line> = Vec::new();
    if let Some(snap) = app.selected_snapshot() {
        lines.push(Line::from(vec![
            Span::styled("ID: ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                snap.account_id.clone(),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled("Provider: ", Style::default().fg(Color::DarkGray)),
            Span::styled(snap.provider.as_str(), Style::default().fg(Color::Cyan)),
        ]));
        if let Some(plan) = &snap.plan {
            lines.push(Line::from(vec![
                Span::styled("Plan: ", Style::default().fg(Color::DarkGray)),
                Span::styled(plan.clone(), Style::default().fg(Color::Yellow)),
            ]));
        }
        lines.push(Line::from(vec![
            Span::styled("Method: ", Style::default().fg(Color::DarkGray)),
            Span::raw(snap.method.clone()),
        ]));
        lines.push(Line::from(vec![
            Span::styled("Fetched: ", Style::default().fg(Color::DarkGray)),
            Span::raw(format!(
                "{}{}",
                snap.fetched_at,
                if snap.cached { " (cached)" } else { "" }
            )),
        ]));
        lines.push(Line::raw(""));

        if let Some(err) = &snap.error {
            lines.push(Line::from(Span::styled(
                "Error:",
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(Span::styled(
                err.clone(),
                Style::default().fg(Color::Red),
            )));
        }

        if !snap.quotas.is_empty() {
            lines.push(Line::from(Span::styled(
                "Quota Windows:",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )));
            for q in &snap.quotas {
                let rem = q.remaining_percent.unwrap_or(0.0);
                let bar = render_bar(rem, 12);
                let color = if rem > 40.0 {
                    Color::Green
                } else if rem > 15.0 {
                    Color::Yellow
                } else {
                    Color::Red
                };
                let short_name: String = q.name.chars().take(20).collect();
                lines.push(Line::from(vec![
                    Span::raw(format!("  {short_name:<20} ")),
                    Span::styled(bar, Style::default().fg(color)),
                    Span::raw(format!(" {:>5.1}% left", rem)),
                ]));
                if let Some(reset) = &q.resets_at {
                    lines.push(Line::from(Span::styled(
                        format!("    resets: {reset}"),
                        Style::default().fg(Color::DarkGray),
                    )));
                }
            }
            lines.push(Line::raw(""));
        }

        if !snap.balances.is_empty() {
            lines.push(Line::from(Span::styled(
                "Balances / Spend:",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )));
            for b in &snap.balances {
                let mut parts = Vec::new();
                if let Some(r) = b.remaining {
                    parts.push(format!("rem {r:.2} {}", b.currency));
                }
                if let Some(u) = b.used {
                    parts.push(format!("used {u:.2} {}", b.currency));
                }
                if let Some(t) = b.total {
                    parts.push(format!("total {t:.2} {}", b.currency));
                }
                if let Some(p) = &b.period {
                    parts.push(format!("({p})"));
                }
                lines.push(Line::from(format!("  • {}", parts.join(" | "))));
            }
            lines.push(Line::raw(""));
        }

        if let Some(tok) = &snap.tokens {
            lines.push(Line::from(Span::styled(
                "Token Usage:",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(format!(
                "  In: {}   Out: {}",
                tok.input_tokens, tok.output_tokens
            )));
            if let Some(cached) = tok.cached_input_tokens {
                lines.push(Line::from(format!("  Cached In: {cached}")));
            }
            if let Some(reqs) = tok.requests {
                lines.push(Line::from(format!("  Requests: {reqs}")));
            }
        }
    } else {
        lines.push(Line::from(Span::styled(
            "No accounts configured yet.",
            Style::default().fg(Color::Yellow),
        )));
        lines.push(Line::raw(
            "Press [a] to add a built-in provider or [c] to construct a custom endpoint.",
        ));
    }

    let panel = Paragraph::new(lines)
        .block(
            Block::default()
                .title(" Details ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::DarkGray)),
        )
        .wrap(Wrap { trim: false });
    f.render_widget(panel, area);
}

fn draw_footer(f: &mut Frame, area: Rect, app: &App) {
    let keys = Line::from(vec![
        Span::styled(" [j/k]", Style::default().fg(Color::Cyan)),
        Span::raw(" Nav  "),
        Span::styled("[r/R]", Style::default().fg(Color::Cyan)),
        Span::raw(" Refresh  "),
        Span::styled("[a]", Style::default().fg(Color::Green)),
        Span::raw(" Add  "),
        Span::styled("[c]", Style::default().fg(Color::Magenta)),
        Span::raw(" Custom Endpoint  "),
        Span::styled("[d]", Style::default().fg(Color::Red)),
        Span::raw(" Delete  "),
        Span::styled("[f]", Style::default().fg(Color::Yellow)),
        Span::raw(" Filter  "),
        Span::styled("[q]", Style::default().fg(Color::Cyan)),
        Span::raw(" Quit"),
    ]);
    let status = Line::from(Span::styled(
        format!(" {}", app.status_notice),
        Style::default().fg(Color::DarkGray),
    ));
    f.render_widget(Paragraph::new(vec![keys, status]), area);
}

fn draw_add_modal(f: &mut Frame, form: &AddAccountForm) {
    let popup = centered_rect(68, 65, f.area());
    f.render_widget(Clear, popup);

    let field_row = |idx: usize, title: &str, value: String| {
        let active = form.active_field == idx;
        let prefix = if active { "▸ " } else { "  " };
        let style = if active {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White)
        };
        Line::from(vec![
            Span::styled(format!("{prefix}{title:<14}: "), style),
            Span::styled(
                value,
                if active {
                    Style::default().fg(Color::Cyan)
                } else {
                    Style::default().fg(Color::Gray)
                },
            ),
        ])
    };

    let mut lines = vec![
        Line::raw(""),
        field_row(0, "Account ID", form.id.clone()),
        field_row(
            1,
            "Provider",
            format!("◀ {} ▶", form.provider().as_str()),
        ),
        field_row(2, "Label", form.label.clone()),
        field_row(3, "Auth Key", form.auth_key.clone()),
        field_row(4, "Auth Value", form.auth_value.clone()),
        field_row(5, "Cache TTL (s)", form.cache_ttl.clone()),
        Line::raw(""),
        Line::from(Span::styled(
            "  Tip: Use `env:VAR` or `.config:KEY` in Auth Value (or press [c] on main view for Custom Wizard).",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "  [Tab/↑↓] Field   [←/→] Change Provider   [Enter] Save   [Esc] Cancel",
            Style::default().fg(Color::Cyan),
        )),
    ];

    if let Some(err) = &form.error {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!("  Error: {err}"),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )));
    }

    let modal = Paragraph::new(lines)
        .block(
            Block::default()
                .title(" Add / Update Account ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Green)),
        )
        .wrap(Wrap { trim: false });
    f.render_widget(modal, popup);
}

fn draw_custom_modal(f: &mut Frame, form: &CustomEndpointForm) {
    let popup = centered_rect(74, 82, f.area());
    f.render_widget(Clear, popup);

    let field_row = |idx: usize, title: &str, value: String| {
        let active = form.active_field == idx;
        let prefix = if active { "▸ " } else { "  " };
        let style = if active {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White)
        };
        Line::from(vec![
            Span::styled(format!("{prefix}{title:<16}: "), style),
            Span::styled(
                value,
                if active {
                    Style::default().fg(Color::Cyan)
                } else {
                    Style::default().fg(Color::Gray)
                },
            ),
        ])
    };

    let masked_token = if form.bearer_token.is_empty() {
        "(leave blank to read existing key in .config)".to_string()
    } else {
        "•".repeat(form.bearer_token.chars().count().min(36))
    };

    let bal_hint = if form.remaining_path.is_empty() && form.active_field != 8 {
        "(auto-detect)".to_string()
    } else {
        form.remaining_path.clone()
    };
    let quota_hint = if form.quota_pct_path.is_empty() && form.active_field != 9 {
        "(auto-detect)".to_string()
    } else {
        form.quota_pct_path.clone()
    };

    let mut lines = vec![
        Line::raw(""),
        field_row(0, "Endpoint ID", form.id.clone()),
        field_row(1, "Label", form.label.clone()),
        field_row(2, "Endpoint URL", form.url.clone()),
        field_row(3, "HTTP Method", format!("◀ {} ▶", form.method())),
        field_row(4, "Plain Config", form.endpoint_file.clone()),
        field_row(5, ".config File", form.credential_file.clone()),
        field_row(6, ".config Key", form.credential_key.clone()),
        field_row(7, "Bearer Token", masked_token),
        field_row(8, "Balance Path", bal_hint),
        field_row(9, "Quota % Path", quota_hint),
        field_row(10, "Currency", form.currency.clone()),
        field_row(11, "Cache TTL (s)", form.cache_ttl.clone()),
        Line::raw(""),
        Line::from(Span::styled(
            "  Writes plain-text `key = value` endpoint config & sends `Authorization: Bearer` from `.config`.",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "  [Tab/↑↓] Field   [←/→] GET/POST   [Enter] Construct & Save   [Esc] Cancel",
            Style::default().fg(Color::Magenta),
        )),
    ];

    if let Some(err) = &form.error {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!("  Error: {err}"),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )));
    }

    let modal = Paragraph::new(lines)
        .block(
            Block::default()
                .title(" Construct Custom Endpoint (Plain-Text + .config Bearer) ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Magenta)),
        )
        .wrap(Wrap { trim: false });
    f.render_widget(modal, popup);
}

fn draw_delete_modal(f: &mut Frame, account_id: &str) {
    let popup = centered_rect(50, 25, f.area());
    f.render_widget(Clear, popup);
    let text = vec![
        Line::raw(""),
        Line::from(format!("  Delete account `{account_id}`?")),
        Line::raw(""),
        Line::from(Span::styled(
            "  [y / Enter] Confirm    [n / Esc] Cancel",
            Style::default().fg(Color::Red),
        )),
    ];
    let modal = Paragraph::new(text).block(
        Block::default()
            .title(" Confirm Delete ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Red)),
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

fn render_bar(remaining_pct: f64, width: usize) -> String {
    let clamped = remaining_pct.clamp(0.0, 100.0);
    let filled = ((clamped / 100.0) * width as f64).round() as usize;
    let empty = width.saturating_sub(filled);
    format!("[{}{}]", "█".repeat(filled), "░".repeat(empty))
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

fn summarize_metric(snap: &UsageSnapshot) -> String {
    if let Some(q) = primary_quota(snap) {
        if let Some(rem) = q.remaining_percent {
            return format!("{} {:>4.0}% left", render_bar(rem, 8), rem);
        }
        if let (Some(u), Some(l)) = (q.used, q.limit) {
            return format!("{u:.0}/{l:.0}");
        }
    }
    if let Some(b) = snap.balances.first() {
        let is_int_unit = matches!(b.currency.as_str(), "POINTS" | "AI_CREDITS");
        if let Some(rem) = b.remaining {
            return if is_int_unit && rem.fract() == 0.0 {
                format!("{rem:.0} {} rem", b.currency)
            } else {
                format!("{rem:.2} {} rem", b.currency)
            };
        }
        if let Some(used) = b.used {
            return if is_int_unit && used.fract() == 0.0 {
                format!("{used:.0} {} spent", b.currency)
            } else {
                format!("{used:.2} {} spent", b.currency)
            };
        }
    }
    if let Some(t) = &snap.tokens {
        if let Some(reqs) = t.requests {
            return format!("{reqs} reqs");
        }
        return format!("{} tok", t.input_tokens + t.output_tokens);
    }
    if snap.error.is_some() {
        return "failed".to_string();
    }
    "—".to_string()
}

fn summarize_reset(snap: &UsageSnapshot) -> String {
    if let Some(q) = primary_quota(snap) {
        if let Some(r) = &q.resets_at {
            if r.len() >= 16 && r.as_bytes()[10] == b'T' {
                return format!("{} {}", &r[5..10], &r[11..16]);
            }
            return r.chars().take(12).collect();
        }
    }
    if let Some(b) = snap.balances.first() {
        if let Some(p) = &b.period {
            return p.clone();
        }
    }
    "—".to_string()
}

async fn fetch_all_snapshots(
    source: &TuiSource,
    http: &Client,
    force_refresh: bool,
) -> Result<(Vec<UsageSnapshot>, String), String> {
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
            let snaps = items.into_iter().map(|(_, s)| s).collect();
            Ok((snaps, now_rfc3339()))
        }
        TuiSource::Remote { base_url, api_key } => {
            let url = format!(
                "{}/api/usage?refresh={}",
                base_url.trim_end_matches('/'),
                force_refresh
            );
            let mut req = http.get(&url);
            if let Some(key) = api_key {
                req = req.bearer_auth(key);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| format!("GET {url} failed: {e}"))?;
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
            Ok((snaps, queried_at))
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
        TuiSource::Remote { base_url, api_key } => {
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
        TuiSource::Remote { base_url, api_key } => {
            let payload = json!({
                "id": sub.spec.id,
                "label": sub.spec.label,
                "url": sub.spec.url,
                "method": sub.spec.method,
                "endpoint_file": sub.endpoint_file,
                "credential_file": sub.spec.credential_file,
                "credential_key": sub.spec.credential_key,
                "bearer_token": sub.bearer_token,
                "currency": sub.spec.currency,
                "remaining_path": sub.spec.remaining_path,
                "quota_remaining_percent_path": sub.spec.quota_remaining_percent_path,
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
        TuiSource::Remote { base_url, api_key } => {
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
