use super::{action_style, card, page_window, zebra};
use super::{Page, WIDE};
use crate::design;
use crate::settings_actions::Action;
use crate::{
    format_log_size, App, Appearance, Confirmation, HealthCondition, HealthTarget, Language,
    Message, NumericSetting, SettingFlag, SettingsTab,
};
use bitnet_core::{Command, APP_VERSION};

use bitnet_runtime::update_policy::{self, DesktopUpdatePath};
use iced::{
    advanced::text as paragraph,
    alignment,
    widget::{button, checkbox, column, container, pick_list, row, text, text_editor, Space},
    Background, Element, Font, Length, Pixels, Size, Theme,
};
use std::sync::OnceLock;

impl SettingsTab {
    pub(super) fn label(self, app: &App) -> &'static str {
        match self {
            Self::General => app.t("常规设置", "Preferences"),
            Self::Checks => app.t("配置检测", "Configure checks"),
            Self::Trust => app.t("网络信任", "Trusted networks"),
            Self::Diagnostics => app.t("日志设置", "Log settings"),
            Self::Updates => app.t("检查更新", "Check for updates"),
            Self::Transfer => app.t("导入设置", "Import settings"),
        }
    }
}

impl App {
    pub(super) fn settings_workspace(&self, size: Size) -> Element<'_, Message> {
        match self.settings_tab {
            SettingsTab::General => self.general_settings(),
            SettingsTab::Checks => self.check_settings(size.width),
            SettingsTab::Trust => self.trust_settings(size),
            SettingsTab::Diagnostics => self.diagnostics_settings(size.width),
            SettingsTab::Updates => self.update_settings(),
            SettingsTab::Transfer => self.transfer_settings(),
        }
    }

    fn trust_settings(&self, size: Size) -> Element<'_, Message> {
        let d = design::get();
        let mut items = Vec::new();
        if let Some(snapshot) = &self.snapshot {
            let settings = &snapshot.settings;
            items.extend(settings.network_permissions.iter().map(|item| {
                let label = match &item.ssid {
                    Some(ssid) => format!("{} ({ssid})", item.adapter_name),
                    None => item.adapter_name.clone(),
                };
                (label, &item.fingerprint, item.allowed)
            }));
            items.extend(
                settings
                    .trusted_networks
                    .iter()
                    .filter(|key| {
                        !settings
                            .network_permissions
                            .iter()
                            .any(|detail| detail.fingerprint.as_str() == key.as_str())
                    })
                    .map(|key| {
                        (
                            self.t("旧版信任记录", "Legacy trusted network").to_owned(),
                            key,
                            true,
                        )
                    }),
            );
        }
        let capacity = super::page_capacity(size.height, 170.0, 38.0, 10);
        let range = super::page_window(items.len(), self.trust_offset, capacity);
        let mut rows = column![text(self.t(
            "可移除已保存的允许或拒绝记录。再次进入该网络时，BitNet 会重新询问。",
            "Remove a saved decision to let BitNet ask again the next time you use that network."
        ))
        .size(d.typography.meta)
        .style(design::text_style(design::muted)),]
        .spacing(d.space.sm);
        if items.is_empty() {
            rows = rows.push(text(self.t("尚无记录", "No saved decisions")));
        }
        let editable = self.snapshot_current
            && !self.busy
            && self.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot
                    .capabilities
                    .iter()
                    .any(|item| item == "network_permissions")
            });
        for (label, fingerprint, allowed) in &items[range.clone()] {
            rows = rows.push(
                row![
                    container(text(label.clone()).wrapping(text::Wrapping::None))
                        .clip(true)
                        .width(Length::Fill),
                    text(if *allowed {
                        self.t("已信任", "Trusted")
                    } else {
                        self.t("不再询问", "Declined")
                    })
                    .size(d.typography.meta),
                    button(text(self.t("移除记录", "Forget")).size(d.typography.meta))
                        .on_press_maybe(editable.then(|| Message::Run(
                            Command::ForgetNetworkPermission {
                                fingerprint: (*fingerprint).clone(),
                            }
                        )))
                        .style(design::bare_button),
                ]
                .align_y(alignment::Vertical::Center)
                .spacing(d.space.md),
            );
        }
        if items.len() > capacity {
            rows = rows.push(self.page_controls(items.len(), range, capacity, Message::TrustPage));
        }
        card(rows).into()
    }

    fn general_settings(&self) -> Element<'_, Message> {
        let english = self.english();
        let d = design::get();
        let can_edit = self.snapshot_current && !self.busy && !self.connecting;
        let autorun = self.t("登录时启动", "Start at sign-in");
        let hidden_unavailable = !self.draft.settings.gui_autostart;
        let resume = self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.settings.automatic && (snapshot.settings.paused || snapshot.verification_hold)
        });
        let interface = column![
            setting_row(
                self.t("界面语言", "Language").to_string(),
                setting_control(
                    pick_list(
                        Some(self.language),
                        [Language::Chinese, Language::English],
                        ToString::to_string,
                    )
                    .on_select(Message::LanguageChanged)
                    .style(design::picker)
                    .width(Length::Fill)
                    .into(),
                ),
            ),
            setting_row(
                self.t("主题", "Theme").to_string(),
                setting_control(
                    pick_list(
                        Some(self.appearance),
                        [Appearance::System, Appearance::Light, Appearance::Dark],
                        move |value: &Appearance| value.label(english).to_string(),
                    )
                    .on_select(Message::AppearanceChanged)
                    .style(design::picker)
                    .width(Length::Fill)
                    .into(),
                ),
            ),
        ]
        .spacing(d.space.xs);

        let mut behaviour = column![checkbox(self.draft.settings.automatic)
            .label(self.t("自动认证", "Automatic authentication"))
            .on_toggle_maybe(
                (!self.busy && self.snapshot_current).then_some(Message::AutomaticChanged),
            )]
        .spacing(d.space.xs);
        if resume {
            behaviour = behaviour.push(
                button(text(
                    self.t("恢复自动认证", "Resume automatic authentication"),
                ))
                .on_press_maybe(
                    (self.snapshot_current && !self.busy).then_some(Message::Run(Command::Resume)),
                )
                .style(design::bare_button),
            );
        }

        let notifications = checkbox(self.draft.settings.notify_errors)
            .label(self.t("需要处理时才通知", "Notify when an error needs attention"))
            .on_toggle(|value| Message::FlagChanged(SettingFlag::NotifyErrors, value));
        let left = column![
            self.group(self.t("界面", "Appearance"), interface.into()),
            self.group(self.t("校园网登录", "Campus sign-in"), behaviour.into()),
            self.group(self.t("通知", "Notifications"), notifications.into())
        ]
        .spacing(6)
        .width(Length::Fill);
        if self.portable {
            return left.into();
        }

        let service = self.observed_service();
        let installed = service.is_some_and(|status| status.installed && status.detail.is_none());
        let enabled = service.is_some_and(|status| status.enabled);
        let service_running = installed && service.is_some_and(|status| status.running);
        let mut startup =
            column![
                checkbox(self.draft.settings.gui_autostart)
                    .label(autorun)
                    .on_toggle_maybe(can_edit.then_some(|value| {
                        Message::FlagChanged(SettingFlag::GuiAutostart, value)
                    })),
                checkbox(self.draft.settings.start_hidden)
                    .label(self.t(
                        "启动时隐藏窗口（仅启动托盘）",
                        "Hide the window on startup (tray only)"
                    ))
                    .on_toggle_maybe((can_edit && !hidden_unavailable).then_some(|value| {
                        Message::FlagChanged(SettingFlag::StartHidden, value)
                    })),
            ]
            .spacing(d.space.xs);
        if !self.draft.settings.gui_autostart {
            let hint = if !self.snapshot_current {
                self.t("正在获取后台状态…", "Checking the background engine…")
            } else if !self.draft.settings.automatic {
                self.t(
                    "如需自动登录，请先开启自动认证。",
                    "Enable automatic sign-in first.",
                )
            } else if resume {
                self.t(
                    "自动认证已暂停，请先恢复。",
                    "Resume automatic sign-in first.",
                )
            } else if self
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.credential_store_available == Some(false))
            {
                self.t(
                    "无法读取已保存账号，请检查后台服务。",
                    "Saved accounts unavailable. Check the background service.",
                )
            } else if self.snapshot.as_ref().is_some_and(|snapshot| {
                !snapshot
                    .accounts
                    .iter()
                    .any(|a| a.has_password && !snapshot.settings.blocked_accounts.contains(&a.id))
            }) {
                self.t(
                    "请先验证并保存用于自动登录的校园账号。",
                    "Verify and save a campus account for automatic sign-in.",
                )
            } else if service_running && !enabled {
                self.t(
                    "系统后台正在运行，重新开机后需手动启动。",
                    "The service is running. Start it manually after a restart.",
                )
            } else if service_running
                && self
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.scope != bitnet_core::Scope::System)
            {
                self.t(
                    "系统服务正在运行，请连接系统后台查看其自动认证设置。",
                    "Connect to the running system service to see its sign-in settings.",
                )
            } else if service_running && !self.snapshot.as_ref().is_some_and(|s| s.network_trusted)
            {
                self.t(
                    "请先信任当前网络，系统服务才会自动登录。",
                    "Trust this network to allow automatic sign-in by the system service.",
                )
            } else if service_running {
                self.t(
                    "无需勾选，系统服务会自动为您登录",
                    "The system service handles automatic sign-in.",
                )
            } else if self.draft.settings.user_autostart {
                self.t(
                    "个人后台会在登录系统时启动。",
                    "The personal engine starts at sign-in.",
                )
            } else {
                self.t(
                    "若不勾选则无法自动登录",
                    "Enable this to sign in automatically.",
                )
            };
            startup = startup.push(setting_hint(hint));
        }

        let mut background = column![checkbox(enabled)
            .label(self.t("开机时启动", "Start at boot"))
            .on_toggle_maybe(
                (installed && !self.busy && !self.connecting && !super::preview_only())
                    .then_some(Message::SetServiceAutostart)
            ),]
        .spacing(d.space.xs);
        if !installed {
            background = background.push(setting_hint(self.t(
                "请先安装系统后台服务。",
                "Install the system service first.",
            )));
        }
        let right = column![
            self.group(self.t("桌面客户端", "Desktop startup"), startup.into()),
            self.group(self.t("系统后台", "System service"), background.into())
        ]
        .spacing(6)
        .width(Length::Fill);
        if self.compact_dashboard() {
            column![left, right].spacing(6).into()
        } else {
            row![left, right].spacing(6).into()
        }
    }

    fn check_settings(&self, width: f32) -> Element<'_, Message> {
        let d = design::get();
        let targets = self.draft.settings.configured_health_targets();
        let target_label = if self.english() {
            format!("Health check URLs ({})", targets.len())
        } else {
            format!("健康探测地址（{} 个）", targets.len())
        };
        let endpoint = self.snapshot.as_ref().map_or("—", |snapshot| {
            snapshot.settings.gateway.base_url.as_str()
        });

        let target_row =
            |label: String, action: Element<'static, Message>| -> Element<'static, Message> {
                if width < 480. {
                    row![
                        text(label).size(12).width(Length::Fill),
                        container(action).width(60)
                    ]
                    .align_y(alignment::Vertical::Center)
                    .into()
                } else {
                    setting_row(label, action)
                }
            };
        let mut body = column![target_row(
            target_label,
            check_setting_button(self.t("修改", "Edit"), Some(Message::OpenHealthEditor),),
        ),]
        .spacing(d.card.gap);

        body = body.push(self.health_preview(targets, width));

        let ipv6_target_count = self.draft.settings.ipv6_targets.len();
        body = body.push(target_row(
            if self.english() {
                format!("Public IPv6 check URLs ({ipv6_target_count})")
            } else {
                format!("公网 IPv6 检测地址（{ipv6_target_count} 个）")
            },
            check_setting_button(
                self.t("修改", "Edit"),
                Some(Message::SettingsAction(Action::OpenIpv6Editor)),
            ),
        ));
        body = body.push(setting_row(
            self.t("认证服务器", "Authentication endpoint").to_string(),
            setting_control(
                super::input("", endpoint)
                    .align_x(alignment::Horizontal::Center)
                    .padding(5)
                    .width(Length::Fill)
                    .into(),
            ),
        ));
        let compact_fields = width < 620.;
        let field = |which: NumericSetting, value, name: &'static str| {
            let label = if compact_fields {
                name.split(['（', '(']).next().unwrap_or(name).trim()
            } else {
                name
            };
            if compact_fields {
                row![
                    text(label).size(12).width(Length::Fill),
                    super::input("", value)
                        .id(which.widget_id())
                        .on_input(move |v| Message::NumberChanged(which, v))
                        .on_submit(Message::SubmitNumber)
                        .align_x(alignment::Horizontal::Center)
                        .padding(5)
                        .width(78),
                    text(self.t("秒", "s"))
                        .size(12)
                        .style(design::text_style(design::muted))
                ]
                .align_y(alignment::Vertical::Center)
                .spacing(5)
                .width(Length::Fill)
            } else {
                row![
                    container(text(label).size(12)).width(Length::Fill),
                    container(
                        row![
                            super::input("", value)
                                .id(which.widget_id())
                                .on_input(move |v| Message::NumberChanged(which, v))
                                .on_submit(Message::SubmitNumber)
                                .align_x(alignment::Horizontal::Center)
                                .padding(5)
                                .width(78),
                            text(self.t("秒", "s"))
                                .size(12)
                                .style(design::text_style(design::muted))
                        ]
                        .align_y(alignment::Vertical::Center)
                        .spacing(5)
                    )
                    .width(Length::Fill)
                    .align_x(alignment::Horizontal::Left)
                ]
                .align_y(alignment::Vertical::Center)
                .width(Length::Fill)
            }
        };
        body = body.push(Self::rule(false));
        for [a, b] in [
            [
                field(
                    NumericSetting::StatusInterval,
                    &self.draft.status_interval,
                    self.t("认证状态间隔（5–3600）", "Auth interval (5–3600)"),
                ),
                field(
                    NumericSetting::HealthInterval,
                    &self.draft.health_interval,
                    self.t("健康探测间隔（30–86400）", "Health interval (30–86400)"),
                ),
            ],
            [
                field(
                    NumericSetting::RetryMaximum,
                    &self.draft.retry_maximum,
                    self.t("最长重试等待（5–3600）", "Retry delay (5–3600)"),
                ),
                field(
                    NumericSetting::RequestTimeout,
                    &self.draft.request_timeout,
                    self.t("单请求超时（1–60）", "Request timeout (1–60)"),
                ),
            ],
        ] {
            body = if width < 620. {
                body.push(a).push(b)
            } else {
                body.push(row![a, b])
            };
        }
        card(body).padding(10).into()
    }

    fn health_preview(
        &self,
        targets: Vec<bitnet_core::HealthTarget>,
        width: f32,
    ) -> Element<'_, Message> {
        let d = design::get();
        let english = self.english();
        let (method_width, ascii_width) = health_preview_metrics(english);
        let available = width - 20.0 - 2.0 * d.space.md - 4.0 * d.space.sm;
        let value_width = (available - method_width - 52.0 * ascii_width)
            .clamp(10.0 * ascii_width, 25.0 * ascii_width);
        let total = targets.len();
        let shown = page_window(total, self.health_preview_offset, HEALTH_PREVIEW_CAPACITY);
        let mut preview = column![].spacing(d.space.xs);
        if total == 0 {
            preview = preview.push(preview_cell(
                self.t("未设置探测地址", "No probe URLs configured")
                    .to_owned(),
                Length::Fill,
                alignment::Horizontal::Left,
                design::family(),
                false,
            ));
        }
        for target in targets.into_iter().skip(shown.start).take(shown.len()) {
            let target = HealthTarget::from(target);
            let value = if target.condition == HealthCondition::AnySuccess {
                "—".to_owned()
            } else {
                target.value.replace(['\r', '\n'], " ")
            };
            let url_font = super::content_font(&target.url);
            let value_font = super::content_font(&value);
            if width < 480. {
                preview = preview.push(
                    column![
                        preview_cell(
                            target.url,
                            Length::Fill,
                            alignment::Horizontal::Left,
                            url_font,
                            true
                        ),
                        row![
                            preview_cell(
                                target.condition.label(english).to_owned(),
                                Length::Fixed(method_width),
                                alignment::Horizontal::Left,
                                design::family(),
                                false
                            ),
                            preview_cell(
                                value,
                                Length::Fill,
                                alignment::Horizontal::Right,
                                value_font,
                                true
                            )
                        ]
                        .spacing(4)
                    ]
                    .spacing(2),
                );
                continue;
            }
            preview = preview.push(
                row![
                    preview_cell(
                        target.url,
                        Length::Fill,
                        alignment::Horizontal::Left,
                        url_font,
                        true
                    ),
                    preview_cell(
                        target.condition.label(english).to_owned(),
                        Length::Fixed(method_width),
                        alignment::Horizontal::Right,
                        design::family(),
                        false,
                    ),
                    preview_cell(
                        value,
                        Length::Fixed(value_width),
                        alignment::Horizontal::Center,
                        value_font,
                        true,
                    ),
                ]
                .spacing(d.space.md)
                .align_y(alignment::Vertical::Center),
            );
        }
        if total > HEALTH_PREVIEW_CAPACITY {
            preview = preview.push(
                container(self.page_controls(
                    total,
                    shown,
                    HEALTH_PREVIEW_CAPACITY,
                    Message::HealthPreviewPage,
                ))
                .width(Length::Fill)
                .align_x(alignment::Horizontal::Right),
            );
        }

        container(
            container(preview)
                .width(Length::Fill)
                .padding([d.space.xs, d.space.sm])
                .clip(true)
                .style(|theme: &Theme| container::Style {
                    background: Some(Background::Color(design::app_style(theme).background_color)),
                    ..container::Style::default()
                }),
        )
        .width(Length::Fill)
        .padding([0.0, d.space.md])
        .into()
    }

    fn diagnostics_settings(&self, width: f32) -> Element<'_, Message> {
        let d = design::get();
        let english = self.english();
        let log_size = self.current_log_size();
        let clear = log_size
            .filter(|(_, bytes)| self.can_read_log_size() && *bytes > 0)
            .map(|(scope, bytes)| Message::Ask(Confirmation::ClearLogs { scope, bytes }));
        let clear_label = log_size.map_or_else(
            || self.t("清除诊断日志", "Clear diagnostic logs").to_owned(),
            |(_, bytes)| {
                format!(
                    "{} ({})",
                    self.t("清除诊断日志", "Clear diagnostic logs"),
                    format_log_size(bytes)
                )
            },
        );
        let clear_button = button(text(clear_label).size(d.typography.meta))
            .padding([5, 6])
            .on_press_maybe(clear)
            .style(design::danger_outline);
        let export = button(text(self.t("导出全部事件", "Export all events")).size(12))
            .padding([5, 6])
            .on_press_maybe(
                (self.snapshot_current && !self.busy && !self.settings_actions.export_pending)
                    .then_some(Message::SettingsAction(Action::ExportHistory)),
            )
            .style(design::bare_button);
        let folder = button(text(self.t("打开日志目录", "Open log folder")).size(12))
            .padding([5, 6])
            .on_press(Message::SettingsAction(Action::OpenLogFolder))
            .style(design::bare_button);
        let logs = button(text(self.t("软件日志", "Software log")).size(12))
            .padding([5, 6])
            .on_press(Message::Navigate(Page::Logs))
            .style(design::bare_button);
        let actions: Element<'_, Message> = if width < 510. {
            column![
                row![clear_button, Space::new().width(Length::Fill), logs].spacing(6),
                container(row![export, folder].spacing(6)).align_right(Length::Fill),
            ]
            .spacing(6)
            .into()
        } else {
            row![
                clear_button,
                Space::new().width(Length::Fill),
                export,
                folder,
                logs
            ]
            .align_y(alignment::Vertical::Center)
            .spacing(6)
            .into()
        };
        column![
            card(
                column![
                    text(self.t("记录与保留期限", "Logging and retention"))
                        .size(15)
                        .font(design::family_medium()),
                    row![
                        container(
                            text(self.t("日志级别", "Log level").to_string())
                                .size(d.typography.body)
                        )
                        .width(Length::Fill),
                        container(
                            pick_list(
                                Some(self.draft.settings.log_level.as_str()),
                                ["error", "warning", "info", "debug"],
                                move |level| level_name(level, english).to_owned(),
                            )
                            .on_select(|level| Message::LogLevelChanged(level.to_owned()))
                            .style(design::picker)
                            .width(Length::Fixed(78.))
                        )
                        .width(Length::Fill)
                        .align_x(alignment::Horizontal::Left),
                    ]
                    .align_y(alignment::Vertical::Center)
                    .width(Length::Fill),
                    row![
                        container(
                            text(
                                self.t("日志保留（1–30）", "Log retention (1–30)")
                                    .to_string()
                            )
                            .size(d.typography.body)
                        )
                        .width(Length::Fill),
                        container(
                            row![
                                super::input("", &self.draft.log_retention)
                                    .id(NumericSetting::LogRetention.widget_id())
                                    .on_input(move |v| Message::NumberChanged(
                                        NumericSetting::LogRetention,
                                        v
                                    ))
                                    .on_submit(Message::SubmitNumber)
                                    .align_x(alignment::Horizontal::Center)
                                    .padding(5)
                                    .width(78),
                                text(if english { "days" } else { "天" })
                                    .size(13)
                                    .style(design::text_style(design::muted)),
                            ]
                            .spacing(6)
                            .align_y(alignment::Vertical::Center)
                        )
                        .width(Length::Fill)
                        .align_x(alignment::Horizontal::Left),
                    ]
                    .align_y(alignment::Vertical::Center)
                    .width(Length::Fill),
                    row![
                        container(
                            text(
                                self.t("历史保留（1–365）", "History retention (1–365)")
                                    .to_string()
                            )
                            .size(d.typography.body)
                        )
                        .width(Length::Fill),
                        container(
                            row![
                                super::input("", &self.draft.history_retention)
                                    .id(NumericSetting::HistoryRetention.widget_id())
                                    .on_input(move |v| Message::NumberChanged(
                                        NumericSetting::HistoryRetention,
                                        v
                                    ))
                                    .on_submit(Message::SubmitNumber)
                                    .align_x(alignment::Horizontal::Center)
                                    .padding(5)
                                    .width(78),
                                text(if english { "days" } else { "天" })
                                    .size(13)
                                    .style(design::text_style(design::muted)),
                            ]
                            .spacing(6)
                            .align_y(alignment::Vertical::Center)
                        )
                        .width(Length::Fill)
                        .align_x(alignment::Horizontal::Left),
                    ]
                    .align_y(alignment::Vertical::Center)
                    .width(Length::Fill),
                ]
                .spacing(7)
            )
            .padding(10),
            actions,
        ]
        .spacing(10)
        .into()
    }
    fn update_settings(&self) -> Element<'_, Message> {
        let engine = self.snapshot.as_ref();
        let available = self.settings_actions.update_release.as_deref();
        let update_path = update_policy::desktop_update_path();
        let can_auto_install = !self.portable
            && update_policy::automatic_personal_update_available(
                self.update_scope(),
                self.observed_service()
                    .is_none_or(|service| service.installed),
            );
        let mut stripe = zebra();
        macro_rules! stripe {
            ($k:expr,$v:expr $(,)?) => {
                stripe($k, ($v).to_string(), false)
            };
        }
        let mut details = column![stripe!(self.t("桌面客户端", "Desktop client"), APP_VERSION)];
        {
            details = details
                .push(stripe!(
                    self.t("当前后台引擎", "Connected engine"),
                    engine.map_or("—", |s| s.app_version.as_str()),
                ))
                .push(stripe!(
                    self.t("接口版本", "API version"),
                    engine.map_or_else(|| "—".into(), |s| s.api_version.to_string()),
                ))
                .push(Space::new().height(8))
                .push(
                    checkbox(self.draft.settings.check_updates)
                        .label(self.t("允许检查新版本", "Allow update checks"))
                        .on_toggle(|value| Message::FlagChanged(SettingFlag::CheckUpdates, value)),
                );
            if can_auto_install {
                details = details.push(
                    checkbox(self.draft.settings.auto_update)
                        .label(self.t(
                            "自动安装无需提权的个人版更新",
                            "Install personal updates without elevation",
                        ))
                        .on_toggle(|value| Message::FlagChanged(SettingFlag::AutoUpdate, value)),
                );
            }
        }
        let guidance = match update_path {
            _ if self.portable => Some(self.t(
                "便捷模式下，下载新版 Portable EXE 后退出托盘并替换原文件。",
                "To update, download the new Portable EXE, exit BitNet from the tray and replace the old file.",
            )),
            DesktopUpdatePath::SignedInstaller if can_auto_install => None,
            DesktopUpdatePath::SignedInstaller => Some(self.t(
                "安装已验证更新时需要系统授权。",
                "Installing a verified update requires system authorization.",
            )),
            DesktopUpdatePath::Rpm => Some(self.t(
                "使用软件包管理器更新已安装的 RPM。",
                "Update the installed RPM with your package manager.",
            )),
            DesktopUpdatePath::AppImage => Some(self.t(
                "下载新版 AppImage 后替换当前文件。",
                "Download the new AppImage and replace the current file.",
            )),
            DesktopUpdatePath::Nix => Some(self.t(
                "通过当前的 Nix 配置或 flake 更新。",
                "Update through your current Nix configuration or flake.",
            )),
            DesktopUpdatePath::ReleaseDownloads => None,
        };
        if let Some(guidance) = guidance {
            details = details.push(text(guidance).size(12));
        }
        if let Some(version) = available {
            details = details.push(stripe!(self.t("可用版本", "Available version"), version));
        }
        details.into()
    }

    pub(super) fn settings_footer(&self) -> Option<Element<'_, Message>> {
        let ready = self.snapshot_current && !self.busy;
        match self.settings_tab {
            SettingsTab::Checks => {
                return Some(
                    row![
                        text(self.t("修改即时生效", "Applies immediately"))
                            .size(12)
                            .style(design::text_style(design::muted)),
                        Space::new().width(Length::Fill),
                        button(self.t("恢复默认时间参数", "Reset timings"))
                            .style(action_style)
                            .on_press_maybe(ready.then_some(Message::RestoreCheckDefaults))
                    ]
                    .align_y(alignment::Vertical::Center)
                    .into(),
                )
            }
            SettingsTab::Transfer => {
                return Some(
                    button(self.t("覆盖并导入设置", "Replace settings"))
                        .on_press_maybe(
                            (ready && !self.import_content.text().trim().is_empty())
                                .then_some(Message::ImportSettings),
                        )
                        .style(action_style)
                        .into(),
                )
            }
            SettingsTab::Updates => {}
            _ => return None,
        }
        let available = self.settings_actions.update_release.as_deref();
        let update_path = update_policy::desktop_update_path();
        let (label, action) = match available {
            Some(_) if !self.portable && update_path == DesktopUpdatePath::SignedInstaller => (
                self.t("安装更新", "Install update"),
                Message::SettingsAction(Action::OpenInstaller),
            ),
            Some(_) => (
                self.t("复制下载地址", "Copy download link"),
                Message::CopyIp(update_policy::RELEASE_DOWNLOADS.to_owned()),
            ),
            None => (
                self.t("检查更新", "Check for updates"),
                Message::CheckUpdates,
            ),
        };
        let checking = self.settings_actions.checking_update();
        Some(
            button(if checking {
                self.t("正在检查…", "Checking…")
            } else {
                label
            })
            .on_press_maybe(
                (!self.busy && !self.connecting && !super::preview_only() && !checking)
                    .then_some(action),
            )
            .style(action_style)
            .into(),
        )
    }

    fn transfer_settings(&self) -> Element<'_, Message> {
        text_editor(&self.import_content)
            .padding([10, 12])
            .size(13)
            .style(|theme, status| {
                let mut style = text_editor::default(theme, status);
                (style.background, style.border) =
                    design::edit_box(theme, matches!(status, text_editor::Status::Focused { .. }));
                style
            })
            .placeholder(self.t(
                "在此粘贴设置 JSON。导入后将覆盖当前设置。",
                "Paste settings JSON here. Importing replaces your current settings.",
            ))
            .height(Length::Fill)
            .on_action(Message::ImportAction)
            .into()
    }

    pub(super) fn settings_extra_dialog(&self) -> Option<Element<'_, Message>> {
        let d = design::get();
        if let Some(targets) = &self.settings_actions.ipv6_editor {
            let mut content = column![text(self.t(
                "网址可填写带方括号的 IPv6 地址，直接连接检测站点。",
                "Use an IPv6 address in brackets to reach a probe site without DNS."
            ))
            .size(d.typography.meta)
            .style(design::text_style(design::muted))]
            .spacing(d.space.sm);
            for (index, value) in targets.iter().enumerate() {
                content = content.push(
                    row![
                        super::input("http://…", value)
                            .on_input(move |value| Message::SettingsAction(
                                Action::Ipv6TargetChanged(index, value)
                            ))
                            .width(Length::Fill),
                        super::remove_target(
                            self.t("删除地址", "Remove URL"),
                            Message::SettingsAction(Action::RemoveIpv6Target(index))
                        ),
                    ]
                    .spacing(d.space.sm)
                    .align_y(alignment::Vertical::Center),
                );
            }
            content = content.push(
                row![button(self.t("添加地址", "Add address"))
                    .on_press_maybe(
                        (targets.len() < bitnet_core::MAX_IPV6_TARGETS)
                            .then_some(Message::SettingsAction(Action::AddIpv6Target))
                    )
                    .style(design::bare_button),]
                .spacing(d.space.sm),
            );
            return Some(self.dialog(
                self.t("修改公网 IPv6 检测地址", "Edit public IPv6 check URLs"),
                content.into(),
                Message::SettingsAction(Action::CloseIpv6Editor),
                WIDE,
                None,
            ));
        }
        let install = self.settings_actions.update_install.as_ref()?;
        let (detail, verified) = match &install.result {
            None => (
                self.t(
                    "正在检查新版本和安装包签名…",
                    "Checking the release and installer signature…",
                )
                .to_owned(),
                false,
            ),
            Some(Ok(Some(update))) => (
                format!(
                    "{} {}",
                    self.t("可下载安装的版本", "Verified update"),
                    update.version
                ),
                true,
            ),
            Some(Ok(None)) => (
                self.t(
                    "当前没有新版可安装",
                    "No newer update is available to install",
                )
                .to_owned(),
                false,
            ),
            Some(Err(error)) => (
                format!(
                    "{} · {}",
                    self.t("无法确认安装包", "Could not verify the installer"),
                    error.message
                ),
                false,
            ),
        };
        let content = column![
            text(detail).size(d.typography.body),
            container(
                button(self.t("下载并安装", "Download and install"))
                    .style(|theme, status| {
                        let mut style = design::solid(theme, status);
                        if status != button::Status::Disabled {
                            style.background = Some(design::success(theme).into());
                            style.text_color = iced::Color::BLACK;
                        }
                        style
                    })
                    .on_press_maybe(
                        (verified && !self.busy && !self.connecting)
                            .then_some(Message::SettingsAction(Action::InstallVerifiedUpdate))
                    )
            )
            .width(Length::Fill)
            .align_x(alignment::Horizontal::Right),
        ]
        .spacing(d.card.gap);
        Some(self.dialog(
            self.t("安装更新", "Install update"),
            content.into(),
            Message::SettingsAction(Action::CloseInstaller),
            WIDE,
            None,
        ))
    }
}

const SETTING_CONTROL_WIDTH: f32 = 148.0;
const HEALTH_PREVIEW_CAPACITY: usize = 2;

fn health_preview_metrics(english: bool) -> (f32, f32) {
    use paragraph::Paragraph;
    type Para = <iced::Renderer as paragraph::Renderer>::Paragraph;

    static ENGLISH: OnceLock<(f32, f32)> = OnceLock::new();
    static CHINESE: OnceLock<(f32, f32)> = OnceLock::new();
    let measurements = if english { &ENGLISH } else { &CHINESE };
    *measurements.get_or_init(|| {
        let design = design::get();
        let size = design.typography.meta;
        let measure = |label: &str, font: Font| {
            Para::with_text(paragraph::Text {
                content: label,
                bounds: Size::INFINITE,
                size: Pixels(size),
                line_height: paragraph::LineHeight::default(),
                font,
                align_x: paragraph::Alignment::Left,
                align_y: alignment::Vertical::Center,
                shaping: paragraph::Shaping::Auto,
                wrapping: paragraph::Wrapping::None,
                ellipsis: paragraph::Ellipsis::None,
                hint_factor: None,
            })
            .min_width()
        };
        let ascii = (measure("0000000000", Font::MONOSPACE) / 10.0).max(size * 0.5);
        let width = HealthCondition::ALL
            .into_iter()
            .map(|condition| measure(condition.label(english), design::family()))
            .fold(0.0, f32::max)
            .ceil();
        // Air on both sides keeps the centred label clear of its neighbours.
        (width + 2.0 * design.space.xs, ascii)
    })
}

fn preview_cell(
    value: String,
    width: Length,
    horizontal: alignment::Horizontal,
    font: Font,
    ellipsis: bool,
) -> Element<'static, Message> {
    container(
        text(value)
            .font(font)
            .size(design::get().typography.meta)
            .style(design::text_style(design::muted))
            .width(Length::Fill)
            .align_x(horizontal)
            .shaping(paragraph::Shaping::Auto)
            .wrapping(paragraph::Wrapping::None)
            .ellipsis(if ellipsis {
                paragraph::Ellipsis::End
            } else {
                paragraph::Ellipsis::None
            }),
    )
    .width(width)
    .padding([0.0, design::get().space.xs])
    .clip(true)
    .into()
}

fn setting_control(control: Element<'_, Message>) -> Element<'_, Message> {
    container(container(control).width(Length::Fill.max(SETTING_CONTROL_WIDTH)))
        .width(Length::Fill)
        .align_x(alignment::Horizontal::Right)
        .into()
}

fn check_setting_button(label: &str, action: Option<Message>) -> Element<'_, Message> {
    setting_control(
        button(super::button_label(label, design::get().typography.body))
            .on_press_maybe(action)
            .padding(5)
            .width(Length::Fill)
            .style(design::bare_button)
            .into(),
    )
}

/// Two-column settings grid: every row shares the same label / control columns
/// so inputs, pickers and buttons line up.
fn setting_row<'a>(label: String, control: Element<'a, Message>) -> Element<'a, Message> {
    let d = design::get();
    row![
        text(label).size(d.typography.body).width(Length::Fill),
        container(control).align_right(Length::Fill),
    ]
    .spacing(d.space.md)
    .align_y(alignment::Vertical::Center)
    .into()
}

fn setting_hint(label: &str) -> Element<'_, Message> {
    text(label)
        .size(design::get().typography.meta)
        .style(design::text_style(design::muted))
        .into()
}

pub(crate) fn level_name(level: &str, english: bool) -> &str {
    match (level, english) {
        ("error", false) => "错误",
        ("warning", false) => "警告",
        ("info", false) => "信息",
        ("debug", false) => "调试",
        ("error", true) => "Error",
        ("warning", true) => "Warning",
        ("info", true) => "Information",
        ("debug", true) => "Debug",
        (label, _) => label,
    }
}
