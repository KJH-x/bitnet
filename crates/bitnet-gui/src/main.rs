#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod activity;
mod browser_check;
mod dashboard;
mod design;
fn animation_snapshot() -> Option<Duration> {
    None
}
mod gui_preferences;
mod lifecycle;
mod traffic;
use traffic::TrafficDraft;
mod ipv6_repair;
mod settings_actions;
mod tray;
mod views;
#[cfg(windows)]
mod window_placement;

use bitnet_core::{
    AccountInfo, AppError, AuthState, Command, EngineState, Environment, ErrorCode, NetworkRule,
    ReplyData, Scope, Secret, Settings, Snapshot, Statistics,
};
use bitnet_core::{HealthExpect, HealthTarget as ConfigHealthTarget, MAX_HEALTH_TARGETS};
use bitnet_desktop::{notifications, Incoming, Intent, Role};
use bitnet_launcher::{LaunchError, WebAction};
use bitnet_platform::browser_detection;
use bitnet_runtime::client::Client;
use bitnet_runtime::diagnostics;
use bitnet_runtime::maintenance::{self, InterfaceTarget, MaintenanceAction, MaintenanceResult};
use bitnet_runtime::update_policy::{UpdateOutcome, UpdatePolicy};
use iced::{widget::text_editor, window, Element, Font, Subscription, Task, Theme};
use ipv6_repair::{Ipv6Repair, Ipv6RepairRequest, RepairResult};
use settings_actions::{Action as SettingsAction, CheckTrigger, SettingsActions};
use std::{
    fmt,
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroize;

fn main() -> iced::Result {
    let started = Instant::now();
    let launch = Startup::from_args(std::env::args_os().skip(1));
    #[cfg(windows)]
    if !launch.tray_child && !launch.automation {
        if let Err(error) = bitnet_desktop::launch_through_tray(bitnet_desktop::StartupRequest {
            system: launch.mode == Mode::System,
            hidden: launch
                .visibility
                .hidden(true, Client::desktop_start_hidden()),
            enable_automatic: launch.enable_automatic,
        }) {
            bitnet_desktop::show_startup_error(&error);
            std::process::exit(1);
        }
        return Ok(());
    }
    let automation = if launch.automation {
        let mut config = iced_mcp::Config::from_env();
        if launch.mode != Mode::User
            || !preview_only()
            || !std::env::var_os("BITNET_DATA_DIR")
                .is_some_and(|dir| std::path::Path::new(&dir).is_absolute())
            || config
                .token
                .as_ref()
                .is_none_or(|token| token.trim().len() < 32)
        {
            eprintln!("--iced-mcp requires an isolated simulation, an absolute BITNET_DATA_DIR and an ICED_MCP_TOKEN of at least 32 characters");
            std::process::exit(2);
        }
        config.message_log = 0;
        config.background = false;
        Some(config)
    } else {
        None
    };
    let tray_ready = if launch.tray_child {
        bitnet_desktop::probe_tray(preview_only()).unwrap_or(false)
    } else {
        bitnet_desktop::ensure_tray()
    };
    if launch
        .visibility
        .hidden(tray_ready, Client::desktop_start_hidden())
        && !launch.automation
    {
        return Ok(());
    }
    let intent = if launch.enable_automatic {
        Intent::EnableAutomatic
    } else {
        Intent::Show
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    let acquisition = loop {
        match bitnet_desktop::acquire(Role::Gui, intent, preview_only()) {
            Err(error)
                if bitnet_desktop::activation_retryable(&error) && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(40));
            }
            result => break result,
        }
    };
    let (_instance, receiver) = match acquisition {
        Ok(bitnet_desktop::Launch::Primary(instance, inbox)) => {
            (instance, std::sync::Mutex::new(Some(inbox)))
        }
        Ok(bitnet_desktop::Launch::Existing) => return Ok(()),
        Err(error) => {
            if launch.tray_child {
                bitnet_desktop::lifecycle(
                    "gui_acquire_failed",
                    format_args!("error={:?}", error.kind()),
                );
            } else {
                bitnet_desktop::show_startup_error(&error);
            }
            std::process::exit(1);
        }
    };
    #[cfg(windows)]
    if !launch.automation {
        // Restart Manager must return through the same tray-owned entry point.
        bitnet_desktop::restart::register("--show");
    }
    let app = iced::daemon(
        move || {
            let (state, task) = App::new(launch, tray_ready, started);
            let task = if let Some(inbox) = receiver.lock().unwrap().take() {
                Task::batch([
                    task,
                    Task::stream(iced::futures::stream::unfold(inbox, |mut inbox| async {
                        inbox
                            .recv()
                            .await
                            .map(|request| (Message::DesktopActivation(request), inbox))
                    })),
                ])
            } else {
                task
            };
            (state, task)
        },
        App::update,
        App::view,
    )
    .settings(iced::Settings {
        font: design::family(),
        text_size: iced::Pixels(design::get().typography.body),
        line_height: iced::widget::text::LineHeight::Relative(design::get().typography.line_height),
        ..iced::Settings::default()
    })
    .title(App::title)
    .theme(App::theme)
    .style(|_, theme| design::app_style(theme))
    .subscription(App::subscription)
    .font(include_bytes!("../assets/fonts/BitNetHanSansSC-Regular-3755.otf").as_slice())
    .font(include_bytes!("../assets/fonts/BitNetHanSansSC-Medium-3755.otf").as_slice());
    let result = match automation {
        Some(config) => iced_mcp::attach(app).config(config).run(),
        None => app.run(),
    };
    if result.is_err() && launch.tray_child {
        bitnet_desktop::lifecycle("gui_startup_failed", "iced");
        std::process::exit(1);
    }
    result
}

fn preview_only() -> bool {
    std::env::var("BITNET_SIMULATE_ONLY").as_deref() == Ok("1")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum Page {
    Logs,
    Report,
    Dashboard,
    Status,
    Accounts,
    Networks,
    Settings,
    Service,
    Health,
    Usage,
    Statistics,
    Diagnostics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NetworkSection {
    Adapters,
    Profiles,
    Rules,
    RuleEditor,
    Ipv6,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HealthDetail {
    Internet,
    Dns,
    Ipv6,
}

#[derive(Clone)]
enum BrowserCheckOutcome {
    Complete(Arc<browser_detection::Report>),
    TimedOut,
    Failed,
}

#[derive(Default)]
enum BrowserDetectionScan {
    #[default]
    Ready,
    Reading {
        previous: Option<Arc<browser_detection::Report>>,
        cached: Option<(usize, usize)>,
    },
    Slow,
    Complete(Arc<browser_detection::Report>),
    Failed,
    Preview,
}
impl Page {
    fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::Logs, false) => "软件日志",
            (Self::Logs, true) => "Software log",
            (Self::Report, false) => "完整报告",
            (Self::Report, true) => "Full report",
            (Self::Dashboard, false) => "看板",
            (Self::Dashboard, true) => "Dashboard",
            (Self::Status, false) => "详情",
            (Self::Status, true) => "Details",
            (Self::Accounts, false) => "管理账号",
            (Self::Accounts, true) => "Manage accounts",
            (Self::Networks, false) => "网络",
            (Self::Networks, true) => "Network",
            (Self::Settings, false) => "软件设置",
            (Self::Settings, true) => "Settings",
            (Self::Service, false) => "后台服务",
            (Self::Service, true) => "Service",
            (Self::Health, false) => "详情",
            (Self::Health, true) => "Details",
            (Self::Usage, false) => "用量详情",
            (Self::Usage, true) => "Usage details",
            (Self::Statistics, false) => "统计详情",
            (Self::Statistics, true) => "Statistics details",
            (Self::Diagnostics, false) => "诊断与修复",
            (Self::Diagnostics, true) => "Diagnose and repair",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Language {
    Chinese,
    English,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Checks,
    Trust,
    Diagnostics,
    Updates,
    Transfer,
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Chinese => "简体中文",
            Self::English => "English",
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Appearance {
    System,
    Light,
    Dark,
}
impl Appearance {
    fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::System, false) => "跟随系统",
            (Self::System, true) => "System",
            (Self::Light, false) => "浅色",
            (Self::Light, true) => "Light",
            (Self::Dark, false) => "深色",
            (Self::Dark, true) => "Dark",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    User,
    System,
}
impl From<Mode> for Scope {
    fn from(value: Mode) -> Self {
        match value {
            Mode::User => Self::User,
            Mode::System => Self::System,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartupVisibility {
    Show,
    Automatic,
    Hide,
}

#[derive(Clone, Copy)]
struct Startup {
    mode: Mode,
    visibility: StartupVisibility,
    automation: bool,
    tray_child: bool,
    enable_automatic: bool,
}

impl Startup {
    fn from_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Self {
        let (mut system, mut autostart, mut show, mut hide, mut automation) =
            (false, false, false, false, false);
        let (mut tray_child, mut enable_automatic) = (false, false);
        for arg in args {
            match arg.to_str() {
                Some("--system") => system = true,
                Some("--autostart") => autostart = true,
                Some("--show") => show = true,
                Some("--iced-mcp") => automation = true,
                Some("--tray-child") => tray_child = true,
                Some("--enable-automatic") => enable_automatic = true,
                Some("--hidden" | "--silent") => hide = true,
                _ => {}
            }
        }
        Self {
            automation,
            tray_child,
            enable_automatic,
            mode: if system { Mode::System } else { Mode::User },
            visibility: if show {
                StartupVisibility::Show
            } else if hide {
                StartupVisibility::Hide
            } else if autostart {
                StartupVisibility::Automatic
            } else {
                StartupVisibility::Show
            },
        }
    }
}

impl StartupVisibility {
    fn hidden(self, tray_available: bool, start_hidden: bool) -> bool {
        tray_available
            && match self {
                Self::Show => false,
                Self::Automatic => start_hidden,
                Self::Hide => true,
            }
    }
}

#[derive(Debug, Clone, Copy)]
enum SettingFlag {
    StartHidden,
    GuiAutostart,
    CheckUpdates,
    AutoUpdate,
    NotifyErrors,
}
#[derive(Debug, Clone, Copy)]
enum NumericSetting {
    StatusInterval,
    HealthInterval,
    RetryMaximum,
    RequestTimeout,
    LogRetention,
    HistoryRetention,
}

impl NumericSetting {
    fn widget_id(self) -> &'static str {
        match self {
            Self::StatusInterval => "setting-status-interval",
            Self::HealthInterval => "setting-health-interval",
            Self::RetryMaximum => "setting-retry-maximum",
            Self::RequestTimeout => "setting-request-timeout",
            Self::LogRetention => "setting-log-retention",
            Self::HistoryRetention => "setting-history-retention",
        }
    }
}

const CURRENT_ACCOUNT_DELETE_DELAY: Duration = Duration::from_secs(5);

#[derive(Clone)]
enum Confirmation {
    LoginOnce,
    EnableAutomatic {
        expected_network: String,
    },
    SwitchAccount(SavedAccountTarget),
    Logout,
    ForceLogin,
    DisableTraffic,
    DeleteAccount {
        id: String,
        unlock_at: Option<Instant>,
        logout: Option<SavedAccountTarget>,
    },
    DeleteRule(String),
    DeleteProfile(String),
    Maintenance(MaintenanceAction),
    Ipv6Repair(Ipv6RepairRequest),
    ClearLogs {
        scope: Scope,
        bytes: u64,
    },
}

impl Confirmation {
    fn is_locked(&self) -> bool {
        matches!(self, Self::DeleteAccount { unlock_at: Some(unlock_at), .. }
            if Instant::now() < *unlock_at)
    }
}

#[derive(Clone)]
struct NetworkPrompt {
    fingerprint: String,
    label: String,
}

#[derive(Clone, PartialEq)]
struct SavedAccountTarget {
    id: String,
    username: String,
    network: String,
    scope: Scope,
    revision: u64,
}

impl SavedAccountTarget {
    fn capture(snapshot: &Snapshot, id: &str) -> Option<Self> {
        if !snapshot
            .capabilities
            .iter()
            .any(|item| item == "switch_account")
            || bitnet_runtime::engine::uses_system_authentication(snapshot)
        {
            return None;
        }
        let account = snapshot.accounts.iter().find(|account| account.id == id)?;
        if !account.has_password {
            return None;
        }
        Self::bind(snapshot, account)
    }

    fn bind(snapshot: &Snapshot, account: &bitnet_core::AccountInfo) -> Option<Self> {
        Some(Self {
            id: account.id.clone(),
            username: account.username.clone(),
            network: confirmation_target(snapshot)?.0,
            scope: snapshot.scope,
            revision: snapshot.settings.revision,
        })
    }

    fn matches(&self, snapshot: &Snapshot) -> bool {
        Self::capture(snapshot, &self.id).as_ref() == Some(self)
    }
}

fn is_alternate_adapter(interface: &bitnet_core::NetworkInterface) -> bool {
    let name = interface.name.to_ascii_lowercase();
    interface.virtual_adapter
        || interface.alternate_adapter
        || [
            "bluetooth",
            "蓝牙",
            "loopback",
            "mihomo",
            "wi-fi direct",
            "local proxy",
            "vmware",
            "virtualbox",
            "vethernet",
            "hyper-v",
            "tailscale",
            "wireguard",
        ]
        .iter()
        .any(|kind| name.contains(kind))
        || name.starts_with("本地连接*")
        || name.starts_with("local area connection*")
}

fn selected_binding(snapshot: &Snapshot) -> Option<&bitnet_core::NetworkBinding> {
    snapshot.active_binding.as_ref().filter(|binding| {
        snapshot
            .settings
            .interface_id
            .as_ref()
            .is_none_or(|id| *id == binding.interface_id)
    })
}

fn ipv6_adapter(snapshot: &Snapshot) -> Option<&bitnet_core::NetworkInterface> {
    let binding = selected_binding(snapshot)?;
    snapshot.interfaces.iter().find(|interface| {
        interface.id == binding.interface_id && interface.index == binding.interface_index
    })
}

fn ipv6_maintenance_target(interface: &bitnet_core::NetworkInterface) -> Option<InterfaceTarget> {
    interface
        .ipv6_operable()
        .then(|| InterfaceTarget::from_interface(interface).ok())
        .flatten()
}

// Recheck the same policy when the confirmation returns. The binding or
// address source can change while a dialog is open, even on the same GUID.
fn ipv6_action_available(
    adapter: &bitnet_core::NetworkInterface,
    action: &MaintenanceAction,
) -> bool {
    if !adapter.ipv6_operable() || !adapter.ipv6_config.trusted {
        return false;
    }
    match action {
        MaintenanceAction::EnableIpv6 { .. } => adapter.ipv6_enabled == Some(false),
        MaintenanceAction::DisableIpv6 { .. } | MaintenanceAction::ResetIpv6 { .. } => {
            adapter.ipv6_enabled == Some(true)
        }
        MaintenanceAction::RenewDhcpv6 { .. } => adapter.ipv6_update().dhcp,
        MaintenanceAction::RefreshSlaac { .. } => adapter.ipv6_update().slaac,
        _ => false,
    }
}

fn ipv6_maintenance_available(snapshot: &Snapshot) -> bool {
    cfg!(windows) && !preview_only() && !snapshot.capabilities.iter().any(|c| c == "simulation")
}

fn profile_id_for(profiles: &[bitnet_core::NetworkProfile], name: &str, now: u128) -> String {
    if let Some(profile) = profiles.iter().find(|profile| profile.name.trim() == name) {
        return profile.id.clone();
    }
    (0..=profiles.len())
        .map(|n| format!("profile-{now}-{n}"))
        .find(|id| !profiles.iter().any(|profile| profile.id == *id))
        .expect("at least one candidate is unused")
}

fn confirmation_target(snapshot: &Snapshot) -> Option<(String, String)> {
    let binding = selected_binding(snapshot)?;
    let adapter = snapshot
        .interfaces
        .iter()
        .find(|adapter| adapter.id == binding.interface_id)?;
    let label = match &adapter.ssid {
        Some(ssid) => format!("{} · {ssid}", adapter.name),
        None => adapter.name.clone(),
    };
    Some((
        bitnet_runtime::engine::network_fingerprint(snapshot)?,
        label,
    ))
}

#[derive(Clone)]
enum Message {
    WindowSize(window::Id, iced::Size),
    TogglePanel,
    Anchor(window::Id, Option<iced::Point>, iced::Size),
    Drag,
    Resize(window::Direction),
    PressIp(String),
    ReleaseIp,
    CopyIp(String),
    AddressCopied(bool),
    CopyVersions,
    TrafficOpen(bool),
    TrafficLimit(String),
    TrafficMove(usize, i8),
    TrafficInclude(String),
    TrafficSave(bool),
    VersionsCopied(bool),
    Usage,
    Turn(u8),
    TurnMid(Instant),
    EditNetwork(NetworkSection),
    EditSetting(SettingsTab),
    PanelRead(u64, Scope, dashboard::PanelRead),
    Tick,
    TrayObserved(bool),
    DesktopActivation(Incoming),
    Lifecycle(lifecycle::Event),
    InitialService(bitnet_core::ServiceStatus),
    NotificationSent(Result<(), String>),
    CheckUpdates,
    UpdateChecked(u64, Result<UpdateOutcome, AppError>, CheckTrigger),
    SettingsAction(SettingsAction),
    Connected(Result<Snapshot, AppError>),
    Refreshed(u64, Result<Snapshot, AppError>),
    Completed(u64, Result<ReplyData, AppError>),
    MaintenanceCompleted(Result<MaintenanceResult, AppError>, Option<bool>),
    AccountDeleteReady,
    LogoutOnDelete(Option<SavedAccountTarget>),
    Navigate(Page),
    ServiceObserved(Scope, bitnet_core::ServiceStatus),
    AutostartRefreshed(Result<(), AppError>),
    SetServiceAutostart(bool),
    HealthDetail(Option<HealthDetail>),
    BrowserDetectionOpen(bool),
    ReadBrowserDetection,
    BrowserDetectionRead(BrowserCheckOutcome),
    LanguageChanged(Language),
    AppearanceChanged(Appearance),
    LogLevelChanged(String),
    FlagChanged(SettingFlag, bool),
    AutomaticChanged(bool),
    BeginAutomatic,
    NumberChanged(NumericSetting, String),
    RestoreCheckDefaults,
    OpenHealthEditor,
    HealthPreviewPage(usize),
    HealthEntryChanged(usize, String),
    HealthEntryExpectChanged(usize, HealthCondition),
    HealthEntryValueChanged(usize, String),
    HealthEntryAdded,
    HealthEntryRemoved(usize),
    SaveHealthEditor,
    CancelHealthEditor,
    ToggleAlternateAdapters(usize),
    NetworkBack,
    NetworkPage(usize),
    BeginRule,
    CommitNumber(u64),
    CheckNumberFocus,
    NumberFocus(u64, bool),
    SubmitNumber,
    Run(Command),
    Ask(Confirmation),
    Confirm,
    Cancel,
    Escape,
    MoveFocus(bool),
    DismissNotice,
    Refresh,
    UsernameChanged(String),
    PasswordChanged(String),
    AccountAdd,
    AccountPage(usize),
    AccountCancel,
    AccountSave {
        expected_network: String,
        allow_sign_out: bool,
    },
    SwitchAccount(SavedAccountTarget),
    OpenQuickLogin,
    TemporaryLogin {
        expected_network: String,
        username: String,
    },
    RuleNameChanged(String),
    ProfileNameChanged(String),
    ProfileSave,
    ProfileSelect(String),
    RuleInterfaceChanged(String),
    RuleSsidChanged(String),
    RuleGatewayChanged(String),
    RuleAccountChanged(String),
    RulePriorityChanged(String),
    RuleIgnoreChanged(bool),
    RuleEdit(usize),
    RuleSave,
    RuleCancel,
    InterfaceSelected(Option<(String, Option<String>)>),
    NetworkDecision {
        fingerprint: String,
        allow: Option<bool>,
    },
    TrustPage(usize),
    ImportAction(text_editor::Action),
    ImportSettings,
    CopyDiagnostics,
    RunDiagnostics,
    OpenIpv6Diagnostics,
    SelectRepairAdapter(InterfaceTarget),
    ToggleDiagnosticEvidence,
    AskIpv6Repair(bool),
    DiagnosticsReady(u64, std::sync::Arc<diagnostics::Report>),
    GuidedRepairCompleted(Result<MaintenanceResult, AppError>),
    GuidedRecheckReady(u64, std::sync::Arc<diagnostics::Report>, RepairResult),
    Ipv6StackResetObserved(Result<Option<maintenance::Ipv6StackResetStatus>, AppError>),
    MoreLogs,
    DashboardTick,
    StatisticsTick,
    IgnoreEnter,
    CheckEditor(Instant),
    FilterEvents(bool),
    HistoryRead(u64, u64, Scope, i64, dashboard::PanelRead),
    NewLogs(u64, u64, Scope, Option<Vec<bitnet_core::HistoryEvent>>),
    ExpandLog(i64),
    SelectLog(i64, dashboard::LogField, text_editor::Action),
    CopyLogJson(i64),
    LogCopied(bool),
    #[allow(dead_code)] // External viewer retained for optional desktop integrations.
    OpenDiagnostics,
    DiagnosticsOpened(Result<(), AppError>),
    DiagnosticsCopied(bool),
    #[allow(dead_code)]
    WebLogs(WebAction),
    WebLogsFinished(WebAction, Result<(), LaunchError>),
    WindowOpened(window::Id),
    WindowCloseRequested(window::Id),
    HideWindow,
    TogglePassword,
    ToggleIps,
    RevealTick,
}

// Text-input messages may contain a freshly entered password. Never derive a
// Debug implementation that would expose their payloads to development logs.
impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PasswordChanged(_) => "PasswordChanged([REDACTED])",
            _ => "GuiMessage",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesktopExit {
    Visible,
    Capturing,
    Waiting,
    Exiting,
}

struct SettingsWrite {
    before: Settings,
    replaces_draft: bool,
    importing: bool,
}

struct SettingsDraft {
    settings: Settings,
    status_interval: String,
    health_interval: String,
    retry_maximum: String,
    request_timeout: String,
    log_retention: String,
    history_retention: String,
    dirty: bool,
}
impl SettingsDraft {
    fn new(settings: Settings) -> Self {
        Self {
            status_interval: settings.status_interval_secs.to_string(),
            health_interval: settings.health_interval_secs.to_string(),
            retry_maximum: settings.retry_max_secs.to_string(),
            request_timeout: settings.request_timeout_secs.to_string(),
            log_retention: settings.log_retention_days.to_string(),
            history_retention: settings.history_retention_days.to_string(),
            settings,
            dirty: false,
        }
    }
    fn validated(&self, english: bool) -> Result<Settings, AppError> {
        fn number<T: std::str::FromStr>(s: &str, english: bool) -> Result<T, AppError> {
            s.trim().parse().map_err(|_| {
                AppError::new(
                    ErrorCode::InvalidInput,
                    if english {
                        "Enter a whole number"
                    } else {
                        "请输入整数"
                    },
                )
            })
        }
        let mut settings = self.settings.clone();
        settings.status_interval_secs = number(&self.status_interval, english)?;
        settings.health_interval_secs = number(&self.health_interval, english)?;
        settings.retry_max_secs = number(&self.retry_maximum, english)?;
        settings.request_timeout_secs = number(&self.request_timeout, english)?;
        settings.log_retention_days = number(&self.log_retention, english)?;
        settings.history_retention_days = number(&self.history_retention, english)?;
        settings.validate()?;
        Ok(settings)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum HealthCondition {
    #[default]
    AnySuccess,
    Status,
    BodyEquals,
    BodyContains,
}

impl HealthCondition {
    const ALL: [Self; 4] = [
        Self::AnySuccess,
        Self::Status,
        Self::BodyEquals,
        Self::BodyContains,
    ];

    fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::AnySuccess, false) => "任意 2xx",
            (Self::AnySuccess, true) => "Any 2xx",
            (Self::Status, false) => "指定状态码",
            (Self::Status, true) => "Exact status code",
            (Self::BodyEquals, false) => "正文完全匹配",
            (Self::BodyEquals, true) => "Body equals text",
            (Self::BodyContains, false) => "正文包含文字",
            (Self::BodyContains, true) => "Body contains text",
        }
    }
}

#[derive(Clone, Default)]
struct HealthTarget {
    url: String,
    condition: HealthCondition,
    value: String,
}

fn multiline(value: &str) -> bool {
    value.contains(['\r', '\n', '\u{0085}', '\u{2028}', '\u{2029}'])
}
impl From<ConfigHealthTarget> for HealthTarget {
    fn from(target: ConfigHealthTarget) -> Self {
        let (condition, value) = match target.expect {
            HealthExpect::AnySuccess => (HealthCondition::AnySuccess, String::new()),
            HealthExpect::Status(code) => (HealthCondition::Status, code.to_string()),
            HealthExpect::BodyEquals(body) => (HealthCondition::BodyEquals, body),
            HealthExpect::BodyContains(body) => (HealthCondition::BodyContains, body),
        };
        Self {
            url: target.url,
            condition,
            value,
        }
    }
}

#[derive(Default)]
struct AccountDraft {
    id: Option<String>,
    username: String,
    password: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CredentialRequest {
    VerifyAccount,
    VerifyQuickLogin,
    TemporaryLogin,
    SwitchAccount,
}
impl CredentialRequest {
    fn saves_account(self) -> bool {
        matches!(self, Self::VerifyAccount | Self::VerifyQuickLogin)
    }
}

impl Drop for AccountDraft {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}
#[derive(Default, PartialEq, Eq)]
struct RuleDraft {
    index: Option<usize>,
    name: String,
    interface_id: String,
    ssid: String,
    gateway: String,
    account_id: String,
    priority: String,
    ignore: bool,
}

struct App {
    dashboard: dashboard::State,
    ipv6_observer: bitnet_runtime::client::Ipv6Observer,
    client: Client,
    portable: bool,
    mode: Mode,
    snapshot: Option<Snapshot>,
    snapshot_current: bool,
    draft: SettingsDraft,
    page: Page,
    language: Language,
    appearance: Appearance,
    account: AccountDraft,
    account_editing: bool,
    account_offset: usize,
    quick_login: Option<AccountDraft>,
    rule: RuleDraft,
    profile_name: String,
    statistics: Option<Statistics>,
    log_viewer_busy: bool,
    log_size: Option<(Scope, u64)>,
    diagnostics: Option<std::sync::Arc<diagnostics::Report>>,
    diagnostics_running: bool,
    ipv6_repair: Ipv6Repair,
    import_content: text_editor::Content,
    confirmation: Option<Confirmation>,
    network_return: Page,
    settings_tab: SettingsTab,
    health_preview_offset: usize,
    health_editor: Option<Vec<HealthTarget>>,
    enabling_automatic: bool,
    alternate_adapters: bool,
    network_section: NetworkSection,
    health_detail: Option<HealthDetail>,
    browser_detection_open: bool,
    version_clicks: Option<(Instant, u8)>,
    traffic_editor: Option<TrafficDraft>,
    traffic_pending: bool,
    browser_detection_scan: BrowserDetectionScan,
    browser_checked: Option<Instant>,
    native_service: Option<bitnet_core::ServiceStatus>,
    deferred_scope: Option<Scope>,
    commit_scope: fn(Scope) -> Result<bool, AppError>,
    network_offset: usize,
    primary_adapter_offset: usize,
    notice: Option<(bool, String)>,
    notice_until: Option<Instant>,
    connection_error: Option<AppError>,
    pending_check: bool,
    connecting: bool,
    polling: bool,
    busy: bool,
    pending_settings: Option<SettingsWrite>,
    pending_account_settings: Option<Settings>,
    credential_request: Option<CredentialRequest>,
    number_edit: Option<NumericSetting>,
    settings_due: bool,
    settings_epoch: u64,
    saved_epoch: u64,
    request_epoch: u64,
    window: Option<window::Id>,
    window_ready: bool,
    desktop_exit: DesktopExit,
    lifecycle: lifecycle::State,
    tray_probe_pending: bool,
    startup_automatic: bool,
    tray: Option<tray::Tray>,
    notification_gate: notifications::Gate,
    pending_notification: Option<notifications::Kind>,
    update_policy: UpdatePolicy,
    settings_actions: SettingsActions,
    /// Wall clock until which an entered password is shown in clear text.
    password_revealed_until: Option<Instant>,
    /// Whether IP addresses are shown in clear text. Never persisted.
    held_ip: Option<(String, std::time::Instant)>,
    ips_revealed: bool,
    network_prompt: Option<NetworkPrompt>,
    skipped_network: Option<String>,
    trust_offset: usize,
}

impl App {
    fn new(startup: Startup, tray_ready: bool, started: Instant) -> (Self, Task<Message>) {
        // Do not wait for SCM on the window thread. An explicit scope may
        // connect immediately. Otherwise observe the service before spawning.
        let known = if preview_only() || startup.mode == Mode::System {
            Some(startup.mode.into())
        } else {
            bitnet_desktop::preferred_scope()
        };
        let mode = if known == Some(Scope::System) {
            Mode::System
        } else {
            Mode::User
        };
        let client = Client::frontend(mode.into());
        let tray = tray_ready.then_some(tray::Tray);
        let geometry = gui_preferences::read_geometry();
        let page = Page::Dashboard;
        let mut app = Self {
            client,
            portable: bitnet_runtime::client::is_portable(),
            mode,
            snapshot: None,
            snapshot_current: false,
            draft: SettingsDraft::new(Settings::default()),
            page,
            language: Language::Chinese,
            appearance: Appearance::System,
            account: AccountDraft::default(),
            account_editing: false,
            account_offset: 0,
            quick_login: None,
            rule: RuleDraft::default(),
            profile_name: String::new(),
            dashboard: dashboard::State::default(),
            ipv6_observer: Default::default(),
            statistics: None,
            log_viewer_busy: false,
            log_size: None,
            diagnostics: None,
            diagnostics_running: false,
            ipv6_repair: Ipv6Repair::default(),
            import_content: text_editor::Content::new(),
            confirmation: None,
            network_return: Page::Dashboard,
            settings_tab: SettingsTab::General,
            health_preview_offset: 0,
            health_editor: None,
            enabling_automatic: false,
            alternate_adapters: gui_preferences::alternate_adapters(),
            network_section: NetworkSection::Adapters,
            health_detail: None,
            browser_detection_open: false,
            version_clicks: None,
            traffic_editor: None,
            traffic_pending: false,
            browser_detection_scan: BrowserDetectionScan::default(),
            browser_checked: None,
            native_service: None,
            deferred_scope: None,
            commit_scope: Self::commit_scope_change,
            network_offset: 0,
            primary_adapter_offset: 0,
            notice: None,
            notice_until: None,
            connection_error: None,
            pending_check: false,
            connecting: true,
            polling: false,
            busy: false,
            pending_settings: None,
            pending_account_settings: None,
            credential_request: None,
            number_edit: None,
            settings_due: false,
            settings_epoch: 0,
            saved_epoch: 0,
            request_epoch: 0,
            window: None,
            window_ready: false,
            desktop_exit: DesktopExit::Visible,
            tray_probe_pending: false,
            lifecycle: lifecycle::State::new(started, startup.tray_child),
            startup_automatic: startup.enable_automatic,
            tray,
            notification_gate: notifications::Gate::default(),
            pending_notification: None,
            update_policy: UpdatePolicy::new(),
            settings_actions: SettingsActions::default(),
            password_revealed_until: None,
            held_ip: None,
            ips_revealed: false,
            network_prompt: None,
            skipped_network: None,
            trust_offset: 0,
        };
        app.dashboard.show_all = gui_preferences::show_all_events();
        app.dashboard.compact = geometry.is_some_and(gui_preferences::Geometry::compact);
        let mut tasks = if known.is_some() {
            vec![Self::connect(app.client.clone()), app.observe_service()]
        } else {
            vec![Task::perform(
                Client::observe_service(None),
                Message::InitialService,
            )]
        };
        if !preview_only() && !tray_ready {
            tasks.push(Task::perform(
                Client::refresh_personal_autostart(),
                Message::AutostartRefreshed,
            ));
        }
        if cfg!(windows) && !preview_only() {
            tasks.push(Self::observe_ipv6_stack_reset());
        }
        tasks.push(app.open_window());
        (app, Task::batch(tasks))
    }

    fn connect(client: Client) -> Task<Message> {
        Task::perform(
            async move { client.connect_frontend(true).await },
            Message::Connected,
        )
    }

    fn password_visible(&self) -> bool {
        self.password_revealed_until
            .is_some_and(|until| Instant::now() < until)
    }

    fn reveal_password(&mut self) {
        self.password_revealed_until = if self.password_visible() {
            None
        } else {
            Some(Instant::now() + Duration::from_secs(5))
        };
    }

    fn t(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.language == Language::English {
            en
        } else {
            zh
        }
    }
    fn english(&self) -> bool {
        self.language == Language::English
    }
    fn set_language(&mut self, language: Language) {
        self.language = language;
    }
    fn login_message(snapshot: &Snapshot) -> Message {
        if snapshot.network_trusted {
            Message::Run(Command::Login {
                account_id: None,
                force: false,
                confirmed: false,
            })
        } else {
            Message::Ask(Confirmation::LoginOnce)
        }
    }
    fn login_draft(&self) -> &AccountDraft {
        self.quick_login.as_ref().unwrap_or(&self.account)
    }
    fn login_draft_mut(&mut self) -> &mut AccountDraft {
        self.quick_login.as_mut().unwrap_or(&mut self.account)
    }
    fn take_confirmed_password(
        &mut self,
        username: &str,
        expected_network: &str,
    ) -> Option<Secret> {
        if self.busy || !self.snapshot_current {
            return None;
        }
        if self
            .snapshot
            .as_ref()
            .and_then(confirmation_target)
            .is_none_or(|(target, _)| target != expected_network)
        {
            self.login_draft_mut().password.zeroize();
            self.show_notice(
                true,
                self.t(
                    "登录网络已变化，请重新确认",
                    "The sign-in network changed. Confirm the new network.",
                )
                .into(),
            );
            return None;
        }
        let draft = self.login_draft_mut();
        if draft.username.trim() != username || draft.password.is_empty() {
            return None;
        }
        Some(Secret::new(std::mem::take(&mut draft.password)))
    }
    fn prepare_login(
        &mut self,
        expected_network: String,
        temporary_username: Option<String>,
        allow_sign_out: bool,
    ) -> Task<Message> {
        let temporary = temporary_username.is_some();
        if multiline(&self.login_draft().password) || multiline(&self.login_draft().username) {
            return Task::none();
        }
        if self.busy
            || !self.snapshot_current
            || self.confirmation.is_some()
            || (temporary && self.quick_login.is_none())
        {
            return Task::none();
        }
        let username =
            temporary_username.unwrap_or_else(|| self.login_draft().username.trim().to_owned());
        if username.is_empty() || self.login_draft().password.is_empty() {
            self.show_notice(
                true,
                self.t(
                    "请输入校园账号和密码",
                    "Enter your campus username and password.",
                )
                .into(),
            );
            return Task::none();
        }
        let Some(snapshot) = &self.snapshot else {
            return Task::none();
        };
        if temporary && snapshot.session.auth == AuthState::Authenticated {
            self.show_notice(
                true,
                self.t(
                    "已有校园网会话在线",
                    "A campus network session is already active.",
                )
                .into(),
            );
            return Task::none();
        }
        if !temporary && !allow_sign_out && snapshot.session.auth == AuthState::Authenticated {
            self.verification_session_changed();
            return Task::none();
        }
        let capability = if temporary {
            "login_once"
        } else {
            "verify_account"
        };
        if !snapshot.capabilities.iter().any(|item| item == capability) {
            self.show_notice(
                true,
                self.t(
                    "请更新认证引擎后重试",
                    "Update the authentication engine and try again.",
                )
                .into(),
            );
            return Task::none();
        }
        if bitnet_runtime::engine::uses_system_authentication(snapshot) {
            self.show_notice(
                true,
                self.t(
                    "BIT-mobile 由系统登录。请在使用校园门户的网络上继续。",
                    "Your system signs in to BIT-mobile. Use a campus portal network to continue.",
                )
                .into(),
            );
            return Task::none();
        }
        self.clear_notice();
        self.password_revealed_until = None;
        let Some(password) = self.take_confirmed_password(&username, &expected_network) else {
            return Task::none();
        };
        if temporary {
            return self.execute(Command::LoginOnce {
                username,
                password,
                expected_network,
            });
        }
        let id = self
            .login_draft()
            .id
            .clone()
            .unwrap_or_else(|| format!("account-{}", bitnet_core::now_ms()));
        self.execute(Command::VerifyAccount {
            id,
            username,
            password,
            expected_network,
            allow_sign_out,
        })
    }
    fn verification_session_changed(&mut self) {
        self.show_notice(
            true,
            self.t(
                "校园网已登录，已保留当前连接。请刷新后重试",
                "A session is now active. It was kept online. Refresh and try again.",
            )
            .into(),
        );
    }
    fn switch_saved_account(
        &mut self,
        target: SavedAccountTarget,
        confirmed: bool,
    ) -> Task<Message> {
        if self.busy || !self.snapshot_current {
            return Task::none();
        }
        let Some(snapshot) = self
            .snapshot
            .as_ref()
            .filter(|snapshot| target.matches(snapshot))
        else {
            self.show_notice(
                true,
                self.t(
                    "账号或网络已变化，请刷新后重新选择",
                    "The account or network changed. Refresh and choose again.",
                )
                .into(),
            );
            return Task::none();
        };
        let disconnecting = snapshot.session.auth != AuthState::Unauthenticated
            && snapshot.session.username.as_deref() != Some(&target.username);
        if disconnecting && !confirmed {
            self.confirmation = Some(Confirmation::SwitchAccount(target));
            return self.open_window();
        }
        self.execute(Command::SwitchAccount {
            id: target.id,
            expected_network: target.network,
            expected_scope: target.scope,
            expected_revision: target.revision,
            confirmed,
        })
    }

    fn title(&self, _: window::Id) -> String {
        let app = if preview_only() {
            self.t("BitNet 预览", "BitNet Preview")
        } else {
            "BitNet"
        };
        format!("{app} · {}", self.page.label(self.english()))
    }
    fn theme(&self, _: window::Id) -> Option<Theme> {
        match self.appearance {
            Appearance::System => None,
            Appearance::Light => Some(design::theme("light")),
            Appearance::Dark => Some(design::theme("dark")),
        }
    }
    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            if self.desktop_exit == DesktopExit::Visible
                && self.page == Page::Statistics
                && self.snapshot_current
            {
                iced::time::every(Duration::from_secs(60)).map(|_| Message::StatisticsTick)
            } else {
                Subscription::none()
            },
            if self.desktop_exit == DesktopExit::Visible
                && (self.page == Page::Logs
                    || (self.page == Page::Dashboard && !self.compact_dashboard()))
            {
                iced::time::every(Duration::from_secs(1)).map(|_| Message::DashboardTick)
            } else {
                Subscription::none()
            },
            window::resize_events().map(|(id, size)| Message::WindowSize(id, size)),
            iced::time::every(Duration::from_secs(2)).map(|_| Message::Tick),
            if self.password_revealed_until.is_some() {
                iced::time::every(Duration::from_millis(250)).map(|_| Message::RevealTick)
            } else {
                Subscription::none()
            },
            iced::event::listen_with(|e, _, _| match e {
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                    iced::mouse::Button::Left,
                )) => Some(Message::ReleaseIp),
                _ => None,
            }),
            window::close_requests().map(Message::WindowCloseRequested),
            window::close_events().map(|id| Message::Lifecycle(lifecycle::Event::Closed(id))),
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                    iced::mouse::Button::Left,
                ))
                | iced::Event::Keyboard(iced::keyboard::Event::KeyReleased {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab),
                    ..
                }) => Some(Message::CheckNumberFocus),
                iced::Event::Window(window::Event::Unfocused) => Some(Message::SubmitNumber),
                _ => None,
            }),
            iced::keyboard::listen().filter_map(|event| match event {
                iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                    ..
                } => Some(Message::Escape),
                iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab),
                    modifiers,
                    ..
                } if modifiers.is_empty() || modifiers == iced::keyboard::Modifiers::SHIFT => {
                    Some(Message::MoveFocus(modifiers.shift()))
                }
                _ => None,
            }),
        ])
    }
    fn open_window(&mut self) -> Task<Message> {
        if self.desktop_exit != DesktopExit::Visible {
            return Task::none();
        }
        if let Some(id) = self.window {
            return Self::focus_window(id);
        }
        let size = dashboard::minimum(self.compact_dashboard());
        let mut settings = window::Settings {
            icon: window::icon::from_rgba(
                include_bytes!("../../bitnet-desktop/icons/all-good.rgba").to_vec(),
                32,
                32,
            )
            .ok(),
            size,
            min_size: Some(size),
            decorations: false,
            // Vello supplies per-pixel coverage for the outer corners.
            transparent: true,
            exit_on_close_request: false,
            ..Default::default()
        };
        #[cfg(windows)]
        {
            // Winit leaves a one-pixel non-client edge for the DWM shadow.
            settings.platform_specific.undecorated_shadow = true;
        }
        if !self.lifecycle.retried {
            if let Some(g) = gui_preferences::read_geometry() {
                g.apply(&mut settings);
            }
        }
        let (id, task) = window::open(settings);
        self.window = Some(id);
        self.window_ready = false;
        Task::batch([task.map(Message::WindowOpened), self.watch_window_open(id)])
    }
    #[cfg(windows)]
    fn focus_window(id: window::Id) -> Task<Message> {
        // The native restore shows the window behind winit's back. Walking back
        // to Windowed first tells winit the window is visible again, otherwise
        // its next hide request sees an unchanged visibility flag and does
        // nothing.
        window::set_mode(id, window::Mode::Windowed)
            .chain(window::run(id, |window| window_placement::restore(window)).discard())
            .chain(window::gain_focus(id))
    }
    #[cfg(not(windows))]
    fn focus_window(id: window::Id) -> Task<Message> {
        window::minimize(id, false).chain(window::gain_focus(id))
    }
    fn page_close_action(&self) -> Message {
        match self.page {
            Page::Networks if self.network_section == NetworkSection::RuleEditor => {
                Message::RuleCancel
            }
            Page::Networks => Message::NetworkBack,
            Page::Settings if self.settings_tab == SettingsTab::Trust => {
                Message::Navigate(Page::Networks)
            }
            Page::Report => Message::Navigate(Page::Diagnostics),
            _ => Message::Navigate(Page::Dashboard),
        }
    }

    fn active_usage(&self) -> Result<&bitnet_core::GatewaySession, &'static str> {
        let Some(snapshot) = self.snapshot.as_ref().filter(|_| self.snapshot_current) else {
            return Err(self.t("尚未连接后台", "Engine disconnected"));
        };
        let session = &snapshot.session;
        if session.auth != AuthState::Authenticated {
            return Err(self.t("当前未激活此账号", "This account is not active"));
        }
        if session.bytes_used.is_none()
            && session.online_seconds.is_none()
            && !session.balance.is_some_and(f64::is_finite)
        {
            return Err(self.t(
                "已登录，网关暂未返回用量数据",
                "Signed in. The gateway has not reported usage yet.",
            ));
        }
        Ok(session)
    }

    fn visible_network_prompt(&self) -> Option<&NetworkPrompt> {
        self.network_prompt.as_ref().filter(|_| {
            self.snapshot_current
                && !self.enabling_automatic
                && self.health_editor.is_none()
                && !self.account_editing
                && self.settings_actions.ipv6_editor.is_none()
                && self.settings_actions.update_install.is_none()
                && self.health_detail.is_none()
                && !self.browser_detection_open
                && self.traffic_editor.is_none()
                && self.quick_login.is_none()
        })
    }

    fn apply_snapshot(&mut self, snapshot: Snapshot) {
        if self.snapshot.as_ref().is_some_and(|previous| {
            previous.scope != snapshot.scope || previous.app_version != snapshot.app_version
        }) {
            self.statistics = None;
            self.dashboard.reset_queries();
            self.diagnostics = None;
            self.diagnostics_running = false;
            self.ipv6_repair.invalidate();
            if matches!(self.confirmation, Some(Confirmation::Ipv6Repair(_))) {
                self.confirmation = None;
            }
            if self.page == Page::Report {
                self.page = Page::Diagnostics;
            }
        }
        if self
            .snapshot
            .as_ref()
            .is_some_and(|old| old.scope != snapshot.scope)
        {
            self.reset_scope_inputs();
            self.log_size = None;
        }
        let target = confirmation_target(&snapshot);
        if let Some(draft) = &mut self.quick_login {
            let old = self.snapshot.as_ref().and_then(confirmation_target);
            if old.as_ref().map(|(fp, _)| fp) != target.as_ref().map(|(fp, _)| fp) {
                draft.password.zeroize();
                self.password_revealed_until = None;
            }
        }
        if let Some((fingerprint, _)) = &target {
            if self
                .skipped_network
                .as_ref()
                .is_some_and(|previous| previous != fingerprint)
            {
                self.skipped_network = None;
            }
        }
        self.network_prompt = target.and_then(|(fingerprint, label)| {
            (snapshot
                .capabilities
                .iter()
                .any(|item| item == "network_permissions")
                && snapshot.settings.automatic
                && !snapshot.settings.paused
                && !snapshot.verification_hold
                && !snapshot.network_trusted
                && !snapshot.accounts.is_empty()
                && snapshot.environment != Environment::NonCampus
                && snapshot.session.auth != AuthState::Unknown
                && !bitnet_runtime::engine::uses_system_authentication(&snapshot)
                && !bitnet_runtime::engine::network_permission_denied(&snapshot)
                && self.skipped_network.as_ref() != Some(&fingerprint))
            .then_some(NetworkPrompt { fingerprint, label })
        });
        if self.tray.is_none() {
            if let Some(kind) = self
                .notification_gate
                .observe(&snapshot, bitnet_core::now_secs())
            {
                self.pending_notification = Some(kind);
            }
        }
        if !self.draft.dirty {
            self.draft = SettingsDraft::new(snapshot.settings.clone());
            self.language = if snapshot.settings.language == "en" {
                Language::English
            } else {
                Language::Chinese
            };
            self.appearance = match snapshot.settings.theme.as_str() {
                "light" => Appearance::Light,
                "dark" => Appearance::Dark,
                _ => Appearance::System,
            };
        }
        self.snapshot_current = true;
        self.connection_error = None;
        // Retain a fresher explicit sample until the daemon catches up.
        if self.native_service.as_ref().is_some_and(|native| {
            let service = &snapshot.service;
            native.installed == service.installed
                && native.running == service.running
                && native.enabled == service.enabled
                && native.detail == service.detail
        }) {
            self.native_service = None;
        }
        self.snapshot = Some(snapshot);
    }
    fn can_start_service(&self) -> bool {
        !self.busy
            && !self.connecting
            && self.observed_service().is_some_and(|service| {
                service.installed && !service.running && service.detail.is_none()
            })
    }
    fn mode_switch_has_pending_changes(&self) -> bool {
        self.draft.dirty
            || !self.account.username.is_empty()
            || !self.account.password.is_empty()
            || self
                .quick_login
                .as_ref()
                .is_some_and(|draft| !draft.username.is_empty() || !draft.password.is_empty())
            || self.health_editor.is_some()
            || self.settings_actions.ipv6_editor.is_some()
            || !self.import_content.text().trim().is_empty()
            || !self.profile_name.trim().is_empty()
            || self.traffic_editor.is_some()
            || self.network_section == NetworkSection::RuleEditor
    }
    fn reset_scope_inputs(&mut self) {
        if self.mode_switch_has_pending_changes() {
            self.show_notice(
                true,
                self.t(
                    "后台已切换，请在新后台重新输入尚未提交的内容",
                    "The background engine changed. Enter pending input again.",
                )
                .into(),
            );
        }
        self.health_editor = None;
        self.health_preview_offset = 0;
        self.profile_name.clear();
        self.rule = RuleDraft::default();
        self.import_content = text_editor::Content::new();
        self.quick_login = None;
        self.confirmation = None;
        self.account_editing = false;
        self.password_revealed_until = None;
        self.network_prompt = None;
        self.skipped_network = None;
        self.trust_offset = 0;
        self.account_offset = 0;
        self.account = AccountDraft::default();
        self.enabling_automatic = false;
        self.network_section = NetworkSection::Adapters;
        self.health_detail = None;
        self.network_offset = 0;
        self.primary_adapter_offset = 0;
        self.settings_actions.reset_scope();
        self.version_clicks = None;
        self.traffic_pending = false;
        self.traffic_editor = None;
        self.draft = SettingsDraft::new(Settings::default());
        self.number_edit = None;
        self.settings_due = false;
        self.settings_epoch = self.settings_epoch.wrapping_add(1);
    }
    fn commit_scope_change(scope: Scope) -> Result<bool, AppError> {
        if preview_only() || maintenance::maintenance_in_progress() {
            return Ok(false);
        }
        bitnet_desktop::save_scope(scope)?;
        Ok(true)
    }

    fn switch_scope(&mut self, scope: Scope) -> Option<Task<Message>> {
        if self.busy || self.desktop_exit != DesktopExit::Visible || scope == self.mode.into() {
            return None;
        }
        match (self.commit_scope)(scope) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(error) => {
                self.error(error);
                return None;
            }
        }
        self.reset_scope_inputs();
        self.mode = match scope {
            Scope::System => Mode::System,
            Scope::User => Mode::User,
        };
        self.request_epoch = self.request_epoch.wrapping_add(1);
        self.client = Client::frontend(scope);
        self.ipv6_observer = Default::default();
        self.snapshot = None;
        self.native_service = None;
        self.snapshot_current = false;
        self.connection_error = None;
        self.statistics = None;
        self.dashboard.reset_queries();
        self.log_size = None;
        self.diagnostics = None;
        self.diagnostics_running = false;
        self.ipv6_repair.invalidate();
        self.update_policy = UpdatePolicy::new();
        self.connecting = true;
        Some(Task::batch([
            Self::connect(self.client.clone()),
            self.observe_service(),
        ]))
    }

    fn observed_service(&self) -> Option<&bitnet_core::ServiceStatus> {
        self.native_service
            .as_ref()
            .or_else(|| self.snapshot.as_ref().map(|s| &s.service))
    }
    fn observe_service(&mut self) -> Task<Message> {
        let origin = self.mode.into();
        self.lifecycle.service_checked = Instant::now();
        Task::perform(Client::observe_service(Some(origin)), move |service| {
            Message::ServiceObserved(origin, service)
        })
    }
    fn supports_ipv6_observation(&self) -> bool {
        self.snapshot_current
            && self.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot
                    .capabilities
                    .iter()
                    .any(|capability| capability == "observe_ipv6")
            })
    }

    fn refresh_view_ipv6(&self, check_external: bool) -> Task<Message> {
        if !self.supports_ipv6_observation() {
            return Task::none();
        }
        Task::future(
            self.ipv6_observer
                .clone()
                .observe(self.client.clone(), check_external),
        )
        .discard()
    }

    fn can_read_log_size(&self) -> bool {
        self.snapshot_current
            && !self.busy
            && self.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot
                    .capabilities
                    .iter()
                    .any(|item| item == "clear_logs")
            })
    }

    fn current_log_size(&self) -> Option<(Scope, u64)> {
        let (scope, bytes) = self.log_size?;
        self.snapshot
            .as_ref()
            .filter(|snapshot| snapshot.scope == scope && self.snapshot_current)?;
        Some((scope, bytes))
    }
    fn refresh(&mut self) -> Task<Message> {
        if self.polling || self.connecting {
            return Task::none();
        }
        self.polling = true;
        let epoch = self.request_epoch;
        let visible = self.window_ready && self.desktop_exit == DesktopExit::Visible;
        let client = self.client.clone();
        let status = Task::perform(async move { client.poll_status().await }, move |result| {
            Message::Refreshed(epoch, result)
        });
        if visible && matches!(self.page, Page::Status | Page::Dashboard) {
            Task::batch([status, self.refresh_view_ipv6(false)])
        } else {
            status
        }
    }
    fn execute(&mut self, command: Command) -> Task<Message> {
        if self.busy {
            return Task::none();
        }
        self.busy = true;
        self.request_epoch = self.request_epoch.wrapping_add(1);
        let replaces_draft = matches!(command, Command::SettingsPut { .. });
        self.pending_settings = matches!(
            command,
            Command::SettingsPut { .. }
                | Command::EnableAutomatic { .. }
                | Command::Resume
                | Command::Pause
                | Command::ForgetNetworkPermission { .. }
        )
        .then(|| SettingsWrite {
            before: self.snapshot.as_ref().map_or_else(
                || self.draft.settings.clone(),
                |snapshot| snapshot.settings.clone(),
            ),
            replaces_draft,
            importing: false,
        });
        self.pending_check = matches!(command, Command::Check);
        self.credential_request = match &command {
            Command::VerifyAccount { .. } if self.quick_login.is_some() => {
                Some(CredentialRequest::VerifyQuickLogin)
            }
            Command::VerifyAccount { .. } => Some(CredentialRequest::VerifyAccount),
            Command::LoginOnce { .. } => Some(CredentialRequest::TemporaryLogin),
            Command::SwitchAccount { .. } => Some(CredentialRequest::SwitchAccount),
            _ => None,
        };
        if replaces_draft {
            self.saved_epoch = self.settings_epoch;
        }
        if let (
            Command::AccountPut { id, .. }
            | Command::VerifyAccount { id, .. }
            | Command::SwitchAccount { id, .. },
            Some(snapshot),
        ) = (&command, &self.snapshot)
        {
            // An account save advances the revision and clears its rejected marker.
            let mut expected = snapshot.settings.clone();
            self.pending_account_settings = expected.revision.checked_add(1).map(|revision| {
                expected.revision = revision;
                if self
                    .credential_request
                    .is_some_and(CredentialRequest::saves_account)
                    || matches!(command, Command::SwitchAccount { .. })
                    || expected.selected_account.is_none()
                {
                    expected.selected_account = Some(id.clone());
                }
                expected.blocked_accounts.retain(|blocked| blocked != id);
                expected
            });
        }
        if self.pending_settings.is_none() {
            self.clear_notice();
        }
        let epoch = self.request_epoch;
        let client = self.client.clone();
        Task::perform(
            async move { client.command(command).await },
            move |result| Message::Completed(epoch, result),
        )
    }
    fn error(&mut self, error: AppError) {
        self.show_notice(true, format!("{} · {:?}", error.message, error.code));
    }
    fn show_notice(&mut self, is_error: bool, message: String) {
        self.notice = Some((is_error, message));
        self.notice_until =
            Some(Instant::now() + Duration::from_secs(if is_error { 10 } else { 5 }));
    }
    fn clear_notice(&mut self) {
        self.notice = None;
        self.notice_until = None;
    }
    fn mark_settings_dirty(&mut self) {
        self.draft.dirty = true;
        self.settings_epoch = self.settings_epoch.wrapping_add(1);
    }

    fn allows_maintenance(&self, action: &MaintenanceAction) -> bool {
        !self.portable
            || !matches!(
                action,
                MaintenanceAction::ServiceInstall
                    | MaintenanceAction::ServiceStart
                    | MaintenanceAction::ServiceStop
                    | MaintenanceAction::ServiceRemove { .. }
                    | MaintenanceAction::Repair
                    | MaintenanceAction::SetAutostart { .. }
                    | MaintenanceAction::SetGuiAutostart { .. }
                    | MaintenanceAction::InstallUpdate
                    | MaintenanceAction::InstallCheckedUpdate { .. }
                    | MaintenanceAction::RollbackUpdate
            )
    }

    fn maintain(&mut self, action: MaintenanceAction) -> Task<Message> {
        if self.busy || self.connecting || !self.allows_maintenance(&action) {
            return Task::none();
        }
        if preview_only() {
            self.show_notice(
                false,
                self.t(
                    "预览模式不执行系统维护",
                    "System maintenance is disabled in preview mode",
                )
                .into(),
            );
            return Task::none();
        }
        if let Some(target) = action.ipv6_target() {
            if !self
                .ipv6_maintenance_adapter(target)
                .is_some_and(|adapter| ipv6_action_available(adapter, &action))
            {
                self.error(AppError::new(
                    ErrorCode::Unavailable,
                    self.t(
                        "无法确认这块网卡的 IPv6 状态，请刷新后重试",
                        "This adapter’s IPv6 setting could not be confirmed. Refresh and try again.",
                    ),
                ));
                return Task::none();
            }
        }
        self.busy = true;
        self.request_epoch = self.request_epoch.wrapping_add(1);
        let current_scope = self
            .snapshot
            .as_ref()
            .map(|s| s.scope)
            .unwrap_or_else(|| self.mode.into());
        let scope = match action {
            MaintenanceAction::ServiceInstall
            | MaintenanceAction::ServiceStart
            | MaintenanceAction::ServiceStop
            | MaintenanceAction::ServiceRemove { .. }
            | MaintenanceAction::Repair
            | MaintenanceAction::SetAutostart { .. }
            | MaintenanceAction::EnableIpv6 { .. }
            | MaintenanceAction::DisableIpv6 { .. }
            | MaintenanceAction::ResetIpv6 { .. }
            | MaintenanceAction::RenewDhcpv6 { .. }
            | MaintenanceAction::RefreshSlaac { .. } => Scope::System,
            _ => current_scope,
        };
        let autostart = match action {
            MaintenanceAction::SetAutostart { enabled } => Some(enabled),
            _ => None,
        };
        Task::perform(maintenance::execute(scope, action, true), move |result| {
            Message::MaintenanceCompleted(result, autostart)
        })
    }
    fn ipv6_maintenance_adapter(
        &self,
        target: &InterfaceTarget,
    ) -> Option<&bitnet_core::NetworkInterface> {
        let snapshot = self
            .snapshot
            .as_ref()
            .filter(|snapshot| self.snapshot_current && ipv6_maintenance_available(snapshot))?;
        snapshot
            .interfaces
            .iter()
            .find(|interface| ipv6_maintenance_target(interface).as_ref() == Some(target))
    }
    fn save_settings(&mut self) -> Task<Message> {
        if self.busy || !self.snapshot_current {
            self.settings_due = self.draft.dirty;
            return Task::none();
        }
        self.settings_due = false;
        self.number_edit = None;
        match self.draft.validated(self.english()) {
            Ok(settings) => {
                // Edits belong to the revision they started from. A later status
                // poll must not silently turn a stale edit into a valid overwrite.
                let revision = self.draft.settings.revision;
                self.execute(Command::SettingsPut {
                    settings,
                    expected_revision: revision,
                })
            }
            Err(error) => {
                // Validation can run during a close. Keep the text so the
                // user can correct it after the window regains focus.
                self.error(error);
                Task::none()
            }
        }
    }

    fn logout_target(&self, id: &str) -> Option<SavedAccountTarget> {
        let s = self.snapshot.as_ref()?;
        if !self.snapshot_current
            || s.session.auth != AuthState::Authenticated
            || bitnet_runtime::engine::uses_system_authentication(s)
            || !s
                .capabilities
                .iter()
                .any(|c| c == "logout_and_delete_account")
        {
            return None;
        }
        let account = s
            .accounts
            .iter()
            .find(|a| a.id == id && s.session.username.as_ref() == Some(&a.username))?;
        SavedAccountTarget::bind(s, account)
    }

    fn is_current_account(&self, id: &str) -> bool {
        self.snapshot.as_ref().is_some_and(|s| {
            s.settings.selected_account.as_deref() == Some(id)
                || (s.session.auth == AuthState::Authenticated
                    && s.accounts
                        .iter()
                        .any(|a| a.id == id && s.session.username.as_ref() == Some(&a.username)))
        })
    }

    fn validated_targets(&self) -> Result<Settings, AppError> {
        let mut next = self.draft.settings.clone();
        if let Some(entries) = &self.health_editor {
            let mut targets = Vec::with_capacity(entries.len());
            for entry in entries {
                let expect = match entry.condition {
                    HealthCondition::AnySuccess => HealthExpect::AnySuccess,
                    HealthCondition::Status => HealthExpect::Status(
                        entry
                            .value
                            .trim()
                            .parse()
                            .ok()
                            .filter(|v| (100..=599).contains(v))
                            .ok_or_else(|| {
                                AppError::new(
                                    ErrorCode::InvalidInput,
                                    "请输入 100 到 599 之间的 HTTP 状态码。",
                                )
                            })?,
                    ),
                    HealthCondition::BodyEquals => HealthExpect::BodyEquals(entry.value.clone()),
                    HealthCondition::BodyContains => {
                        HealthExpect::BodyContains(entry.value.clone())
                    }
                };
                targets.push(ConfigHealthTarget {
                    url: entry.url.trim().to_owned(),
                    expect,
                });
            }
            next.set_health_targets(targets)?;
        } else if let Some(targets) = &self.settings_actions.ipv6_editor {
            next.set_ipv6_targets(targets.clone())?;
        }
        Ok(next)
    }
    fn check_editor(&mut self) {
        self.settings_actions.editor_result =
            Some(self.validated_targets().map(|_| ()).map_err(|e| e.message));
    }
    fn save_editor(&mut self, ipv6: bool) -> Task<Message> {
        if self.busy
            || (if ipv6 {
                self.settings_actions.ipv6_editor.is_none()
            } else {
                self.health_editor.is_none()
            })
        {
            return Task::none();
        }
        match self.validated_targets() {
            Ok(next) => {
                self.draft.settings = next;
                self.health_editor = None;
                self.settings_actions.ipv6_editor = None;
                self.settings_actions.editor_edit = None;
                self.clear_notice();
                self.mark_settings_dirty();
                self.save_settings()
            }
            Err(err) => {
                self.error(err);
                Task::none()
            }
        }
    }
    fn update(&mut self, message: Message) -> Task<Message> {
        if self.desktop_exit == DesktopExit::Exiting
            && !matches!(
                message,
                Message::Lifecycle(_) | Message::DesktopActivation(_) | Message::WindowOpened(_)
            )
        {
            return Task::none();
        }
        if matches!(&message, Message::Completed(epoch, _) if !self.busy || *epoch != self.request_epoch)
        {
            return Task::none();
        }
        self.guard_update();
        let task = self.handle_update(message);
        self.finish_update();
        task
    }

    fn handle_update(&mut self, message: Message) -> Task<Message> {
        let failed = matches!(
            &message,
            Message::Completed(_, Err(_))
                | Message::SettingsAction(
                    SettingsAction::HistoryExportSaved(Err(_))
                        | SettingsAction::ExportSaved(Err(_))
                        | SettingsAction::ExportPrepared(_, _, Err(_))
                        | SettingsAction::HistoryExportPrepared(_, Err(_))
                        | SettingsAction::ExportCopied(false)
                )
                | Message::MaintenanceCompleted(Err(_), _)
                | Message::GuidedRepairCompleted(Err(_))
        );
        let edit = matches!(
            &message,
            Message::HealthEntryChanged(..)
                | Message::HealthEntryExpectChanged(..)
                | Message::HealthEntryValueChanged(..)
                | Message::HealthEntryAdded
                | Message::HealthEntryRemoved(_)
                | Message::SettingsAction(
                    SettingsAction::Ipv6TargetChanged(..)
                        | SettingsAction::RemoveIpv6Target(_)
                        | SettingsAction::AddIpv6Target
                )
        );
        let opening = matches!(
            &message,
            Message::OpenHealthEditor | Message::SettingsAction(SettingsAction::OpenIpv6Editor)
        );
        let importing = self.page == Page::Settings && self.settings_tab == SettingsTab::Transfer;
        let profiles =
            self.page == Page::Networks && self.network_section == NetworkSection::Profiles;
        let task = self.update_inner(message);
        if profiles
            && (self.page != Page::Networks || self.network_section != NetworkSection::Profiles)
        {
            self.profile_name.clear();
        }
        if importing && (self.page != Page::Settings || self.settings_tab != SettingsTab::Transfer)
        {
            self.import_content = text_editor::Content::new();
        }
        if self.health_editor.is_none() && self.settings_actions.ipv6_editor.is_none() {
            self.settings_actions.editor_edit = None;
            self.settings_actions.editor_result = None;
        } else if opening {
            self.settings_actions.editor_edit = None;
            self.check_editor();
        } else if edit {
            let now = Instant::now();
            self.settings_actions.editor_result = None;
            self.settings_actions.editor_edit = Some(now);
            return Task::batch([
                task,
                Task::perform(
                    async { tokio::time::sleep(Duration::from_millis(500)).await },
                    move |_| Message::CheckEditor(now),
                ),
            ]);
        }
        if failed
            && matches!(
                self.desktop_exit,
                DesktopExit::Capturing | DesktopExit::Waiting
            )
        {
            return Task::batch([task, self.cancel_exit()]);
        }
        Task::batch([task, self.advance_exit()])
    }

    fn update_inner(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::WindowSize(id, size) => {
                self.remember_size(id, size);
                Task::none()
            }
            Message::TogglePanel => self.toggle_density(),
            Message::Anchor(id, p, size) => self.anchor(id, p, size),
            Message::Resize(dir) => self
                .window
                .map_or_else(Task::none, |id| window::drag_resize(id, dir)),
            Message::Drag => self.window.map_or_else(Task::none, window::drag),
            Message::PressIp(value) => {
                self.held_ip = Some((value, std::time::Instant::now()));
                Task::none()
            }
            Message::ReleaseIp => {
                if let Some((value, t)) = self.held_ip.take() {
                    if t.elapsed().as_millis() < 250 {
                        return self.update_inner(Message::CopyIp(value));
                    }
                }
                Task::none()
            }
            Message::CopyIp(value) => {
                iced::clipboard::write(value).map(|result| Message::AddressCopied(result.is_ok()))
            }
            Message::AddressCopied(ok) => {
                self.show_notice(
                    !ok,
                    if ok {
                        self.t("已复制地址", "Address copied")
                    } else {
                        self.t("复制失败", "Copy failed")
                    }
                    .into(),
                );
                Task::none()
            }
            Message::TrafficOpen(open) => self.open_traffic(open),
            Message::TrafficLimit(limit) => {
                if let Some(editor) = &mut self.traffic_editor {
                    if limit.len() <= 10 && limit.bytes().all(|c| c.is_ascii_digit()) {
                        editor.limit = limit;
                    }
                }
                Task::none()
            }
            Message::TrafficMove(index, delta) => {
                if let Some(editor) = &mut self.traffic_editor {
                    editor.move_account(index, delta);
                }
                Task::none()
            }
            Message::TrafficInclude(id) => {
                if let Some(editor) = &mut self.traffic_editor {
                    if editor.order.contains(&id) {
                        editor.order.retain(|a| *a != id);
                    } else {
                        editor.order.push(id);
                    }
                }
                Task::none()
            }
            Message::TrafficSave(false)
                if self.traffic_editor.as_ref().is_some_and(|editor| {
                    self.snapshot.as_ref().is_some_and(|s| {
                        editor.current(s)
                            && s.settings
                                .traffic_switch
                                .as_ref()
                                .is_some_and(|r| !r.order.is_empty())
                    })
                }) =>
            {
                self.update(Message::Ask(Confirmation::DisableTraffic))
            }
            Message::TrafficSave(enable) => self.save_traffic(enable),
            Message::CopyVersions => {
                if self.version_click(Instant::now()) {
                    return self.reveal_traffic();
                }
                let engine = self
                    .snapshot
                    .as_ref()
                    .map_or("—", |s| s.app_version.as_str());
                let text = format!(
                    "{} {} · {} {}",
                    self.t("客户端", "App"),
                    bitnet_core::APP_VERSION,
                    self.t("后台", "Engine"),
                    engine
                );
                iced::clipboard::write(text).map(|result| Message::VersionsCopied(result.is_ok()))
            }
            Message::VersionsCopied(ok) => {
                self.show_notice(
                    !ok,
                    if ok {
                        self.t("已复制版本号", "Versions copied")
                    } else {
                        self.t("复制失败", "Copy failed")
                    }
                    .into(),
                );
                Task::none()
            }
            Message::Usage => match self.active_usage() {
                Ok(_) => {
                    self.clear_notice();
                    self.update_inner(Message::Navigate(Page::Usage))
                }
                Err(message) => {
                    self.show_notice(false, message.into());
                    Task::none()
                }
            },
            Message::Turn(mask) => {
                let t = Instant::now();
                self.dashboard.transition = Some(t);
                self.dashboard.turning = if mask == 0 {
                    if self.dashboard.back & 1 == 0 {
                        63 ^ self.dashboard.back
                    } else {
                        self.dashboard.back
                    }
                } else {
                    mask
                };
                self.dashboard.swapped = false;
                Task::perform(
                    async { tokio::time::sleep(Duration::from_millis(110)).await },
                    move |_| Message::TurnMid(t),
                )
            }
            Message::TurnMid(t) => {
                if self.dashboard.transition == Some(t) && !self.dashboard.swapped {
                    self.dashboard.back ^= self.dashboard.turning;
                    self.dashboard.swapped = true;
                    if self.dashboard.back & self.dashboard.turning & 2 != 0 {
                        return self.read_dashboard();
                    }
                }
                Task::none()
            }
            Message::EditNetwork(section) => {
                self.health_detail = None;
                let task = self.update_inner(Message::Navigate(Page::Networks));
                self.network_section = section;
                task
            }
            Message::EditSetting(tab) => {
                if self.page == Page::Settings {
                    if self.settings_tab == tab {
                        return Task::none();
                    }
                    self.settings_tab = tab;
                    return self.settings_tab_entered();
                }
                self.settings_tab = tab;
                self.update_inner(Message::Navigate(Page::Settings))
            }
            Message::PanelRead(epoch, scope, result) => {
                let initial = matches!(
                    result,
                    dashboard::PanelRead::LogPage {
                        before: None,
                        rows: Some(_)
                    }
                );
                self.panel_read(epoch, scope, result);
                if initial {
                    self.follow_logs()
                } else {
                    Task::none()
                }
            }
            Message::DesktopActivation(request) => self.activation(request),
            Message::Lifecycle(event) => self.lifecycle_event(event),
            Message::TrayObserved(available) => {
                self.tray_probe_pending = false;
                if available {
                    self.tray = Some(tray::Tray);
                    self.lifecycle.tray_missed = false;
                    self.pending_notification = None;
                } else if self.lifecycle.tray_missed {
                    self.tray = None;
                } else {
                    self.lifecycle.tray_missed = true;
                }
                Task::none()
            }
            Message::Tick => {
                if self.desktop_exit != DesktopExit::Visible {
                    return Task::none();
                }
                let tray = self.observe_tray();
                if self
                    .notice_until
                    .is_some_and(|until| until <= Instant::now())
                {
                    self.clear_notice();
                }
                let service = if self.should_observe_service() {
                    self.observe_service()
                } else {
                    Task::none()
                };
                let status = if self.busy {
                    Task::none()
                } else if !self.snapshot_current && !self.connecting {
                    self.request_epoch = self.request_epoch.wrapping_add(1);
                    self.connecting = true;
                    Self::connect(self.client.clone())
                } else {
                    self.refresh()
                };
                let notification = self
                    .pending_notification
                    .take()
                    .filter(|_| !preview_only())
                    .map(|kind| {
                        Task::perform(
                            notifications::show(kind, self.english()),
                            Message::NotificationSent,
                        )
                    })
                    .unwrap_or_else(Task::none);
                let update = self.check_desktop_update(CheckTrigger::Scheduled);
                let log_size = self.refresh_settings_log_size();
                let ipv6_recheck = self.recheck_ipv6_after_boot();
                let settings = if self.settings_due {
                    self.save_settings()
                } else {
                    Task::none()
                };
                Task::batch([
                    settings,
                    tray,
                    status,
                    service,
                    notification,
                    update,
                    log_size,
                    ipv6_recheck,
                    self.check_browsers(false),
                ])
            }
            Message::NotificationSent(result) => {
                if result.is_err() && self.notice.is_none() {
                    self.show_notice(
                        true,
                        self.t("系统通知暂不可用", "Desktop notifications are unavailable")
                            .into(),
                    );
                }
                Task::none()
            }
            Message::CheckUpdates => self.check_desktop_update(CheckTrigger::User),
            Message::UpdateChecked(request, result, trigger) => {
                self.desktop_update_checked(request, result, trigger)
            }
            Message::SettingsAction(action) => self.settings_action(action),
            Message::InitialService(service) => {
                self.mode = match Client::observed_scope(None, &service) {
                    Scope::System => Mode::System,
                    Scope::User => Mode::User,
                };
                self.native_service = Some(service);
                self.client = Client::frontend(self.mode.into());
                Self::connect(self.client.clone())
            }
            Message::Connected(result) => {
                self.connecting = false;
                // A confirmed service transition may finish before the old
                // connection does. Apply it before publishing the old reply.
                if let Some(scope) = self.deferred_scope.take() {
                    if let Some(task) = self.switch_scope(scope) {
                        return task;
                    }
                }
                match result {
                    Ok(snapshot) => self.apply_snapshot(snapshot),
                    Err(error) => {
                        self.snapshot_current = false;
                        self.connection_error = Some(error);
                    }
                }
                let ipv6 = if self.window.is_some()
                    && matches!(self.page, Page::Status | Page::Dashboard)
                {
                    self.refresh_view_ipv6(true)
                } else {
                    Task::none()
                };
                let automatic = if self.snapshot_current && self.startup_automatic {
                    self.startup_automatic = false;
                    self.update(Message::AutomaticChanged(true))
                } else {
                    Task::none()
                };
                Task::batch([ipv6, automatic, self.check_browsers(false)])
            }
            Message::Refreshed(epoch, result) => {
                self.polling = false;
                // A status request sent before a command cannot replace the
                // command's result even if its reply arrives afterwards.
                if epoch != self.request_epoch {
                    return Task::none();
                }
                match result {
                    Ok(snapshot) => self.apply_snapshot(snapshot),
                    Err(error) => {
                        self.snapshot_current = false;
                        self.connection_error = Some(error);
                    }
                }
                if self.statistics.is_none() && !self.dashboard.stats_read.failed {
                    self.read_dashboard()
                } else {
                    Task::none()
                }
            }
            Message::Completed(_, result) => {
                self.busy = false;
                let traffic_pending = std::mem::take(&mut self.traffic_pending);
                let credential_request = self.credential_request.take();
                let checked = std::mem::take(&mut self.pending_check);
                let settings_write = self.pending_settings.take();
                let replaces_draft = settings_write
                    .as_ref()
                    .is_some_and(|write| write.replaces_draft);
                if settings_write.as_ref().is_some_and(|write| write.importing)
                    && matches!(&result, Ok(ReplyData::Snapshot(_) | ReplyData::Ok { .. }))
                {
                    self.import_content = text_editor::Content::new();
                }
                let expected_account_settings = self.pending_account_settings.take();
                match result {
                    Ok(ReplyData::Snapshot(snapshot)) => {
                        if replaces_draft {
                            if self.saved_epoch == self.settings_epoch {
                                self.draft.dirty = false;
                            } else {
                                self.draft.settings.revision = snapshot.settings.revision;
                            }
                        }
                        // Rebase only the revision produced by our account
                        // write. A poll or a different settings write must
                        // never make a stale draft valid.
                        if self.draft.dirty
                            && self.draft.settings.revision.checked_add(1)
                                == Some(snapshot.settings.revision)
                            && expected_account_settings.as_ref() == Some(&snapshot.settings)
                        {
                            self.draft.settings.revision = snapshot.settings.revision;
                            self.draft.settings.selected_account =
                                snapshot.settings.selected_account.clone();
                            self.draft.settings.blocked_accounts =
                                snapshot.settings.blocked_accounts.clone();
                        }
                        let (attention, message) = if traffic_pending {
                            self.traffic_editor = None;
                            (
                                false,
                                match &snapshot.settings.traffic_switch {
                                    Some(r) if r.order.is_empty() => self.traffic_shortcut_hint(),
                                    Some(_) => {
                                        self.t("已保存自动切换规则", "Auto-switch rule saved")
                                    }
                                    None => self.t(
                                        "自动切换已停用，入口已隐藏",
                                        "Auto-switch disabled and hidden",
                                    ),
                                },
                            )
                        } else if credential_request.is_some_and(CredentialRequest::saves_account) {
                            if credential_request == Some(CredentialRequest::VerifyQuickLogin) {
                                self.quick_login = None;
                            } else {
                                self.account = AccountDraft::default();
                                self.account_editing = false;
                            }
                            (
                                false,
                                self.t(
                                    "登录验证通过，账号已保存",
                                    "Sign-in verified. Account saved.",
                                ),
                            )
                        } else if credential_request == Some(CredentialRequest::TemporaryLogin) {
                            self.quick_login = None;
                            (
                                false,
                                self.t("已登录，未保存凭据", "Signed in for this session"),
                            )
                        } else if credential_request == Some(CredentialRequest::SwitchAccount) {
                            (
                                false,
                                self.t("已切换并确认账号在线", "Account switched and connected"),
                            )
                        } else if !checked {
                            (false, self.t("操作已完成", "Operation completed"))
                        } else if snapshot.active_binding.is_none() {
                            (
                                true,
                                self.t(
                                    "未检测：请选择可用网卡",
                                    "Check skipped: select an available adapter",
                                ),
                            )
                        } else if snapshot.environment == Environment::NonCampus {
                            (
                                true,
                                self.t(
                                    "未检测：当前网络已跳过",
                                    "Check skipped on the current network",
                                ),
                            )
                        } else {
                            (
                                false,
                                self.t("已查询校园网状态", "Campus network status checked"),
                            )
                        };
                        let message = settings_write.as_ref().map_or_else(
                            || message.into(),
                            |write| self.settings_saved_notice(&write.before, &snapshot.settings),
                        );
                        self.apply_snapshot(*snapshot);
                        self.show_notice(attention, message);
                    }
                    Ok(
                        ReplyData::History(_)
                        | ReplyData::LogSize { .. }
                        | ReplyData::Statistics(_),
                    ) => {}
                    Ok(ReplyData::LogsCleared { scope, bytes }) => {
                        self.log_size = Some((scope, 0));
                        self.show_notice(
                            false,
                            format!(
                                "{} · {}",
                                self.t("已清除诊断日志", "Diagnostic logs cleared"),
                                format_log_size(bytes)
                            ),
                        );
                    }
                    Ok(ReplyData::Diagnostics(_)) => {}
                    Ok(ReplyData::Settings(_)) => {}
                    Ok(ReplyData::Ok { message }) => {
                        if replaces_draft && self.saved_epoch == self.settings_epoch {
                            self.draft.dirty = false;
                        }
                        self.show_notice(false, message);
                    }
                    Err(error)
                        if credential_request == Some(CredentialRequest::VerifyQuickLogin)
                            && error.code == ErrorCode::ConfirmationRequired =>
                    {
                        self.verification_session_changed();
                    }
                    Err(error) if credential_request.is_some() => {
                        self.show_notice(true, error.message)
                    }
                    Err(error) => {
                        if replaces_draft {
                            // Failure or an unknown write outcome must not
                            // replace the editable draft or trigger a retry.
                            self.number_edit = None;
                            self.settings_due = false;
                        }
                        self.error(error);
                    }
                }
                if self.settings_due {
                    self.save_settings()
                } else {
                    self.refresh()
                }
            }
            Message::ExpandLog(id) => {
                self.toggle_log(id);
                Task::none()
            }
            Message::SelectLog(id, field, action) => {
                if let Some(detail) = self.dashboard.expanded.get_mut(&id) {
                    detail.select(field, action);
                }
                Task::none()
            }
            Message::CopyLogJson(id) => {
                let Some(json) = self
                    .dashboard
                    .expanded
                    .get(&id)
                    .and_then(|entry| entry.json.as_ref())
                else {
                    return Task::none();
                };
                iced::clipboard::write(json.text()).map(|result| Message::LogCopied(result.is_ok()))
            }
            Message::LogCopied(ok) => {
                let message = if ok {
                    self.t("已复制 JSON", "JSON copied")
                } else {
                    self.t("复制失败", "Copy failed")
                };
                self.show_notice(!ok, message.into());
                Task::none()
            }
            Message::StatisticsTick
                if self.page == Page::Statistics && self.desktop_exit == DesktopExit::Visible =>
            {
                self.read_statistics()
            }
            Message::StatisticsTick => Task::none(),
            Message::FilterEvents(all) => {
                if self.dashboard.show_all == all {
                    return Task::none();
                }
                self.dashboard.show_all = all;
                self.dashboard.reset_history();
                if !preview_only()
                    && !cfg!(test)
                    && gui_preferences::save_event_filter(all).is_err()
                {
                    self.show_notice(
                        true,
                        self.t("未能保存筛选偏好", "Could not save filter").into(),
                    );
                }
                if self.page == Page::Logs {
                    self.load_logs(None)
                } else {
                    self.read_dashboard()
                }
            }
            Message::HistoryRead(epoch, generation, scope, latest, result) => {
                if generation != self.dashboard.history_generation {
                    return Task::none();
                }
                if epoch != self.request_epoch
                    || !self.snapshot_current
                    || !self.snapshot.as_ref().is_some_and(|s| s.scope == scope)
                {
                    // Release only a pending read stamped with this epoch.
                    self.panel_read(epoch, scope, result);
                    return Task::none();
                }
                match &result {
                    dashboard::PanelRead::Events(Some(_)) => self.dashboard.event_cursor = latest,
                    dashboard::PanelRead::LogPage {
                        before: None,
                        rows: Some(_),
                    } => self.dashboard.live_cursor = latest,
                    _ => {}
                }
                self.update_inner(Message::PanelRead(epoch, scope, result))
            }
            Message::DashboardTick => {
                if self.page == Page::Logs {
                    self.follow_logs()
                } else {
                    self.read_dashboard()
                }
            }
            Message::NewLogs(epoch, generation, scope, rows) => {
                if generation != self.dashboard.history_generation {
                    return Task::none();
                }
                self.dashboard.watching = false;
                if self.page != Page::Logs
                    || (self.dashboard.page_read.loading() && self.dashboard.logs.is_empty())
                    || epoch != self.request_epoch
                    || !self.snapshot.as_ref().is_some_and(|s| s.scope == scope)
                {
                    return Task::none();
                }
                let Some(mut rows) = rows else {
                    return Task::none();
                };
                let latest = self.dashboard.live_cursor;
                self.dashboard.live_cursor = rows
                    .iter()
                    .map(|r| r.id)
                    .max()
                    .unwrap_or(latest)
                    .max(latest);
                rows.retain(|e| {
                    e.id > latest && (self.dashboard.show_all || dashboard::abnormal(e))
                });
                rows.sort_by_key(|e| std::cmp::Reverse(e.id));
                self.dashboard.logs.splice(0..0, rows);
                self.follow_logs()
            }
            Message::MoreLogs => {
                if let Some(last) = self.dashboard.logs.last() {
                    self.load_logs(Some(last.id))
                } else {
                    Task::none()
                }
            }
            Message::Navigate(Page::Service) | Message::SetServiceAutostart(_) if self.portable => {
                Task::none()
            }
            Message::Navigate(page) => match page {
                Page::Service => {
                    self.enabling_automatic = false;
                    self.page = page;
                    self.observe_service()
                }
                Page::Logs => {
                    if self.busy {
                        return Task::none();
                    }
                    self.page = page;
                    self.dashboard.reset_log_page();
                    self.load_logs(None)
                }
                Page::Networks => {
                    if self.page == Page::Settings && self.settings_tab == SettingsTab::Trust {
                        self.page = Page::Networks;
                        self.network_section = NetworkSection::Adapters;
                        return Task::none();
                    }
                    if self.page != Page::Networks {
                        self.network_return = self.page;
                    }
                    self.page = page;
                    self.network_section = NetworkSection::Adapters;
                    self.network_offset = 0;
                    self.primary_adapter_offset = 0;
                    Task::none()
                }
                Page::Statistics => {
                    self.enabling_automatic = false;
                    self.page = page;
                    self.read_statistics()
                }
                Page::Diagnostics => {
                    self.enabling_automatic = false;
                    self.page = Page::Diagnostics;
                    if self.diagnostics.is_none() && self.can_run_diagnostics() {
                        self.run_diagnostics(None)
                    } else {
                        Task::none()
                    }
                }
                Page::Settings => {
                    if self.page == Page::Settings {
                        return Task::none();
                    }
                    self.enabling_automatic = false;
                    self.page = page;
                    Task::batch([self.settings_tab_entered(), self.observe_service()])
                }
                Page::Status | Page::Dashboard => {
                    self.enabling_automatic = false;
                    self.page = page;
                    Task::batch([self.refresh_view_ipv6(true), self.check_browsers(false)])
                }
                _ => {
                    self.enabling_automatic = false;
                    self.page = page;
                    Task::none()
                }
            },
            Message::MaintenanceCompleted(result, autostart) => {
                self.busy = false;
                match result {
                    Ok(result) => {
                        let message = if let Some(enabled) = autostart {
                            self.setting_completed(&self.setting_toggle_text(
                                enabled,
                                self.t("系统后台开机时启动", "system service start at boot"),
                            ))
                        } else if result.details["dhcpv6_renew_requested"] == true {
                            self.t(
                                "已请求续租 DHCPv6，请查看 IPv6 检测结果",
                                "DHCPv6 renewal requested. Check IPv6 status.",
                            )
                            .into()
                        } else if result.details["slaac_refresh_requested"] == true {
                            self.t(
                                "已请求刷新 SLAAC（重置 IPv6 绑定），请查看 IPv6 检测结果",
                                "SLAAC refresh (IPv6 binding reset) requested. Check IPv6 status.",
                            )
                            .into()
                        } else if result.details["ipv6_binding_reset"] == true {
                            self.t(
                                "已重置 IPv6 绑定，请查看 IPv6 检测结果",
                                "IPv6 binding reset. Check IPv6 status.",
                            )
                            .into()
                        } else {
                            match result.details["ipv6_enabled"].as_bool() {
                                Some(true) => self.t("IPv6 已启用", "IPv6 enabled").into(),
                                Some(false) => self.t("IPv6 已关闭", "IPv6 disabled").into(),
                                None => result.message,
                            }
                        };
                        self.show_notice(false, message);
                    }
                    Err(error) => self.error(error),
                }
                self.observe_service()
            }
            Message::ServiceObserved(origin, service) => {
                if origin != self.mode.into() {
                    return Task::none();
                }
                let scope = Client::observed_scope(Some(origin), &service);
                self.native_service = Some(service);
                if self.connecting {
                    self.deferred_scope = (scope != origin).then_some(scope);
                    return Task::none();
                }
                self.switch_scope(scope).unwrap_or_else(Task::none)
            }
            Message::AutostartRefreshed(result) => {
                if let Err(error) = result {
                    self.error(error);
                }
                Task::none()
            }
            Message::SetServiceAutostart(enabled) => {
                if self.observed_service().is_some_and(|service| {
                    service.installed && service.detail.is_none() && service.enabled != enabled
                }) {
                    self.maintain(MaintenanceAction::SetAutostart { enabled })
                } else {
                    Task::none()
                }
            }
            Message::Refresh => {
                // Maintenance may intentionally stop/replace the daemon. Polling
                // status is safe, but reconnect must not spawn a competing engine.
                if self.busy {
                    return Task::none();
                }
                let status = if !self.snapshot_current && !self.connecting {
                    self.request_epoch = self.request_epoch.wrapping_add(1);
                    self.connecting = true;
                    Self::connect(self.client.clone())
                } else {
                    self.refresh()
                };
                Task::batch([status, self.observe_service()])
            }
            Message::HealthDetail(detail) => {
                self.health_detail = detail;
                if detail == Some(HealthDetail::Ipv6) {
                    self.refresh_view_ipv6(true)
                } else {
                    Task::none()
                }
            }
            Message::BrowserDetectionOpen(open) => {
                self.browser_detection_open = open;
                if open {
                    self.check_browsers(false)
                } else {
                    Task::none()
                }
            }
            Message::ReadBrowserDetection if self.browser_detection_open => {
                self.check_browsers(true)
            }
            Message::ReadBrowserDetection => Task::none(),
            Message::BrowserDetectionRead(outcome) => {
                if let Some(counts) = self.finish_browser_check(outcome) {
                    Task::future(async move {
                        let _ = tokio::task::spawn_blocking(move || {
                            crate::gui_preferences::save_browser_counts(counts)
                        })
                        .await;
                    })
                    .discard()
                } else {
                    Task::none()
                }
            }
            Message::Run(Command::Check) if !self.busy => {
                Task::batch([self.execute(Command::Check), self.check_browsers(true)])
            }
            Message::Run(Command::Resume)
                if self
                    .snapshot
                    .as_ref()
                    .is_some_and(|snapshot| !snapshot.settings.automatic) =>
            {
                let task = self.update(Message::AutomaticChanged(true));
                Task::batch([task, self.open_window()])
            }
            Message::Run(Command::Statistics) => self.read_statistics(),
            Message::Run(command) => self.execute(command),
            Message::Ask(Confirmation::Maintenance(ref action))
                if !self.allows_maintenance(action) =>
            {
                Task::none()
            }
            Message::Ask(mut confirmation) => {
                let mut ready = Task::none();
                if let Confirmation::DeleteAccount { id, unlock_at, .. } = &mut confirmation {
                    if self.is_current_account(id) {
                        let deadline = Instant::now() + CURRENT_ACCOUNT_DELETE_DELAY;
                        *unlock_at = Some(deadline);
                        ready = Task::perform(
                            async move { tokio::time::sleep_until(deadline.into()).await },
                            |_| Message::AccountDeleteReady,
                        );
                    }
                }
                self.confirmation = Some(confirmation);
                Task::batch([self.open_window(), ready])
            }
            Message::AccountDeleteReady => Task::none(),
            Message::LogoutOnDelete(target) => {
                if let Some(Confirmation::DeleteAccount { logout, .. }) = &mut self.confirmation {
                    *logout = target;
                }
                Task::none()
            }
            Message::Confirm
                if self
                    .confirmation
                    .as_ref()
                    .is_some_and(Confirmation::is_locked) =>
            {
                Task::none()
            }
            Message::Confirm => match self.confirmation.take() {
                Some(Confirmation::EnableAutomatic {
                    expected_network, ..
                }) => {
                    self.enabling_automatic = false;
                    if self.page == Page::Networks {
                        self.page = self.network_return;
                    }
                    self.execute(Command::EnableAutomatic { expected_network })
                }
                Some(Confirmation::LoginOnce) => self.execute(Command::Login {
                    account_id: None,
                    force: false,
                    confirmed: true,
                }),
                Some(Confirmation::Logout) => self.execute(Command::Logout { confirmed: true }),
                Some(Confirmation::ForceLogin) => self.execute(Command::Login {
                    account_id: None,
                    force: true,
                    confirmed: true,
                }),
                Some(Confirmation::DisableTraffic) => self.save_traffic(false),
                Some(Confirmation::DeleteAccount {
                    id,
                    logout: Some(target),
                    ..
                }) => {
                    if self.logout_target(&id).as_ref() != Some(&target) {
                        self.show_notice(
                            true,
                            self.t(
                                "账号或网络已变化，请刷新后重新选择",
                                "The account or network changed. Refresh and choose again.",
                            )
                            .into(),
                        );
                        return Task::none();
                    }
                    self.execute(Command::LogoutAndDeleteAccount {
                        id,
                        expected_username: target.username,
                        expected_network: target.network,
                        expected_scope: target.scope,
                        expected_revision: target.revision,
                    })
                }
                Some(Confirmation::DeleteAccount {
                    id,
                    unlock_at: None,
                    ..
                }) if self.is_current_account(&id) => {
                    self.update(Message::Ask(Confirmation::DeleteAccount {
                        id,
                        unlock_at: None,
                        logout: None,
                    }))
                }
                Some(Confirmation::DeleteAccount { id, .. }) => {
                    self.execute(Command::AccountDelete { id })
                }
                Some(Confirmation::DeleteRule(id)) => {
                    self.draft.settings.rules.retain(|rule| rule.id != id);
                    self.mark_settings_dirty();
                    self.save_settings()
                }
                Some(Confirmation::DeleteProfile(id)) => {
                    self.execute(Command::ProfileDelete { id })
                }
                Some(Confirmation::Maintenance(action)) => self.maintain(action),
                Some(Confirmation::SwitchAccount(target)) => {
                    self.switch_saved_account(target, true)
                }
                Some(Confirmation::ClearLogs { scope, .. }) => {
                    if !self.can_read_log_size()
                        || self.current_log_size().map(|entry| entry.0) != Some(scope)
                    {
                        return Task::none();
                    }
                    self.log_size = None;
                    self.dashboard.reset_history();
                    self.execute(Command::ClearLogs {
                        expected_scope: scope,
                    })
                }
                Some(Confirmation::Ipv6Repair(request)) => self.start_ipv6_repair(request),
                None => Task::none(),
            },
            Message::Cancel => {
                if self.credential_request.is_some() {
                    return Task::none();
                }
                self.password_revealed_until = None;
                if self.confirmation.take().is_some() {
                    return Task::none();
                }
                if self.quick_login.take().is_some() {
                    return Task::none();
                }
                if self.health_editor.take().is_some() {
                    return Task::none();
                }
                self.enabling_automatic = false;
                Task::none()
            }
            Message::Escape => {
                if self.confirmation.is_some() {
                    return self.update(Message::Cancel);
                }
                if self.traffic_editor.is_some() {
                    return self.update(Message::TrafficOpen(false));
                }
                if self.browser_detection_open {
                    return self.update(Message::BrowserDetectionOpen(false));
                }
                if self.health_detail.is_some() {
                    return self.update(Message::HealthDetail(None));
                }
                if self.settings_actions.ipv6_editor.is_some() {
                    return self.update(Message::SettingsAction(SettingsAction::CloseIpv6Editor));
                }
                if self.settings_actions.update_install.is_some() {
                    return self.update(Message::SettingsAction(SettingsAction::CloseInstaller));
                }
                if self.quick_login.is_some() {
                    return self.update(Message::Cancel);
                }
                if let Some(prompt) = self.visible_network_prompt() {
                    return self.update(Message::NetworkDecision {
                        fingerprint: prompt.fingerprint.clone(),
                        allow: None,
                    });
                }
                if self.account_editing {
                    return self.update(Message::AccountCancel);
                }
                if self.health_editor.is_some() {
                    return self.update(Message::CancelHealthEditor);
                }
                if self.page != Page::Dashboard {
                    return self.update(self.page_close_action());
                }
                match self.window {
                    Some(id) if self.tray.as_ref().is_some_and(tray::Tray::is_available) => {
                        self.update(Message::WindowCloseRequested(id))
                    }
                    _ => Task::none(),
                }
            }
            Message::MoveFocus(previous) => {
                if previous {
                    iced::widget::operation::focus_previous()
                } else {
                    iced::widget::operation::focus_next()
                }
            }
            Message::TogglePassword => {
                self.reveal_password();
                Task::none()
            }
            Message::ToggleIps => {
                self.ips_revealed = !self.ips_revealed;
                Task::none()
            }
            Message::RevealTick => {
                if self
                    .password_revealed_until
                    .is_some_and(|until| Instant::now() >= until)
                {
                    self.password_revealed_until = None;
                }
                Task::none()
            }
            Message::DismissNotice => {
                self.clear_notice();
                Task::none()
            }
            Message::IgnoreEnter => Task::none(),
            Message::UsernameChanged(value) => {
                if multiline(&value) {
                    return Task::none();
                }
                self.login_draft_mut().username = value;
                Task::none()
            }
            Message::PasswordChanged(mut value) => {
                if multiline(&value) {
                    value.zeroize();
                    return Task::none();
                }
                let draft = self.login_draft_mut();
                draft.password.zeroize();
                draft.password = value;
                Task::none()
            }
            Message::AccountAdd => {
                self.clear_notice();
                self.password_revealed_until = None;
                self.account = AccountDraft::default();
                self.account_editing = true;
                iced::widget::operation::focus("add-account-username")
            }
            Message::AccountPage(offset) => {
                self.account_offset = offset;
                Task::none()
            }
            Message::AccountCancel => {
                if self.credential_request == Some(CredentialRequest::VerifyAccount) {
                    return Task::none();
                }
                self.clear_notice();
                self.password_revealed_until = None;
                self.account = AccountDraft::default();
                self.account_editing = false;
                Task::none()
            }
            Message::OpenQuickLogin => {
                if self.busy || !self.snapshot_current {
                    return Task::none();
                }
                self.clear_notice();
                self.password_revealed_until = None;
                self.quick_login = Some(AccountDraft::default());
                iced::widget::operation::focus("quick-login-username")
            }
            Message::TemporaryLogin {
                expected_network,
                username,
            } => self.prepare_login(expected_network, Some(username), false),
            Message::AccountSave {
                expected_network,
                allow_sign_out,
            } => self.prepare_login(expected_network, None, allow_sign_out),
            Message::SwitchAccount(target) => self.switch_saved_account(target, false),
            Message::LanguageChanged(language) => {
                self.set_language(language);
                self.draft.settings.language = if language == Language::English {
                    "en"
                } else {
                    "zh-CN"
                }
                .into();
                self.mark_settings_dirty();
                self.save_settings()
            }
            Message::AppearanceChanged(appearance) => {
                self.appearance = appearance;
                self.draft.settings.theme = match appearance {
                    Appearance::System => "system",
                    Appearance::Light => "light",
                    Appearance::Dark => "dark",
                }
                .into();
                self.mark_settings_dirty();
                self.save_settings()
            }
            Message::LogLevelChanged(level) => {
                self.draft.settings.log_level = level;
                self.mark_settings_dirty();
                self.save_settings()
            }
            Message::FlagChanged(
                SettingFlag::StartHidden | SettingFlag::GuiAutostart | SettingFlag::AutoUpdate,
                _,
            ) if self.portable => Task::none(),
            Message::FlagChanged(flag, value) => {
                match flag {
                    SettingFlag::StartHidden => self.draft.settings.start_hidden = value,
                    SettingFlag::GuiAutostart => self.draft.settings.gui_autostart = value,
                    SettingFlag::CheckUpdates => self.draft.settings.check_updates = value,
                    SettingFlag::AutoUpdate => self.draft.settings.auto_update = value,
                    SettingFlag::NotifyErrors => self.draft.settings.notify_errors = value,
                }
                self.mark_settings_dirty();
                self.save_settings()
            }
            Message::NumberChanged(field, value) => {
                match field {
                    NumericSetting::StatusInterval => self.draft.status_interval = value,
                    NumericSetting::HealthInterval => self.draft.health_interval = value,
                    NumericSetting::RetryMaximum => self.draft.retry_maximum = value,
                    NumericSetting::RequestTimeout => self.draft.request_timeout = value,
                    NumericSetting::LogRetention => self.draft.log_retention = value,
                    NumericSetting::HistoryRetention => self.draft.history_retention = value,
                }
                self.mark_settings_dirty();
                self.number_edit = Some(field);
                let epoch = self.settings_epoch;
                Task::perform(tokio::time::sleep(Duration::from_millis(500)), move |_| {
                    Message::CommitNumber(epoch)
                })
            }
            Message::CommitNumber(epoch) => {
                if self.number_edit.is_some() && epoch == self.settings_epoch {
                    self.save_settings()
                } else {
                    Task::none()
                }
            }
            Message::SubmitNumber => {
                self.held_ip = None;
                self.password_revealed_until = None;
                if self.number_edit.is_some() {
                    self.save_settings()
                } else {
                    Task::none()
                }
            }
            Message::CheckNumberFocus => {
                let Some(field) = self.number_edit else {
                    return Task::none();
                };
                let epoch = self.settings_epoch;
                iced::widget::operation::is_focused(field.widget_id())
                    .map(move |focused| Message::NumberFocus(epoch, focused))
            }
            Message::NumberFocus(epoch, focused) => {
                if !focused {
                    self.update(Message::CommitNumber(epoch))
                } else {
                    Task::none()
                }
            }
            Message::AutomaticChanged(false) => {
                self.draft.settings.automatic = false;
                self.mark_settings_dirty();
                self.save_settings()
            }
            Message::AutomaticChanged(true) => {
                let Some(snapshot) = self
                    .snapshot
                    .as_ref()
                    .filter(|_| self.snapshot_current && !self.busy)
                else {
                    return Task::none();
                };
                if snapshot.settings.automatic {
                    self.draft.settings.automatic = true;
                    return Task::none();
                }
                if !snapshot
                    .capabilities
                    .iter()
                    .any(|item| item == "enable_automatic")
                {
                    self.error(AppError::new(
                        ErrorCode::Incompatible,
                        self.t(
                            "请先更新后台，再开启自动保持登录",
                            "Update the background engine before enabling automatic authentication",
                        ),
                    ));
                    return Task::none();
                }
                if !snapshot.accounts.iter().any(|account| account.has_password) {
                    self.page = Page::Accounts;
                    self.error(AppError::new(
                        ErrorCode::Credentials,
                        self.t("请先保存校园账号", "Save a campus account first"),
                    ));
                    return Task::none();
                }
                let mut candidates = snapshot.interfaces.iter().filter(|adapter| {
                    adapter.up
                        && !is_alternate_adapter(adapter)
                        && adapter
                            .ipv4
                            .iter()
                            .chain(adapter.gateway.iter())
                            .any(|ip| ip.octets()[0] == 10)
                });
                let unique = candidates.next().filter(|_| candidates.next().is_none());
                if !bitnet_runtime::engine::uses_system_authentication(snapshot)
                    && selected_binding(snapshot).is_some_and(|binding| {
                        snapshot.settings.interface_id.is_some()
                            || unique.is_some_and(|adapter| binding.interface_id == adapter.id)
                    })
                {
                    return self.update(Message::BeginAutomatic);
                }
                self.enabling_automatic = true;
                self.update(Message::Navigate(Page::Networks))
            }
            Message::BeginAutomatic => {
                if self.busy || !self.snapshot_current {
                    return Task::none();
                }
                if self.snapshot.as_ref().is_some_and(|snapshot| {
                    bitnet_runtime::engine::uses_system_authentication(snapshot)
                        || (selected_binding(snapshot).is_some()
                            && snapshot.environment == Environment::NonCampus)
                }) {
                    self.error(AppError::new(
                        ErrorCode::Network,
                        self.t("当前网络不使用校园门户认证，请选择其他网卡", "This network does not use campus portal sign-in. Select another adapter."),
                    ));
                    return Task::none();
                }
                let candidate = self.snapshot.as_ref().and_then(confirmation_target);
                match candidate {
                    Some((expected_network, _)) => {
                        self.confirmation =
                            Some(Confirmation::EnableAutomatic { expected_network });
                    }
                    None => self.error(AppError::new(
                        ErrorCode::Network,
                        self.t(
                            "请选择可用的校园网网卡",
                            "Select an available campus network adapter",
                        ),
                    )),
                }
                Task::none()
            }
            Message::HealthPreviewPage(offset) => {
                self.health_preview_offset = offset;
                Task::none()
            }
            Message::RestoreCheckDefaults => {
                if self.snapshot_current && !self.busy {
                    let defaults = Settings::default();
                    self.draft.status_interval = defaults.status_interval_secs.to_string();
                    self.draft.health_interval = defaults.health_interval_secs.to_string();
                    self.draft.retry_maximum = defaults.retry_max_secs.to_string();
                    self.draft.request_timeout = defaults.request_timeout_secs.to_string();
                    self.mark_settings_dirty();
                    return self.save_settings();
                }
                Task::none()
            }
            Message::OpenHealthEditor => {
                self.clear_notice();
                self.health_editor = Some(
                    self.draft
                        .settings
                        .configured_health_targets()
                        .into_iter()
                        .map(Into::into)
                        .collect(),
                );
                Task::none()
            }
            Message::HealthEntryChanged(index, address) => {
                if let Some(entries) = self
                    .health_editor
                    .as_mut()
                    .filter(|entries| index < entries.len())
                {
                    entries[index].url = address;
                }
                Task::none()
            }
            Message::HealthEntryExpectChanged(index, condition) => {
                if let Some(entries) = self
                    .health_editor
                    .as_mut()
                    .filter(|entries| index < entries.len())
                {
                    let entry = &mut entries[index];
                    if entry.condition != condition {
                        entry.condition = condition;
                        entry.value.clear();
                    }
                }
                Task::none()
            }
            Message::HealthEntryValueChanged(index, value) => {
                if let Some(entries) = self
                    .health_editor
                    .as_mut()
                    .filter(|entries| index < entries.len())
                {
                    entries[index].value = value;
                }
                Task::none()
            }
            Message::HealthEntryAdded => {
                if let Some(entries) = &mut self.health_editor {
                    if entries.len() < MAX_HEALTH_TARGETS {
                        entries.push(HealthTarget::default());
                    }
                }
                Task::none()
            }
            Message::HealthEntryRemoved(index) => {
                if let Some(entries) = &mut self.health_editor {
                    if index < entries.len() {
                        entries.remove(index);
                    }
                }
                Task::none()
            }
            Message::CheckEditor(stamp) => {
                if self.settings_actions.editor_edit == Some(stamp) {
                    self.settings_actions.editor_edit = None;
                    self.check_editor();
                }
                Task::none()
            }
            Message::SaveHealthEditor => self.save_editor(false),
            Message::CancelHealthEditor => {
                self.health_editor = None;
                self.clear_notice();
                Task::none()
            }
            Message::ToggleAlternateAdapters(capacity) => {
                self.toggle_alternate_adapters(capacity);
                if !preview_only()
                    && !cfg!(test)
                    && gui_preferences::save_alternate_adapters(self.alternate_adapters).is_err()
                {
                    self.show_notice(
                        true,
                        self.t("未能保存网卡显示偏好", "Could not save adapter visibility")
                            .into(),
                    );
                }
                Task::none()
            }
            Message::NetworkBack => {
                self.enabling_automatic = false;
                self.page = self.network_return;
                Task::none()
            }
            Message::NetworkPage(offset) => {
                self.network_offset = offset;
                Task::none()
            }
            Message::InterfaceSelected(value) => {
                if self.busy || !self.snapshot_current {
                    return Task::none();
                }
                let selected = if let Some((id, ssid)) = value {
                    let Some(interface) = self
                        .snapshot
                        .as_ref()
                        .and_then(|snapshot| {
                            snapshot
                                .interfaces
                                .iter()
                                .find(|interface| interface.id == id && interface.ssid == ssid)
                        })
                        .filter(|interface| interface.binding().is_some())
                    else {
                        self.show_notice(
                            true,
                            self.t(
                                "网卡连接已变化，请重新选择。",
                                "The adapter connection changed. Choose again.",
                            )
                            .into(),
                        );
                        return Task::none();
                    };
                    Some(interface)
                } else {
                    None
                };
                self.draft.settings.interface_ssid = selected
                    .filter(|_| {
                        self.snapshot.as_ref().is_some_and(|snapshot| {
                            snapshot
                                .capabilities
                                .iter()
                                .any(|item| item == "network_permissions")
                        })
                    })
                    .and_then(|interface| interface.ssid.clone());
                self.draft.settings.interface_id = selected.map(|interface| interface.id.clone());
                self.network_offset = 0;
                self.primary_adapter_offset = 0;
                self.mark_settings_dirty();
                self.save_settings()
            }
            Message::NetworkDecision { fingerprint, allow } => {
                if self.busy || !self.snapshot_current {
                    return Task::none();
                }
                if self
                    .network_prompt
                    .as_ref()
                    .is_none_or(|prompt| prompt.fingerprint != fingerprint)
                {
                    return Task::none();
                }
                self.network_prompt = None;
                if let Some(allow) = allow {
                    self.execute(Command::SetNetworkPermission {
                        expected_network: fingerprint,
                        allow,
                    })
                } else {
                    self.skipped_network = Some(fingerprint);
                    Task::none()
                }
            }
            Message::TrustPage(offset) => {
                self.trust_offset = offset;
                Task::none()
            }
            Message::ProfileNameChanged(value) => {
                self.profile_name = value;
                Task::none()
            }
            Message::ProfileSave => {
                let name = self.profile_name.trim();
                let Some(snapshot) = self.snapshot.as_ref().filter(|_| self.snapshot_current)
                else {
                    return Task::none();
                };
                if name.is_empty() {
                    return Task::none();
                }
                let id = profile_id_for(&snapshot.settings.profiles, name, bitnet_core::now_ms());
                self.execute(Command::ProfileSave {
                    id,
                    name: name.into(),
                })
            }
            Message::ProfileSelect(id) => self.execute(Command::ProfileSelect { id }),
            Message::RuleNameChanged(value) => {
                self.rule.name = value;
                Task::none()
            }
            Message::RuleInterfaceChanged(value) => {
                self.rule.interface_id = value;
                Task::none()
            }
            Message::RuleSsidChanged(value) => {
                self.rule.ssid = value;
                Task::none()
            }
            Message::RuleGatewayChanged(value) => {
                self.rule.gateway = value;
                Task::none()
            }
            Message::RuleAccountChanged(value) => {
                self.rule.account_id = value;
                Task::none()
            }
            Message::RulePriorityChanged(value) => {
                self.rule.priority = value;
                Task::none()
            }
            Message::RuleIgnoreChanged(value) => {
                self.rule.ignore = value;
                Task::none()
            }
            Message::BeginRule => {
                self.rule = RuleDraft::default();
                self.network_section = NetworkSection::RuleEditor;
                Task::none()
            }
            Message::RuleCancel => {
                self.rule = RuleDraft::default();
                self.network_section = NetworkSection::Rules;
                Task::none()
            }
            Message::RuleEdit(index) => {
                if let Some(rule) = self.draft.settings.rules.get(index) {
                    self.rule = RuleDraft {
                        index: Some(index),
                        name: rule.name.clone(),
                        interface_id: rule.interface_id.clone().unwrap_or_default(),
                        ssid: rule.ssid.clone().unwrap_or_default(),
                        gateway: rule.gateway.map(|x| x.to_string()).unwrap_or_default(),
                        account_id: rule.account_id.clone().unwrap_or_default(),
                        priority: rule.priority.to_string(),
                        ignore: rule.ignore,
                    };
                    self.network_section = NetworkSection::RuleEditor;
                }
                Task::none()
            }
            Message::RuleSave => match self.validated_rule() {
                Ok(rule) => {
                    if let Some(index) = self.rule.index {
                        if let Some(existing) = self.draft.settings.rules.get_mut(index) {
                            *existing = rule;
                        }
                    } else {
                        self.draft.settings.rules.push(rule);
                    }
                    self.rule = RuleDraft::default();
                    self.network_section = NetworkSection::Rules;
                    self.mark_settings_dirty();
                    self.save_settings()
                }
                Err(error) => {
                    self.error(error);
                    Task::none()
                }
            },
            Message::ImportAction(action) => {
                if !self
                    .pending_settings
                    .as_ref()
                    .is_some_and(|write| write.importing)
                {
                    self.import_content.perform(action);
                }
                Task::none()
            }
            Message::ImportSettings => {
                if self.busy || !self.snapshot_current {
                    return Task::none();
                }
                match serde_json::from_str::<Settings>(&self.import_content.text()) {
                    Ok(mut settings) => {
                        if let Some(snapshot) = &self.snapshot {
                            // Import is a normal settings mutation; the daemon enforces
                            // administrative endpoint policy and revision checks too.
                            settings.revision = snapshot.settings.revision;
                            if self.portable {
                                settings.user_autostart = snapshot.settings.user_autostart;
                                settings.gui_autostart = snapshot.settings.gui_autostart;
                                settings.start_hidden = snapshot.settings.start_hidden;
                                settings.auto_update = snapshot.settings.auto_update;
                            }
                        }
                        self.draft = SettingsDraft::new(settings);
                        self.mark_settings_dirty();
                        let task = self.save_settings();
                        if let Some(write) = &mut self.pending_settings {
                            write.importing = true;
                        }
                        task
                    }
                    Err(_) => {
                        self.error(AppError::new(
                            ErrorCode::InvalidInput,
                            self.t(
                                "配置内容不是有效的 BitNet JSON",
                                "This is not a valid BitNet settings JSON document",
                            ),
                        ));
                        Task::none()
                    }
                }
            }
            Message::RunDiagnostics => self.run_diagnostics(None),
            Message::OpenIpv6Diagnostics => {
                self.health_detail = None;
                self.enabling_automatic = false;
                self.page = Page::Diagnostics;
                self.run_diagnostics(None)
            }
            Message::SelectRepairAdapter(target) => self.select_repair_adapter(target),
            Message::ToggleDiagnosticEvidence => {
                self.ipv6_repair.show_evidence = !self.ipv6_repair.show_evidence;
                Task::none()
            }
            Message::AskIpv6Repair(stack_reset) => self.ask_ipv6_repair(stack_reset),
            Message::DiagnosticsReady(run, report) => self.accept_diagnostics(run, report),
            Message::GuidedRepairCompleted(result) => self.ipv6_repair_completed(result),
            Message::GuidedRecheckReady(run, report, result) => {
                self.ipv6_recheck_ready(run, report, result)
            }
            Message::Ipv6StackResetObserved(result) => self.ipv6_stack_reset_observed(result),
            Message::OpenDiagnostics => {
                let Some(report) = self.diagnostics.clone() else {
                    return Task::none();
                };
                Task::perform(
                    diagnostics::open_in_browser(report, self.english()),
                    Message::DiagnosticsOpened,
                )
            }
            Message::DiagnosticsOpened(result) => {
                match result {
                    Ok(()) => self.show_notice(
                        false,
                        self.t("报告已在浏览器中打开", "Report opened in the browser")
                            .into(),
                    ),
                    Err(error) => self.error(error),
                }
                Task::none()
            }
            Message::CopyDiagnostics => {
                let Some(report) = self.diagnostics.as_ref() else {
                    return Task::none();
                };
                iced::clipboard::write(report.text.clone())
                    .map(|result| Message::DiagnosticsCopied(result.is_ok()))
            }
            Message::DiagnosticsCopied(ok) => {
                let message = if ok {
                    self.t("已复制报告", "Report copied")
                } else {
                    self.t("未能复制诊断报告", "Could not copy the report")
                };
                self.show_notice(!ok, message.into());
                Task::none()
            }
            Message::WebLogs(action) => {
                if self.log_viewer_busy {
                    return Task::none();
                }
                self.log_viewer_busy = true;
                let client = self.client.clone();
                let english = self.english();
                let (sender, receiver) = iced::futures::channel::oneshot::channel();
                let _ = std::thread::Builder::new().spawn(move || {
                    let _ = sender.send(bitnet_launcher::web_exact(
                        client.effective_scope(),
                        action,
                        english,
                    ));
                });
                Task::perform(
                    async move { receiver.await.unwrap_or(Err(LaunchError::Failed)) },
                    move |result| Message::WebLogsFinished(action, result),
                )
            }
            Message::WebLogsFinished(action, result) => {
                self.log_viewer_busy = false;
                let (error, text) = match result {
                    Ok(()) if action == WebAction::Open => (
                        false,
                        self.t("已请求打开日志 Web 界面", "Requested to open web logs"),
                    ),
                    Ok(()) => (
                        false,
                        self.t("日志 Web 服务已停止", "Web log service stopped"),
                    ),
                    Err(LaunchError::Missing) => (
                        true,
                        self.t(
                            "请先安装日志 Web 组件",
                            "Install the web log component first",
                        ),
                    ),
                    Err(LaunchError::Failed) => (
                        true,
                        self.t("日志 Web 服务操作失败", "Web log service operation failed"),
                    ),
                };
                self.show_notice(error, text.into());
                Task::none()
            }
            Message::WindowOpened(id) => self.window_opened(id),
            Message::HideWindow => {
                self.password_revealed_until = None;
                if self.tray.is_some() {
                    self.request_exit().1
                } else {
                    self.window
                        .map_or_else(Task::none, |id| window::minimize(id, true))
                }
            }
            Message::WindowCloseRequested(id) => {
                if self.window != Some(id) {
                    return Task::none();
                }
                self.request_exit().1
            }
        }
    }

    fn validated_rule(&self) -> Result<NetworkRule, AppError> {
        let optional = |s: &str| {
            if s.trim().is_empty() {
                None
            } else {
                Some(s.trim().to_owned())
            }
        };
        if self.rule.name.trim().is_empty() {
            return Err(AppError::new(
                ErrorCode::InvalidInput,
                self.t("请填写规则名称", "Enter a rule name"),
            ));
        }
        let gateway = if self.rule.gateway.trim().is_empty() {
            None
        } else {
            Some(self.rule.gateway.trim().parse().map_err(|_| {
                AppError::new(
                    ErrorCode::InvalidInput,
                    self.t(
                        "网关必须是有效的 IPv4 地址",
                        "Gateway must be a valid IPv4 address",
                    ),
                )
            })?)
        };
        let priority = if self.rule.priority.trim().is_empty() {
            0
        } else {
            self.rule.priority.trim().parse().map_err(|_| {
                AppError::new(
                    ErrorCode::InvalidInput,
                    self.t("优先级必须是整数", "Priority must be an integer"),
                )
            })?
        };
        let account_id = optional(&self.rule.account_id);
        if let Some(id) = &account_id {
            if !self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.accounts.iter().any(|a| &a.id == id))
            {
                return Err(AppError::new(
                    ErrorCode::InvalidInput,
                    self.t(
                        "规则中的账号不存在",
                        "The rule refers to an unknown account",
                    ),
                ));
            }
        }
        Ok(NetworkRule {
            id: self
                .rule
                .index
                .and_then(|i| self.draft.settings.rules.get(i))
                .map(|r| r.id.clone())
                .unwrap_or_else(|| format!("rule-{}", bitnet_core::now_ms())),
            name: self.rule.name.trim().to_owned(),
            interface_id: optional(&self.rule.interface_id),
            ssid: optional(&self.rule.ssid),
            gateway,
            account_id,
            ignore: self.rule.ignore,
            priority,
        })
    }

    fn view(&self, _: window::Id) -> Element<'_, Message> {
        self.shell()
    }
    fn state_label(&self, state: &EngineState) -> &'static str {
        match state {
            EngineState::Initializing => self.t("正在初始化", "Starting"),
            EngineState::Checking => self.t("正在检查", "Checking"),
            EngineState::Idle => self.t("等待连接", "Idle"),
            EngineState::LoggingIn => self.t("正在认证", "Authenticating"),
            EngineState::Online => self.t("已联网", "Online"),
            EngineState::Retrying => self.t("等待重试", "Retry scheduled"),
            EngineState::Paused => self.t("自动认证已暂停", "Automatic authentication paused"),
            EngineState::NeedsCredentials => self.t("请添加账号", "Add an account"),
            EngineState::CredentialsUnavailable => {
                self.t("凭据暂不可用", "Credentials unavailable")
            }
            EngineState::AuthError => self.t("认证需要处理", "Authentication needs attention"),
            EngineState::NetworkDegraded => self.t("网络部分不可用", "Network degraded"),
            EngineState::Stopping => self.t("正在停止", "Stopping"),
        }
    }
}

fn account_label(account: &AccountInfo) -> String {
    format!("{}  ·  {}", account.username, account.id)
}
fn format_bytes(bytes: u64) -> String {
    const GIB: f64 = 1_073_741_824.0;
    if bytes >= 1_073_741_824 {
        format!("{:.2} GiB", bytes as f64 / GIB)
    } else {
        format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
    }
}
fn format_log_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    }
}
const LOG_BATCH: usize = 30;
fn format_duration(seconds: u64) -> String {
    elapsed_units(seconds, ["d", "h", "m"])
}
fn elapsed_units(seconds: u64, units: [&str; 3]) -> String {
    let parts = [seconds / 86400, seconds / 3600 % 24, seconds / 60 % 60];
    if seconds < 60 {
        return format!("0{}", units[2]);
    }
    parts
        .into_iter()
        .zip(units)
        .filter(|(n, _)| *n > 0)
        .map(|(n, u)| format!("{n}{u}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    // Construct state without App::new: no windows, tray, tasks, IPC or engine.
    pub(super) fn fixture() -> App {
        App {
            client: Client::new(Scope::User),
            portable: false,
            mode: Mode::User,
            snapshot: Some(Snapshot::new(Scope::User)),
            snapshot_current: true,
            draft: SettingsDraft::new(Settings::default()),
            page: Page::Status,
            language: Language::Chinese,
            appearance: Appearance::System,
            account: AccountDraft::default(),
            account_editing: false,
            account_offset: 0,
            quick_login: None,
            rule: RuleDraft::default(),
            profile_name: String::new(),
            dashboard: dashboard::State::default(),
            ipv6_observer: Default::default(),
            statistics: None,
            log_viewer_busy: false,
            log_size: None,
            diagnostics: None,
            diagnostics_running: false,
            ipv6_repair: Ipv6Repair::default(),
            import_content: text_editor::Content::new(),
            confirmation: None,
            network_return: Page::Dashboard,
            settings_tab: SettingsTab::General,
            health_preview_offset: 0,
            health_editor: None,
            enabling_automatic: false,
            alternate_adapters: false,
            network_section: NetworkSection::Adapters,
            network_offset: 0,
            primary_adapter_offset: 0,
            health_detail: None,
            browser_detection_open: false,
            version_clicks: None,
            traffic_editor: None,
            traffic_pending: false,
            browser_detection_scan: BrowserDetectionScan::default(),
            browser_checked: None,
            native_service: None,
            deferred_scope: None,
            commit_scope: |_| Ok(true),
            notice: None,
            notice_until: None,
            connection_error: None,
            pending_check: false,
            connecting: false,
            polling: false,
            busy: false,
            pending_settings: None,
            pending_account_settings: None,
            credential_request: None,
            number_edit: None,
            settings_due: false,
            settings_epoch: 0,
            saved_epoch: 0,
            request_epoch: 0,
            window: None,
            window_ready: false,
            desktop_exit: DesktopExit::Visible,
            tray_probe_pending: false,
            lifecycle: lifecycle::State::new(Instant::now(), false),
            startup_automatic: false,
            tray: None,
            notification_gate: notifications::Gate::default(),
            pending_notification: None,
            update_policy: UpdatePolicy::new_at(0),
            settings_actions: SettingsActions::default(),
            password_revealed_until: None,
            held_ip: None,
            ips_revealed: false,
            network_prompt: None,
            skipped_network: None,
            trust_offset: 0,
        }
    }
    #[test]
    fn portable_rejects_service_and_startup_actions_but_keeps_network_tools() {
        let mut app = login_fixture();
        app.page = Page::Dashboard;
        app.portable = true;
        for message in [
            Message::Navigate(Page::Service),
            Message::SetServiceAutostart(true),
            Message::Ask(Confirmation::Maintenance(MaintenanceAction::ServiceInstall)),
            Message::FlagChanged(SettingFlag::GuiAutostart, true),
            Message::FlagChanged(SettingFlag::StartHidden, true),
            Message::FlagChanged(SettingFlag::AutoUpdate, true),
        ] {
            assert_eq!(app.update(message).units(), 0);
        }
        for action in [
            MaintenanceAction::ServiceStart,
            MaintenanceAction::ServiceStop,
            MaintenanceAction::Repair,
            MaintenanceAction::InstallUpdate,
            MaintenanceAction::RollbackUpdate,
        ] {
            assert_eq!(app.maintain(action).units(), 0);
        }
        assert!(matches!(app.page, Page::Dashboard));
        assert!(!app.busy && app.confirmation.is_none() && !app.draft.dirty);
        assert!(app.allows_maintenance(&MaintenanceAction::FlushDnsCache));
        app.portable = false;
        assert!(app.allows_maintenance(&MaintenanceAction::ServiceInstall));
        let _ = app.update(Message::Navigate(Page::Service));
        assert!(matches!(app.page, Page::Service));
    }

    #[test]
    fn portable_import_preserves_startup_and_update_preferences_only() {
        for portable in [false, true] {
            let mut app = login_fixture();
            app.portable = portable;
            let current = app.snapshot.as_ref().unwrap().settings.clone();
            let input = Settings {
                user_autostart: !current.user_autostart,
                gui_autostart: !current.gui_autostart,
                start_hidden: !current.start_hidden,
                auto_update: !current.auto_update,
                notify_errors: !current.notify_errors,
                ..current.clone()
            };
            app.import_content =
                text_editor::Content::with_text(&serde_json::to_string(&input).unwrap());
            let _ = app.update(Message::ImportSettings);
            assert!(app.pending_settings.as_ref().is_some_and(|w| w.importing));
            let saved = &app.draft.settings;
            let expected = if portable { &current } else { &input };
            assert_eq!(saved.user_autostart, expected.user_autostart);
            assert_eq!(saved.gui_autostart, expected.gui_autostart);
            assert_eq!(saved.start_hidden, expected.start_hidden);
            assert_eq!(saved.auto_update, expected.auto_update);
            assert_eq!(saved.notify_errors, input.notify_errors);
        }
    }

    #[test]
    fn traffic_unlock_requires_five_close_clicks_and_a_capable_engine() {
        let mut app = fixture();
        let start = Instant::now();
        for _ in 0..4 {
            assert!(!app.version_click(start));
        }
        assert!(!app.version_click(start + Duration::from_secs(4)));
        app.version_clicks = None;
        for _ in 0..5 {
            let _ = app.update(Message::CopyVersions);
        }
        assert!(!app.traffic_pending);
        app.snapshot
            .as_mut()
            .unwrap()
            .capabilities
            .push("traffic_switch".into());
        for _ in 0..4 {
            let _ = app.update(Message::CopyVersions);
            assert!(!app.traffic_pending);
        }
        let _ = app.update(Message::CopyVersions);
        assert!(app.traffic_pending);
        assert!(app
            .snapshot
            .as_ref()
            .unwrap()
            .settings
            .traffic_switch
            .is_none());
        let mut reply = app.snapshot.clone().unwrap();
        reply.settings.traffic_switch = Some(Default::default());
        reply.settings.revision += 1;
        let _ = app.update(Message::Completed(
            app.request_epoch,
            Ok(ReplyData::Snapshot(Box::new(reply))),
        ));
        assert!(!app.traffic_pending);
        assert!(app
            .snapshot
            .as_ref()
            .unwrap()
            .settings
            .traffic_switch
            .as_ref()
            .unwrap()
            .order
            .is_empty());
    }

    #[test]
    fn traffic_editor_reopens_from_engine_orders_validates_and_hides() {
        let mut app = fixture();
        let s = app.snapshot.as_mut().unwrap();
        s.settings.traffic_switch = Some(Default::default());
        let _ = app.update(Message::TrafficOpen(true));
        let _ = app.update(Message::TrafficInclude("a".into()));
        let _ = app.update(Message::TrafficSave(true));
        assert!(!app.busy);
        let _ = app.update(Message::TrafficInclude("b".into()));
        let _ = app.update(Message::TrafficMove(1, -1));
        let _ = app.update(Message::TrafficMove(0, -1));
        let _ = app.update(Message::TrafficLimit("0".into()));
        assert!(app.traffic_editor.as_ref().unwrap().rule().is_none());
        let _ = app.update(Message::TrafficLimit("500".into()));
        let rule = app.traffic_editor.as_ref().unwrap().rule().unwrap();
        assert_eq!(rule.order, ["b", "a"]);
        let mut app = fixture();
        app.snapshot.as_mut().unwrap().settings.traffic_switch = Some(rule);
        let _ = app.update(Message::TrafficOpen(true));
        assert_eq!(app.traffic_editor.as_ref().unwrap().order, ["b", "a"]);
        app.snapshot.as_mut().unwrap().settings.revision += 1;
        let _ = app.update(Message::TrafficSave(false));
        assert!(!app.busy);
        let _ = app.update(Message::TrafficOpen(false));
        let _ = app.update(Message::TrafficOpen(true));
        let _ = app.update(Message::TrafficLimit("610".into()));
        let _ = app.update(Message::TrafficSave(false));
        assert!(matches!(
            app.confirmation,
            Some(Confirmation::DisableTraffic)
        ));
        assert!(!app.traffic_pending && !app.busy);
        let _ = app.update(Message::Escape);
        assert!(app.confirmation.is_none());
        assert_eq!(app.traffic_editor.as_ref().unwrap().limit, "610");
        let _ = app.update(Message::TrafficSave(false));
        let _ = app.update(Message::Confirm);
        assert!(app.traffic_pending);
        let mut reply = app.snapshot.clone().unwrap();
        reply.settings.traffic_switch = None;
        reply.settings.revision += 1;
        let _ = app.update(Message::Completed(
            app.request_epoch,
            Ok(ReplyData::Snapshot(Box::new(reply))),
        ));
        assert!(app.traffic_editor.is_none());
        assert!(app
            .snapshot
            .as_ref()
            .unwrap()
            .settings
            .traffic_switch
            .is_none());
    }

    #[test]
    fn startup_intent_keeps_manual_and_automatic_visibility_separate() {
        let parse =
            |args: &[&str]| Startup::from_args(args.iter().copied().map(std::ffi::OsString::from));
        assert!(!parse(&[]).visibility.hidden(true, true));
        assert!(parse(&["--silent"]).visibility.hidden(true, false));
        assert!(parse(&["--autostart"]).visibility.hidden(true, true));
        assert!(!parse(&["--autostart"]).visibility.hidden(true, false));
        assert!(!parse(&["--autostart"]).visibility.hidden(true, false));
        assert!(!parse(&["--autostart", "--silent", "--show"])
            .visibility
            .hidden(true, true));
        assert!(!parse(&["--hidden"]).visibility.hidden(false, true));
    }
    #[test]
    fn closing_the_gui_marks_exit_and_disables_password_reveal() {
        let mut app = fixture();
        app.window = Some(window::Id::unique());
        app.password_revealed_until = Some(Instant::now());
        assert!(app.request_exit().0);
        assert_eq!(app.desktop_exit, DesktopExit::Exiting);
        assert!(app.password_revealed_until.is_none());
        assert!(!app.request_exit().0);
    }
    #[test]
    fn message_debug_never_exposes_password() {
        assert!(
            !format!("{:?}", Message::PasswordChanged("sensitive-fixture".into()))
                .contains("sensitive-fixture")
        );
        assert!(!format!(
            "{:?}",
            Message::Run(Command::AccountPut {
                id: "x".into(),
                username: "u".into(),
                password: Secret::new("sensitive-fixture")
            })
        )
        .contains("sensitive-fixture"));
    }
    #[test]
    fn settings_draft_uses_shared_validation() {
        let mut draft = SettingsDraft::new(Settings::default());
        assert!(draft.validated(false).is_ok());
        draft.status_interval = "0".into();
        assert!(draft.validated(false).is_err());
        draft.status_interval = "not-a-number".into();
        assert!(draft.validated(false).is_err());
    }
    #[test]
    fn statistics_timer_only_reads_visible_statistics_and_deduplicates() {
        let mut app = login_fixture();
        let _ = app.update(Message::StatisticsTick);
        assert!(!app.dashboard.stats_read.loading());
        app.page = Page::Statistics;
        app.desktop_exit = DesktopExit::Waiting;
        let _ = app.update(Message::StatisticsTick);
        assert!(!app.dashboard.stats_read.loading());
        app.desktop_exit = DesktopExit::Visible;
        let _ = app.update(Message::StatisticsTick);
        assert!(app.dashboard.stats_read.loading());
        assert_eq!(app.update(Message::StatisticsTick).units(), 0);
    }

    #[test]
    fn campus_login_rejects_multiline_paste_without_altering_draft() {
        let mut app = login_fixture();
        let _ = app.update(Message::AccountAdd);
        let _ = app.update(Message::UsernameChanged("1020250001".into()));
        let _ = app.update(Message::PasswordChanged("fixture".into()));
        for value in [
            "a\nb",
            "a\rb",
            "a\r\nb",
            "a\u{0085}b",
            "a\u{2028}b",
            "a\u{2029}b",
        ] {
            let _ = app.update(Message::PasswordChanged(value.into()));
            let _ = app.update(Message::UsernameChanged(value.into()));
            assert_eq!(app.login_draft().username, "1020250001");
            assert_eq!(app.login_draft().password, "fixture");
        }
    }

    #[test]
    fn editor_validation_tracks_only_the_latest_open_draft() {
        let mut app = fixture();
        let initial = app.draft.settings.configured_health_targets();
        let _ = app.update(Message::OpenHealthEditor);
        assert!(matches!(app.settings_actions.editor_result, Some(Ok(()))));
        let _ = app.update(Message::HealthEntryChanged(0, "invalid".into()));
        let stamp = app.settings_actions.editor_edit.unwrap();
        let _ = app.update(Message::CheckEditor(stamp - Duration::from_millis(1)));
        assert!(app.settings_actions.editor_result.is_none());
        let _ = app.update(Message::CheckEditor(stamp));
        assert!(matches!(app.settings_actions.editor_result, Some(Err(_))));
        let _ = app.update(Message::HealthEntryChanged(0, initial[0].url.clone()));
        let pending = app.settings_actions.editor_edit.unwrap();
        let _ = app.update(Message::CancelHealthEditor);
        let _ = app.update(Message::CheckEditor(pending));
        assert!(app.settings_actions.editor_result.is_none());
        assert_eq!(initial, app.draft.settings.configured_health_targets());
        let _ = app.update(Message::OpenHealthEditor);
        assert!(matches!(app.settings_actions.editor_result, Some(Ok(()))));
    }

    #[test]
    fn health_editor_preserves_legacy_and_custom_response_conditions() {
        let mut app = fixture();
        let legacy = app.draft.settings.configured_health_targets();
        let _ = app.update(Message::OpenHealthEditor);
        let _ = app.update(Message::SaveHealthEditor);
        assert_eq!(app.draft.settings.configured_health_targets(), legacy);
        // Simulate the background acknowledgement before the next edit.
        app.busy = false;

        let _ = app.update(Message::OpenHealthEditor);
        let _ = app.update(Message::HealthEntryExpectChanged(
            0,
            HealthCondition::BodyContains,
        ));
        let _ = app.update(Message::HealthEntryValueChanged(0, "ready".into()));
        let _ = app.update(Message::HealthEntryValueChanged(1, "202".into()));
        let _ = app.update(Message::SaveHealthEditor);

        let mut expected = legacy;
        expected[0].expect = HealthExpect::BodyContains("ready".into());
        expected[1].expect = HealthExpect::Status(202);
        assert_eq!(app.draft.settings.configured_health_targets(), expected);
    }
    #[test]
    fn remote_status_preserves_unsaved_settings_and_their_base_revision() {
        let mut app = fixture();
        app.draft.settings.revision = 7;
        let _ = app.update(Message::LanguageChanged(Language::English));
        let mut remote = Snapshot::new(Scope::User);
        remote.settings.revision = 8;
        remote.settings.paused = true;
        app.apply_snapshot(remote);
        assert_eq!(app.draft.settings.language, "en");
        assert_eq!(app.draft.settings.revision, 7);
        assert_eq!(app.snapshot.as_ref().unwrap().settings.revision, 8);
        assert!(app.draft.dirty);
    }
    #[test]
    fn saving_an_account_rebases_the_pending_automatic_setting() {
        let mut app = fixture();
        let mut reply = Snapshot::new(Scope::User);
        reply.settings.revision = 7;
        reply.settings.automatic = true;
        reply.settings.blocked_accounts.push("first".into());
        app.apply_snapshot(reply.clone());
        let _ = app.execute(Command::AccountPut {
            id: "first".into(),
            username: "test-user".into(),
            password: Secret::new("test-password"),
        });
        let _ = app.update(Message::AutomaticChanged(false));
        reply.settings.revision = 8;
        reply.settings.selected_account = Some("first".into());
        reply.settings.blocked_accounts.clear();
        let _ = app.update(Message::Completed(
            app.request_epoch,
            Ok(ReplyData::Snapshot(Box::new(reply))),
        ));

        let submitted = app.draft.validated(app.english()).unwrap();
        assert!(app.draft.dirty);
        assert!(app.pending_settings.is_some());
        assert!(!submitted.automatic);
        assert_eq!(submitted.revision, 8);
        assert_eq!(submitted.selected_account.as_deref(), Some("first"));
        assert!(submitted.blocked_accounts.is_empty());
    }
    #[test]
    fn saving_an_account_preserves_a_concurrent_settings_conflict() {
        let mut app = fixture();
        let mut reply = Snapshot::new(Scope::User);
        reply.settings.revision = 7;
        reply.settings.automatic = true;
        app.apply_snapshot(reply.clone());
        let _ = app.execute(Command::AccountPut {
            id: "first".into(),
            username: "test-user".into(),
            password: Secret::new("test-password"),
        });
        let _ = app.update(Message::AutomaticChanged(false));
        reply.settings.revision = 9;
        reply.settings.selected_account = Some("first".into());
        reply.settings.language = "en".into();
        let _ = app.update(Message::Completed(
            app.request_epoch,
            Ok(ReplyData::Snapshot(Box::new(reply))),
        ));

        assert!(app.draft.dirty);
        assert_eq!(app.draft.settings.revision, 7);
        assert_eq!(app.snapshot.as_ref().unwrap().settings.revision, 9);
    }
    pub(super) fn login_fixture() -> App {
        let mut app = fixture();
        let mut snapshot = Snapshot::new(Scope::User);
        let adapter = bitnet_core::NetworkInterface {
            id: "ethernet".into(),
            name: "Ethernet".into(),
            index: 5,
            ipv4: vec![std::net::Ipv4Addr::new(10, 1, 2, 3)],
            gateway: Some(std::net::Ipv4Addr::new(10, 1, 2, 1)),
            up: true,
            wireless: false,
            ssid: None,
            virtual_adapter: false,
            alternate_adapter: false,
            dns: Vec::new(),
            dns_config: None,
            ipv6: Vec::new(),
            ipv6_details: Vec::new(),
            ipv6_maintenance: Default::default(),
            ipv6_config: Default::default(),
            ipv4_mode: None,
            ipv6_enabled: None,
        };
        snapshot.active_binding = adapter.binding();
        snapshot.interfaces.push(adapter);
        snapshot.capabilities.extend([
            "verify_account".into(),
            "login_once".into(),
            "switch_account".into(),
        ]);
        app.apply_snapshot(snapshot);
        app
    }

    #[test]
    fn saved_account_switch_binds_confirmation_to_the_displayed_network() {
        let mut app = login_fixture();
        let snapshot = app.snapshot.as_mut().unwrap();
        snapshot.session.auth = AuthState::Authenticated;
        snapshot.session.username = Some("old-user".into());
        snapshot.accounts.push(AccountInfo {
            id: "other".into(),
            username: "other-user".into(),
            has_password: true,
        });
        let target = SavedAccountTarget::capture(snapshot, "other").unwrap();
        let _ = app.update(Message::SwitchAccount(target));
        assert!(matches!(
            app.confirmation,
            Some(Confirmation::SwitchAccount(_))
        ));
        assert!(!app.busy);

        let mut replacement = app.snapshot.clone().unwrap();
        replacement.interfaces[0].gateway = Some(std::net::Ipv4Addr::new(10, 1, 2, 254));
        app.apply_snapshot(replacement);
        let _ = app.update(Message::Confirm);
        assert!(!app.busy);
        assert!(app.notice.as_ref().is_some_and(|(error, _)| *error));
    }

    #[test]
    fn offline_saved_account_switch_starts_without_a_disconnect_confirmation() {
        let mut app = login_fixture();
        let snapshot = app.snapshot.as_mut().unwrap();
        snapshot.session.auth = AuthState::Unauthenticated;
        snapshot.accounts.push(AccountInfo {
            id: "other".into(),
            username: "other-user".into(),
            has_password: true,
        });
        let target = SavedAccountTarget::capture(snapshot, "other").unwrap();
        let _ = app.update(Message::SwitchAccount(target));
        assert!(app.confirmation.is_none());
        assert!(app.busy);
        assert!(app.credential_request == Some(CredentialRequest::SwitchAccount));
    }

    #[test]
    fn account_save_confirms_in_place_and_failure_keeps_the_account_draft() {
        let mut app = login_fixture();
        let _ = app.update(Message::AccountAdd);
        app.account.id = Some("existing".into());
        app.account.username = "test-user".into();
        app.account.password = "incorrect".into();

        let (fingerprint, _) = confirmation_target(app.snapshot.as_ref().unwrap()).unwrap();
        let _ = app.update(Message::AccountSave {
            expected_network: fingerprint,
            allow_sign_out: true,
        });
        assert!(app.confirmation.is_none());
        assert!(app.account_editing);
        assert!(app.busy);
        assert!(app.credential_request == Some(CredentialRequest::VerifyAccount));
        assert!(app.account.password.is_empty());
        let _ = app.update(Message::Completed(
            app.request_epoch,
            Err(AppError::new(ErrorCode::Credentials, "Login failed")),
        ));
        assert!(app.account_editing);
        assert_eq!(app.account.username, "test-user");
        assert_eq!(app.account.id.as_deref(), Some("existing"));
        assert_eq!(
            app.notice
                .as_ref()
                .map(|(err, message)| (*err, message.as_str())),
            Some((true, "Login failed"))
        );
    }

    #[test]
    fn decisions_from_a_replaced_network_view_cannot_use_the_new_network() {
        let mut app = login_fixture();
        let (previous, _) = confirmation_target(app.snapshot.as_ref().unwrap()).unwrap();
        let mut current = app.snapshot.clone().unwrap();
        current.interfaces[0].gateway = Some(std::net::Ipv4Addr::new(10, 1, 2, 254));
        let (fingerprint, label) = confirmation_target(&current).unwrap();
        assert_ne!(previous, fingerprint);
        app.apply_snapshot(current);
        app.network_prompt = Some(NetworkPrompt {
            fingerprint: fingerprint.clone(),
            label,
        });
        let _ = app.update(Message::NetworkDecision {
            fingerprint: previous.clone(),
            allow: Some(true),
        });
        assert_eq!(
            app.network_prompt.as_ref().unwrap().fingerprint,
            fingerprint
        );
        assert!(!app.busy);
        let _ = app.update(Message::AccountAdd);
        app.account.username = "fixture-user".into();
        app.account.password = "fixture-password".into();
        let _ = app.update(Message::AccountSave {
            expected_network: previous,
            allow_sign_out: true,
        });
        assert!(!app.busy);
        assert!(app.account.password.is_empty());
        assert!(app.notice.as_ref().is_some_and(|(error, _)| *error));
    }
    #[test]
    fn quick_login_submits_once_without_saving_or_changing_account_draft() {
        let mut app = login_fixture();
        let expected_network = confirmation_target(app.snapshot.as_ref().unwrap())
            .unwrap()
            .0;
        app.account.username = "saved-draft".into();
        app.account.password = "draft-secret".into();
        let _ = app.update(Message::OpenQuickLogin);
        let _ = app.update(Message::UsernameChanged("one-time".into()));
        let _ = app.update(Message::PasswordChanged("one-time-secret".into()));
        let submit = Message::TemporaryLogin {
            expected_network,
            username: "one-time".into(),
        };
        let _ = app.update(submit.clone());
        assert!(app.confirmation.is_none());
        assert!(app.busy);
        let epoch = app.request_epoch;
        let _ = app.update(submit);
        assert_eq!(epoch, app.request_epoch);
        assert!(app.credential_request == Some(CredentialRequest::TemporaryLogin));
        assert!(app.quick_login.as_ref().unwrap().password.is_empty());
        assert!(app.pending_account_settings.is_none());
        let _ = app.update(Message::Completed(
            app.request_epoch,
            Ok(ReplyData::Snapshot(Box::new(Snapshot::new(Scope::User)))),
        ));
        assert!(app.quick_login.is_none());
        assert_eq!(app.account.username, "saved-draft");
        assert_eq!(app.account.password, "draft-secret");
    }
    #[test]
    fn quick_login_password_is_bound_to_the_network_where_it_was_entered() {
        let mut app = login_fixture();
        let _ = app.update(Message::OpenQuickLogin);
        let _ = app.update(Message::UsernameChanged("fixture-user".into()));
        let _ = app.update(Message::PasswordChanged("fixture-secret".into()));
        let mut snapshot = app.snapshot.clone().unwrap();
        app.apply_snapshot(snapshot.clone());
        assert!(!app.login_draft().password.is_empty());
        app.password_revealed_until = Some(Instant::now() + Duration::from_secs(2));
        snapshot.interfaces[0].gateway = Some(std::net::Ipv4Addr::new(10, 1, 2, 254));
        app.apply_snapshot(snapshot.clone());
        assert_eq!(app.login_draft().username, "fixture-user");
        assert!(app.login_draft().password.is_empty() && app.password_revealed_until.is_none());
        let _ = app.update(Message::PasswordChanged("new-secret".into()));
        snapshot.active_binding = None;
        app.apply_snapshot(snapshot);
        assert!(app.login_draft().password.is_empty());
    }

    #[test]
    fn quick_login_rejects_a_changed_username_or_network() {
        let mut app = login_fixture();
        let _ = app.update(Message::OpenQuickLogin);
        let _ = app.update(Message::UsernameChanged("first".into()));
        let _ = app.update(Message::PasswordChanged("one-time-secret".into()));
        let submit = Message::TemporaryLogin {
            expected_network: confirmation_target(app.snapshot.as_ref().unwrap())
                .unwrap()
                .0,
            username: "first".into(),
        };
        let _ = app.update(Message::UsernameChanged("second".into()));
        let _ = app.update(submit.clone());
        assert!(!app.busy);
        assert!(app.credential_request.is_none());

        let _ = app.update(Message::UsernameChanged("first".into()));
        app.snapshot.as_mut().unwrap().interfaces[0].gateway =
            Some(std::net::Ipv4Addr::new(10, 1, 2, 254));
        let _ = app.update(submit);
        assert!(!app.busy);
        assert!(app.credential_request.is_none());
        assert!(app.quick_login.as_ref().unwrap().password.is_empty());
        assert!(app.notice.as_ref().is_some_and(|(error, _)| *error));
    }
    #[test]
    fn queued_settings_report_each_acknowledged_change() {
        let mut app = fixture();
        let _ = app.update(Message::FlagChanged(SettingFlag::GuiAutostart, true));
        let _ = app.update(Message::FlagChanged(SettingFlag::StartHidden, true));
        let mut saved = Snapshot::new(Scope::User);
        saved.settings.gui_autostart = true;
        saved.settings.revision = 1;
        let _ = app.update(Message::Completed(
            app.request_epoch,
            Ok(ReplyData::Snapshot(Box::new(saved.clone()))),
        ));
        assert!(app.draft.dirty);
        assert!(app.draft.settings.start_hidden);
        assert!(app.busy && app.pending_settings.is_some());
        assert_eq!(
            app.notice.as_ref().unwrap().1,
            "操作已完成 [启用登录时启动]"
        );

        saved.settings.start_hidden = true;
        saved.settings.revision = 2;
        let _ = app.update(Message::Completed(
            app.request_epoch,
            Ok(ReplyData::Snapshot(Box::new(saved))),
        ));
        assert!(!app.draft.dirty);
        assert_eq!(
            app.notice.as_ref().unwrap().1,
            "操作已完成 [启用客户端启动时隐藏窗口]"
        );
    }

    #[test]
    fn logout_on_delete_requires_the_same_live_account_and_network() {
        let mut app = login_fixture();
        let s = app.snapshot.as_mut().unwrap();
        s.capabilities.push("logout_and_delete_account".into());
        s.settings.selected_account = Some("chosen".into());
        s.session.auth = AuthState::Authenticated;
        s.session.username = Some("signed-in".into());
        for id in ["chosen", "signed-in"] {
            s.accounts.push(AccountInfo {
                id: id.into(),
                username: id.into(),
                has_password: true,
            });
        }
        assert!(app.logout_target("chosen").is_none());
        assert!(app.logout_target("signed-in").is_some());
        let ask = || {
            Message::Ask(Confirmation::DeleteAccount {
                id: "signed-in".into(),
                unlock_at: None,
                logout: None,
            })
        };
        let _ = app.update(ask());
        assert!(matches!(
            app.confirmation,
            Some(Confirmation::DeleteAccount { logout: None, .. })
        ));
        // A refresh can win the race with delivery of the checkbox event.
        let consent = Message::LogoutOnDelete(app.logout_target("signed-in"));
        app.snapshot.as_mut().unwrap().settings.revision += 1;
        let _ = app.update(consent);
        let _ = app.update(Message::Confirm);
        assert!(!app.busy && app.confirmation.as_ref().unwrap().is_locked());
        let Some(Confirmation::DeleteAccount {
            unlock_at,
            logout: Some(_),
            ..
        }) = &mut app.confirmation
        else {
            panic!("missing logout consent");
        };
        *unlock_at = Some(Instant::now());
        let _ = app.update(Message::Confirm);
        assert!(!app.busy && app.notice.as_ref().unwrap().0);
        let _ = app.update(ask());
        let _ = app.update(Message::LogoutOnDelete(app.logout_target("signed-in")));
        let _ = app.update(Message::LogoutOnDelete(None));
        assert!(matches!(
            app.confirmation,
            Some(Confirmation::DeleteAccount { logout: None, .. })
        ));
        let _ = app.update(Message::LogoutOnDelete(app.logout_target("signed-in")));
        let Some(Confirmation::DeleteAccount { unlock_at, .. }) = &mut app.confirmation else {
            unreachable!()
        };
        *unlock_at = Some(Instant::now());
        let _ = app.update(Message::Confirm);
        assert!(app.busy && app.confirmation.is_none());
    }

    #[test]
    fn only_current_account_is_locked_before_deletion() {
        let mut app = fixture();
        app.snapshot.as_mut().unwrap().settings.selected_account = Some("current".into());
        let ask = |id: &str| {
            Message::Ask(Confirmation::DeleteAccount {
                id: id.into(),
                unlock_at: None,
                logout: None,
            })
        };
        let _ = app.update(ask("other"));
        assert!(!app.confirmation.as_ref().unwrap().is_locked());
        let _ = app.update(Message::Cancel);

        let _ = app.update(ask("current"));
        assert!(app.confirmation.as_ref().unwrap().is_locked());
        let _ = app.update(Message::Confirm);
        assert!(!app.busy);
        let Some(Confirmation::DeleteAccount { unlock_at, .. }) = &mut app.confirmation else {
            panic!("confirmation closed before the five-second delay");
        };
        *unlock_at = Some(Instant::now());
        let _ = app.update(Message::Confirm);
        assert!(app.busy && app.confirmation.is_none());
    }

    #[test]
    fn reselecting_the_open_updates_page_does_not_check_again() {
        let mut app = fixture();
        app.page = Page::Settings;
        app.settings_tab = SettingsTab::Updates;
        assert_eq!(
            app.update(Message::EditSetting(SettingsTab::Updates))
                .units(),
            0
        );
        assert_eq!(app.update(Message::Navigate(Page::Settings)).units(), 0);
        let _ = app.update(Message::EditSetting(SettingsTab::General));
        assert_eq!(app.settings_tab, SettingsTab::General);
        let _ = app.update(Message::EditSetting(SettingsTab::Updates));
        assert_eq!(app.settings_tab, SettingsTab::Updates);
    }

    #[test]
    fn usage_requires_a_live_login_and_accepts_zero_values() {
        let mut app = login_fixture();
        app.page = Page::Dashboard;
        app.snapshot.as_mut().unwrap().session.bytes_used = Some(1);
        let _ = app.update(Message::Usage);
        assert_eq!(app.page, Page::Dashboard);
        let session = &mut app.snapshot.as_mut().unwrap().session;
        session.auth = AuthState::Authenticated;
        session.bytes_used = None;
        let _ = app.update(Message::Usage);
        assert_eq!(app.page, Page::Dashboard);
        app.snapshot.as_mut().unwrap().session.balance = Some(0.);
        let _ = app.update(Message::Usage);
        assert_eq!(app.page, Page::Usage);
        app.snapshot_current = false;
        assert!(app.active_usage().is_err());
    }

    #[test]
    fn recent_events_grow_with_the_visible_panel() {
        let mut app = login_fixture();
        app.dashboard.compact = false;
        app.dashboard.size = Some(iced::Size::new(860., 480.));
        assert_eq!(app.recent_event_capacity(), 6);
        app.dashboard.size = Some(iced::Size::new(860., 720.));
        assert!(app.recent_event_capacity() > 6);
    }

    #[test]
    fn escape_discards_only_the_visible_editor() {
        let mut app = login_fixture();
        app.page = Page::Networks;
        app.network_section = NetworkSection::RuleEditor;
        app.rule.name = "uncommitted".into();
        app.confirmation = Some(Confirmation::Logout);
        let _ = app.update(Message::Escape);
        assert!(app.confirmation.is_none());
        assert_eq!(app.rule.name, "uncommitted");
        let _ = app.update(Message::Escape);
        assert!(app.rule.name.is_empty());
        assert!(matches!(app.network_section, NetworkSection::Rules));
        assert_eq!(app.page, Page::Networks);
        app.page = Page::Settings;
        app.settings_tab = SettingsTab::Transfer;
        app.import_content = text_editor::Content::with_text("draft");
        let _ = app.update(Message::Escape);
        assert_eq!(app.page, Page::Dashboard);
        assert!(app.import_content.text().trim().is_empty());
    }

    #[test]
    fn leaving_trust_records_restores_the_adapter_list_and_its_caller() {
        let mut app = login_fixture();
        app.page = Page::Networks;
        app.network_return = Page::Status;
        app.network_offset = 3;
        let _ = app.update(Message::EditSetting(SettingsTab::Trust));
        assert_eq!(app.page, Page::Settings);
        let _ = app.update(Message::Escape);
        assert_eq!(app.page, Page::Networks);
        assert_eq!(app.network_offset, 3);
        let _ = app.update(Message::Escape);
        assert_eq!(app.page, Page::Status);
    }

    #[test]
    fn drafts_do_not_cross_engine_scopes() {
        let mut app = login_fixture();
        app.health_editor = Some(Vec::new());
        app.profile_name = "profile".into();
        app.rule.name = "rule".into();
        app.import_content = text_editor::Content::with_text("draft");
        app.apply_snapshot(Snapshot::new(Scope::System));
        assert!(app.profile_name.is_empty());
        assert!(app.rule.name.is_empty());
        assert!(app.health_editor.is_none());
        assert!(app.import_content.text().trim().is_empty());
        assert!(!app.mode_switch_has_pending_changes());
    }

    #[test]
    fn dashboard_rejects_results_from_old_scope_or_request() {
        use dashboard::PanelRead;
        let mut app = login_fixture();
        app.request_epoch = 4;
        app.page = Page::Dashboard;
        app.dashboard.compact = false;
        assert_eq!(app.read_dashboard().units(), 2);
        assert_eq!(app.read_dashboard().units(), 0);
        let _ = app.update(Message::PanelRead(
            3,
            Scope::User,
            PanelRead::Stats(Some(Statistics::default())),
        ));
        assert!(app.statistics.is_none());
        assert_eq!(app.read_dashboard().units(), 0);
        let _ = app.update(Message::PanelRead(
            4,
            Scope::System,
            PanelRead::Stats(Some(Statistics::default())),
        ));
        assert!(app.statistics.is_none());
        app.request_epoch = 5;
        let _ = app.update(Message::PanelRead(4, Scope::User, PanelRead::Events(None)));
        assert!(!app.dashboard.events_read.failed);
        assert_eq!(app.read_dashboard().units(), 2);
        let _ = app.update(Message::PanelRead(
            5,
            Scope::User,
            PanelRead::Stats(Some(Statistics::default())),
        ));
        assert!(app.statistics.is_some());
        app.apply_snapshot(Snapshot::new(Scope::System));
        assert!(app.statistics.is_none());
        let _ = app.update(Message::PanelRead(5, Scope::User, PanelRead::Events(None)));
        assert!(!app.dashboard.events_read.failed);
    }

    #[test]
    fn dashboard_keeps_last_good_values_and_accepts_confirmed_empty_history() {
        use dashboard::PanelRead;
        let mut app = login_fixture();
        app.page = Page::Dashboard;
        app.dashboard.compact = false;
        let epoch = app.request_epoch;
        let event = bitnet_core::HistoryEvent {
            id: 12,
            at: 7,
            kind: "login_success".into(),
            message: String::new(),
            account: None,
            duration_ms: None,
            details: None,
        };
        assert_eq!(app.read_dashboard().units(), 2);
        app.panel_read(epoch, Scope::User, PanelRead::Events(Some(vec![event])));
        // Statistics is still pending and does not hold back the next event read.
        assert_eq!(app.read_dashboard().units(), 1);
        app.panel_read(
            epoch,
            Scope::User,
            PanelRead::Stats(Some(Statistics::default())),
        );
        app.panel_read(epoch, Scope::User, PanelRead::Events(None));
        assert_eq!(app.dashboard.events[0].id, 12);
        assert!(app.dashboard.events_read.failed && !app.dashboard.stats_read.failed);
        assert!(app.snapshot_current && app.connection_error.is_none());
        assert_eq!(app.read_dashboard().units(), 2);
        app.panel_read(epoch, Scope::User, PanelRead::Stats(None));
        app.panel_read(epoch, Scope::User, PanelRead::Events(Some(vec![])));
        assert!(app.statistics.is_some() && app.dashboard.stats_read.failed);
        assert!(app.dashboard.events.is_empty() && !app.dashboard.events_read.failed);
        assert!(app.snapshot_current && !app.connecting);
    }

    #[test]
    fn synchronized_flip_follows_core_and_keeps_dimensions() {
        let mut app = login_fixture();
        let size = app.dashboard.size;
        for (mask, expected) in [(4, 4), (0, 63), (1, 62), (0, 63), (0, 0)] {
            let _ = app.update(Message::Turn(mask));
            let t = app.dashboard.transition.unwrap();
            let _ = app.update(Message::TurnMid(t));
            let _ = app.update(Message::TurnMid(t));
            assert_eq!(app.dashboard.back, expected);
            assert_eq!(app.dashboard.size, size);
        }
    }
    #[test]
    fn dashboard_navigation_keeps_drafts_and_reaches_management_tools() {
        let mut app = login_fixture();
        app.snapshot.as_mut().unwrap().session.auth = AuthState::Authenticated;
        app.page = Page::Dashboard;
        app.draft.health_interval = "42".into();
        let _ = app.update(Message::TogglePanel);
        assert!(app.compact_dashboard());
        let _ = app.update(Message::Navigate(Page::Networks));
        assert!(app.compact_dashboard());
        let _ = app.update(Message::EditNetwork(NetworkSection::Ipv6));
        assert_eq!(app.network_section, NetworkSection::Ipv6);
        let _ = app.update(Message::Navigate(Page::Dashboard));
        assert!(app.compact_dashboard());
        assert_eq!(app.draft.health_interval, "42");
        let _ = app.update(Message::Navigate(Page::Diagnostics));
        assert_eq!(app.page, Page::Diagnostics);
        assert!(app.diagnostics_running);
        app.diagnostics_running = false;
        app.snapshot = None;
        app.snapshot_current = false;
        assert!(app.can_run_diagnostics());
    }

    #[test]
    fn profile_ids_preserve_legacy_keys_and_avoid_existing_ids() {
        let settings = Settings::default();
        let profile = |id: &str, name: &str| bitnet_core::NetworkProfile {
            id: id.into(),
            name: name.into(),
            gateway: settings.gateway.clone(),
            interface_id: None,
            interface_ssid: None,
            account_id: None,
            rules: Vec::new(),
        };
        let profiles = [
            profile("legacy-campus", "校园"),
            profile("profile-42-0", "宿舍"),
        ];
        assert_eq!(profile_id_for(&profiles, "校园", 42), "legacy-campus");
        assert_eq!(profile_id_for(&profiles, "办公室", 42), "profile-42-1");
    }

    #[test]
    fn browser_detection_keeps_one_worker_and_closes_before_the_underlying_page() {
        let mut app = fixture();
        let _ = app.update(Message::BrowserDetectionOpen(true));
        assert!(matches!(
            app.browser_detection_scan,
            BrowserDetectionScan::Ready
        ));

        app.window_ready = true;
        assert_eq!(app.check_browsers(false).units(), 1);
        assert_eq!(app.update(Message::ReadBrowserDetection).units(), 0);
        let _ = app.update(Message::Escape);
        assert_eq!(app.page, Page::Status);
        assert!(!app.browser_detection_open);

        let _ = app.update(Message::BrowserDetectionOpen(true));
        assert_eq!(app.update(Message::ReadBrowserDetection).units(), 0);
        let _ = app.update(Message::BrowserDetectionRead(
            BrowserCheckOutcome::Complete(Arc::default()),
        ));
        assert!(matches!(
            app.browser_detection_scan,
            BrowserDetectionScan::Complete(_)
        ));
    }

    #[test]
    fn escape_leaves_ipv6_details_open_when_canceling_a_confirmation() {
        let mut app = fixture();
        app.health_detail = Some(HealthDetail::Ipv6);
        app.confirmation = Some(Confirmation::Maintenance(MaintenanceAction::ResetIpv6 {
            interface: InterfaceTarget::parse("00112233-4455-6677-8899-aabbccddeeff@2").unwrap(),
        }));
        let _ = app.update(Message::Escape);
        assert!(app.confirmation.is_none());
        assert_eq!(app.health_detail, Some(HealthDetail::Ipv6));
        let _ = app.update(Message::Escape);
        assert!(app.health_detail.is_none());
    }

    #[test]
    fn status_sent_before_a_command_cannot_replace_its_result() {
        let mut app = fixture();
        app.snapshot.as_mut().unwrap().settings.paused = true;
        app.request_epoch = 2;
        app.polling = true;
        let _ = app.update(Message::Refreshed(1, Ok(Snapshot::new(Scope::User))));
        assert!(app.snapshot.as_ref().unwrap().settings.paused);
        assert!(!app.polling);
    }
    #[test]
    fn successful_refresh_clears_only_the_disconnected_warning() {
        let mut app = fixture();
        let disconnected = AppError::new(ErrorCode::Unavailable, "engine disconnected");
        let _ = app.update(Message::Refreshed(0, Err(disconnected)));
        assert!(app.connection_error.is_some());
        app.show_notice(true, "operation failed".into());

        let _ = app.update(Message::Refreshed(0, Ok(Snapshot::new(Scope::User))));
        assert!(app.connection_error.is_none());
        assert!(app.snapshot_current);
        assert!(app.notice.is_some());
    }
    #[test]
    fn automatic_setup_waits_for_the_newly_selected_adapter_binding() {
        let mut snapshot = Snapshot::new(Scope::User);
        snapshot.settings.interface_id = Some("ethernet".into());
        snapshot.active_binding = Some(bitnet_core::NetworkBinding {
            interface_id: "wireless".into(),
            interface_index: 5,
            source_ip: std::net::Ipv4Addr::new(192, 168, 1, 2),
        });
        assert!(selected_binding(&snapshot).is_none());
        snapshot.active_binding.as_mut().unwrap().interface_id = "ethernet".into();
        assert!(selected_binding(&snapshot).is_some());
    }
    #[test]
    fn maintenance_and_engine_startup_never_overlap() {
        let mut app = fixture();
        app.snapshot = None;
        app.busy = true;
        let _ = app.update(Message::Refresh);
        assert!(
            !app.connecting,
            "Maintenance must not trigger engine startup"
        );
        app.busy = false;
        app.connecting = true;
        let _ = app.maintain(MaintenanceAction::ServiceInstall);
        assert!(
            !app.busy,
            "Maintenance waits until pending startup completes"
        );
    }
    #[test]
    fn an_untrusted_network_login_requires_explicit_one_time_confirmation() {
        let mut snapshot = Snapshot::new(Scope::User);
        assert!(matches!(
            App::login_message(&snapshot),
            Message::Ask(Confirmation::LoginOnce)
        ));
        snapshot.network_trusted = true;
        assert!(matches!(
            App::login_message(&snapshot),
            Message::Run(Command::Login {
                force: false,
                confirmed: false,
                ..
            })
        ));
    }
    #[test]
    fn an_unavailable_service_does_not_leave_start_disabled_by_its_old_snapshot() {
        let mut app = fixture();
        let snapshot = app.snapshot.as_mut().unwrap();
        snapshot.service.installed = true;
        snapshot.service.running = true;
        assert!(!app.can_start_service());
        let _ = app.update(Message::Refreshed(
            0,
            Err(AppError::new(ErrorCode::Unavailable, "offline")),
        ));
        assert!(!app.snapshot_current);
        assert!(!app.can_start_service());
        let _ = app.update(Message::ServiceObserved(
            app.mode.into(),
            bitnet_core::ServiceStatus {
                installed: true,
                ..Default::default()
            },
        ));
        assert!(app.can_start_service());
        assert!(
            !app.connecting,
            "Failed periodic status must not spawn an engine"
        );
        let _ = app.update(Message::Refresh);
        assert!(
            app.connecting,
            "Explicit reconnect can recover from a stale snapshot"
        );
    }
    #[test]
    fn maintenance_blocks_explicit_reconnect_even_with_a_stale_snapshot() {
        let mut app = fixture();
        app.snapshot_current = false;
        app.busy = true;
        let _ = app.update(Message::Refresh);
        assert!(!app.connecting);
    }

    #[test]
    fn leaving_the_profile_editor_releases_its_exit_guard() {
        let mut app = fixture();
        app.page = Page::Networks;
        app.network_section = NetworkSection::Profiles;
        app.profile_name = "old profile".into();
        let _ = app.update(Message::NetworkBack);
        assert!(app.profile_name.is_empty());
        assert!(!app.mode_switch_has_pending_changes());
    }

    #[test]
    fn focus_loss_and_minimize_end_password_reveal() {
        let mut app = fixture();
        for message in [Message::SubmitNumber, Message::HideWindow] {
            app.reveal_password();
            assert!(app.password_visible());
            let _ = app.update(message);
            assert!(!app.password_visible());
        }
    }

    #[test]
    fn held_address_is_cleared_on_release_and_focus_loss() {
        let mut app = fixture();
        for end in [Message::ReleaseIp, Message::SubmitNumber] {
            let _ = app.update(Message::PressIp("10.1.2.3".into()));
            assert!(app.held_ip.is_some());
            let _ = app.update(end);
            assert!(app.held_ip.is_none());
            assert!(!app.ips_revealed);
        }
    }
    #[test]
    fn stale_service_samples_and_pending_restarts_leave_input_intact() {
        let mut app = fixture();
        app.mode = Mode::System;
        app.account.password = "fixture-password".into();
        for (origin, detail) in [(Scope::User, None), (Scope::System, Some("pending".into()))] {
            let _ = app.update(Message::ServiceObserved(
                origin,
                bitnet_core::ServiceStatus {
                    installed: true,
                    detail,
                    ..Default::default()
                },
            ));
            assert_eq!(app.mode, Mode::System);
            assert!(!app.connecting);
            assert_eq!(app.account.password, "fixture-password");
        }
    }

    #[test]
    fn data_queries_leave_heartbeat_and_commands_independent() {
        for page in [Page::Logs, Page::Statistics] {
            let mut app = login_fixture();
            let epoch = app.request_epoch;
            assert_eq!(app.update(Message::Navigate(page)).units(), 1);
            assert_eq!(app.request_epoch, epoch);
            assert!(!app.busy);
            let _ = app.update(Message::Tick);
            assert!(app.polling && !app.connecting);
        }
    }

    #[test]
    fn a_service_change_arriving_during_connect_is_applied_once() {
        for restored in [false, true] {
            let mut app = fixture();
            app.mode = Mode::System;
            app.connecting = true;
            app.account.password = "fixture-password".into();
            for running in [false, restored] {
                let _ = app.update(Message::ServiceObserved(
                    Scope::System,
                    bitnet_core::ServiceStatus {
                        installed: true,
                        running,
                        ..Default::default()
                    },
                ));
            }
            assert_eq!(app.mode, Mode::System);
            assert!(!app.account.password.is_empty());
            let _ = app.update(Message::Connected(Err(AppError::new(
                ErrorCode::Unavailable,
                "offline",
            ))));
            assert_eq!(app.mode, if restored { Mode::System } else { Mode::User });
            assert_eq!(app.connecting, !restored);
            assert_eq!(app.account.password.is_empty(), !restored);
            assert!(app.deferred_scope.is_none());
        }
    }

    #[test]
    fn maintenance_or_failed_scope_save_keeps_the_current_draft() {
        for blocked in [false, true] {
            let mut app = fixture();
            app.commit_scope = if blocked {
                |_| Ok(false)
            } else {
                |_| {
                    Err(AppError::new(
                        ErrorCode::PermissionDenied,
                        "scope is read-only",
                    ))
                }
            };
            app.account.password = "fixture-password".into();
            let _ = app.update(Message::ServiceObserved(
                Scope::User,
                bitnet_core::ServiceStatus {
                    installed: true,
                    running: true,
                    ..Default::default()
                },
            ));
            assert_eq!(app.mode, Mode::User);
            assert!(!app.connecting);
            assert_eq!(app.account.password, "fixture-password");
        }
    }

    #[test]
    fn automatic_fallback_discards_credentials_entered_for_the_old_scope() {
        let mut app = fixture();
        app.mode = Mode::System;
        app.account.password = "fixture-password".into();
        let _ = app.update(Message::ServiceObserved(
            app.mode.into(),
            bitnet_core::ServiceStatus {
                installed: true,
                ..Default::default()
            },
        ));
        assert!(app.account.password.is_empty());
        assert!(app.confirmation.is_none());
        assert_eq!(app.mode, Mode::User);
        assert!(app.connecting);
    }
}
