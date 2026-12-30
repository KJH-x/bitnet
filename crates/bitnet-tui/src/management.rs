use crate::app::{App, Page};
use bitnet_core::{
    AppError, Command, ErrorCode, NetworkRule, ReplyData, Scope, Settings, Snapshot,
};
use bitnet_runtime::{
    client::Client,
    diagnostics,
    engine::network_fingerprint,
    maintenance::{self, CheckedUpdate, InterfaceTarget, MaintenanceAction},
    update_policy::{self, DesktopUpdatePath, UpdateOutcome},
};
use crossterm::event::KeyCode;
use std::{path::PathBuf, sync::Arc};

pub(super) enum Output {
    Reply(ReplyData),
    Report(Arc<diagnostics::Report>),
    Update(Option<CheckedUpdate>),
}

pub(super) struct Job {
    pub scope: Scope,
    pub work: Work,
}

pub(super) enum Work {
    Ipc(Box<Command>),
    Maintain(MaintenanceAction),
    Diagnose(Box<Snapshot>),
    OpenReport(Arc<diagnostics::Report>),
    CheckUpdate,
    OpenReleaseDownloads,
    LogWeb(bitnet_launcher::WebAction),
    Export(PathBuf),
    Import(PathBuf, u64),
}

impl Job {
    pub async fn run(self, english: bool) -> Result<Output, AppError> {
        let client = Client::frontend(self.scope);
        let message = |message| Ok(Output::Reply(ReplyData::Ok { message }));
        let result = match self.work {
            Work::Ipc(command) => client.command(*command).await?,
            Work::Maintain(action) => {
                return message(
                    maintenance::execute(self.scope, action, true)
                        .await?
                        .message,
                )
            }
            Work::Diagnose(snapshot) => {
                return Ok(Output::Report(Arc::new(
                    diagnostics::collect(*snapshot, english).await,
                )))
            }
            Work::OpenReport(report) => {
                diagnostics::open_in_browser(report, english).await?;
                return message("已打开浏览器报告 / Report opened".into());
            }
            Work::CheckUpdate => {
                if update_policy::desktop_update_path() == DesktopUpdatePath::SignedInstaller {
                    return Ok(Output::Update(
                        maintenance::check_installable_update(self.scope).await?,
                    ));
                }
                let status = update_policy::check_desktop(self.scope, false).await?;
                return message(match status {
                    UpdateOutcome::Available { version }
                    | UpdateOutcome::PublicRelease { version } => format!(
                        "{} {version}",
                        if english {
                            "Update available"
                        } else {
                            "发现新版本"
                        }
                    ),
                    _ if english => "No newer release is available".into(),
                    _ => "当前没有新版".into(),
                });
            }
            Work::OpenReleaseDownloads => {
                update_policy::open_release_downloads().await?;
                return message(
                    if english {
                        "Opened release downloads"
                    } else {
                        "已打开版本下载页"
                    }
                    .into(),
                );
            }
            Work::LogWeb(action) => {
                let scope = self.scope;
                file_task(move || {
                    bitnet_launcher::web(scope, action, false)
                        .map_err(|error| AppError::new(ErrorCode::Unavailable, error.to_string()))
                })
                .await?;
                return message("日志 Web UI 操作完成 / Log viewer updated".into());
            }
            Work::Export(path) => {
                let ReplyData::Settings(settings) = client.command(Command::ExportSettings).await?
                else {
                    return Err(invalid("后台未返回设置"));
                };
                file_task(move || {
                    use std::io::Write;
                    let document = serde_json::to_vec_pretty(&settings)
                        .map_err(|_| invalid("无法编码设置"))?;
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(path)
                        .and_then(|mut file| file.write_all(&document))
                        .map_err(|_| invalid("无法创建文件，目标文件可能已存在"))
                })
                .await?;
                return message("设置已导出 / Settings exported".into());
            }
            Work::Import(path, expected_revision) => {
                let mut settings = file_task(move || {
                    use std::io::Read;
                    let file =
                        std::fs::File::open(path).map_err(|_| invalid("无法打开设置文件"))?;
                    if !file.metadata().is_ok_and(|info| info.is_file()) {
                        return Err(invalid("请选择设置文件"));
                    }
                    let mut data = Vec::new();
                    file.take(512 * 1024 + 1)
                        .read_to_end(&mut data)
                        .map_err(|_| invalid("无法读取设置文件"))?;
                    if data.len() > 512 * 1024 {
                        return Err(invalid("设置文件过大"));
                    }
                    let mut settings: Settings =
                        serde_json::from_slice(&data).map_err(|_| invalid("设置文件无效"))?;
                    settings.revision = expected_revision;
                    settings.validate()?;
                    Ok(settings)
                })
                .await?;
                let previous = client.status().await?.settings;
                settings.gui_autostart = previous.gui_autostart;
                settings.user_autostart = previous.user_autostart;
                settings.start_hidden = previous.start_hidden;
                if bitnet_runtime::client::is_portable() {
                    settings.auto_update = previous.auto_update;
                }
                client
                    .command(Command::SettingsPut {
                        settings,
                        expected_revision,
                    })
                    .await?
            }
        };
        Ok(Output::Reply(result))
    }
}

async fn file_task<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|_| AppError::new(ErrorCode::Internal, "操作已中断"))?
}

fn invalid(message: &'static str) -> AppError {
    AppError::new(ErrorCode::InvalidInput, message)
}

pub(super) struct Entry {
    pub label: String,
    action: Action,
}

enum Action {
    Run(Job, bool),
    Edit(Field, String),
}

#[derive(Clone, Copy)]
enum Number {
    Status,
    Health,
    Retry,
    Timeout,
    LogRetention,
    HistoryRetention,
}

enum Field {
    Number(Number),
    HealthTargets,
    Ipv6Targets,
    EducationProbes,
    Profile,
    Rule(Option<String>),
    Import,
    Export,
}

struct Input {
    field: Field,
    value: String,
    scope: Scope,
    revision: u64,
}

impl Input {
    fn finish(self, settings: &Settings) -> Result<(Job, bool), AppError> {
        if self.revision != settings.revision {
            return Err(AppError::new(ErrorCode::Busy, "设置已更新，请重新编辑"));
        }
        let value = self.value.trim();
        let (work, confirm) = match self.field {
            Field::Import | Field::Export => {
                let path = PathBuf::from(value);
                if !path.is_absolute() {
                    return Err(invalid("请输入绝对文件路径"));
                }
                if matches!(self.field, Field::Import) {
                    (Work::Import(path, self.revision), true)
                } else {
                    (Work::Export(path), false)
                }
            }
            Field::Profile => (
                ipc(Command::ProfileSave {
                    name: value.into(),
                    id: format!("profile-{}", bitnet_core::now_ms()),
                }),
                false,
            ),
            Field::Number(field) => {
                let value: u32 = value.parse().map_err(|_| invalid("请输入整数"))?;
                let mut settings = settings.clone();
                match field {
                    Number::Status => settings.status_interval_secs = value.into(),
                    Number::Health => settings.health_interval_secs = value.into(),
                    Number::Retry => settings.retry_max_secs = value.into(),
                    Number::Timeout => settings.request_timeout_secs = value.into(),
                    Number::LogRetention => settings.log_retention_days = value,
                    Number::HistoryRetention => settings.history_retention_days = value,
                }
                (settings_work(settings), false)
            }
            Field::HealthTargets | Field::Ipv6Targets | Field::EducationProbes => {
                let mut settings = settings.clone();
                let error = |_| invalid("请输入有效的 JSON 数组 / Enter a valid JSON array");
                match self.field {
                    Field::HealthTargets => {
                        settings.set_health_targets(serde_json::from_str(value).map_err(error)?)?;
                    }
                    Field::Ipv6Targets => {
                        settings.set_ipv6_targets(serde_json::from_str(value).map_err(error)?)?;
                    }
                    Field::EducationProbes => {
                        settings
                            .set_education_probes(serde_json::from_str(value).map_err(error)?)?;
                    }
                    _ => unreachable!(),
                }
                (settings_work(settings), false)
            }
            Field::Rule(id) => {
                let fields: Vec<_> = value.split('|').map(str::trim).collect();
                let [name, adapter, ssid, gateway, account, priority, policy] = fields.as_slice()
                else {
                    return Err(invalid("规则需要七个字段，以 | 分隔"));
                };
                let optional = |value: &str| (!value.is_empty()).then(|| value.to_owned());
                let ignore = match *policy {
                    "allow" => false,
                    "ignore" => true,
                    _ => return Err(invalid("规则动作应为 allow 或 ignore")),
                };
                let rule = NetworkRule {
                    id: id
                        .clone()
                        .unwrap_or_else(|| format!("rule-{}", bitnet_core::now_ms())),
                    name: (*name).into(),
                    interface_id: optional(adapter),
                    ssid: optional(ssid),
                    gateway: optional(gateway)
                        .map(|value| value.parse())
                        .transpose()
                        .map_err(|_| invalid("请输入有效的 IPv4 网关"))?,
                    account_id: optional(account),
                    priority: priority.parse().map_err(|_| invalid("优先级应为整数"))?,
                    ignore,
                };
                let mut settings = settings.clone();
                if let Some(existing) = settings
                    .rules
                    .iter_mut()
                    .find(|entry| Some(&entry.id) == id.as_ref())
                {
                    *existing = rule;
                } else {
                    settings.rules.push(rule);
                }
                (settings_work(settings), false)
            }
        };
        Ok((
            Job {
                scope: self.scope,
                work,
            },
            confirm,
        ))
    }
}

fn ipc(command: Command) -> Work {
    Work::Ipc(Box::new(command))
}

fn settings_work(settings: Settings) -> Work {
    ipc(Command::SettingsPut {
        expected_revision: settings.revision,
        settings,
    })
}

#[derive(Default)]
pub(super) struct Management {
    pub cursor: usize,
    pub report: Option<Arc<diagnostics::Report>>,
    pub statistics: Option<bitnet_core::Statistics>,
    pub update: Option<CheckedUpdate>,
    pub log_size: Option<u64>,
    queued: Option<Job>,
    awaiting: Option<(String, Job)>,
    input: Option<Input>,
}

impl Management {
    pub fn has_job(&self) -> bool {
        self.queued.is_some()
    }

    pub fn take_job(&mut self) -> Option<Job> {
        self.queued.take()
    }

    pub fn prompt(&self) -> Option<String> {
        if let Some((label, _)) = &self.awaiting {
            return Some(format!("{label}？ y 确认 · Esc 取消"));
        }
        self.input.as_ref().map(|input| {
            let label = match input.field {
                Field::Number(_) => "整数 / number",
                Field::HealthTargets | Field::Ipv6Targets | Field::EducationProbes => {
                    "JSON 数组 / JSON array"
                }
                Field::Profile => "环境名称 / profile name",
                Field::Rule(_) => "名称|网卡ID|SSID|网关|账号ID|优先级|allow 或 ignore",
                Field::Import | Field::Export => "文件绝对路径 / absolute file path",
            };
            format!("{label}  › {}  ·  Enter 提交 · Esc 取消", input.value)
        })
    }

    pub fn input_key(
        &mut self,
        key: KeyCode,
        snapshot: Option<&Snapshot>,
    ) -> Result<bool, AppError> {
        if let Some((_, job)) = self.awaiting.take() {
            if key == KeyCode::Char('y') {
                self.queued = Some(job);
            }
            return Ok(true);
        }
        let Some(input) = self.input.as_mut() else {
            return Ok(false);
        };
        match key {
            KeyCode::Esc => self.input = None,
            KeyCode::Delete => input.value.clear(),
            KeyCode::Backspace => {
                input.value.pop();
            }
            KeyCode::Char(c) if !c.is_control() && input.value.len() < 32 * 1024 => {
                input.value.push(c)
            }
            KeyCode::Enter => {
                if let Some(input) = self.input.take() {
                    let snapshot = snapshot
                        .filter(|snapshot| snapshot.scope == input.scope)
                        .ok_or_else(|| invalid("后台已切换，请重新操作"))?;
                    let (job, confirm) = input.finish(&snapshot.settings)?;
                    if confirm {
                        self.awaiting = Some(("导入并应用设置".into(), job));
                    } else {
                        self.queued = Some(job);
                    }
                }
            }
            _ => {}
        }
        Ok(true)
    }

    pub fn select(&mut self, entry: Entry, snapshot: &Snapshot) {
        match entry.action {
            Action::Run(job, true) => self.awaiting = Some((entry.label, job)),
            Action::Run(job, false) => self.queued = Some(job),
            Action::Edit(field, value) => {
                self.input = Some(Input {
                    field,
                    value,
                    scope: snapshot.scope,
                    revision: snapshot.settings.revision,
                })
            }
        }
    }
}

pub(super) fn entries(app: &App) -> Vec<Entry> {
    let Some(snapshot) = app.snapshot.as_ref() else {
        return Vec::new();
    };
    let settings = &snapshot.settings;
    let simulation = app.status.as_ref().is_some_and(|status| status.simulation);
    let scope = snapshot.scope;
    let service_action = |label: &str, action| Entry {
        label: label.into(),
        action: Action::Run(
            Job {
                scope: Scope::System,
                work: Work::Maintain(action),
            },
            true,
        ),
    };
    let entry = |label: String, work, confirm| Entry {
        label,
        action: Action::Run(Job { scope, work }, confirm),
    };
    let command = |label: &str, command, confirm| entry(label.into(), ipc(command), confirm);
    let edit = |label: &str, field, value| Entry {
        label: label.into(),
        action: Action::Edit(field, value),
    };
    let mut items = Vec::new();
    match app.page {
        Page::Status => {
            items.push(command("刷新运行统计", Command::Statistics, false));
            items.push(entry(
                "生成详细诊断报告".into(),
                Work::Diagnose(Box::new(snapshot.clone())),
                false,
            ));
            if let Some(report) = &app.management.report {
                items.push(entry(
                    "用浏览器打开报告".into(),
                    Work::OpenReport(report.clone()),
                    false,
                ));
            }
            let fingerprint = network_fingerprint(snapshot);
            if let Some(expected_network) = fingerprint {
                if !settings.automatic {
                    items.push(command(
                        "信任当前网络并启用自动认证",
                        Command::EnableAutomatic {
                            expected_network: expected_network.clone(),
                        },
                        true,
                    ));
                }
                if !snapshot.network_trusted {
                    items.push(command(
                        "信任当前网络",
                        Command::SetNetworkPermission {
                            expected_network,
                            allow: true,
                        },
                        true,
                    ));
                }
            }
            if snapshot.session.auth == bitnet_core::AuthState::Authenticated {
                items.push(command(
                    "注销校园网（网络可能中断）",
                    Command::Logout { confirmed: true },
                    true,
                ));
            }
        }
        Page::Accounts => {
            for account in &snapshot.accounts {
                if let Some(expected_network) =
                    network_fingerprint(snapshot).filter(|_| account.has_password)
                {
                    items.push(entry(
                        format!("切换并登录 {}（网络可能中断）", account.username),
                        ipc(Command::SwitchAccount {
                            id: account.id.clone(),
                            expected_network,
                            expected_scope: scope,
                            expected_revision: settings.revision,
                            confirmed: true,
                        }),
                        true,
                    ));
                } else {
                    items.push(entry(
                        format!("设为当前 {}", account.username),
                        ipc(Command::AccountSelect {
                            id: account.id.clone(),
                        }),
                        false,
                    ));
                }
                items.push(entry(
                    format!("删除 {}", account.username),
                    ipc(Command::AccountDelete {
                        id: account.id.clone(),
                    }),
                    true,
                ));
            }
        }
        Page::Networks => {
            let mut automatic = settings.clone();
            automatic.interface_id = None;
            automatic.interface_ssid = None;
            items.push(entry(
                "自动选择网卡".into(),
                settings_work(automatic),
                false,
            ));
            for adapter in &snapshot.interfaces {
                if adapter.up && !adapter.ipv4.is_empty() {
                    let mut settings = settings.clone();
                    settings.interface_id = Some(adapter.id.clone());
                    settings.interface_ssid = adapter.ssid.clone();
                    items.push(entry(
                        format!("使用 {}", adapter.name),
                        settings_work(settings),
                        true,
                    ));
                }
                if cfg!(windows)
                    && !simulation
                    && adapter.ipv6_operable()
                    && adapter.ipv6_config.trusted
                {
                    if let Ok(interface) = InterfaceTarget::from_interface(adapter) {
                        let (label, action) = if adapter.ipv6_enabled == Some(true) {
                            (
                                "禁用",
                                MaintenanceAction::DisableIpv6 {
                                    interface: interface.clone(),
                                },
                            )
                        } else {
                            (
                                "启用",
                                MaintenanceAction::EnableIpv6 {
                                    interface: interface.clone(),
                                },
                            )
                        };
                        let label = format!("{label} {} IPv6 · 远程连接可能中断", adapter.name);
                        items.push(service_action(&label, action));
                        let update = adapter.ipv6_update();
                        if update.dhcp {
                            let label = if update.dhcp_recommended {
                                format!("续租 {} DHCPv6", adapter.name)
                            } else {
                                format!(
                                    "强制续租 {} DHCPv6 · 会短暂中断全部 IPv6 连接",
                                    adapter.name
                                )
                            };
                            items.push(service_action(
                                &label,
                                MaintenanceAction::RenewDhcpv6 {
                                    interface: interface.clone(),
                                },
                            ));
                        }
                        if update.slaac {
                            let label = if update.slaac_recommended {
                                format!(
                                    "刷新 {} SLAAC（重置 IPv6 绑定）· 连接将短暂中断",
                                    adapter.name
                                )
                            } else {
                                format!(
                                    "强制刷新 {} SLAAC（重置 IPv6 绑定）· 会短暂中断全部 IPv6 连接",
                                    adapter.name
                                )
                            };
                            items.push(service_action(
                                &label,
                                MaintenanceAction::RefreshSlaac {
                                    interface: interface.clone(),
                                },
                            ));
                        }
                        if adapter.ipv6_enabled == Some(true) && !update.slaac {
                            items.push(service_action(
                                &format!("重置 {} IPv6 绑定 · 远程连接可能中断", adapter.name),
                                MaintenanceAction::ResetIpv6 { interface },
                            ));
                        }
                    }
                }
            }
            items.push(edit(
                "保存当前配置为认证环境",
                Field::Profile,
                String::new(),
            ));
            for profile in &settings.profiles {
                items.push(entry(
                    format!("应用环境 {}", profile.name),
                    ipc(Command::ProfileSelect {
                        id: profile.id.clone(),
                    }),
                    true,
                ));
                items.push(entry(
                    format!("删除环境 {}", profile.name),
                    ipc(Command::ProfileDelete {
                        id: profile.id.clone(),
                    }),
                    true,
                ));
            }
            items.push(edit("添加规则", Field::Rule(None), "|||||100|allow".into()));
            for rule in &settings.rules {
                let mut updated = settings.clone();
                updated.rules.retain(|item| item.id != rule.id);
                items.push(edit(
                    &format!("编辑规则 {}", rule.name),
                    Field::Rule(Some(rule.id.clone())),
                    format!(
                        "{}|{}|{}|{}|{}|{}|{}",
                        rule.name,
                        rule.interface_id.as_deref().unwrap_or_default(),
                        rule.ssid.as_deref().unwrap_or_default(),
                        rule.gateway
                            .map_or_else(String::new, |value| value.to_string()),
                        rule.account_id.as_deref().unwrap_or_default(),
                        rule.priority,
                        if rule.ignore { "ignore" } else { "allow" }
                    ),
                ));
                items.push(entry(
                    format!("删除规则 {}", rule.name),
                    settings_work(updated),
                    true,
                ));
            }
        }
        Page::Service if !simulation && !app.portable => {
            let service = &snapshot.service;
            if service.installed {
                items.push(if service.running {
                    service_action("停止系统后台", MaintenanceAction::ServiceStop)
                } else {
                    service_action("启动系统后台", MaintenanceAction::ServiceStart)
                });
                items.push(service_action("修复安装", MaintenanceAction::Repair));
                items.push(service_action(
                    "卸载并保留数据",
                    MaintenanceAction::ServiceRemove { purge: false },
                ));
            } else {
                items.push(service_action(
                    "安装系统后台",
                    MaintenanceAction::ServiceInstall,
                ));
            }
        }
        Page::Settings => {
            let english = app.english();
            let t = |zh, en| if english { en } else { zh };
            for (label, number, value) in [
                (
                    "认证状态间隔",
                    Number::Status,
                    settings.status_interval_secs,
                ),
                (
                    "健康探测间隔",
                    Number::Health,
                    settings.health_interval_secs,
                ),
                ("最长重试等待", Number::Retry, settings.retry_max_secs),
                ("单请求超时", Number::Timeout, settings.request_timeout_secs),
                (
                    "日志保留期限",
                    Number::LogRetention,
                    settings.log_retention_days.into(),
                ),
                (
                    "历史保留期限",
                    Number::HistoryRetention,
                    settings.history_retention_days.into(),
                ),
            ] {
                let value = value.to_string();
                items.push(edit(
                    &format!("{label} · {value}"),
                    Field::Number(number),
                    value,
                ));
            }
            items.extend([
                edit(
                    t("健康探测地址", "Health probe targets"),
                    Field::HealthTargets,
                    serde_json::to_string(&settings.configured_health_targets())
                        .unwrap_or_default(),
                ),
                edit(
                    t("公网 IPv6 测点", "Public IPv6 targets"),
                    Field::Ipv6Targets,
                    serde_json::to_string(&settings.ipv6_targets).unwrap_or_default(),
                ),
                edit(
                    t("教育网 IPv6 测点", "Education network IPv6 targets"),
                    Field::EducationProbes,
                    serde_json::to_string(&settings.education_probes).unwrap_or_default(),
                ),
            ]);
            for (label, enabled, change) in [
                (
                    t("异常通知", "Error notifications"),
                    settings.notify_errors,
                    (|settings: &mut Settings| settings.notify_errors = !settings.notify_errors)
                        as fn(&mut Settings),
                ),
                (
                    t("检查新版本", "Check for releases"),
                    settings.check_updates,
                    |settings: &mut Settings| settings.check_updates = !settings.check_updates,
                ),
            ] {
                let mut updated = settings.clone();
                change(&mut updated);
                let status = if enabled {
                    t("开启", "On")
                } else {
                    t("关闭", "Off")
                };
                items.push(entry(
                    format!("{label} · {status}"),
                    settings_work(updated),
                    false,
                ));
            }
            if !app.portable
                && update_policy::automatic_personal_update_available(
                    scope,
                    snapshot.service.installed,
                )
            {
                let mut updated = settings.clone();
                updated.auto_update = !updated.auto_update;
                let label = t("自动安装个人更新", "Install personal updates automatically");
                let status = if settings.auto_update {
                    t("开启", "On")
                } else {
                    t("关闭", "Off")
                };
                items.push(entry(
                    format!("{label} · {status}"),
                    settings_work(updated),
                    false,
                ));
            }
            let mut updated = settings.clone();
            updated.language = if settings.language == "en" {
                "zh-CN"
            } else {
                "en"
            }
            .into();
            items.push(entry(
                format!("界面语言 · {}", settings.language),
                settings_work(updated),
                false,
            ));
            let mut updated = settings.clone();
            updated.log_level = match settings.log_level.as_str() {
                "info" => "debug",
                "debug" => "error",
                "error" => "warning",
                _ => "info",
            }
            .into();
            items.push(entry(
                format!("日志级别 · {}", settings.log_level),
                settings_work(updated),
                false,
            ));
            for record in &settings.network_permissions {
                items.push(entry(
                    format!("取消网络记录 {}", record.adapter_name),
                    ipc(Command::ForgetNetworkPermission {
                        fingerprint: record.fingerprint.clone(),
                    }),
                    true,
                ));
            }
            items.push(command("读取诊断日志大小", Command::LogSize, false));
            let size = app
                .management
                .log_size
                .map_or_else(String::new, |bytes| format!(" ({bytes} B)"));
            items.push(entry(
                format!("清除诊断日志{size}"),
                ipc(Command::ClearLogs {
                    expected_scope: scope,
                }),
                true,
            ));
            items.push(entry(
                "打开日志 Web UI".into(),
                Work::LogWeb(bitnet_launcher::WebAction::Open),
                false,
            ));
            items.push(entry(
                "停止日志 Web UI".into(),
                Work::LogWeb(bitnet_launcher::WebAction::Stop),
                false,
            ));
            if !simulation {
                items.push(entry("检查可用更新".into(), Work::CheckUpdate, false));
                if !app.portable
                    && update_policy::desktop_update_path() == DesktopUpdatePath::SignedInstaller
                {
                    if let Some(update) = &app.management.update {
                        items.push(entry(
                            format!("安装 {}", update.version),
                            Work::Maintain(MaintenanceAction::InstallCheckedUpdate {
                                manifest_sha256: update.manifest_sha256.clone(),
                            }),
                            true,
                        ));
                    }
                    items.push(entry(
                        "恢复上一已验证版本".into(),
                        Work::Maintain(MaintenanceAction::RollbackUpdate),
                        true,
                    ));
                } else {
                    items.push(entry(
                        "查看发行包".into(),
                        Work::OpenReleaseDownloads,
                        false,
                    ));
                }
            }
            items.push(edit("导出设置", Field::Export, String::new()));
            items.push(edit("导入设置", Field::Import, String::new()));
        }
        Page::Service | Page::History => {}
    }
    items
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use bitnet_core::{
        Ipv6AddressInfo, Ipv6AddressState, Ipv6Config, Ipv6Lifetime, Ipv6MaintenanceRole,
        Ipv6Origin, NetworkInterface,
    };

    fn adapter(
        name: &str,
        config: Ipv6Config,
        addresses: Vec<Ipv6AddressInfo>,
    ) -> NetworkInterface {
        let mut row: NetworkInterface = serde_json::from_value(serde_json::json!({
            "id": "00112233-4455-6677-8899-aabbccddeeff",
            "index": 23,
            "name": name,
            "ipv4": [],
            "up": true,
            "wireless": false,
            "virtual_adapter": true,
            "ipv6_enabled": true
        }))
        .unwrap();
        row.ipv6_maintenance = Ipv6MaintenanceRole::Connected;
        row.ipv6_config = config;
        row.ipv6_details = addresses;
        row
    }

    fn address(state: Ipv6AddressState, origin: Ipv6Origin, host: &str) -> Ipv6AddressInfo {
        let mut info = Ipv6AddressInfo::unknown(host.parse().unwrap());
        info.state = state;
        info.prefix_origin = origin;
        info.suffix_origin = origin;
        info.preferred_lifetime = Ipv6Lifetime::Seconds(3600);
        info.valid_lifetime = Ipv6Lifetime::Seconds(7200);
        info
    }

    fn labels(adapter: NetworkInterface) -> Vec<String> {
        let mut app = App::new(Scope::System);
        app.page = Page::Networks;
        let mut snapshot = Snapshot::new(Scope::System);
        snapshot.interfaces.push(adapter);
        app.snapshot = Some(snapshot);
        entries(&app).into_iter().map(|entry| entry.label).collect()
    }

    #[test]
    fn ipv6_entries_follow_shared_policy_and_merge_binding_action() {
        let trusted = Ipv6Config {
            dhcp: Some(true),
            managed: Some(true),
            router_discovery: Some(true),
            trusted: true,
        };
        let dhcp = labels(adapter(
            "vEthernet (Lab)",
            trusted,
            vec![address(
                Ipv6AddressState::Deprecated,
                Ipv6Origin::Dhcp,
                "2001:da8::1",
            )],
        ));
        assert!(dhcp.iter().any(|l| l == "续租 vEthernet (Lab) DHCPv6"));
        assert!(dhcp
            .iter()
            .any(|l| l.starts_with("重置 vEthernet (Lab) IPv6 绑定")));
        assert!(dhcp
            .iter()
            .any(|l| l.starts_with("禁用 vEthernet (Lab) IPv6")));
        assert!(!dhcp.iter().any(|l| l.contains("SLAAC")));

        let mixed = labels(adapter(
            "vEthernet (Lab)",
            trusted,
            vec![
                address(Ipv6AddressState::Preferred, Ipv6Origin::Dhcp, "2001:da8::1"),
                address(
                    Ipv6AddressState::Deprecated,
                    Ipv6Origin::RouterAdvertisement,
                    "2001:da8::2",
                ),
            ],
        ));
        assert!(mixed
            .iter()
            .any(|l| l == "强制续租 vEthernet (Lab) DHCPv6 · 会短暂中断全部 IPv6 连接"));
        assert!(mixed
            .iter()
            .any(|l| l == "刷新 vEthernet (Lab) SLAAC（重置 IPv6 绑定）· 连接将短暂中断"));
        assert!(!mixed
            .iter()
            .any(|l| l.starts_with("重置 vEthernet (Lab) IPv6 绑定")));
        assert!(!mixed.iter().any(|l| l.contains("强制刷新")));

        let untrusted = labels(adapter(
            "vEthernet (Lab)",
            Ipv6Config {
                trusted: false,
                ..trusted
            },
            vec![address(
                Ipv6AddressState::Deprecated,
                Ipv6Origin::Dhcp,
                "2001:da8::1",
            )],
        ));
        assert!(!untrusted
            .iter()
            .any(|l| l.contains("IPv6") || l.contains("DHCPv6")));
    }
}
