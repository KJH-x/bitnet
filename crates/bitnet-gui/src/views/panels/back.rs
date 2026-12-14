use super::*;
use crate::settings_actions::ExportTo;

use crate::views::settings::level_name;
use iced::widget::column;
use Message::{EditNetwork as network, EditSetting as setting, Navigate as open};

fn line<'a>(name: impl Into<String>, value: impl Into<String>, ink: Ink) -> Panel<'a> {
    row![
        label(name, 12., design::muted),
        label(value, 12., ink)
            .width(Length::Fill)
            .align_x(alignment::Horizontal::Right)
    ]
    .spacing(6)
    .align_y(alignment::Vertical::Center)
    .into()
}

fn summary<'a>(
    heading: impl Into<String>,
    detail: impl Into<String>,
    action: Panel<'a>,
) -> Panel<'a> {
    row![
        column![
            label(heading, 13., design::text).width(Length::Fill),
            label(detail, 12., design::muted).width(Length::Fill)
        ]
        .spacing(1)
        .width(Length::Fill),
        action
    ]
    .spacing(5)
    .align_y(alignment::Vertical::Center)
    .into()
}

impl App {
    pub(super) fn reverse<'a>(&'a self, bit: u8, s: &'a Snapshot) -> Panel<'a> {
        let cfg = &s.settings;
        let iface = s.active_binding.as_ref().and_then(|b| {
            s.interfaces
                .iter()
                .find(|i| i.id == b.interface_id && i.index == b.interface_index)
        });
        let name = iface.map_or(self.t("尚未连接", "Disconnected"), |i| i.name.as_str());
        let en = self.english();
        let edit = |title, tab| quick(title, Some(setting(tab)));
        let net = |title, tab| quick(title, Some(network(tab)));
        let probes = cfg.configured_health_targets().len();
        let v6 = cfg.ipv6_targets.len();
        match bit {
            1 => self.client_back(s),
            2 => self.logs_back(s),
            4 => {
                let strategy = if cfg.interface_id.is_some() {
                    self.t("手动", "Manual")
                } else {
                    self.t("自动", "Auto")
                };
                let kind = iface.map_or(self.t("未绑定", "No binding"), |i| {
                    if i.virtual_adapter {
                        self.t("虚拟网卡", "Virtual")
                    } else {
                        self.t("物理网卡", "Physical")
                    }
                });
                let profile = cfg
                    .profiles
                    .iter()
                    .find(|p| Some(&p.id) == cfg.active_profile.as_ref());
                let count = cfg.rules.len();
                let body = column![
                    summary(
                        format!("{strategy} · {name}"),
                        {
                            let n = networks::alternate_count(s);
                            if en {
                                format!("{kind} · {n} more")
                            } else {
                                format!("{kind} · 备选 {n} 张")
                            }
                        },
                        net(self.t("选择网卡", "Select"), NetworkSection::Adapters).into()
                    ),
                    summary(
                        self.t("认证环境", "Profiles"),
                        profile.map_or_else(
                            || if cfg.profiles.is_empty() {
                                self.t("未保存环境", "None saved").into()
                            } else {
                                format!("{} {}", cfg.profiles.len(), self.t("个已保存", "saved"))
                            },
                            |p| p.name.clone()
                        ),
                        net(self.t("管理环境", "Manage"), NetworkSection::Profiles).into()
                    ),
                    summary(
                        self.t("网络规则", "Rules"),
                        if en {
                            format!("{count} · Priority order")
                        } else {
                            format!("{count} 条 · 按优先级匹配")
                        },
                        net(self.t("管理规则", "Edit rules"), NetworkSection::Rules).into()
                    )
                ]
                .spacing(7);
                section(
                    self.t("网络配置", "Network"),
                    body.into(),
                    row![
                        label(self.t("本机 IP", "Local IP"), 12., design::muted),
                        gap(),
                        ip_chip(
                            &s.active_binding
                                .as_ref()
                                .map_or_else(|| "—".into(), |b| b.source_ip.to_string()),
                            self.ips_revealed
                        )
                    ]
                    .align_y(alignment::Vertical::Center)
                    .into(),
                )
            }
            8 => {
                let (local, ink): (_, Ink) = match s.connection_ipv6.status {
                    LocalIpv6Status::Disabled => (self.t("已禁用", "Disabled"), design::muted),
                    LocalIpv6Status::Normal => (self.t("已启用", "Enabled"), design::success),
                    LocalIpv6Status::Pending => (self.t("待确认", "Pending"), design::muted),
                };
                let ready = self.diagnostics.is_some() && !self.diagnostics_running;
                let body = column![
                    summary(
                        self.t("认证 / 探测 / 超时", "Auth / probe / timeout"),
                        format!(
                            "{}s · {}s · {}s",
                            cfg.status_interval_secs,
                            cfg.health_interval_secs,
                            cfg.request_timeout_secs
                        ),
                        edit(self.t("修改参数", "Edit"), SettingsTab::Checks).into()
                    ),
                    line(
                        self.t("探针", "Probes"),
                        format!("{} {probes} · IPv6 {v6}", self.t("健康", "Health")),
                        design::text
                    ),
                    Self::rule(false),
                    row![
                        label(format!("IPv6 · {name}"), 12., design::muted).width(Length::Fill),
                        label(local, 12., ink)
                    ],
                    row![
                        net(self.t("IPv6 管理", "IPv6 tools"), NetworkSection::Ipv6),
                        gap(),
                        quick(
                            if self.diagnostics_running {
                                self.t("诊断中…", "Running…")
                            } else {
                                self.t("一键诊断", "Diagnose")
                            },
                            self.can_run_diagnostics()
                                .then_some(Message::RunDiagnostics)
                        )
                        .style(design::solid)
                    ]
                ]
                .spacing(8);
                section(
                    self.t("连接检测", "Connectivity"),
                    body.into(),
                    row![
                        quick(self.t("查看报告", "Report"), Some(open(Page::Diagnostics))),
                        quick(
                            self.t("复制报告", "Copy"),
                            ready.then_some(Message::CopyDiagnostics)
                        )
                    ]
                    .spacing(4)
                    .into(),
                )
            }
            16 => {
                let user = s
                    .accounts
                    .iter()
                    .find(|a| Some(&a.id) == cfg.selected_account.as_ref())
                    .map_or("—", |a| a.username.as_str());
                let forget = bitnet_runtime::engine::network_fingerprint(s)
                    .filter(|_| {
                        s.network_trusted
                            && !self.busy
                            && s.capabilities.iter().any(|c| c == "network_permissions")
                    })
                    .map(|fingerprint| {
                        Message::Run(Command::ForgetNetworkPermission { fingerprint })
                    });
                let body = column![
                    line(
                        format!("{} {}", s.accounts.len(), self.t("个账号", "accounts")),
                        format!("{} {user}", self.t("默认", "Default")),
                        design::text
                    ),
                    row![
                        quick(
                            self.t("添加账号", "Add"),
                            (!self.busy).then_some(Message::AccountAdd)
                        ),
                        quick(self.t("管理账号", "Accounts"), Some(open(Page::Accounts)))
                    ]
                    .spacing(6),
                    Self::rule(false),
                    line(self.t("当前网络", "Network"), name, design::text),
                    line(
                        self.t("网络信任", "Trust"),
                        if s.network_trusted {
                            self.t("已信任", "Trusted")
                        } else {
                            self.t("未信任", "Untrusted")
                        },
                        if s.network_trusted {
                            design::success
                        } else {
                            design::muted
                        }
                    )
                ]
                .spacing(7);
                let mut actions =
                    row![edit(self.t("信任记录", "Permissions"), SettingsTab::Trust)].spacing(6);
                if forget.is_some() {
                    actions = actions.push(
                        quick(self.t("移除信任", "Forget"), forget).style(design::danger_outline),
                    );
                }
                section(
                    self.t("账号与信任", "Accounts and trust"),
                    body.into(),
                    actions.into(),
                )
            }
            32 => {
                let mut body = column![].spacing(5);
                if let Some(stats) = &self.statistics {
                    body = body
                        .push(line(
                            self.t("总事件", "Events"),
                            stats.events.to_string(),
                            design::text,
                        ))
                        .push(line(
                            self.t("健康异常", "Health issues"),
                            stats.health_anomalies.to_string(),
                            design::text,
                        ))
                        .push(line(
                            self.t("认证失败", "Failed logins"),
                            stats.login_failures.to_string(),
                            design::text,
                        ))
                        .push(line(
                            self.t("平均恢复", "Mean recovery"),
                            stats
                                .average_recovery_ms
                                .map_or("—".into(), |ms| format!("{:.1} s", ms as f64 / 1000.)),
                            design::text,
                        ));
                } else {
                    body = body.push(label(
                        self.t("暂无统计数据", "No statistics yet"),
                        12.,
                        design::muted,
                    ));
                }
                let host = cfg
                    .gateway
                    .base_url
                    .split_once("://")
                    .map_or(cfg.gateway.base_url.as_str(), |(_, rest)| rest)
                    .split('/')
                    .next()
                    .unwrap_or("—");
                body = body
                    .push(Self::rule(false))
                    .push(
                        row![
                            label(self.t("认证点", "Gateway"), 12., design::muted),
                            gap(),
                            ip_chip(host, self.ips_revealed)
                        ]
                        .align_y(alignment::Vertical::Center),
                    )
                    .push(line(
                        self.t("探针", "Probes"),
                        format!("{} {probes} · IPv6 {v6}", self.t("健康", "Health")),
                        design::text,
                    ));
                section(
                    self.t("运行记录", "Activity"),
                    body.into(),
                    row![
                        quick(
                            self.t("完整统计", "Statistics"),
                            Some(open(Page::Statistics))
                        ),
                        quick(self.t("探测详情", "Probes"), Some(open(Page::Health)))
                    ]
                    .spacing(6)
                    .into(),
                )
            }
            _ => unreachable!("unknown panel"),
        }
    }

    fn client_back<'a>(&'a self, s: &'a Snapshot) -> Panel<'a> {
        let edit = |title, tab| quick(title, Some(setting(tab)));
        let enabled = !self.busy && !self.connecting && self.snapshot_current;
        let status = if s.scope == Scope::System {
            self.t("系统后台运行中", "System service online")
        } else if self
            .observed_service()
            .is_some_and(|service| service.running)
        {
            self.t("个人后台 · 系统服务运行中", "Personal · Service on")
        } else {
            self.t("个人后台运行中", "Personal engine online")
        };
        let pending = self.settings_actions.checking_update();
        let version = if let Some(new) = &self.settings_actions.update_release {
            format!("{} {new}", self.t("发现新版", "Available"))
        } else if self.settings_actions.up_to_date && s.app_version == bitnet_core::APP_VERSION {
            format!(
                "{} · {}",
                bitnet_core::APP_VERSION,
                self.t("已是最新", "Up to date")
            )
        } else {
            format!(
                "{} {} · {} {}",
                self.t("客户端", "App"),
                bitnet_core::APP_VERSION,
                self.t("后台", "Engine"),
                s.app_version
            )
        };
        let action = if self.settings_actions.update_release.is_some() {
            setting(SettingsTab::Updates)
        } else {
            Message::CheckUpdates
        };
        let flags = row![
            checkbox(s.settings.automatic)
                .label(self.t("自动认证", "Auto sign-in"))
                .text_size(12)
                .size(14)
                .on_toggle_maybe(enabled.then_some(Message::AutomaticChanged)),
            checkbox(s.settings.gui_autostart)
                .label(self.t("登录时启动", "Start at login"))
                .text_size(12)
                .size(14)
                .on_toggle_maybe(
                    enabled.then_some(|v| Message::FlagChanged(SettingFlag::GuiAutostart, v))
                )
        ]
        .spacing(8);
        let export = |target| {
            (!self.busy && self.snapshot_current && !self.settings_actions.export_pending)
                .then_some(Message::SettingsAction(SettingsAction::Export(target)))
        };
        let content = column![
            row![
                flags,
                gap(),
                edit(self.t("常规设置", "Preferences"), SettingsTab::General)
            ]
            .align_y(alignment::Vertical::Center),
            Self::rule(false),
            row![
                label(status, 12., design::success).width(Length::Fill),
                quick(self.t("后台服务", "Service"), Some(open(Page::Service)))
            ]
            .align_y(alignment::Vertical::Center),
            row![
                label(version, 12., design::muted).width(Length::Fill),
                quick(
                    if pending {
                        self.t("检查中…", "Checking…")
                    } else if self.settings_actions.update_release.is_some() {
                        self.t("查看更新", "Update")
                    } else {
                        self.t("检查更新", "Check")
                    },
                    (enabled && !preview_only() && !pending).then_some(action)
                )
            ]
            .spacing(4)
            .align_y(alignment::Vertical::Center)
        ]
        .spacing(7);
        container(column![
            container(
                row![
                    label(self.t("客户端", "Client"), 14., design::text),
                    gap(),
                    button(label(self.t("软件更新", "Updates"), 12., design::accent))
                        .style(design::bare_button)
                        .padding(0)
                        .on_press(setting(SettingsTab::Updates))
                ]
                .align_y(alignment::Vertical::Center)
            )
            .padding([6, 10])
            .width(Length::Fill)
            .style(design::chrome),
            Self::rule(false),
            container(content).padding(iced::Padding {
                top: 4.,
                left: 10.,
                right: 10.,
                bottom: 4.
            }),
            grow(),
            Self::rule(false),
            container(
                row![
                    quick(
                        self.t("复制 JSON", "Copy JSON"),
                        export(ExportTo::Clipboard)
                    ),
                    quick(self.t("导出…", "Export…"), export(ExportTo::File)),
                    quick(
                        self.t("导入设置…", "Import settings…"),
                        Some(setting(SettingsTab::Transfer))
                    )
                ]
                .spacing(5)
            )
            .width(Length::Fill)
            .center_y(FOOTER_HEIGHT)
            .padding(iced::Padding {
                left: 8.,
                right: 26.,
                ..Default::default()
            })
            .style(design::chrome)
        ])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(design::panel)
        .padding(1)
        .into()
    }

    fn logs_back<'a>(&'a self, s: &'a Snapshot) -> Panel<'a> {
        let cfg = &s.settings;
        let size = self.current_log_size();
        let clear = size
            .filter(|(_, bytes)| self.can_read_log_size() && *bytes > 0)
            .map(|(scope, bytes)| Message::Ask(Confirmation::ClearLogs { scope, bytes }));
        let body = column![
            line(
                self.t("日志级别", "Log level"),
                level_name(&cfg.log_level, self.english()),
                design::text
            ),
            line(
                self.t("日志占用", "Disk usage"),
                size.map_or_else(|| "—".into(), |(_, b)| format_log_size(b)),
                design::text
            ),
            Self::rule(false),
            summary(
                self.t("保留期限", "Retention"),
                if self.english() {
                    format!(
                        "Logs {}d · History {}d",
                        cfg.log_retention_days, cfg.history_retention_days
                    )
                } else {
                    format!(
                        "日志 {} 天 · 历史 {} 天",
                        cfg.log_retention_days, cfg.history_retention_days
                    )
                },
                quick(
                    self.t("调整", "Edit"),
                    Some(setting(SettingsTab::Diagnostics))
                )
                .into()
            )
        ]
        .spacing(5);
        section(
            self.t("日志", "Logs"),
            body.into(),
            row![
                quick(
                    self.t("查看日志", "View logs"),
                    Some(Message::Navigate(Page::Logs))
                ),
                quick(self.t("清除…", "Clear…"), clear).style(design::danger_outline)
            ]
            .spacing(5)
            .align_y(alignment::Vertical::Center)
            .into(),
        )
    }
}
