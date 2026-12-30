use super::*;
use crate::settings_actions::ExportTo;

use crate::views::settings::level_name;
use iced::widget::column;
use Message::{EditNetwork as network, EditSetting as setting, Navigate as open};

fn line<'a>(name: impl Into<String>, value: impl Into<String>, ink: Ink) -> Panel<'a> {
    row![
        label(name, 12., design::muted).width(Length::Fill),
        label(value, 12., ink).width(Length::Fill),
    ]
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

fn section<'a>(title: &'static str, body: Panel<'a>, footer: Panel<'a>) -> Panel<'a> {
    panel_frame(label(title, 14., design::text).into(), body, footer, true)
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
                        name,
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
                            self.address_visible()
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
                let body = column![
                    summary(
                        self.t("认证 / 探测 / 超时", "Auth / probe / timeout"),
                        format!(
                            "{}s · {}s · {}s",
                            cfg.status_interval_secs,
                            cfg.health_interval_secs,
                            cfg.request_timeout_secs
                        ),
                        edit(self.t("配置检测", "Configure checks"), SettingsTab::Checks).into()
                    ),
                    label(
                        if en {
                            format!("Configured {probes} Internet · {v6} IPv6 targets")
                        } else {
                            format!("已配置 {probes} 个互联网 · {v6} 个 IPv6 测点")
                        },
                        12.,
                        design::muted,
                    ),
                    Self::rule(false),
                    row![
                        row![label("IPv6 ·", 12., design::muted), label(local, 12., ink),]
                            .spacing(4)
                            .align_y(alignment::Vertical::Center)
                            .width(Length::Fill),
                        net(self.t("IPv6 管理", "IPv6 management"), NetworkSection::Ipv6),
                    ]
                    .align_y(alignment::Vertical::Center)
                    .spacing(8),
                    label(name, 12., design::muted),
                ]
                .spacing(8);
                section(
                    self.t("连接检测", "Connectivity"),
                    body.into(),
                    row![quick(
                        self.t("诊断", "Diagnose"),
                        Some(open(Page::Diagnostics))
                    )]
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
                let online = if s.session.auth == AuthState::Authenticated {
                    s.session.username.as_deref().unwrap_or("—")
                } else {
                    "—"
                };
                let count = if s.credential_store_available == Some(false) {
                    self.t("无法读取已保存账号", "Saved accounts unavailable")
                        .to_owned()
                } else if en {
                    format!("Saved accounts: {}", s.accounts.len())
                } else {
                    format!("已保存 {} 个账号", s.accounts.len())
                };
                let mut body = column![
                    line(self.t("已登录", "Online"), online, design::text),
                    line(self.t("已选", "Selected"), user, design::text),
                    label(count, 12., design::muted),
                ]
                .spacing(5);
                let mut footer: Panel = Space::new().into();
                if let Some(rule) = &cfg.traffic_switch {
                    if !rule.order.is_empty() {
                        body = body.push(line(
                            self.t("切换阈值", "Switch at"),
                            format!("{} GiB", rule.limit_gib),
                            design::text,
                        ));
                    }
                    footer = quick(
                        self.t("自动切换", "Auto-switch"),
                        (!self.busy && self.snapshot_current).then_some(Message::TrafficOpen(true)),
                    )
                    .into();
                }
                section(self.t("账号设置", "Account settings"), body.into(), footer)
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
                            if stats.health_anomalies > 0 {
                                design::warning
                            } else {
                                design::text
                            },
                        ))
                        .push(line(
                            self.t("登录失败", "Failed logins"),
                            stats.login_failures.to_string(),
                            if stats.login_failures > 0 {
                                design::warning
                            } else {
                                design::text
                            },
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
                        if self.dashboard.stats_read.failed {
                            self.t("读取统计失败", "Statistics unavailable")
                        } else {
                            self.t("正在读取统计", "Loading statistics")
                        },
                        12.,
                        design::muted,
                    ));
                }
                section(
                    self.t("运行记录", "Activity"),
                    body.into(),
                    row![
                        quick(
                            self.t("统计详情", "Stats details"),
                            Some(open(Page::Statistics))
                        ),
                        quick(self.t("用量", "Usage"), Some(Message::Usage))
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
        let action = setting(SettingsTab::Updates);
        let mut flags = row![checkbox(s.settings.automatic)
            .label(self.t("自动认证", "Auto sign-in"))
            .text_size(12)
            .size(14)
            .on_toggle_maybe(enabled.then_some(Message::AutomaticChanged))]
        .spacing(8);
        if !self.portable {
            flags = flags.push(
                checkbox(s.settings.gui_autostart)
                    .label(self.t("登录时启动", "Start at sign-in"))
                    .text_size(12)
                    .size(14)
                    .on_toggle_maybe(
                        enabled.then_some(|v| Message::FlagChanged(SettingFlag::GuiAutostart, v)),
                    ),
            );
        }
        let mut engine = row![label(status, 12., design::success).width(Length::Fill)]
            .align_y(alignment::Vertical::Center);
        if !self.portable {
            engine = engine.push(quick(
                self.t("后台服务", "Service"),
                Some(open(Page::Service)),
            ));
        }
        let export = |target| {
            (!self.busy && self.snapshot_current && !self.settings_actions.export_pending)
                .then_some(Message::SettingsAction(SettingsAction::Export(target)))
        };
        let row_padding = iced::Padding {
            left: 10.,
            right: 10.,
            top: 6.,
            bottom: 6.,
        };
        let content_body = container(
            column![
                container(
                    row![
                        flags,
                        gap(),
                        edit(self.t("常规设置", "Preferences"), SettingsTab::General)
                    ]
                    .align_y(alignment::Vertical::Center)
                )
                .width(Length::Fill)
                .padding(row_padding),
                container(engine).width(Length::Fill).padding(row_padding),
                button(
                    container(
                        row![
                            label(version, 12., design::muted),
                            gap(),
                            quick(
                                if pending {
                                    self.t("检查中…", "Checking…")
                                } else {
                                    self.t("检查更新", "Check")
                                },
                                Some(action)
                            )
                        ]
                        .align_y(alignment::Vertical::Center)
                    )
                    .width(Length::Fill)
                    .padding(iced::Padding {
                        left: 10.,
                        right: 10.,
                        ..Default::default()
                    })
                )
                .on_press(Message::CopyVersions)
                .width(Length::Fill)
                .padding([6, 0])
                .style(|theme, status| {
                    let mut style = design::bare_button(theme, status);
                    style.border.radius = 0.0.into();
                    if !matches!(
                        status,
                        iced::widget::button::Status::Hovered
                            | iced::widget::button::Status::Pressed
                    ) {
                        style.background = None;
                    }
                    style
                })
            ]
            .spacing(7),
        )
        .width(Length::Fill)
        .padding(iced::Padding {
            top: 7.,
            bottom: 4.,
            ..Default::default()
        });
        container(column![
            panel_header(
                label(
                    if self.portable {
                        self.t("便捷模式", "Portable")
                    } else {
                        self.t("客户端", "Client")
                    },
                    14.,
                    design::text
                )
                .into(),
                true
            ),
            Self::rule(false),
            content_body,
            grow(),
            Self::rule(false),
            container(
                row![
                    quick(
                        self.t("复制 JSON", "Copy JSON"),
                        export(ExportTo::Clipboard)
                    ),
                    quick(self.t("导出", "Export"), export(ExportTo::File)),
                    quick(
                        self.t("导入", "Import"),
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
            .style(design::panel_footer)
        ])
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |theme| {
            let mut style = design::panel_tone(theme, -4.);
            style.border.color = iced::Color::from_rgb(0.93, 0.75, 0.38);
            style.border.width = 1.5;
            style
        })
        .padding(1)
        .into()
    }

    fn logs_back<'a>(&'a self, s: &'a Snapshot) -> Panel<'a> {
        let cfg = &s.settings;
        let size = self.current_log_size();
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
        ]
        .spacing(5);
        section(
            self.t("日志", "Logs"),
            body.into(),
            row![
                quick(
                    self.t("日志设置", "Log settings"),
                    Some(setting(SettingsTab::Diagnostics))
                ),
                quick(
                    self.t("软件日志", "Software log"),
                    Some(Message::Navigate(Page::Logs))
                ),
            ]
            .spacing(5)
            .align_y(alignment::Vertical::Center)
            .into(),
        )
    }
}
