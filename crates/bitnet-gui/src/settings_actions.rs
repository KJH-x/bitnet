use crate::{App, Message, Page, SettingsTab};
use bitnet_core::{AppError, ErrorCode, ReplyData, Scope, Settings};
use bitnet_runtime::{
    client::Client,
    maintenance::{self, CheckedUpdate, MaintenanceAction},
    update_policy::{self, DesktopUpdatePath, UpdateOutcome},
};
use iced::Task;
use std::path::PathBuf;
#[cfg(not(windows))]
use std::process::{Command, Stdio};

#[cfg(windows)]
mod save_dialog;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExportError {
    Dialog,
    #[cfg(windows)]
    Windows(&'static str, i32),
    Write,
}

#[derive(Default)]
pub(crate) struct SettingsActions {
    pub update_release: Option<String>,
    pub up_to_date: bool,
    pub update_install: Option<UpdateInstall>,
    pub editor_result: Option<Result<(), String>>,
    pub editor_edit: Option<std::time::Instant>,
    pub ipv6_editor: Option<Vec<String>>,
    pub export_pending: bool,
    #[cfg(windows)]
    saving_file: bool,
    log_refresh_requested: bool,
    update_entry_requested: bool,
    request_serial: u64,
    update_request: Option<u64>,
}

pub(crate) struct UpdateInstall {
    request: u64,
    pub result: Option<Result<Option<CheckedUpdate>, AppError>>,
}

#[derive(Clone, Copy)]
pub(crate) enum CheckTrigger {
    Scheduled,
    OnEntry,
    User,
}

#[derive(Clone, Copy)]
pub(crate) enum ExportTo {
    Clipboard,
    File,
}

#[derive(Clone)]
pub(crate) enum Action {
    OpenIpv6Editor,
    Ipv6TargetChanged(usize, String),
    AddIpv6Target,
    RemoveIpv6Target(usize),
    SaveIpv6Targets,
    CloseIpv6Editor,
    OpenInstaller,
    OpenReleaseDownloads,
    ReleaseDownloadsOpened(Result<(), AppError>),
    VerifiedUpdate(u64, Result<Option<CheckedUpdate>, AppError>),
    InstallVerifiedUpdate,
    CloseInstaller,
    OpenLogFolder,
    LogFolderOpened(bool),
    ExportHistory,
    HistoryExportPrepared(Scope, Result<String, AppError>),
    HistoryExportSaved(Result<bool, ExportError>),
    Export(ExportTo),
    ExportPrepared(ExportTo, Scope, Result<String, AppError>),
    ExportCopied(bool),
    ExportSaved(Result<bool, ExportError>),
}

impl SettingsActions {
    fn next_request(&mut self) -> u64 {
        self.request_serial = self.request_serial.wrapping_add(1);
        self.request_serial
    }

    pub fn reset_scope(&mut self) {
        self.update_release = None;
        self.up_to_date = false;
        self.update_install = None;
        self.ipv6_editor = None;
        self.editor_edit = None;
        self.editor_result = None;
        self.update_request = None;
        self.log_refresh_requested = true;
        self.update_entry_requested = true;
    }

    pub fn checking_update(&self) -> bool {
        self.update_request.is_some()
    }
}

impl App {
    pub(crate) fn update_scope(&self) -> Scope {
        self.snapshot
            .as_ref()
            .filter(|_| self.snapshot_current)
            .map_or_else(|| self.mode.into(), |snapshot| snapshot.scope)
    }

    pub(crate) fn settings_tab_entered(&mut self) -> Task<Message> {
        match self.settings_tab {
            SettingsTab::Diagnostics => {
                self.log_size = None;
                self.settings_actions.log_refresh_requested = true;
                self.refresh_settings_log_size()
            }
            SettingsTab::Updates if self.draft.settings.check_updates => {
                self.settings_actions.update_entry_requested = true;
                self.check_desktop_update(CheckTrigger::OnEntry)
            }
            _ => Task::none(),
        }
    }

    pub(crate) fn setting_toggle_text(&self, enabled: bool, label: &str) -> String {
        if self.english() {
            let verb = if enabled { "Enabled" } else { "Disabled" };
            format!("{verb} {label}")
        } else {
            let verb = if enabled { "启用" } else { "停用" };
            format!("{verb}{label}")
        }
    }

    pub(crate) fn setting_completed(&self, change: &str) -> String {
        if self.compact_dashboard() && self.page == Page::Dashboard {
            return if self.english() {
                change.to_owned()
            } else if change.starts_with("启用") || change.starts_with("停用") {
                format!("已{change}")
            } else {
                format!("已保存 · {change}")
            };
        }
        let completed = self.t("操作已完成", "Operation completed");
        format!("{completed} [{change}]")
    }

    pub(crate) fn settings_saved_notice(&self, previous: &Settings, saved: &Settings) -> String {
        let mut changes = Vec::new();
        for (old, new, label) in [
            (
                previous.gui_autostart,
                saved.gui_autostart,
                self.t("登录时启动", "Start at sign-in"),
            ),
            (
                previous.start_hidden,
                saved.start_hidden,
                self.t(
                    "客户端启动时隐藏窗口",
                    "hiding the desktop window at startup",
                ),
            ),
            (
                previous.automatic,
                saved.automatic,
                self.t("自动认证", "automatic authentication"),
            ),
            (
                previous.notify_errors,
                saved.notify_errors,
                self.t("异常通知", "error notifications"),
            ),
            (
                previous.check_updates,
                saved.check_updates,
                self.t("检查更新", "update checks"),
            ),
            (
                previous.auto_update,
                saved.auto_update,
                self.t("自动安装个人更新", "automatic personal updates"),
            ),
        ] {
            if old != new {
                changes.push(self.setting_toggle_text(new, label));
            }
        }
        if previous.paused && !saved.paused && saved.automatic {
            changes.push(
                self.t("恢复自动认证", "Resumed automatic authentication")
                    .into(),
            );
        } else if !previous.paused && saved.paused {
            changes.push(
                self.t("暂停自动认证", "Paused automatic authentication")
                    .into(),
            );
        }
        for (old, new, label, unit) in [
            (
                previous.status_interval_secs,
                saved.status_interval_secs,
                self.t("认证状态间隔", "Authentication interval"),
                self.t("秒", "s"),
            ),
            (
                previous.health_interval_secs,
                saved.health_interval_secs,
                self.t("健康探测间隔", "Health interval"),
                self.t("秒", "s"),
            ),
            (
                previous.retry_max_secs,
                saved.retry_max_secs,
                self.t("最长重试等待", "Maximum retry delay"),
                self.t("秒", "s"),
            ),
            (
                previous.request_timeout_secs,
                saved.request_timeout_secs,
                self.t("单请求超时", "Request timeout"),
                self.t("秒", "s"),
            ),
            (
                previous.log_retention_days.into(),
                saved.log_retention_days.into(),
                self.t("日志保留期限", "Log retention"),
                self.t("天", "days"),
            ),
            (
                previous.history_retention_days.into(),
                saved.history_retention_days.into(),
                self.t("历史保留期限", "History retention"),
                self.t("天", "days"),
            ),
        ] {
            if old != new {
                changes.push(format!("{label} {new} {unit}"));
            }
        }
        if previous.language != saved.language {
            let language = if saved.language == "en" {
                "English"
            } else {
                "简体中文"
            };
            changes.push(format!(
                "{} {language}",
                self.t("界面语言", "Interface language")
            ));
        }
        if previous.theme != saved.theme {
            let theme = match saved.theme.as_str() {
                "dark" => self.t("深色", "Dark"),
                "light" => self.t("浅色", "Light"),
                _ => self.t("跟随系统", "System"),
            };
            changes.push(format!("{} {theme}", self.t("主题", "Theme")));
        }
        if previous.log_level != saved.log_level {
            changes.push(format!(
                "{} {}",
                self.t("日志级别", "Log level"),
                crate::views::level_name(&saved.log_level, self.english())
            ));
        }
        for (changed, label) in [
            (
                previous.health_targets != saved.health_targets
                    || previous.health_expectations != saved.health_expectations,
                self.t("已更新健康探测地址", "Updated health check URLs"),
            ),
            (
                previous.ipv6_targets != saved.ipv6_targets,
                self.t("已更新公网 IPv6 检测地址", "Updated public IPv6 check URLs"),
            ),
            (
                previous.education_probes != saved.education_probes,
                self.t(
                    "已更新教育网 IPv6 测点",
                    "Updated education network IPv6 probes",
                ),
            ),
            (
                previous.interface_id != saved.interface_id
                    || previous.interface_ssid != saved.interface_ssid,
                self.t("已更新网卡选择", "Updated adapter selection"),
            ),
            (
                previous.rules != saved.rules,
                self.t("已更新网络规则", "Updated network rules"),
            ),
            (
                previous.network_permissions != saved.network_permissions
                    || previous.trusted_networks != saved.trusted_networks,
                self.t("已更新网络信任设置", "Updated trusted networks"),
            ),
        ] {
            if changed {
                changes.push(label.into());
            }
        }
        if changes.is_empty() {
            self.t("设置已保存", "Settings saved").into()
        } else {
            self.setting_completed(&changes.join(" · "))
        }
    }

    pub(crate) fn refresh_settings_log_size(&mut self) -> Task<Message> {
        let visible = self.page == Page::Settings && self.settings_tab == SettingsTab::Diagnostics;
        if !visible || !self.settings_actions.log_refresh_requested || !self.can_read_log_size() {
            return Task::none();
        }
        self.settings_actions.log_refresh_requested = false;
        self.read_log_size()
    }

    pub(crate) fn check_desktop_update(&mut self, trigger: CheckTrigger) -> Task<Message> {
        if self.busy
            || self.connecting
            || crate::preview_only()
            || self.settings_actions.update_install.is_some()
        {
            return Task::none();
        }
        let trigger = if matches!(trigger, CheckTrigger::Scheduled)
            && self.settings_actions.update_entry_requested
            && self.page == Page::Settings
            && self.settings_tab == SettingsTab::Updates
            && self.draft.settings.check_updates
        {
            CheckTrigger::OnEntry
        } else {
            trigger
        };
        let scheduled = matches!(trigger, CheckTrigger::Scheduled);
        if scheduled && self.tray.is_some() {
            return Task::none();
        }
        let started = if scheduled {
            self.snapshot.as_ref().is_some_and(|snapshot| {
                self.update_policy
                    .due(&snapshot.settings, bitnet_core::now_secs())
            })
        } else {
            self.update_policy.begin_manual()
        };
        if !started {
            return Task::none();
        }
        self.settings_actions.update_entry_requested = false;
        let request = self.settings_actions.next_request();
        self.settings_actions.update_request = Some(request);
        let auto = scheduled
            && !self.portable
            && self
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.settings.auto_update);
        Task::perform(
            update_policy::check_desktop(self.update_scope(), auto),
            move |result| Message::UpdateChecked(request, result, trigger),
        )
    }

    pub(crate) fn desktop_update_checked(
        &mut self,
        request: u64,
        result: Result<UpdateOutcome, AppError>,
        trigger: CheckTrigger,
    ) -> Task<Message> {
        if self.settings_actions.update_request != Some(request) {
            return Task::none();
        }
        self.settings_actions.update_request = None;
        self.settings_actions.up_to_date = matches!(result, Ok(UpdateOutcome::NoUpdate));
        self.update_policy
            .complete(result.is_ok(), bitnet_core::now_secs());
        match result {
            Ok(UpdateOutcome::Available { version }) => {
                let new_release = self.settings_actions.update_release.as_ref() != Some(&version);
                self.settings_actions.update_release = Some(version.clone());
                if new_release || matches!(trigger, CheckTrigger::User) {
                    self.show_notice(
                        false,
                        format!("{} {version}", self.t("发现新版本", "Update available")),
                    );
                }
                if new_release && matches!(trigger, CheckTrigger::Scheduled) {
                    self.pending_notification
                        .get_or_insert(crate::notifications::Kind::Update);
                }
            }
            Ok(UpdateOutcome::PublicRelease { version }) => {
                self.settings_actions.update_release = Some(version);
            }
            Ok(UpdateOutcome::InstallerStarted { message }) => {
                self.settings_actions.update_release = None;
                self.show_notice(false, message);
            }
            Ok(UpdateOutcome::Unconfigured) => {
                self.settings_actions.update_release = None;
                if matches!(trigger, CheckTrigger::User) {
                    self.show_notice(
                        true,
                        self.t("未配置更新来源", "No update source configured")
                            .into(),
                    );
                }
            }
            Ok(UpdateOutcome::NoUpdate) => {
                self.settings_actions.update_release = None;
                if matches!(trigger, CheckTrigger::User) {
                    self.show_notice(
                        false,
                        self.t("当前没有新版", "No newer release is available")
                            .into(),
                    );
                }
            }
            Err(error) => {
                if !matches!(trigger, CheckTrigger::Scheduled) || self.notice.is_none() {
                    self.error(error);
                }
            }
        }
        Task::none()
    }

    pub(crate) fn settings_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::OpenIpv6Editor => {
                self.settings_actions.ipv6_editor = Some(self.draft.settings.ipv6_targets.clone());
            }
            Action::Ipv6TargetChanged(index, value) => {
                if let Some(target) = self
                    .settings_actions
                    .ipv6_editor
                    .as_mut()
                    .and_then(|targets| targets.get_mut(index))
                {
                    *target = value;
                }
            }
            Action::AddIpv6Target => {
                if let Some(targets) = self
                    .settings_actions
                    .ipv6_editor
                    .as_mut()
                    .filter(|targets| targets.len() < bitnet_core::MAX_IPV6_TARGETS)
                {
                    targets.push(String::new());
                }
            }
            Action::RemoveIpv6Target(index) => {
                if let Some(targets) = self
                    .settings_actions
                    .ipv6_editor
                    .as_mut()
                    .filter(|targets| index < targets.len())
                {
                    targets.remove(index);
                }
            }
            Action::SaveIpv6Targets => return self.save_editor(true),
            Action::CloseIpv6Editor => self.settings_actions.ipv6_editor = None,
            Action::OpenReleaseDownloads => {
                if !crate::preview_only() {
                    return Task::perform(update_policy::open_release_downloads(), |result| {
                        Message::SettingsAction(Action::ReleaseDownloadsOpened(result))
                    });
                }
            }
            Action::ReleaseDownloadsOpened(Err(error)) => self.error(error),
            Action::ReleaseDownloadsOpened(Ok(())) => {}
            Action::OpenInstaller | Action::InstallVerifiedUpdate if self.portable => {
                return Task::none()
            }
            Action::OpenInstaller => {
                if self.busy
                    || self.connecting
                    || crate::preview_only()
                    || self.settings_actions.update_install.is_some()
                {
                    return Task::none();
                }
                if update_policy::desktop_update_path() != DesktopUpdatePath::SignedInstaller {
                    return self.settings_action(Action::OpenReleaseDownloads);
                }
                let request = self.settings_actions.next_request();
                self.settings_actions.update_install = Some(UpdateInstall {
                    request,
                    result: None,
                });
                return Task::perform(
                    maintenance::check_installable_update(self.update_scope()),
                    move |result| Message::SettingsAction(Action::VerifiedUpdate(request, result)),
                );
            }
            Action::VerifiedUpdate(request, result) => {
                if let Some(install) = self
                    .settings_actions
                    .update_install
                    .as_mut()
                    .filter(|install| install.request == request)
                {
                    install.result = Some(result);
                }
            }
            Action::InstallVerifiedUpdate => {
                if self.busy
                    || self.connecting
                    || crate::preview_only()
                    || update_policy::desktop_update_path() != DesktopUpdatePath::SignedInstaller
                {
                    return Task::none();
                }
                let Some(update) = self
                    .settings_actions
                    .update_install
                    .as_ref()
                    .and_then(|install| install.result.as_ref())
                    .and_then(|result| result.as_ref().ok())
                    .and_then(Option::as_ref)
                    .filter(|update| update.scope == self.update_scope())
                else {
                    return Task::none();
                };
                let action = MaintenanceAction::InstallCheckedUpdate {
                    manifest_sha256: update.manifest_sha256.clone(),
                };
                self.settings_actions.update_install = None;
                return self.maintain(action);
            }
            Action::CloseInstaller => self.settings_actions.update_install = None,
            Action::OpenLogFolder => {
                if crate::preview_only() {
                    return Task::none();
                }
                return Task::perform(
                    bitnet_runtime::diagnostics::open_log_folder(self.update_scope()),
                    |ok| Message::SettingsAction(Action::LogFolderOpened(ok)),
                );
            }
            Action::LogFolderOpened(ok) => {
                if !ok {
                    self.show_notice(
                        true,
                        self.t("无法打开日志目录", "Could not open the log folder")
                            .into(),
                    );
                }
            }
            Action::ExportHistory => {
                if crate::preview_only()
                    || self.busy
                    || self.settings_actions.export_pending
                    || !self.snapshot_current
                {
                    return Task::none();
                }
                self.settings_actions.export_pending = true;
                let scope = self.update_scope();
                return Task::perform(export_history(scope), move |result| {
                    Message::SettingsAction(Action::HistoryExportPrepared(scope, result))
                });
            }
            Action::HistoryExportPrepared(scope, result) => {
                match result {
                    Ok(encoded) if scope == self.update_scope() && self.snapshot_current => {
                        return self.save_export(encoded, true);
                    }
                    Ok(_) => {
                        self.show_notice(
                            true,
                            self.t(
                                "后台连接已变化，请重新导出",
                                "Engine changed. Export again.",
                            )
                            .into(),
                        );
                    }
                    Err(error) => self.show_notice(true, error.message),
                }
                self.settings_actions.export_pending = false;
            }
            Action::HistoryExportSaved(result) => self.export_finished(result, true),
            Action::Export(destination) => {
                if self.busy || self.settings_actions.export_pending || !self.snapshot_current {
                    return Task::none();
                }
                self.settings_actions.export_pending = true;
                let scope = self.update_scope();
                return Task::perform(
                    async move {
                        match Client::exact(scope)
                            .command(bitnet_core::Command::ExportSettings)
                            .await?
                        {
                            ReplyData::Settings(value) => serde_json::to_string_pretty(&value)
                                .map_err(|_| {
                                    AppError::new(
                                        ErrorCode::Internal,
                                        "Could not encode the exported settings",
                                    )
                                }),
                            _ => Err(AppError::new(
                                ErrorCode::Incompatible,
                                "The engine did not return settings",
                            )),
                        }
                    },
                    move |result| {
                        Message::SettingsAction(Action::ExportPrepared(destination, scope, result))
                    },
                );
            }
            Action::ExportPrepared(destination, scope, result) => {
                let encoded = match result {
                    Ok(encoded) if scope == self.update_scope() && self.snapshot_current => encoded,
                    Ok(_) => {
                        self.settings_actions.export_pending = false;
                        self.show_notice(
                            true,
                            self.t(
                                "连接范围已变化，请重新导出",
                                "Connection scope changed. Export again.",
                            )
                            .into(),
                        );
                        return Task::none();
                    }
                    Err(error) => {
                        self.settings_actions.export_pending = false;
                        self.error(error);
                        return Task::none();
                    }
                };
                return match destination {
                    ExportTo::Clipboard => iced::clipboard::write(encoded).map(|result| {
                        Message::SettingsAction(Action::ExportCopied(result.is_ok()))
                    }),
                    ExportTo::File => self.save_export(encoded, false),
                };
            }
            Action::ExportCopied(copied) => {
                self.settings_actions.export_pending = false;
                self.show_notice(
                    !copied,
                    if copied {
                        self.t("已复制", "Copied")
                    } else {
                        self.t("无法复制到剪贴板", "Could not copy to the clipboard")
                    }
                    .into(),
                );
            }
            Action::ExportSaved(saved) => self.export_finished(saved, false),
        }
        Task::none()
    }

    fn export_finished(&mut self, result: Result<bool, ExportError>, history: bool) {
        self.settings_actions.export_pending = false;
        #[cfg(windows)]
        {
            self.settings_actions.saving_file = false;
        }
        let message = match result {
            Ok(false) => return,
            Ok(true) if history => self
                .t("全部事件日志已导出", "All retained events exported")
                .into(),
            Ok(true) => self
                .t("设置已导出到文件", "Settings exported to file")
                .into(),
            Err(ExportError::Write) if history => self
                .t("无法写入日志文件", "Could not write the event log")
                .into(),
            Err(ExportError::Write) => self
                .t("无法写入设置文件", "Could not write the settings file")
                .into(),
            Err(ExportError::Dialog) => self
                .t("无法打开保存窗口", "Could not open the save dialog")
                .into(),
            #[cfg(windows)]
            Err(ExportError::Windows(stage, code)) => {
                let title = self.t("保存窗口出错", "Save dialog failed");
                format!("{title} ({stage}, 0x{code:08X})")
            }
        };
        self.show_notice(result.is_err(), message);
    }

    fn save_export(&mut self, encoded: String, history: bool) -> Task<Message> {
        let english = self.english();
        #[cfg(windows)]
        {
            let Some(id) = self
                .window
                .filter(|_| self.window_ready && self.desktop_exit == crate::DesktopExit::Visible)
            else {
                self.settings_actions.export_pending = false;
                return Task::none();
            };
            self.settings_actions.saving_file = true;
            iced::window::run(id, move |window| (save_dialog::owner(window), encoded)).then(
                move |(owner, encoded)| {
                    write_export(encoded, history, move || {
                        save_dialog::choose(owner.ok_or(ExportError::Dialog)?, english, history)
                    })
                },
            )
        }
        #[cfg(not(windows))]
        write_export(encoded, history, move || {
            save_dialog(english, history).map_err(|_| ExportError::Dialog)
        })
    }

    // Keep the owner alive until the modal dialog and any atomic write have finished.
    // Tray quit can arrive while the shell is still creating the dialog.
    #[cfg(windows)]
    pub(super) fn cancel_export_before_close(
        &self,
        attempt: crate::lifecycle::Attempt,
    ) -> Option<Task<Message>> {
        if !self.settings_actions.saving_file {
            return None;
        }
        let id = self.window?;
        Some(
            iced::window::run(id, |window| save_dialog::dismiss(window))
                .discard()
                .chain(Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_millis(100)).await },
                    move |_| Message::Lifecycle(crate::lifecycle::Event::CloseAfterExport(attempt)),
                )),
        )
    }
}

fn export_date(at: u64, local: bool) -> Option<String> {
    let utc = time::OffsetDateTime::from_unix_timestamp(i64::try_from(at).ok()?).ok()?;
    let dt = if local {
        utc.to_offset(time::UtcOffset::local_offset_at(utc).ok()?)
    } else {
        utc
    };
    let offset = dt.offset().whole_seconds();
    let zone = if offset == 0 {
        "Z".to_owned()
    } else {
        let seconds = offset.unsigned_abs();
        format!(
            "{}{:02}:{:02}",
            if offset < 0 { '-' } else { '+' },
            seconds / 3600,
            (seconds / 60) % 60
        )
    };
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{zone}",
        dt.year(),
        dt.month() as u8,
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second()
    ))
}

#[cfg(test)]
#[test]
fn exported_log_date_keeps_the_original_epoch() {
    assert_eq!(
        export_date(0, false).as_deref(),
        Some("1970-01-01T00:00:00Z")
    );
    assert_eq!(
        export_date(1_798_000_000, false).as_deref(),
        Some("2026-12-23T04:26:40Z")
    );
    assert!(export_date(u64::MAX, false).is_none());
}

async fn export_history(scope: Scope) -> Result<String, AppError> {
    let client = Client::exact(scope);
    let mut before = i64::MAX;
    let mut limit = 30;
    let mut events = Vec::new();
    loop {
        let result = client
            .command(bitnet_core::Command::HistoryBefore {
                limit,
                before_id: before,
            })
            .await;
        let rows = match result {
            Ok(ReplyData::History(rows)) => rows,
            Err(_) if limit > 1 => {
                // A page may exceed the IPC frame limit. Retry from the same cursor.
                limit = (limit / 2).max(1);
                continue;
            }
            Err(error) => return Err(error),
            _ => {
                return Err(AppError::new(
                    ErrorCode::Incompatible,
                    "Unexpected history response",
                ))
            }
        };
        if rows.is_empty() {
            break;
        }
        if rows.iter().any(|row| row.id >= before)
            || rows.windows(2).any(|pair| pair[0].id <= pair[1].id)
        {
            return Err(AppError::new(
                ErrorCode::Incompatible,
                "Invalid history page",
            ));
        }
        before = rows.last().unwrap().id;
        events.extend(rows);
    }
    let exported_at = bitnet_core::now_secs();
    let events = events
        .into_iter()
        .map(|event| {
            let mut value = serde_json::json!(event);
            value["at_utc"] = serde_json::json!(export_date(event.at, false));
            value["at_local"] = serde_json::json!(export_date(event.at, true));
            value
        })
        .collect::<Vec<_>>();
    serde_json::to_string_pretty(&serde_json::json!({
        "schema_version": 2, "scope": scope, "exported_at": exported_at,
        "exported_at_utc": export_date(exported_at, false),
        "exported_at_local": export_date(exported_at, true), "events": events,
    }))
    .map_err(|_| AppError::new(ErrorCode::Internal, "Could not encode event history"))
}

fn write_export(
    encoded: String,
    history: bool,
    choose: impl FnOnce() -> Result<Option<PathBuf>, ExportError> + Send + 'static,
) -> Task<Message> {
    let (send, receive) = iced::futures::channel::oneshot::channel();
    let _ = std::thread::Builder::new().spawn(move || {
        let result = choose().and_then(|choice| save_file(choice, &encoded));
        let _ = send.send(result);
    });
    Task::perform(
        async move { receive.await.unwrap_or(Err(ExportError::Dialog)) },
        move |result| {
            Message::SettingsAction(if history {
                Action::HistoryExportSaved(result)
            } else {
                Action::ExportSaved(result)
            })
        },
    )
}

fn save_file(choice: Option<PathBuf>, encoded: &str) -> Result<bool, ExportError> {
    let Some(path) = choice else {
        return Ok(false);
    };
    if !path.is_absolute() {
        return Err(ExportError::Write);
    }
    bitnet_runtime::persistence::atomic_write(&path, encoded.as_bytes())
        .map_err(|_| ExportError::Write)?;
    Ok(true)
}

#[cfg(target_os = "linux")]
fn save_dialog(english: bool, history: bool) -> Result<Option<PathBuf>, ()> {
    let (title, name) = match (english, history) {
        (true, true) => ("Export all events", "bitnet-events.json"),
        (false, true) => ("导出全部事件", "bitnet-events.json"),
        (true, false) => ("Export settings", "bitnet-settings.json"),
        (false, false) => ("导出设置", "bitnet-settings.json"),
    };
    let kde = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .any(|name| name.eq_ignore_ascii_case("kde"));
    let helpers = if kde {
        ["/usr/bin/kdialog", "/usr/bin/zenity"]
    } else {
        ["/usr/bin/zenity", "/usr/bin/kdialog"]
    };
    let helper = helpers
        .into_iter()
        .find(|helper| std::path::Path::new(helper).is_file())
        .ok_or(())?;
    let mut command = Command::new(helper);
    if helper.ends_with("kdialog") {
        command.args([
            "--title",
            title,
            "--getsavefilename",
            name,
            "*.json|JSON (*.json)",
        ]);
    } else {
        command.args([
            "--file-selection",
            "--save",
            "--confirm-overwrite",
            "--title",
            title,
            "--filename",
            name,
            "--file-filter",
            "JSON | *.json",
        ]);
    }
    dialog_output(command)
}

#[cfg(target_os = "macos")]
fn save_dialog(english: bool, history: bool) -> Result<Option<PathBuf>, ()> {
    let (prompt, name) = match (english, history) {
        (true, true) => ("Export all events", "bitnet-events.json"),
        (false, true) => ("导出全部事件", "bitnet-events.json"),
        (true, false) => ("Export settings", "bitnet-settings.json"),
        (false, false) => ("导出设置", "bitnet-settings.json"),
    };
    let mut command = Command::new("/usr/bin/osascript");
    command.args(["-e", "on run argv", "-e", "try", "-e", "return POSIX path of (choose file name with prompt (item 1 of argv) default name (item 2 of argv))", "-e", "on error number -128", "-e", "return \"\"", "-e", "end try", "-e", "end run", prompt, name]);
    dialog_output(command)
}

#[cfg(not(windows))]
fn dialog_output(mut command: Command) -> Result<Option<PathBuf>, ()> {
    let output = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| ())?;
    if !output.status.success() {
        return if output.status.code() == Some(1) && output.stdout.is_empty() {
            Ok(None)
        } else {
            Err(())
        };
    }
    let value = String::from_utf8(output.stdout).map_err(|_| ())?;
    let path = value.trim_end_matches(['\r', '\n']);
    Ok((!path.is_empty()).then(|| PathBuf::from(path)))
}

#[cfg(test)]
#[test]
fn save_file_handles_cancel_and_relative_paths_without_writing() {
    assert_eq!(save_file(None, ""), Ok(false));
    assert_eq!(
        save_file(Some("bitnet-settings.json".into()), ""),
        Err(ExportError::Write)
    );
}

#[cfg(all(windows, test))]
#[test]
fn tray_quit_keeps_dialog_owner_until_cancellation() {
    use crate::DesktopExit;

    let mut app = crate::tests::fixture();
    let window = iced::window::Id::unique();
    app.window = Some(window);
    app.window_ready = true;
    app.settings_actions.export_pending = true;
    let _ = app.save_export("{}".into(), true);
    assert!(app.request_exit().0);
    let _ = app.close_window_for_exit();
    assert_eq!(app.window, Some(window));
    assert_eq!(app.desktop_exit, DesktopExit::Waiting);
    let _ = app.update(Message::SettingsAction(Action::HistoryExportSaved(Ok(
        false,
    ))));
    assert!(app.window.is_none());
    assert_eq!(app.desktop_exit, DesktopExit::Exiting);
    assert!(!app.settings_actions.export_pending);
}
