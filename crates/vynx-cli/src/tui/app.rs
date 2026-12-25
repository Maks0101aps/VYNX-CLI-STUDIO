//! Состояние TUI и обработка клавиш без привязки к терминалу (удобно тестировать).
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use tokio::sync::watch;
use vynx_agents::{AgentEvent, ProviderStatus, RunEvent, strip_ansi};

use super::input::TextInput;
use crate::commands::{canonical_project, provider_cfg};
use crate::render::{display_path, short_text};
use vynx_core::config::{
    GlobalConfig, ProjectConfig, ProviderConfig, TeamStepConfig, global_config_path,
    load_global_config, load_project_config, project_config_path, resolved_providers,
    save_project_config,
};
use vynx_core::trust::{self, TrustState, TrustStore};
use vynx_core::worktree;
use vynx_core::{
    AccessMode, MergeStrategy, ProviderId, RunKind, RunRecord, RunStatus, RunStore, StepRecord,
    VynxError, format_duration, new_run_id,
};

pub const MENU_COUNT: usize = 9;

pub const MENU_LABELS: [&str; MENU_COUNT] = [
    "Один агент · чат",
    "Команда агентов",
    "Диагностика",
    "Модели и роли",
    "История задач",
    "Доверие проекту",
    "Статистика токенов",
    "Проверка доступа",
    "Смена проекта",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartTab {
    Home,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Sidebar,
    Content,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunPurpose {
    Chat,
    Team,
    AccessCheck(ProviderId),
}

#[derive(Debug, Clone)]
pub struct RunSpec {
    pub id: String,
    pub purpose: RunPurpose,
    pub project: PathBuf,
    pub configs: BTreeMap<ProviderId, ProviderConfig>,
    /// Пусто для одиночного запуска; иначе план цепочки.
    pub team: Vec<TeamStepConfig>,
    pub task: String,
    pub provider: ProviderId,
    pub model: Option<String>,
    pub access: AccessMode,
    /// Изолированный запуск в worktree (одиночный агент или параллельная команда).
    pub isolated: bool,
    /// Независимые шаги команды параллельно.
    pub parallel: bool,
    /// Максимум одновременно выполняемых шагов.
    pub jobs: usize,
    /// Стратегия сведения результатов worktree.
    pub merge: MergeStrategy,
    pub cancel: watch::Receiver<bool>,
    /// Отмена одного шага: `Some(номер шага с 1)`.
    pub cancel_step: watch::Receiver<Option<usize>>,
}

#[derive(Debug)]
pub enum AppCommand {
    RefreshProbes,
    StartRun(RunSpec),
    Quit,
}

#[derive(Debug)]
pub enum TuiMsg {
    ProbeFinished(Box<ProviderStatus>),
    RunPrepared {
        run_id: String,
    },
    StepStarted {
        run_id: String,
        index: usize,
    },
    StepFinished {
        run_id: String,
        step: Box<StepRecord>,
    },
    RunEvent {
        run_id: String,
        event: RunEvent,
    },
    RunCompleted {
        run_id: String,
        record: Box<RunRecord>,
        exec_error: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub enum ProbeView {
    Checking,
    Done(Box<ProviderStatus>),
}

impl ProbeView {
    pub fn status(&self) -> Option<&ProviderStatus> {
        match self {
            ProbeView::Checking => None,
            ProbeView::Done(status) => Some(status),
        }
    }

    pub fn is_ready(&self) -> bool {
        self.status().is_some_and(|s| s.available)
    }

    pub fn badge(&self) -> String {
        match self {
            ProbeView::Checking => "проверка…".to_string(),
            ProbeView::Done(s) if s.available => {
                format!("готов · {}", s.version.as_deref().unwrap_or("версия ?"))
            }
            ProbeView::Done(_) => "недоступен".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatMsgKind {
    User,
    Agent(ProviderId),
    System,
    Error,
}

#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub title: String,
    pub kind: ChatMsgKind,
    pub body: String,
    pub meta: String,
}

#[derive(Debug, Clone)]
pub struct StepLive {
    pub agent: ProviderId,
    pub status: RunStatus,
    pub duration_ms: Option<u64>,
    pub started: Option<Instant>,
    pub last_activity: String,
}

#[derive(Debug)]
pub struct ActiveRun {
    pub id: String,
    pub purpose: RunPurpose,
    pub cancel_tx: watch::Sender<bool>,
    /// Отмена одного шага (номер шага с 1; `None` — сбросить выбор).
    pub step_cancel_tx: watch::Sender<Option<usize>>,
    pub parallel: bool,
    /// Выбранный шаг для отмены/подсветки в параллельном режиме.
    pub selected_step: usize,
    pub started: Instant,
    pub preflight: bool,
    pub current_step: usize,
    pub steps: Vec<StepLive>,
    pub feed: VecDeque<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelTarget {
    Session,
    ProjectConfig,
}

#[derive(Debug, Clone)]
pub struct ModelChoice {
    pub label: String,
    pub detail: String,
    pub value: Option<String>,
    pub manual: bool,
}

#[derive(Debug, Clone)]
pub struct ModelPicker {
    pub provider: ProviderId,
    pub target: ModelTarget,
    pub filter: String,
    pub selected: usize,
    pub manual_mode: bool,
    pub manual_input: TextInput,
}

impl ModelPicker {
    pub fn new(provider: ProviderId, target: ModelTarget) -> Self {
        Self {
            provider,
            target,
            filter: String::new(),
            selected: 0,
            manual_mode: false,
            manual_input: TextInput::default(),
        }
    }

    pub fn all_choices(&self) -> Vec<ModelChoice> {
        let default_label = match self.target {
            ModelTarget::Session => "Авто · модель из конфига проекта",
            ModelTarget::ProjectConfig => "По умолчанию · выбор CLI",
        };
        let mut out = vec![ModelChoice {
            label: default_label.into(),
            detail: "не передавать --model".into(),
            value: None,
            manual: false,
        }];
        for (model, detail) in presets_for(self.provider) {
            out.push(ModelChoice {
                label: model.to_string(),
                detail: detail.to_string(),
                value: Some(model.to_string()),
                manual: false,
            });
        }
        out.push(ModelChoice {
            label: "Ввести модель вручную…".to_string(),
            detail: match self.provider {
                ProviderId::Codex => "точный ID модели из `codex`".into(),
                ProviderId::Gemini => "например, ID из команды /model в Gemini".into(),
                ProviderId::Opencode => {
                    "формат provider/model (например anthropic/claude-sonnet-5-5)".into()
                }
            },
            value: None,
            manual: true,
        });
        out
    }

    pub fn filtered_choices(&self) -> Vec<ModelChoice> {
        let needle = self.filter.trim().to_lowercase();
        self.all_choices()
            .into_iter()
            .filter(|choice| {
                choice.manual
                    || needle.is_empty()
                    || choice.label.to_lowercase().contains(&needle)
                    || choice.detail.to_lowercase().contains(&needle)
            })
            .collect()
    }

    pub fn hint(&self) -> &'static str {
        match self.provider {
            ProviderId::Codex => {
                "Полный список моделей вашего аккаунта показывает /model внутри Codex CLI."
            }
            ProviderId::Gemini => {
                "Варианты из документации Gemini CLI. Доступность зависит от аккаунта."
            }
            ProviderId::Opencode => {
                "Формат provider/model. Подключённые провайдеры и модели: /models в OpenCode."
            }
        }
    }
}

fn presets_for(provider: ProviderId) -> &'static [(&'static str, &'static str)] {
    match provider {
        ProviderId::Codex => &[("gpt-6.2-sol", "пример из документации Codex CLI")],
        ProviderId::Gemini => &[
            (
                "gemini-3-pro-preview",
                "Pro · сложные задачи (Gemini CLI docs)",
            ),
            (
                "gemini-3-flash-preview",
                "Flash · быстрые задачи (Gemini CLI docs)",
            ),
            ("gemini-2.5-pro", "Gemini 2.5 Pro (Gemini CLI docs)"),
            ("gemini-2.5-flash", "Gemini 2.5 Flash (Gemini CLI docs)"),
        ],
        ProviderId::Opencode => &[
            (
                "anthropic/claude-sonnet-5-5",
                "пример из документации OpenCode",
            ),
            ("openai/gpt-6.1-sol", "пример из документации OpenCode"),
        ],
    }
}

#[derive(Debug, Clone)]
pub enum ConfirmAction {
    GrantTrust,
    RevokeTrust,
    AccessCheck(ProviderId),
}

#[derive(Debug, Clone)]
pub enum Modal {
    Help,
    Model(ModelPicker),
    Confirm {
        title: String,
        lines: Vec<String>,
        action: ConfirmAction,
    },
    /// Просмотр diff и конфликтов запуска (история / команда).
    Diff {
        title: String,
        lines: Vec<String>,
        scroll: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingRow {
    Model(ProviderId),
    StepAgent(usize),
    StepAccess(usize),
    Save,
}

pub struct ChatState {
    pub messages: Vec<ChatMessage>,
    pub input: TextInput,
    pub history: Vec<String>,
    pub history_idx: Option<usize>,
    pub provider: ProviderId,
    pub model_override: Option<String>,
    pub model_is_override: bool,
    pub access: AccessMode,
    /// Запускать одиночного агента в изолированном worktree.
    pub isolated: bool,
    pub scroll: usize,
    pub stick_bottom: bool,
}

pub struct App {
    pub project: PathBuf,
    pub project_cfg: ProjectConfig,
    pub config_original: Option<Vec<u8>>,
    pub dirty_config: bool,
    pub configs: BTreeMap<ProviderId, ProviderConfig>,
    pub probes: BTreeMap<ProviderId, ProbeView>,
    pub trust_state: TrustState,
    pub trust_store_path: PathBuf,
    pub run_store: RunStore,
    pub selected: usize,
    pub focus: Focus,
    pub modal: Option<Modal>,
    pub active_run: Option<ActiveRun>,
    pub last_record: Option<RunRecord>,
    pub tick: usize,
    pub toast: Option<(String, bool, Instant)>,
    pub should_quit: bool,
    pub chat: ChatState,
    pub team_input: TextInput,
    /// Запускать команду параллельно в отдельных worktree.
    pub team_parallel: bool,
    /// Стратегия сведения результатов worktree для команды.
    pub team_merge: MergeStrategy,
    pub team_transcript: Vec<ChatMessage>,
    pub team_scroll: usize,
    pub settings_index: usize,
    pub history: Vec<RunRecord>,
    pub history_selected: usize,
    pub history_all_projects: bool,
    pub history_scroll: usize,
    pub access_provider: ProviderId,
    pub access_result: Option<(RunStatus, String, String)>,
    pub project_input: TextInput,
}

impl App {
    pub fn new(project: PathBuf, start_tab: StartTab) -> Result<Self, VynxError> {
        Self::with_stores(
            project,
            start_tab,
            trust::trust_store_path(),
            RunStore::from_env(),
        )
    }

    pub fn with_stores(
        project: PathBuf,
        start_tab: StartTab,
        trust_store_path: PathBuf,
        run_store: RunStore,
    ) -> Result<Self, VynxError> {
        let (project_cfg, configs, config_original, trust_state) =
            load_project_bundle(&project, &trust_store_path)?;
        let mut probes = BTreeMap::new();
        for id in ProviderId::ALL {
            probes.insert(id, ProbeView::Checking);
        }
        let access = project_cfg.default_access.unwrap_or(AccessMode::ReadOnly);
        let selected = if start_tab == StartTab::Settings {
            3
        } else {
            0
        };
        let chat_messages = vec![ChatMessage {
            title: "VYNX".into(),
            kind: ChatMsgKind::System,
            body: "Интерактивный чат агентов. Введите задачу и нажмите Enter. Tab — смена агента, \
                   /model — выбор модели, /access — режим доступа, F1 — все горячие клавиши."
                .into(),
            meta: String::new(),
        }];
        Ok(Self {
            project: project.clone(),
            project_cfg,
            config_original,
            dirty_config: false,
            configs,
            probes,
            trust_state,
            trust_store_path,
            run_store,
            selected,
            focus: Focus::Content,
            modal: None,
            active_run: None,
            last_record: None,
            tick: 0,
            toast: None,
            should_quit: false,
            chat: ChatState {
                messages: chat_messages,
                input: TextInput::default(),
                history: Vec::new(),
                history_idx: None,
                provider: ProviderId::Codex,
                model_override: None,
                model_is_override: false,
                access,
                isolated: false,
                scroll: 0,
                stick_bottom: true,
            },
            team_input: TextInput::default(),
            team_parallel: false,
            team_merge: MergeStrategy::Auto,
            team_transcript: Vec::new(),
            team_scroll: 0,
            settings_index: 0,
            history: Vec::new(),
            history_selected: 0,
            history_all_projects: false,
            history_scroll: 0,
            access_provider: ProviderId::Codex,
            access_result: None,
            project_input: TextInput::new(display_path(&project)),
        })
    }

    pub fn toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some((message.into(), is_error, Instant::now()));
    }

    pub fn active_toast(&self) -> Option<&(String, bool, Instant)> {
        match &self.toast {
            Some(item) if item.2.elapsed() < Duration::from_secs(10) => Some(item),
            _ => None,
        }
    }

    pub fn refresh_probes_state(&mut self) {
        for view in self.probes.values_mut() {
            *view = ProbeView::Checking;
        }
    }

    pub fn refresh_trust(&mut self) {
        let store = trust::load_trust_store(&self.trust_store_path).unwrap_or_default();
        self.trust_state = trust::evaluate_trust(&self.project, &self.project_cfg, &store);
    }

    pub fn reload_history(&mut self) {
        match self.run_store.list() {
            Ok(mut records) => {
                if !self.history_all_projects {
                    let path = self.project.to_string_lossy().into_owned();
                    records.retain(|r| r.project.path == path);
                }
                records.truncate(100);
                self.history = records;
                if self.history_selected >= self.history.len() {
                    self.history_selected = self.history.len().saturating_sub(1);
                }
            }
            Err(err) => self.toast(format!("Не удалось прочитать историю: {err}"), true),
        }
    }

    pub fn settings_rows(&self) -> Vec<SettingRow> {
        let mut rows = Vec::new();
        for provider in ProviderId::ALL {
            rows.push(SettingRow::Model(provider));
        }
        for (index, _) in self.project_cfg.effective_team().iter().enumerate() {
            rows.push(SettingRow::StepAgent(index));
            rows.push(SettingRow::StepAccess(index));
        }
        rows.push(SettingRow::Save);
        rows
    }

    pub fn effective_chat_model(&self) -> Option<String> {
        if self.chat.model_is_override {
            self.chat.model_override.clone()
        } else {
            provider_cfg(&self.configs, self.chat.provider).model
        }
    }

    pub fn project_display(&self) -> String {
        display_path(&self.project)
    }

    pub fn is_input_focused(&self) -> bool {
        if self.modal.is_some() {
            return true;
        }
        if self.focus != Focus::Content {
            return false;
        }
        matches!(self.selected, 0 | 1 | 8)
    }

    pub fn switch_menu(&mut self, index: usize) {
        if index >= MENU_COUNT {
            return;
        }
        self.selected = index;
        if index == 8 {
            self.project_input = TextInput::new(self.project_display());
        }
        if matches!(index, 0 | 1 | 8) {
            self.focus = Focus::Content;
        }
        if index == 4 || index == 6 {
            self.reload_history();
        }
        if index == 5 {
            self.refresh_trust();
        }
    }

    // -----------------------------------------------------------------------
    // Верхнеуровневый обработчик клавиш
    // -----------------------------------------------------------------------

    pub fn handle_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        if key.kind != KeyEventKind::Press {
            return Vec::new();
        }
        self.tick = self.tick.wrapping_add(1);

        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            if self.active_run.is_some() {
                return self.cancel_active_run();
            }
            self.should_quit = true;
            return vec![AppCommand::Quit];
        }
        if key.code == KeyCode::F(5) {
            self.refresh_probes_state();
            self.refresh_trust();
            self.reload_history();
            self.toast("Обновляю статусы агентов и историю…", false);
            return vec![AppCommand::RefreshProbes];
        }

        if self.modal.is_some() {
            return self.handle_modal_key(key);
        }
        if key.code == KeyCode::F(1) {
            self.modal = Some(Modal::Help);
            return Vec::new();
        }

        if key.modifiers.contains(KeyModifiers::ALT)
            && let KeyCode::Char(ch) = key.code
            && let Some(digit) = ch.to_digit(10)
            && (1..=9).contains(&digit)
        {
            self.switch_menu((digit - 1) as usize);
            return Vec::new();
        }

        if !self.is_input_focused()
            && key.modifiers.is_empty()
            && let KeyCode::Char(ch) = key.code
            && let Some(digit) = ch.to_digit(10)
            && (1..=9).contains(&digit)
        {
            self.switch_menu((digit - 1) as usize);
            return Vec::new();
        }
        if !self.is_input_focused()
            && key.modifiers.difference(KeyModifiers::SHIFT).is_empty()
            && matches!(key.code, KeyCode::Char('?'))
        {
            self.modal = Some(Modal::Help);
            return Vec::new();
        }

        if self.focus == Focus::Sidebar {
            return self.handle_sidebar_key(key);
        }

        if self.active_run.is_some() && key.code == KeyCode::Esc {
            return self.cancel_active_run();
        }

        match self.selected {
            0 => self.handle_chat_key(key),
            1 => self.handle_team_key(key),
            2 => self.handle_diagnostics_key(key),
            3 => self.handle_settings_key(key),
            4 => self.handle_history_key(key),
            5 => self.handle_trust_key(key),
            6 => self.handle_usage_key(key),
            7 => self.handle_access_key(key),
            8 => self.handle_project_switch_key(key),
            _ => Vec::new(),
        }
    }

    fn handle_sidebar_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        match key.code {
            KeyCode::Up => self.selected = (self.selected + MENU_COUNT - 1) % MENU_COUNT,
            KeyCode::Down => self.selected = (self.selected + 1) % MENU_COUNT,
            KeyCode::Enter | KeyCode::Right | KeyCode::Tab => {
                self.focus = Focus::Content;
            }
            KeyCode::Char('q') | KeyCode::Esc if key.modifiers.is_empty() => {
                if self.active_run.is_some() {
                    self.toast(
                        "Сначала остановите текущий запуск (Esc) или дождитесь его завершения",
                        true,
                    );
                } else {
                    self.should_quit = true;
                    return vec![AppCommand::Quit];
                }
            }
            _ => {}
        }
        Vec::new()
    }

    // -----------------------------------------------------------------------
    // 1. Чат с одним агентом
    // -----------------------------------------------------------------------

    fn handle_chat_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        match key.code {
            KeyCode::Esc | KeyCode::BackTab => {
                self.focus = Focus::Sidebar;
                Vec::new()
            }
            KeyCode::Tab => {
                let pos = ProviderId::ALL
                    .iter()
                    .position(|p| *p == self.chat.provider)
                    .unwrap_or(0);
                let next = if key.modifiers.contains(KeyModifiers::SHIFT) {
                    (pos + ProviderId::ALL.len() - 1) % ProviderId::ALL.len()
                } else {
                    (pos + 1) % ProviderId::ALL.len()
                };
                self.chat.provider = ProviderId::ALL[next];
                self.chat.model_is_override = false;
                Vec::new()
            }
            KeyCode::F(2) => {
                self.open_session_model_picker();
                Vec::new()
            }
            KeyCode::Up => {
                self.chat_history_prev();
                Vec::new()
            }
            KeyCode::Down => {
                self.chat_history_next();
                Vec::new()
            }
            KeyCode::PageUp => {
                self.chat.stick_bottom = false;
                self.chat.scroll = self.chat.scroll.saturating_add(8);
                Vec::new()
            }
            KeyCode::PageDown => {
                self.chat.scroll = self.chat.scroll.saturating_sub(8);
                if self.chat.scroll == 0 {
                    self.chat.stick_bottom = true;
                }
                Vec::new()
            }
            KeyCode::Char('i') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.chat.isolated = !self.chat.isolated;
                self.toast(
                    if self.chat.isolated {
                        "Изолированный запуск: worktree (нужен чистый git-репозиторий)"
                    } else {
                        "Обычный запуск: рабочая копия проекта"
                    },
                    false,
                );
                Vec::new()
            }
            KeyCode::Enter => {
                if self.chat.input.text.trim().eq_ignore_ascii_case("/model") {
                    self.chat.input.clear();
                    self.open_session_model_picker();
                    return Vec::new();
                }
                self.submit_chat()
            }
            KeyCode::Backspace => {
                self.chat.input.backspace();
                Vec::new()
            }
            KeyCode::Delete => {
                self.chat.input.delete();
                Vec::new()
            }
            KeyCode::Left => {
                self.chat.input.move_left();
                Vec::new()
            }
            KeyCode::Right => {
                self.chat.input.move_right();
                Vec::new()
            }
            KeyCode::Home => {
                self.chat.input.home();
                Vec::new()
            }
            KeyCode::End => {
                self.chat.input.end();
                Vec::new()
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.chat.input.insert_char(ch);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn open_session_model_picker(&mut self) {
        self.modal = Some(Modal::Model(ModelPicker::new(
            self.chat.provider,
            ModelTarget::Session,
        )));
    }

    fn chat_history_prev(&mut self) {
        if self.chat.history.is_empty() {
            return;
        }
        let next = match self.chat.history_idx {
            None => self.chat.history.len() - 1,
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.chat.history_idx = Some(next);
        let text = self.chat.history[next].clone();
        self.chat.input.set_text(&text);
    }

    fn chat_history_next(&mut self) {
        let Some(i) = self.chat.history_idx else {
            return;
        };
        if i + 1 < self.chat.history.len() {
            self.chat.history_idx = Some(i + 1);
            let text = self.chat.history[i + 1].clone();
            self.chat.input.set_text(&text);
        } else {
            self.chat.history_idx = None;
            self.chat.input.clear();
        }
    }

    pub fn submit_chat(&mut self) -> Vec<AppCommand> {
        if self.active_run.is_some() {
            self.toast("Агент уже выполняет задачу. Esc — остановить его.", true);
            return Vec::new();
        }
        let text = self.chat.input.text.trim().to_string();
        if text.is_empty() {
            return Vec::new();
        }
        if let Err(err) = self.ensure_trusted() {
            self.chat.input.clear();
            self.push_chat(ChatMessage {
                title: "Доступ ограничен".into(),
                kind: ChatMsgKind::Error,
                body: err.clone(),
                meta: "Пункт 6 · Доверие проекту".into(),
            });
            self.toast(err, true);
            return Vec::new();
        }
        self.chat.input.clear();
        self.chat.history_idx = None;
        self.chat.stick_bottom = true;
        self.chat.scroll = 0;

        if text.starts_with('/') {
            return self.run_slash_command(&text);
        }

        self.push_user_chat(&text);
        self.chat.history.push(text.clone());
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (step_cancel_tx, step_cancel_rx) = watch::channel(None);
        let spec = RunSpec {
            id: new_run_id(),
            purpose: RunPurpose::Chat,
            project: self.project.clone(),
            configs: self.configs.clone(),
            team: Vec::new(),
            task: text,
            provider: self.chat.provider,
            model: self.effective_chat_model(),
            access: self.chat.access,
            isolated: self.chat.isolated,
            parallel: false,
            jobs: 1,
            merge: MergeStrategy::Auto,
            cancel: cancel_rx,
            cancel_step: step_cancel_rx,
        };
        self.begin_active_run(&spec, cancel_tx, step_cancel_tx);
        vec![AppCommand::StartRun(spec)]
    }

    fn run_slash_command(&mut self, text: &str) -> Vec<AppCommand> {
        let (cmd, rest) = text
            .split_once(char::is_whitespace)
            .map(|(a, b)| (a, b.trim()))
            .unwrap_or((text, ""));
        match cmd {
            "/help" => self.modal = Some(Modal::Help),
            "/clear" => self.chat.messages.clear(),
            "/model" => {
                if rest.is_empty() {
                    self.open_session_model_picker();
                } else if rest == "auto" || rest == "reset" {
                    self.chat.model_is_override = false;
                    self.chat.model_override = None;
                    self.toast("Модель чата: из конфига проекта", false);
                } else {
                    self.chat.model_override = Some(rest.to_string());
                    self.chat.model_is_override = true;
                    self.toast(format!("Модель чата: {rest}"), false);
                }
            }
            "/agent" => match ProviderId::from_str(rest) {
                Ok(provider) => {
                    self.chat.provider = provider;
                    self.chat.model_is_override = false;
                    self.toast(format!("Агент чата: {}", provider.title()), false);
                }
                Err(err) => self.toast(err, true),
            },
            "/access" => match AccessMode::from_str(rest) {
                Ok(mode) => {
                    self.chat.access = mode;
                    self.toast(format!("Доступ чата: {}", mode.label_ru()), false);
                }
                Err(err) => self.toast(err, true),
            },
            "/isolated" => {
                let next = match rest.to_ascii_lowercase().as_str() {
                    "" => !self.chat.isolated,
                    "on" | "1" | "true" | "вкл" => true,
                    "off" | "0" | "false" | "выкл" => false,
                    _ => {
                        self.toast("Использование: /isolated [on|off]", true);
                        return Vec::new();
                    }
                };
                self.chat.isolated = next;
                self.toast(
                    if next {
                        "Изолированный запуск: worktree (нужен чистый git-репозиторий)"
                    } else {
                        "Обычный запуск: рабочая копия проекта"
                    },
                    false,
                );
            }
            "/team" => {
                if rest.is_empty() {
                    self.selected = 1;
                    self.focus = Focus::Content;
                    self.toast("Раздел «Команда агентов»: введите задачу", false);
                } else {
                    self.selected = 1;
                    self.focus = Focus::Content;
                    self.team_input.set_text(rest);
                    return self.submit_team();
                }
            }
            _ => {
                self.push_chat(ChatMessage {
                    title: "Неизвестная команда".into(),
                    kind: ChatMsgKind::System,
                    body: "Доступны: /model [имя|auto], /agent <codex|gemini|opencode>, \
                           /access <read-only|workspace-write|full-access>, \
                           /isolated [on|off], /team <задача>, /clear, /help"
                        .into(),
                    meta: String::new(),
                });
            }
        }
        Vec::new()
    }

    fn push_user_chat(&mut self, text: &str) {
        self.push_chat(ChatMessage {
            title: "Вы".into(),
            kind: ChatMsgKind::User,
            body: text.to_string(),
            meta: format!(
                "{} · {} · {}{}",
                self.chat.provider.title(),
                self.effective_chat_model()
                    .unwrap_or_else(|| "модель CLI".into()),
                self.chat.access.as_str(),
                if self.chat.isolated {
                    " · worktree"
                } else {
                    ""
                }
            ),
        });
    }

    fn push_chat(&mut self, msg: ChatMessage) {
        self.chat.messages.push(msg);
        if self.chat.messages.len() > 300 {
            self.chat.messages.drain(..self.chat.messages.len() - 300);
        }
    }

    // -----------------------------------------------------------------------
    // 2. Команда агентов
    // -----------------------------------------------------------------------

    fn handle_team_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('p') | KeyCode::Char('P') => {
                    self.team_parallel = !self.team_parallel;
                    self.toast(
                        if self.team_parallel {
                            "Команда: параллельно в отдельных worktree (нужен чистый git-репозиторий)"
                        } else {
                            "Команда: последовательно в рабочей копии проекта"
                        },
                        false,
                    );
                    return Vec::new();
                }
                KeyCode::Char('m') | KeyCode::Char('M') => {
                    self.team_merge = match self.team_merge {
                        MergeStrategy::Auto => MergeStrategy::Manual,
                        MergeStrategy::Manual => MergeStrategy::None,
                        MergeStrategy::None => MergeStrategy::Auto,
                    };
                    self.toast(
                        format!("Сведение worktree: {}", self.team_merge.as_str()),
                        false,
                    );
                    return Vec::new();
                }
                KeyCode::Char('x') | KeyCode::Char('X') => {
                    let selected = self
                        .active_run
                        .as_ref()
                        .map(|run| run.selected_step)
                        .unwrap_or(0);
                    return self.cancel_step(selected);
                }
                KeyCode::Char('d') | KeyCode::Char('D') => {
                    if let Some(record) = self.last_record.clone() {
                        self.open_diff_modal(&record);
                    } else {
                        self.toast("Пока нет завершённого запуска для просмотра diff", true);
                    }
                    return Vec::new();
                }
                _ => {}
            }
        }
        match key.code {
            KeyCode::Up => {
                if let Some(run) = self.active_run.as_mut() {
                    run.selected_step = run.selected_step.saturating_sub(1);
                }
                Vec::new()
            }
            KeyCode::Down => {
                if let Some(run) = self.active_run.as_mut()
                    && run.selected_step + 1 < run.steps.len()
                {
                    run.selected_step += 1;
                }
                Vec::new()
            }
            KeyCode::Esc | KeyCode::BackTab => {
                self.focus = Focus::Sidebar;
                Vec::new()
            }
            KeyCode::Enter => self.submit_team(),
            KeyCode::Backspace => {
                self.team_input.backspace();
                Vec::new()
            }
            KeyCode::Delete => {
                self.team_input.delete();
                Vec::new()
            }
            KeyCode::Left => {
                self.team_input.move_left();
                Vec::new()
            }
            KeyCode::Right => {
                self.team_input.move_right();
                Vec::new()
            }
            KeyCode::Home => {
                self.team_input.home();
                Vec::new()
            }
            KeyCode::End => {
                self.team_input.end();
                Vec::new()
            }
            KeyCode::PageUp => {
                self.team_scroll = self.team_scroll.saturating_add(8);
                Vec::new()
            }
            KeyCode::PageDown => {
                self.team_scroll = self.team_scroll.saturating_sub(8);
                Vec::new()
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.team_input.insert_char(ch);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    pub fn submit_team(&mut self) -> Vec<AppCommand> {
        if self.active_run.is_some() {
            self.toast(
                "Дождитесь завершения или остановите текущий запуск (Esc).",
                true,
            );
            return Vec::new();
        }
        let task = self.team_input.text.trim().to_string();
        if task.is_empty() {
            self.toast("Введите задачу для команды", true);
            return Vec::new();
        }
        if let Err(err) = self.ensure_trusted() {
            self.toast(err, true);
            return Vec::new();
        }
        let team = self.project_cfg.effective_team();
        let Some(first) = team.first() else {
            self.toast("Команда пуста — проверьте настройки ролей", true);
            return Vec::new();
        };
        let provider = first.agent;
        let model = provider_cfg(&self.configs, provider).model;
        let access = first.effective_access();
        self.team_input.clear();
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (step_cancel_tx, step_cancel_rx) = watch::channel(None);
        let parallel = self.team_parallel;
        let spec = RunSpec {
            id: new_run_id(),
            purpose: RunPurpose::Team,
            project: self.project.clone(),
            configs: self.configs.clone(),
            task: task.clone(),
            team,
            provider,
            model,
            access,
            isolated: parallel,
            parallel,
            jobs: 2,
            merge: self.team_merge,
            cancel: cancel_rx,
            cancel_step: step_cancel_rx,
        };
        self.begin_active_run(&spec, cancel_tx, step_cancel_tx);
        self.team_transcript.push(ChatMessage {
            title: "Вы · задача команде".into(),
            kind: ChatMsgKind::User,
            body: task,
            meta: format!(
                "{} шагов{}",
                spec.team.len(),
                if parallel {
                    format!(" · параллельно · сведение {}", self.team_merge.as_str())
                } else {
                    String::new()
                }
            ),
        });
        vec![AppCommand::StartRun(spec)]
    }

    // -----------------------------------------------------------------------
    // 3, 4, 5, 6, 7, 8, 9 — остальные разделы
    // -----------------------------------------------------------------------

    fn handle_diagnostics_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        match key.code {
            KeyCode::Esc => self.focus = Focus::Sidebar,
            KeyCode::Char('r') if key.modifiers.is_empty() => {
                self.refresh_probes_state();
                self.toast("Повторная проверка версий агентов…", false);
                return vec![AppCommand::RefreshProbes];
            }
            KeyCode::Char('8') if key.modifiers.is_empty() => self.switch_menu(7),
            _ => {}
        }
        Vec::new()
    }

    fn handle_settings_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        let rows = self.settings_rows();
        if rows.is_empty() {
            return Vec::new();
        }
        if self.settings_index >= rows.len() {
            self.settings_index = rows.len() - 1;
        }
        let current = rows[self.settings_index];
        match key.code {
            KeyCode::Esc | KeyCode::BackTab => self.focus = Focus::Sidebar,
            KeyCode::Up => {
                self.settings_index = (self.settings_index + rows.len() - 1) % rows.len();
            }
            KeyCode::Down => self.settings_index = (self.settings_index + 1) % rows.len(),
            KeyCode::Enter => return self.activate_setting_row(current, true),
            KeyCode::Left => return self.activate_setting_row(current, false),
            KeyCode::Right => return self.activate_setting_row(current, true),
            KeyCode::Char('s') | KeyCode::Char('S') if key.modifiers.is_empty() => {
                self.save_settings();
            }
            KeyCode::Char('g') if key.modifiers.is_empty() => {
                self.open_grant_trust_confirm();
            }
            _ => {}
        }
        Vec::new()
    }

    fn activate_setting_row(&mut self, row: SettingRow, forward: bool) -> Vec<AppCommand> {
        match row {
            SettingRow::Model(provider) => {
                if forward {
                    self.modal = Some(Modal::Model(ModelPicker::new(
                        provider,
                        ModelTarget::ProjectConfig,
                    )));
                }
            }
            SettingRow::StepAgent(index) => {
                let mut team = self.project_cfg.effective_team();
                if let Some(step) = team.get_mut(index) {
                    let pos = ProviderId::ALL
                        .iter()
                        .position(|p| *p == step.agent)
                        .unwrap_or(0);
                    let next = if forward {
                        (pos + 1) % ProviderId::ALL.len()
                    } else {
                        (pos + ProviderId::ALL.len() - 1) % ProviderId::ALL.len()
                    };
                    step.agent = ProviderId::ALL[next];
                    self.project_cfg.team = Some(team);
                    self.dirty_config = true;
                }
            }
            SettingRow::StepAccess(index) => {
                let mut team = self.project_cfg.effective_team();
                if let Some(step) = team.get_mut(index) {
                    let cur = step.effective_access();
                    let pos = AccessMode::ALL.iter().position(|m| *m == cur).unwrap_or(0);
                    let next = if forward {
                        (pos + 1) % AccessMode::ALL.len()
                    } else {
                        (pos + AccessMode::ALL.len() - 1) % AccessMode::ALL.len()
                    };
                    step.access = Some(AccessMode::ALL[next]);
                    self.project_cfg.team = Some(team);
                    self.dirty_config = true;
                }
            }
            SettingRow::Save if forward => self.save_settings(),
            SettingRow::Save => {}
        }
        Vec::new()
    }

    fn save_settings(&mut self) {
        let file = project_config_path(&self.project);
        let current_bytes = std::fs::read(&file).ok();
        if current_bytes != self.config_original {
            self.toast(
                "Файл .vynx/config.json изменился извне. Смените проект на него и обратно, чтобы перечитать.",
                true,
            );
            return;
        }
        match save_project_config(&self.project, &self.project_cfg) {
            Ok(()) => {
                self.config_original = std::fs::read(&file).ok();
                self.dirty_config = false;
                let global = load_global_config(&global_config_path())
                    .unwrap_or_else(|_| GlobalConfig::default());
                self.configs = resolved_providers(&self.project_cfg, &global);
                self.refresh_trust();
                if !self.trust_state.allowed() {
                    self.toast(
                        "Настройки сохранены. Новые разрешения требуют доверия — нажмите [g] здесь или откройте пункт 6.",
                        false,
                    );
                } else {
                    self.toast("Настройки сохранены в .vynx/config.json", false);
                }
            }
            Err(err) => self.toast(format!("Ошибка сохранения: {err}"), true),
        }
    }

    fn handle_history_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        match key.code {
            KeyCode::Esc | KeyCode::BackTab => self.focus = Focus::Sidebar,
            KeyCode::Up => {
                self.history_selected = self.history_selected.saturating_sub(1);
                self.history_scroll = 0;
            }
            KeyCode::Down => {
                if !self.history.is_empty() {
                    self.history_selected = (self.history_selected + 1).min(self.history.len() - 1);
                    self.history_scroll = 0;
                }
            }
            KeyCode::PageUp => self.history_scroll = self.history_scroll.saturating_add(10),
            KeyCode::PageDown => self.history_scroll = self.history_scroll.saturating_sub(10),
            KeyCode::Enter | KeyCode::Char('d') if key.modifiers.is_empty() => {
                if let Some(record) = self.history.get(self.history_selected).cloned() {
                    self.open_diff_modal(&record);
                }
            }
            KeyCode::Char('p') if key.modifiers.is_empty() => {
                self.history_all_projects = !self.history_all_projects;
                self.history_selected = 0;
                self.reload_history();
            }
            KeyCode::Char('r') if key.modifiers.is_empty() => self.reload_history(),
            _ => {}
        }
        Vec::new()
    }

    fn handle_trust_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        match key.code {
            KeyCode::Esc | KeyCode::BackTab => self.focus = Focus::Sidebar,
            KeyCode::Char('g') if key.modifiers.is_empty() => self.open_grant_trust_confirm(),
            KeyCode::Char('x') if key.modifiers.is_empty() => {
                self.modal = Some(Modal::Confirm {
                    title: "Отозвать доверие проекта?".into(),
                    lines: vec![
                        self.project_display(),
                        "Новые запуски с небезопасными разрешениями будут заблокированы.".into(),
                    ],
                    action: ConfirmAction::RevokeTrust,
                });
            }
            _ => {}
        }
        Vec::new()
    }

    fn open_grant_trust_confirm(&mut self) {
        let perms = trust::requested_permissions(&self.project_cfg);
        let mut lines = vec![
            self.project_display(),
            "VYNX будет запускать агенты с этими разрешениями локального конфига:".into(),
        ];
        if perms.is_empty() {
            lines.push("Опасных разрешений нет — доверие не требуется.".into());
        } else {
            lines.extend(perms.into_iter().map(|p| format!("• {p}")));
        }
        self.modal = Some(Modal::Confirm {
            title: "Подтвердить доверие проекту?".into(),
            lines,
            action: ConfirmAction::GrantTrust,
        });
    }

    fn handle_usage_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        match key.code {
            KeyCode::Esc | KeyCode::BackTab => self.focus = Focus::Sidebar,
            KeyCode::Char('r') if key.modifiers.is_empty() => self.reload_history(),
            _ => {}
        }
        Vec::new()
    }

    fn handle_access_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        match key.code {
            KeyCode::Esc | KeyCode::BackTab => self.focus = Focus::Sidebar,
            KeyCode::Left => {
                let pos = ProviderId::ALL
                    .iter()
                    .position(|p| *p == self.access_provider)
                    .unwrap_or(0);
                self.access_provider =
                    ProviderId::ALL[(pos + ProviderId::ALL.len() - 1) % ProviderId::ALL.len()];
            }
            KeyCode::Right | KeyCode::Tab => {
                let pos = ProviderId::ALL
                    .iter()
                    .position(|p| *p == self.access_provider)
                    .unwrap_or(0);
                self.access_provider = ProviderId::ALL[(pos + 1) % ProviderId::ALL.len()];
            }
            KeyCode::Enter => {
                if self.active_run.is_some() {
                    self.toast("Сначала дождитесь завершения текущего запуска.", true);
                } else {
                    let p = self.access_provider;
                    self.modal = Some(Modal::Confirm {
                        title: format!("Проверить реальный доступ {}?", p.title()),
                        lines: vec![
                            "Будет отправлен один запрос к CLI агента и израсходована его квота."
                                .into(),
                            format!("Проект: {}", self.project_display()),
                            "Режим: read-only · промпт: «Reply with OK only…»".into(),
                            "Подтверждаете? [y / Enter]".into(),
                        ],
                        action: ConfirmAction::AccessCheck(p),
                    });
                }
            }
            _ => {}
        }
        Vec::new()
    }

    fn handle_project_switch_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        match key.code {
            KeyCode::Esc | KeyCode::BackTab => {
                self.focus = Focus::Sidebar;
                Vec::new()
            }
            KeyCode::Enter => {
                if self.active_run.is_some() {
                    self.toast("Нельзя сменить проект во время запуска агента.", true);
                    return Vec::new();
                }
                let raw = self.project_input.text.trim().trim_matches('"').to_string();
                if raw.is_empty() {
                    return Vec::new();
                }
                match canonical_project(Path::new(&raw)) {
                    Ok(dir) => match self.load_project(&dir) {
                        Ok(()) => {
                            self.focus = Focus::Content;
                            self.project_input = TextInput::new(self.project_display());
                            self.toast(format!("Открыт проект: {}", self.project_display()), false);
                            return vec![AppCommand::RefreshProbes];
                        }
                        Err(err) => self.toast(format!("Не удалось открыть проект: {err}"), true),
                    },
                    Err(err) => self.toast(format!("Путь недоступен: {err}"), true),
                }
                Vec::new()
            }
            KeyCode::Backspace => {
                self.project_input.backspace();
                Vec::new()
            }
            KeyCode::Delete => {
                self.project_input.delete();
                Vec::new()
            }
            KeyCode::Left => {
                self.project_input.move_left();
                Vec::new()
            }
            KeyCode::Right => {
                self.project_input.move_right();
                Vec::new()
            }
            KeyCode::Home => {
                self.project_input.home();
                Vec::new()
            }
            KeyCode::End => {
                self.project_input.end();
                Vec::new()
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.project_input.insert_char(ch);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    pub fn load_project(&mut self, dir: &Path) -> Result<(), VynxError> {
        let (cfg, configs, original, trust_state) =
            load_project_bundle(dir, &self.trust_store_path)?;
        self.project = dir.to_path_buf();
        self.project_cfg = cfg;
        self.configs = configs;
        self.config_original = original;
        self.dirty_config = false;
        self.trust_state = trust_state;
        self.history_selected = 0;
        self.history_all_projects = false;
        self.access_result = None;
        self.chat.access = self
            .project_cfg
            .default_access
            .unwrap_or(AccessMode::ReadOnly);
        self.chat.model_is_override = false;
        self.refresh_probes_state();
        self.reload_history();
        self.push_chat(ChatMessage {
            title: "Проект изменён".into(),
            kind: ChatMsgKind::System,
            body: self.project_display(),
            meta: String::new(),
        });
        Ok(())
    }

    fn ensure_trusted(&self) -> Result<(), String> {
        let store = trust::load_trust_store(&self.trust_store_path).map_err(|e| e.to_string())?;
        let state = trust::evaluate_trust(&self.project, &self.project_cfg, &store);
        if state.allowed() {
            Ok(())
        } else {
            Err(format!(
                "Проект не подтверждён ({}). Проверьте разрешения в пункте 6 «Доверие проекту» и нажмите [g].",
                state.as_str()
            ))
        }
    }

    // -----------------------------------------------------------------------
    // Модальные окна
    // -----------------------------------------------------------------------

    fn handle_modal_key(&mut self, key: KeyEvent) -> Vec<AppCommand> {
        let Some(modal) = self.modal.take() else {
            return Vec::new();
        };
        match modal {
            Modal::Help => {
                if !matches!(
                    key.code,
                    KeyCode::Esc | KeyCode::Enter | KeyCode::F(1) | KeyCode::Char('q')
                ) {
                    self.modal = Some(Modal::Help);
                }
                Vec::new()
            }
            Modal::Model(mut picker) => {
                if picker.manual_mode {
                    match key.code {
                        KeyCode::Esc => {
                            picker.manual_mode = false;
                            self.modal = Some(Modal::Model(picker));
                        }
                        KeyCode::Enter => {
                            let value = picker.manual_input.text.trim().to_string();
                            if value.is_empty() {
                                self.toast("Введите непустое имя модели", true);
                                self.modal = Some(Modal::Model(picker));
                            } else {
                                self.apply_model(picker.target, picker.provider, Some(value));
                            }
                        }
                        KeyCode::Backspace => {
                            picker.manual_input.backspace();
                            self.modal = Some(Modal::Model(picker));
                        }
                        KeyCode::Delete => {
                            picker.manual_input.delete();
                            self.modal = Some(Modal::Model(picker));
                        }
                        KeyCode::Left => {
                            picker.manual_input.move_left();
                            self.modal = Some(Modal::Model(picker));
                        }
                        KeyCode::Right => {
                            picker.manual_input.move_right();
                            self.modal = Some(Modal::Model(picker));
                        }
                        KeyCode::Home => {
                            picker.manual_input.home();
                            self.modal = Some(Modal::Model(picker));
                        }
                        KeyCode::End => {
                            picker.manual_input.end();
                            self.modal = Some(Modal::Model(picker));
                        }
                        KeyCode::Char(ch)
                            if !key.modifiers.contains(KeyModifiers::CONTROL)
                                && !key.modifiers.contains(KeyModifiers::ALT) =>
                        {
                            picker.manual_input.insert_char(ch);
                            self.modal = Some(Modal::Model(picker));
                        }
                        _ => self.modal = Some(Modal::Model(picker)),
                    }
                    return Vec::new();
                }

                let len = picker.filtered_choices().len();
                match key.code {
                    KeyCode::Esc => {}
                    KeyCode::Up if len > 0 => {
                        picker.selected = (picker.selected + len - 1) % len;
                        self.modal = Some(Modal::Model(picker));
                    }
                    KeyCode::Down if len > 0 => {
                        picker.selected = (picker.selected + 1) % len;
                        self.modal = Some(Modal::Model(picker));
                    }
                    KeyCode::Enter if len > 0 => {
                        let choices = picker.filtered_choices();
                        let choice = &choices[picker.selected.min(choices.len() - 1)];
                        if choice.manual {
                            let initial = picker.filter.clone();
                            picker.manual_mode = true;
                            picker.manual_input = TextInput::new(initial);
                            self.modal = Some(Modal::Model(picker));
                        } else {
                            let value = choice.value.clone();
                            let target = picker.target;
                            let provider = picker.provider;
                            self.apply_model(target, provider, value);
                        }
                    }
                    KeyCode::Backspace => {
                        picker.filter.pop();
                        picker.selected = 0;
                        self.modal = Some(Modal::Model(picker));
                    }
                    KeyCode::Char(ch)
                        if !key.modifiers.contains(KeyModifiers::CONTROL)
                            && !key.modifiers.contains(KeyModifiers::ALT) =>
                    {
                        picker.filter.push(ch);
                        picker.selected = 0;
                        self.modal = Some(Modal::Model(picker));
                    }
                    _ => self.modal = Some(Modal::Model(picker)),
                }
                Vec::new()
            }
            Modal::Confirm { action, .. } => {
                let yes = key.code == KeyCode::Enter
                    || matches!(
                        key.code,
                        KeyCode::Char('y')
                            | KeyCode::Char('Y')
                            | KeyCode::Char('д')
                            | KeyCode::Char('Д')
                    );
                if !yes {
                    return Vec::new();
                }
                match action {
                    ConfirmAction::GrantTrust => {
                        self.grant_trust_now();
                        Vec::new()
                    }
                    ConfirmAction::RevokeTrust => {
                        self.revoke_trust_now();
                        Vec::new()
                    }
                    ConfirmAction::AccessCheck(provider) => self.start_access_check(provider),
                }
            }
            Modal::Diff {
                title,
                lines,
                scroll,
            } => {
                let max_scroll = lines.len().saturating_sub(1);
                let next_scroll = match key.code {
                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => None,
                    KeyCode::Up => Some(scroll.saturating_sub(1)),
                    KeyCode::Down => Some((scroll + 1).min(max_scroll)),
                    KeyCode::PageUp => Some(scroll.saturating_sub(10)),
                    KeyCode::PageDown => Some((scroll + 10).min(max_scroll)),
                    KeyCode::Home => Some(0),
                    KeyCode::End => Some(max_scroll),
                    _ => Some(scroll),
                };
                if let Some(scroll) = next_scroll {
                    self.modal = Some(Modal::Diff {
                        title,
                        lines,
                        scroll,
                    });
                }
                Vec::new()
            }
        }
    }

    /// Открыть просмотр diff и конфликтов запуска.
    pub fn open_diff_modal(&mut self, record: &RunRecord) {
        let mut lines: Vec<String> = Vec::new();
        if let Some(merge) = &record.merge {
            lines.extend(worktree::merge_report_lines(merge));
            lines.push(String::new());
        }
        for step in &record.steps {
            let has_diff = step
                .diff
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty());
            let has_changes = step
                .changes
                .as_ref()
                .is_some_and(|changes| !changes.is_empty());
            let merge_entry = record
                .merge
                .as_ref()
                .and_then(|merge| merge.steps.iter().find(|s| s.step_index == step.index));
            let has_conflict = merge_entry.is_some_and(|s| !s.conflicts.is_empty());
            if !has_diff && !has_changes && !has_conflict && step.worktree_branch.is_none() {
                continue;
            }
            lines.push(format!(
                "### Шаг {} · {} · {} · {}",
                step.index,
                step.role,
                step.agent.title(),
                step.status.label_ru()
            ));
            if let Some(branch) = &step.worktree_branch {
                let commit = step
                    .commit
                    .as_deref()
                    .map(|commit| format!(" · коммит {}", worktree::short_commit(commit)))
                    .unwrap_or_else(|| " · без изменений".into());
                lines.push(format!("  ветка: {branch}{commit}"));
            }
            if let Some(entry) = merge_entry
                && !entry.conflicts.is_empty()
            {
                lines.push(format!("  конфликты: {}", entry.conflicts.join(", ")));
            }
            if let Some(changes) = &step.changes
                && !changes.is_empty()
            {
                let files: Vec<String> = changes
                    .iter()
                    .map(|change| format!("{} {}", change.status, change.path))
                    .collect();
                lines.push(format!("  изменения: {}", files.join(", ")));
            }
            if let Some(diff) = step.diff.as_deref().filter(|text| !text.trim().is_empty()) {
                lines.push(String::new());
                lines.extend(diff.lines().map(str::to_string));
            }
            lines.push(String::new());
        }
        if lines.iter().all(|line| line.trim().is_empty()) {
            lines.push("Сохранённых изменений, diff и конфликтов нет.".into());
        }
        self.modal = Some(Modal::Diff {
            title: format!("Diff и конфликты · {}", record.id),
            lines,
            scroll: 0,
        });
    }

    fn apply_model(&mut self, target: ModelTarget, provider: ProviderId, value: Option<String>) {
        match target {
            ModelTarget::Session => {
                self.chat.model_is_override = value.is_some();
                self.chat.model_override = value.clone();
                let shown = value.as_deref().unwrap_or("из конфига проекта");
                self.toast(
                    format!("Модель чата для {}: {shown}", provider.title()),
                    false,
                );
            }
            ModelTarget::ProjectConfig => {
                self.project_cfg
                    .providers
                    .entry(provider)
                    .or_default()
                    .model = value.clone();
                self.dirty_config = true;
                self.toast(
                    format!(
                        "Модель {} изменена на {}. Нажмите [s] для сохранения.",
                        provider.title(),
                        value.as_deref().unwrap_or("по умолчанию")
                    ),
                    false,
                );
            }
        }
    }

    fn grant_trust_now(&mut self) {
        let path = self.trust_store_path.clone();
        match trust::load_trust_store(&path) {
            Ok(mut store) => {
                trust::grant_trust(&mut store, &self.project, &self.project_cfg);
                match trust::save_trust_store(&path, &store) {
                    Ok(()) => {
                        self.refresh_trust();
                        self.toast("Доверие к проекту подтверждено", false);
                    }
                    Err(err) => self.toast(format!("Не удалось сохранить доверие: {err}"), true),
                }
            }
            Err(err) => self.toast(
                format!("Не удалось прочитать хранилище доверия: {err}"),
                true,
            ),
        }
    }

    fn revoke_trust_now(&mut self) {
        let path = self.trust_store_path.clone();
        match trust::load_trust_store(&path) {
            Ok(mut store) => {
                let removed = trust::revoke_trust(&mut store, &self.project);
                if removed && let Err(err) = trust::save_trust_store(&path, &store) {
                    self.toast(format!("Не удалось сохранить доверие: {err}"), true);
                    return;
                }
                self.refresh_trust();
                self.toast(
                    if removed {
                        "Доверие отозвано"
                    } else {
                        "Проект не был в списке доверенных"
                    },
                    false,
                );
            }
            Err(err) => self.toast(
                format!("Не удалось прочитать хранилище доверия: {err}"),
                true,
            ),
        }
    }

    pub fn start_access_check(&mut self, provider: ProviderId) -> Vec<AppCommand> {
        if self.active_run.is_some() {
            self.toast("Уже выполняется запуск — подождите.", true);
            return Vec::new();
        }
        if let Err(err) = self.ensure_trusted() {
            self.toast(err, true);
            return Vec::new();
        }
        let task = "Reply with OK only. Do not use tools or read files.".to_string();
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (step_cancel_tx, step_cancel_rx) = watch::channel(None);
        let spec = RunSpec {
            id: new_run_id(),
            purpose: RunPurpose::AccessCheck(provider),
            project: self.project.clone(),
            configs: self.configs.clone(),
            team: Vec::new(),
            task,
            provider,
            model: provider_cfg(&self.configs, provider).model,
            access: AccessMode::ReadOnly,
            isolated: false,
            parallel: false,
            jobs: 1,
            merge: MergeStrategy::Auto,
            cancel: cancel_rx,
            cancel_step: step_cancel_rx,
        };
        self.access_result = None;
        self.begin_active_run(&spec, cancel_tx, step_cancel_tx);
        vec![AppCommand::StartRun(spec)]
    }

    // -----------------------------------------------------------------------
    // Живой цикл запуска и события движка
    // -----------------------------------------------------------------------

    fn begin_active_run(
        &mut self,
        spec: &RunSpec,
        cancel_tx: watch::Sender<bool>,
        step_cancel_tx: watch::Sender<Option<usize>>,
    ) {
        let steps = if spec.team.is_empty() {
            vec![StepLive {
                agent: spec.provider,
                status: RunStatus::Pending,
                duration_ms: None,
                started: None,
                last_activity: "Подготовка…".into(),
            }]
        } else {
            spec.team
                .iter()
                .map(|s| StepLive {
                    agent: s.agent,
                    status: RunStatus::Pending,
                    duration_ms: None,
                    started: None,
                    last_activity: format!("{} · {}", s.effective_name(), s.agent.title()),
                })
                .collect()
        };
        self.active_run = Some(ActiveRun {
            id: spec.id.clone(),
            purpose: spec.purpose.clone(),
            cancel_tx,
            step_cancel_tx,
            parallel: spec.parallel,
            selected_step: 0,
            started: Instant::now(),
            preflight: true,
            current_step: 0,
            steps,
            feed: VecDeque::new(),
        });
    }

    pub fn cancel_active_run(&mut self) -> Vec<AppCommand> {
        if let Some(run) = &self.active_run {
            let _ = run.cancel_tx.send(true);
            self.toast("Останавливаю агента…", false);
        }
        Vec::new()
    }

    /// Остановить один шаг активного запуска (в параллельном режиме остальные
    /// шаги продолжают работу).
    pub fn cancel_step(&mut self, index: usize) -> Vec<AppCommand> {
        let Some(run) = self.active_run.as_ref() else {
            return Vec::new();
        };
        let Some(step) = run.steps.get(index) else {
            return Vec::new();
        };
        if step.status != RunStatus::Running {
            self.toast("Выбранный шаг сейчас не выполняется", true);
            return Vec::new();
        }
        let number = index + 1;
        let _ = run.step_cancel_tx.send(Some(number));
        self.toast(format!("Останавливаю шаг {number}…"), false);
        Vec::new()
    }

    pub fn handle_msg(&mut self, msg: TuiMsg) {
        match msg {
            TuiMsg::ProbeFinished(status) => {
                let provider = status.provider;
                self.probes.insert(provider, ProbeView::Done(status));
            }
            TuiMsg::RunPrepared { run_id } => {
                if let Some(run) = self.active_run.as_mut().filter(|r| r.id == run_id) {
                    run.preflight = false;
                }
            }
            TuiMsg::StepStarted { run_id, index } => {
                if let Some(run) = self.active_run.as_mut().filter(|r| r.id == run_id) {
                    run.preflight = false;
                    run.current_step = index;
                    if let Some(step) = run.steps.get_mut(index) {
                        step.status = RunStatus::Running;
                        step.started = Some(Instant::now());
                    }
                }
            }
            TuiMsg::StepFinished { run_id, step } => {
                if let Some(run) = self.active_run.as_mut().filter(|r| r.id == run_id) {
                    let index = step.index.saturating_sub(1);
                    if let Some(live) = run.steps.get_mut(index) {
                        live.status = step.status;
                        live.duration_ms = step.duration_ms;
                        live.last_activity = step
                            .error
                            .as_deref()
                            .map(|e| short_text(e, 90))
                            .unwrap_or_else(|| "Завершено".into());
                    }
                    if let Some(u) = step.usage.as_ref().and_then(|u| u.summary_ru()) {
                        run.feed
                            .push_front(format!("{} · токены: {}", step.agent.title(), u));
                    }
                }
            }
            TuiMsg::RunEvent { run_id, event } => {
                let progress_only: Option<(&str, ProviderId)> = match &event {
                    RunEvent::Agent {
                        provider,
                        event: AgentEvent::Progress { message },
                    } => Some((message.as_str(), *provider)),
                    _ => None,
                };
                let line = match &event {
                    RunEvent::Agent {
                        provider,
                        event: AgentEvent::Progress { message },
                    } => format!("[{provider}] {}", short_text(message, 140)),
                    RunEvent::Agent {
                        provider,
                        event: AgentEvent::Error { message },
                    } => format!("[{provider}] ошибка: {}", short_text(message, 140)),
                    RunEvent::Stderr { provider, line } => {
                        let clean = strip_ansi(line);
                        if clean.trim().is_empty() {
                            String::new()
                        } else {
                            format!("[{provider}] {}", short_text(clean.trim(), 140))
                        }
                    }
                };
                if line.is_empty() {
                    return;
                }
                if let Some(run) = self.active_run.as_mut().filter(|r| r.id == run_id) {
                    if let Some((msg, provider)) = progress_only {
                        // В параллельном режиме несколько шагов работают одновременно:
                        // относим событие к выполняющемуся шагу с тем же агентом.
                        let target = run
                            .steps
                            .iter()
                            .position(|s| s.status == RunStatus::Running && s.agent == provider)
                            .or(if run.parallel {
                                None
                            } else {
                                Some(run.current_step)
                            });
                        if let Some(idx) = target
                            && let Some(live) = run.steps.get_mut(idx)
                        {
                            live.last_activity = short_text(msg, 80);
                        }
                    }
                    run.feed.push_front(line);
                    while run.feed.len() > 80 {
                        run.feed.pop_back();
                    }
                }
            }
            TuiMsg::RunCompleted {
                run_id,
                record,
                exec_error,
            } => {
                let purpose = self
                    .active_run
                    .as_ref()
                    .filter(|r| r.id == run_id)
                    .map(|r| r.purpose.clone());
                let Some(purpose) = purpose else {
                    return;
                };
                self.active_run = None;
                self.last_record = Some((*record).clone());
                self.reload_history();
                match purpose {
                    RunPurpose::Chat => {
                        if let Some(err) = exec_error {
                            self.push_chat(ChatMessage {
                                title: "Ошибка запуска".into(),
                                kind: ChatMsgKind::Error,
                                body: err,
                                meta: record.id.clone(),
                            });
                        } else {
                            self.push_record_messages(&record, true);
                        }
                    }
                    RunPurpose::Team => {
                        if let Some(err) = exec_error {
                            self.team_transcript.push(ChatMessage {
                                title: "Ошибка команды".into(),
                                kind: ChatMsgKind::Error,
                                body: err,
                                meta: record.id.clone(),
                            });
                        } else {
                            self.push_record_messages(&record, false);
                        }
                    }
                    RunPurpose::AccessCheck(_) => {
                        let response = record
                            .last_final_response()
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let status = record.status;
                        let summary = exec_error
                            .or_else(|| record.error.clone())
                            .or_else(|| record.steps.first().and_then(|s| s.error.clone()))
                            .unwrap_or_else(|| {
                                format!(
                                    "{} за {}",
                                    record.status.label_ru(),
                                    record
                                        .duration_ms
                                        .map(format_duration)
                                        .unwrap_or_else(|| "—".into())
                                )
                            });
                        self.access_result = Some((status, summary, response));
                    }
                }
            }
        }
    }

    fn push_record_messages(&mut self, record: &RunRecord, to_chat: bool) {
        for step in &record.steps {
            self.push_step_message(step, to_chat);
        }
        if let Some(merge) = &record.merge
            && record.kind == RunKind::Single
        {
            let msg = ChatMessage {
                title: "Worktree · сведение".into(),
                kind: if merge.status.is_success() {
                    ChatMsgKind::System
                } else {
                    ChatMsgKind::Error
                },
                body: worktree::merge_report_lines(merge).join("\n"),
                meta: record.id.clone(),
            };
            if to_chat {
                self.push_chat(msg);
            } else {
                self.team_transcript.push(msg);
            }
        }
        if record.kind != RunKind::Single {
            let changes = match &record.changes {
                Some(files) if files.is_empty() => "изменений git нет".to_string(),
                Some(files) => format!("изменено путей в git: {}", files.len()),
                None => "git не отслеживался".to_string(),
            };
            let merge = record
                .merge
                .as_ref()
                .map(|merge| format!("\n{}", worktree::merge_report_lines(merge).join("\n")))
                .unwrap_or_default();
            let summary = format!(
                "Итог команды: {} · {} · {} · запуск {}\n{changes}{merge}",
                record.status.label_ru(),
                record
                    .duration_ms
                    .map(format_duration)
                    .unwrap_or_else(|| "—".into()),
                record
                    .error
                    .as_deref()
                    .map(|e| format!("Причина: {e}"))
                    .unwrap_or_else(|| "все шаги выполнены".into()),
                record.id
            );
            let msg = ChatMessage {
                title: "Сводка команды".into(),
                kind: if record.status.is_success() {
                    ChatMsgKind::System
                } else {
                    ChatMsgKind::Error
                },
                body: summary,
                meta: String::new(),
            };
            if to_chat {
                self.push_chat(msg);
            } else {
                self.team_transcript.push(msg);
            }
        }
    }

    fn push_step_message(&mut self, step: &StepRecord, to_chat: bool) {
        let meta = format!(
            "{}{} · {}{}{}{}",
            step.agent.title(),
            step.model
                .as_deref()
                .map(|m| format!(" · {m}"))
                .unwrap_or_default(),
            step.status.label_ru(),
            step.duration_ms
                .map(|ms| format!(" · {}", format_duration(ms)))
                .unwrap_or_default(),
            step.usage
                .as_ref()
                .and_then(|u| u.summary_ru())
                .map(|u| format!(" · {u}"))
                .unwrap_or_default(),
            if step.role != "task" {
                format!(" · роль {}", step.role)
            } else {
                String::new()
            },
        );
        let (title, kind, body) = if let Some(resp) = step
            .final_response
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            (
                format!("{} · {}", step.role, step.agent.title()),
                ChatMsgKind::Agent(step.agent),
                resp.to_string(),
            )
        } else {
            (
                format!("{} · {}", step.role, step.status.label_ru()),
                if step.status == RunStatus::Cancelled {
                    ChatMsgKind::System
                } else {
                    ChatMsgKind::Error
                },
                step.error
                    .clone()
                    .unwrap_or_else(|| "Агент не вернул текстовый ответ.".into()),
            )
        };
        let body = step
            .hint
            .as_deref()
            .map(|h| format!("{body}\n\nПодсказка: {h}"))
            .unwrap_or(body);
        let msg = ChatMessage {
            title,
            kind,
            body,
            meta,
        };
        if to_chat {
            self.push_chat(msg);
        } else {
            self.team_transcript.push(msg);
        }
    }
}

type ProjectBundle = (
    ProjectConfig,
    BTreeMap<ProviderId, ProviderConfig>,
    Option<Vec<u8>>,
    TrustState,
);

fn load_project_bundle(
    project: &Path,
    trust_store_path: &Path,
) -> Result<ProjectBundle, VynxError> {
    let project_cfg = load_project_config(project)?;
    let config_original = std::fs::read(project_config_path(project)).ok();
    let global = load_global_config(&global_config_path())?;
    let configs = resolved_providers(&project_cfg, &global);
    let store = trust::load_trust_store(trust_store_path).unwrap_or_else(|_| TrustStore::default());
    let trust_state = trust::evaluate_trust(project, &project_cfg, &store);
    Ok((project_cfg, configs, config_original, trust_state))
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProviderUsageRow {
    pub provider: Option<ProviderId>,
    pub steps: usize,
    pub known: usize,
    pub input: u64,
    pub output: u64,
    pub total: u64,
    pub has_input: bool,
    pub has_output: bool,
    pub cost: Option<f64>,
}

pub fn aggregate_usage(records: &[RunRecord], project: &Path) -> Vec<ProviderUsageRow> {
    let target = project.to_string_lossy().into_owned();
    let mut rows: Vec<ProviderUsageRow> = ProviderId::ALL
        .into_iter()
        .map(|p| ProviderUsageRow {
            provider: Some(p),
            ..Default::default()
        })
        .collect();
    for record in records.iter().filter(|r| r.project.path == target) {
        for step in record.steps.iter().filter(|s| s.started_at.is_some()) {
            if let Some(row) = rows.iter_mut().find(|r| r.provider == Some(step.agent)) {
                row.steps += 1;
                if let Some(u) = &step.usage {
                    row.known += 1;
                    if let Some(n) = u.input_tokens {
                        row.input = row.input.saturating_add(n);
                        row.has_input = true;
                    }
                    if let Some(n) = u.output_tokens {
                        row.output = row.output.saturating_add(n);
                        row.has_output = true;
                    }
                    if let Some(n) = u.total_tokens {
                        row.total = row.total.saturating_add(n);
                    }
                    if let Some(c) = u.cost_usd {
                        row.cost = Some(row.cost.unwrap_or(0.0) + c);
                    }
                }
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::input::wrap_text;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vynx-tui-{tag}-{}", new_run_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn test_app(tag: &str) -> (PathBuf, App) {
        let root = temp_dir(tag);
        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let app = App::with_stores(
            canonical_project(&project).unwrap(),
            StartTab::Home,
            home.join("trusted_projects.json"),
            RunStore::new(home.join("history")),
        )
        .unwrap();
        (root, app)
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn arrow_navigation_and_focus_switching() {
        let (root, mut app) = test_app("nav");
        app.focus = Focus::Sidebar;
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.selected, 2);
        app.handle_key(key(KeyCode::Up));
        assert_eq!(app.selected, 1);
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.focus, Focus::Content);
        // Цифра 2 внутри поля ввода печатается, а не переключает меню.
        app.handle_key(key(KeyCode::Char('2')));
        assert_eq!(app.team_input.text, "2");
        // Alt+2 переключает меню даже из поля ввода.
        app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::ALT));
        assert_eq!(app.selected, 2);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn question_mark_with_shift_opens_help() {
        let (root, mut app) = test_app("help");
        // На Windows символ «?» приходит с модификатором SHIFT.
        app.focus = Focus::Sidebar;
        app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::SHIFT));
        assert!(matches!(app.modal, Some(Modal::Help)));
        // В поле ввода «?» остаётся обычным символом.
        app.modal = None;
        app.switch_menu(0);
        app.handle_key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::SHIFT));
        assert!(app.modal.is_none());
        assert_eq!(app.chat.input.text, "?");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn model_picker_list_filter_manual_and_session_override() {
        let (root, mut app) = test_app("model");
        app.chat.provider = ProviderId::Gemini;
        app.chat.input.set_text("/model");
        app.handle_key(key(KeyCode::Enter));
        assert!(matches!(app.modal, Some(Modal::Model(_))));
        // Фильтруем по "flash".
        for ch in "flash".chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        if let Some(Modal::Model(p)) = &app.modal {
            let presets = p
                .filtered_choices()
                .into_iter()
                .filter(|c| !c.manual)
                .count();
            assert_eq!(presets, 2);
        } else {
            panic!("ожидался ModelPicker");
        }
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            app.chat.model_override.as_deref(),
            Some("gemini-3-flash-preview")
        );
        assert!(app.chat.model_is_override);

        // Ручной ввод модели для проекта через настройки.
        app.switch_menu(3);
        app.focus = Focus::Content;
        app.handle_key(key(KeyCode::Enter)); // строка модели Codex
        for ch in "my-custom-1".chars() {
            // Отфильтровать, затем выбрать «Ввести модель вручную…» стрелкой в конец списка.
            app.handle_key(key(KeyCode::Char(ch)));
        }
        // Выбор последнего пункта списка (ручной ввод).
        for _ in 0..6 {
            app.handle_key(key(KeyCode::Down));
        }
        // Гарантируем переход в ручной режим через нажатие на пункт manual.
        if let Some(Modal::Model(p)) = &mut app.modal {
            let len = p.filtered_choices().len();
            p.selected = len - 1;
        }
        app.handle_key(key(KeyCode::Enter));
        if let Some(Modal::Model(p)) = &app.modal {
            assert!(p.manual_mode);
            assert_eq!(p.manual_input.text, "my-custom-1");
        } else {
            panic!("ожидался ручной режим");
        }
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            app.project_cfg
                .providers
                .get(&ProviderId::Codex)
                .unwrap()
                .model
                .as_deref(),
            Some("my-custom-1")
        );
        assert!(app.dirty_config);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn untrusted_config_blocks_chat_run_until_grant() {
        let (root, mut app) = test_app("trust");
        let cfg = ProjectConfig::template();
        vynx_core::config::save_project_config(&app.project, &cfg).unwrap();
        app.load_project(&app.project.clone()).unwrap();
        assert!(!app.trust_state.allowed());

        app.chat.input.set_text("Опиши проект");
        let cmds = app.handle_key(key(KeyCode::Enter));
        assert!(cmds.is_empty(), "запуск без доверия заблокирован");
        assert!(app.active_run.is_none());

        // Выдаём доверие через экран подтверждения.
        app.switch_menu(5);
        app.focus = Focus::Content;
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('y')));
        assert!(app.trust_state.allowed());

        app.switch_menu(0);
        app.chat.input.set_text("Опиши проект");
        let cmds = app.handle_key(key(KeyCode::Enter));
        assert_eq!(cmds.len(), 1);
        assert!(matches!(cmds[0], AppCommand::StartRun(_)));
        assert!(app.active_run.is_some());

        // Отмена активного запуска через Esc.
        let active_id = app.active_run.as_ref().unwrap().id.clone();
        app.handle_key(key(KeyCode::Esc));
        // Игнорируем чужие сообщения о завершении.
        app.handle_msg(TuiMsg::RunCompleted {
            run_id: "other-id".into(),
            record: Box::new(RunRecord::new_pending(
                "other-id".into(),
                RunKind::Single,
                "x".into(),
                vynx_core::ProjectRef {
                    name: "p".into(),
                    path: "x".into(),
                },
                None,
                vec![],
            )),
            exec_error: None,
        });
        assert!(app.active_run.as_ref().is_some_and(|r| r.id == active_id));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn settings_edit_save_and_conflict_detection() {
        let (root, mut app) = test_app("settings");
        app.switch_menu(3);
        app.focus = Focus::Content;
        // Строки: 0..2 модели, 3 agent planner, 4 access planner.
        app.settings_index = 4;
        let before = app.project_cfg.effective_team()[0].effective_access();
        app.handle_key(key(KeyCode::Right));
        assert_ne!(
            app.project_cfg.effective_team()[0].effective_access(),
            before
        );
        app.handle_key(key(KeyCode::Char('s')));
        assert!(!app.dirty_config);
        let saved = load_project_config(&app.project).unwrap();
        assert_eq!(
            saved.effective_team()[0].effective_access(),
            app.project_cfg.effective_team()[0].effective_access()
        );
        // Изменяем файл снаружи — сохранение должно отклониться.
        std::fs::write(project_config_path(&app.project), b"{\"version\":1}").unwrap();
        app.dirty_config = true;
        app.handle_key(key(KeyCode::Char('s')));
        assert!(
            app.dirty_config,
            "конфликт внешнего изменения блокирует запись"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn usage_aggregation_only_counts_known_tokens() {
        let project = PathBuf::from("/p");
        let mut r = RunRecord::new_pending(
            "r1".into(),
            RunKind::Single,
            "t".into(),
            vynx_core::ProjectRef {
                name: "p".into(),
                path: "/p".into(),
            },
            None,
            vec![StepRecord::new_pending(
                1,
                "task",
                ProviderId::Codex,
                AccessMode::ReadOnly,
                None,
            )],
        );
        r.steps[0].started_at = Some("2026-12-25T00:00:00Z".into());
        r.steps[0].usage = Some(vynx_core::Usage {
            input_tokens: Some(10),
            output_tokens: Some(5),
            ..Default::default()
        });
        let mut r2 = r.clone();
        r2.id = "r2".into();
        r2.steps[0].usage = None;
        let rows = aggregate_usage(&[r, r2], &project);
        assert_eq!(rows[0].steps, 2);
        assert_eq!(rows[0].known, 1);
        assert_eq!(rows[0].input, 10);
        assert_eq!(rows[0].output, 5);
        let _ = wrap_text("ok", 10);
    }
}
