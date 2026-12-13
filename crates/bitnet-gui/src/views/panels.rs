//! Live panels share the same messages, confirmation dialogs and IPC as detail pages.
use super::*;
use iced::widget::column;
type Panel<'a> = Element<'a, Message>;
type Ink = fn(&Theme) -> Color;

fn gap() -> Space {
    Space::new().width(Length::Fill)
}
fn grow() -> Space {
    Space::new().height(Length::Fill)
}
fn label<'a>(value: impl Into<String>, size: f32, ink: Ink) -> iced::widget::Text<'a> {
    text(value.into())
        .size(size)
        .font(if size > 12. {
            design::family_medium()
        } else {
            design::family()
        })
        .style(design::text_style(ink))
        .wrapping(text::Wrapping::None)
        .ellipsis(text::Ellipsis::End)
}
fn item<'a>(
    title: &'static str,
    msg: Option<Message>,
    primary: bool,
) -> iced::widget::Button<'a, Message> {
    button(
        container(text(title).size(12).wrapping(text::Wrapping::None))
            .align_x(alignment::Horizontal::Center),
    )
    .padding([4, 8])
    .on_press_maybe(msg)
    .style(if primary {
        design::solid
    } else {
        design::flat_button
    })
}
fn wide<'a>(title: &'static str, msg: Option<Message>) -> iced::widget::Button<'a, Message> {
    button(button_label(title, 12.))
        .padding([4, 6])
        .on_press_maybe(msg)
        .width(Length::Fill)
        .style(design::flat_button)
}
fn link<'a>(title: &'static str, page: Page) -> Panel<'a> {
    item(title, Some(Message::Navigate(page)), false).into()
}
fn section<'a>(title: &'static str, body: Panel<'a>, footer: Panel<'a>) -> Panel<'a> {
    container(
        column![
            container(label(title, 13., design::text))
                .width(Length::Fill)
                .padding([6, 10])
                .style(design::chrome),
            App::rule(false),
            container(body).padding([7, 10]).width(Length::Fill),
            grow(),
            App::rule(false),
            container(footer)
                .width(Length::Fill)
                .center_y(36)
                .padding([0, 8])
                .style(design::chrome)
        ]
        .height(Length::Fill),
    )
    .padding(1)
    .clip(true)
    .style(design::panel)
    .into()
}

impl App {
    pub(super) fn home(&self) -> Panel<'_> {
        let compact = self.compact_dashboard();
        let snap = self.snapshot.as_ref().filter(|_| self.snapshot_current);
        let first = self.first_use();
        let mut bar = row![
            label(
                if preview_only() {
                    self.t("模拟", "Demo")
                } else {
                    "BitNet"
                },
                15.,
                design::text
            ),
            gap()
        ]
        .align_y(alignment::Vertical::Center)
        .spacing(5);
        if !first && snap.is_some() {
            if compact {
                bar = bar.push(link(self.t("诊断", "Tests"), Page::Diagnostics));
            } else {
                bar = bar
                    .push(ips_eye_button(self.ips_revealed))
                    .push(link(self.t("连接详情", "Details"), Page::Status));
            }
            bar = bar.push(item(
                if compact {
                    self.t("看板", "Expand")
                } else {
                    self.t("收起看板", "Compact")
                },
                Some(Message::TogglePanel),
                false,
            ));
        }
        bar = bar
            .push(link(self.t("后台", "Service"), Page::Service))
            .push(link(self.t("设置", "Settings"), Page::Settings));
        if !compact && self.tray.as_ref().is_some_and(tray::Tray::is_available) {
            bar = bar.push(item(
                self.t("隐藏", "Hide"),
                Some(Message::HideWindow),
                false,
            ));
        }
        let body: Panel = match snap {
            None => container(
                column![
                    label(
                        if self.connecting {
                            self.t("正在连接后台", "Connecting…")
                        } else {
                            self.t("后台未连接", "Engine unavailable")
                        },
                        17.,
                        design::text
                    ),
                    row![
                        item(
                            self.t("重新连接", "Retry"),
                            (!self.connecting).then_some(Message::Refresh),
                            true
                        ),
                        link(self.t("网络诊断", "Diagnostics"), Page::Diagnostics)
                    ]
                    .spacing(6)
                ]
                .spacing(12)
                .align_x(alignment::Horizontal::Center),
            )
            .center(Length::Fill)
            .into(),
            Some(s) if first => self.onboarding(s),
            Some(s) if compact => container(self.identity(s, true))
                .center(Length::Fill)
                .into(),
            Some(s) => {
                let side = |top, bottom| {
                    column![top, bottom]
                        .spacing(6)
                        .width(Length::FillPortion(10))
                        .height(Length::Fill)
                };
                let center = column![
                    container(self.identity(s, false)).height(Length::Fill),
                    self.event_panel()
                ]
                .spacing(6)
                .width(Length::FillPortion(12))
                .height(Length::Fill);
                row![
                    side(self.adapter_panel(s), self.probe_panel(s)),
                    center,
                    side(self.account_panel(s), self.stats_panel())
                ]
                .spacing(6)
                .height(Length::Fill)
                .into()
            }
        };
        column![
            container(bar)
                .width(Length::Fill)
                .center_y(36)
                .padding([0, 6])
                .style(design::chrome),
            Self::rule(false),
            container(body)
                .padding(6)
                .width(Length::Fill)
                .height(Length::Fill)
        ]
        .height(Length::Fill)
        .into()
    }

    fn onboarding(&self, s: &Snapshot) -> Panel<'_> {
        let ready = s.active_binding.is_some();
        let mut steps = column![container(label(
            self.t("连接校园网", "Connect to campus"),
            17.,
            design::text
        ))
        .width(Length::Fill)
        .padding(10)
        .style(design::chrome)];
        for (n, desc, action) in [
            (
                "01",
                if ready {
                    self.t("网络已连接", "Network ready")
                } else {
                    self.t("连接 Wi-Fi 或网线", "Connect to a network")
                },
                item(
                    self.t("选择网卡", "Adapters"),
                    Some(Message::Navigate(Page::Networks)),
                    !ready,
                ),
            ),
            (
                "02",
                self.t("登录校园账号", "Sign in"),
                item(
                    self.t("登录", "Sign in"),
                    (!self.busy && ready).then_some(Message::OpenQuickLogin),
                    ready,
                ),
            ),
            (
                "03",
                self.t(
                    "保存账号，按需启用自动登录",
                    "Save an account for auto sign-in",
                ),
                item(
                    self.t("账号", "Accounts"),
                    Some(Message::Navigate(Page::Accounts)),
                    false,
                ),
            ),
        ] {
            steps = steps.push(
                container(
                    row![
                        label(n, 14., design::accent),
                        label(desc, 12., design::text).width(Length::Fill),
                        action
                    ]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                )
                .padding([7, 10]),
            );
        }
        container(
            container(steps)
                .width(Length::Fill.max(460))
                .style(design::panel),
        )
        .center(Length::Fill)
        .into()
    }

    fn identity<'a>(&'a self, s: &'a Snapshot, compact: bool) -> Panel<'a> {
        let online = s.session.auth == AuthState::Authenticated;
        let system = bitnet_runtime::engine::uses_system_authentication(s);

        let busy = self.busy
            || matches!(
                s.state,
                EngineState::Initializing
                    | EngineState::Checking
                    | EngineState::LoggingIn
                    | EngineState::Stopping
            );
        let enabled = !busy && !system;
        let failed = matches!(
            s.state,
            EngineState::AuthError | EngineState::CredentialsUnavailable
        );
        let v6 = &self.ipv6_health_for_view(s).ipv6;
        let bad = |v: &Health| matches!(v, Health::Unavailable | Health::Degraded);
        let degraded = online && (bad(v6) || bad(&s.health.internet) || bad(&s.health.dns));
        let disconnected = !online
            && s.active_binding.is_none()
            && !s
                .interfaces
                .iter()
                .any(|i| i.up && !i.alternate_adapter && !i.virtual_adapter);
        let (title, ink): (_, Ink) = if busy {
            (
                if self.busy && s.state == EngineState::Online {
                    self.t("正在处理", "Working…")
                } else {
                    self.state_label(&s.state)
                },
                design::accent,
            )
        } else if failed {
            (self.t("登录异常", "Sign-in issue"), design::danger)
        } else if disconnected {
            (self.t("未连接网络", "Offline"), design::danger)
        } else if degraded {
            (self.t("连接受限", "Limited"), design::physical)
        } else if online {
            (self.t("已连接", "Connected"), design::success)
        } else {
            (self.state_label(&s.state), design::accent)
        };
        let iface = s
            .active_binding
            .as_ref()
            .and_then(|b| s.interfaces.iter().find(|i| i.id == b.interface_id))
            .map(|i| i.ssid.as_deref().unwrap_or(&i.name))
            .unwrap_or("—");
        let detail = if busy {
            self.t("正在等待后台响应", "Waiting for the engine")
        } else if system {
            self.t("当前网络由系统认证", "System authentication")
        } else if failed {
            self.t("请检查账号或密码", "Review account settings")
        } else if disconnected {
            self.t("请连接 Wi-Fi 或插入网线", "Connect Wi-Fi or Ethernet")
        } else if degraded && bad(&s.health.internet) {
            self.t("校园网已登录 · 互联网异常", "Signed in · Internet issue")
        } else if degraded && bad(&s.health.dns) {
            self.t("校园网已登录 · DNS 异常", "Signed in · DNS issue")
        } else if degraded {
            self.t("校园网已登录 · IPv6 异常", "Signed in · IPv6 issue")
        } else if online && s.health.internet == Health::Healthy {
            self.t(
                "校园网已登录 · 互联网可用",
                "Signed in · Internet available",
            )
        } else if online {
            self.t("校园网已登录", "Signed in")
        } else if s.session.auth == AuthState::Unknown {
            self.t("尚未确认登录状态", "Sign-in status unknown")
        } else {
            self.t("校园网未登录", "Signed out")
        };
        let head = container(
            column![
                row![
                    label(title, 17., ink).width(Length::FillPortion(3)),
                    label(iface, 12., design::text)
                        .width(Length::FillPortion(2))
                        .align_x(alignment::Horizontal::Right)
                ]
                .spacing(5)
                .align_y(alignment::Vertical::Center),
                label(detail, 12., design::text)
            ]
            .spacing(3),
        )
        .padding([8, 10])
        .width(Length::Fill)
        .style(design::tint(ink, 0.12));
        let selected = s
            .accounts
            .iter()
            .find(|a| Some(&a.id) == s.settings.selected_account.as_ref());
        let user = if online {
            s.session.username.as_deref()
        } else {
            selected.map(|a| a.username.as_str())
        }
        .unwrap_or("—");
        let auto = if s.settings.paused || s.verification_hold {
            self.t("自动认证已暂停", "Auto sign-in paused")
        } else if !s.settings.automatic {
            self.t("手动登录", "Manual sign-in")
        } else if !s.network_trusted {
            self.t("网络未信任", "Network not trusted")
        } else {
            self.t("自动认证", "Auto sign-in")
        };
        let mut account = row![
            column![
                label(user, 13., design::text).width(Length::Fill),
                label(auto, 12., design::muted).width(Length::Fill)
            ]
            .spacing(1)
            .width(Length::Fill),
            link(self.t("账号", "Account"), Page::Accounts)
        ]
        .spacing(5)
        .align_y(alignment::Vertical::Center);
        if !system {
            account = account.push(if online {
                item(
                    self.t("注销", "Sign out"),
                    enabled.then_some(Message::Ask(Confirmation::Logout)),
                    false,
                )
            } else {
                item(
                    self.t("登录", "Sign in"),
                    enabled.then_some(if selected.is_some() {
                        Self::login_message(s)
                    } else {
                        Message::OpenQuickLogin
                    }),
                    true,
                )
            });
        }
        let mut body = column![
            activity::divider(head.into(), busy, Color::from_rgb8(110, 139, 255)),
            container(account).padding([6, 10])
        ];
        if !compact {
            let info = s
                .active_binding
                .as_ref()
                .and_then(|b| s.interfaces.iter().find(|i| i.id == b.interface_id))
                .and_then(|i| i.ipv4.first())
                .filter(|_| self.ips_revealed)
                .map(ToString::to_string);
            body = body.push(
                container(
                    row![
                        label(
                            info.unwrap_or_else(|| if s.network_trusted {
                                self.t("已信任此网络", "Trusted network")
                            } else {
                                self.t("尚未信任此网络", "Untrusted network")
                            }
                            .into()),
                            12.,
                            design::muted
                        )
                        .width(Length::Fill),
                        item(
                            if online {
                                self.t("重新认证", "Reauthenticate")
                            } else {
                                self.t("单次登录", "One-time sign-in")
                            },
                            if online {
                                (enabled && !s.accounts.is_empty())
                                    .then_some(Message::Ask(Confirmation::ForceLogin))
                            } else {
                                enabled.then_some(Message::OpenQuickLogin)
                            },
                            false
                        )
                    ]
                    .align_y(alignment::Vertical::Center),
                )
                .padding([2, 10]),
            );
        }
        let val = |key: &str, v: Option<String>| {
            label(
                format!("{} {}", key, v.unwrap_or_else(|| "—".into())),
                12.,
                design::text,
            )
        };
        let mut metrics = row![
            val(
                self.t("流量", "Data"),
                s.session.bytes_used.map(format_bytes)
            ),
            gap(),
            val(
                self.t("在线", "Time"),
                s.session
                    .online_seconds
                    .map(|n| format!("{}h{}m", n / 3600, n / 60 % 60))
            )
        ];
        if !self.english() || !compact {
            metrics = metrics.push(gap()).push(val(
                self.t("余额", "Bal."),
                s.session.balance.map(|v| format!("¥{v:.2}")),
            ));
        }
        let inline = self.notice.as_ref().filter(|(error, _)| compact && !error);
        let metrics: Panel = if let Some((_, message)) = inline {
            button(
                label(message, 12., design::success)
                    .width(Length::Fill)
                    .align_x(alignment::Horizontal::Center),
            )
            .on_press(Message::DismissNotice)
            .padding([5, 10])
            .style(button::text)
            .into()
        } else {
            container(metrics)
                .width(Length::Fill)
                .padding([5, 10])
                .style(design::chrome)
                .into()
        };
        body = body.push(metrics);
        let mut bottom = row![label(
            if s.scope == Scope::System {
                self.t("系统后台", "Service")
            } else {
                self.t("个人后台", "Personal")
            },
            12.,
            design::muted
        )
        .width(Length::Fill)]
        .spacing(5)
        .align_y(alignment::Vertical::Center);
        if compact {
            bottom = bottom.push(link(self.t("详情", "Details"), Page::Status));
        }
        let primary = if failed {
            link(self.t("管理账号", "Accounts"), Page::Accounts)
        } else if disconnected {
            link(self.t("选择网卡", "Network"), Page::Networks)
        } else if degraded && (bad(&s.health.internet) || bad(&s.health.dns)) {
            item(
                self.t("重新检测", "Recheck"),
                enabled.then_some(Message::Run(Command::Check)),
                true,
            )
            .into()
        } else if degraded {
            item(
                self.t("诊断与修复", "Troubleshoot"),
                self.can_run_diagnostics()
                    .then_some(Message::OpenIpv6Diagnostics),
                true,
            )
            .into()
        } else if system {
            link(self.t("网络", "Network"), Page::Networks)
        } else {
            item(
                self.t("立即检测", "Check"),
                enabled.then_some(Message::Run(Command::Check)),
                true,
            )
            .into()
        };
        bottom = bottom.push(primary);
        if !compact {
            body = body.push(grow());
        }
        container(body.push(container(bottom).padding([5, 10])))
            .height(if compact {
                Length::Shrink
            } else {
                Length::Fill
            })
            .padding(1)
            .width(Length::Fill)
            .style(|theme| {
                let mut style = design::panel(theme);
                style.border.color = design::accent(theme);
                style.border.width = 1.;
                style
            })
            .into()
    }
    fn adapter_panel<'a>(&'a self, s: &'a Snapshot) -> Panel<'a> {
        let active = |i: &bitnet_core::NetworkInterface| {
            s.active_binding
                .as_ref()
                .is_some_and(|b| b.interface_id == i.id && b.interface_index == i.index)
        };
        let mut cards = s.interfaces.iter().collect::<Vec<_>>();
        cards.sort_by_key(|i| {
            (
                !active(i),
                Some(&i.id) != s.settings.interface_id.as_ref(),
                i.alternate_adapter || i.virtual_adapter,
                !i.up,
                networks::adapter_tier(i),
                i.index,
            )
        });
        let mut body = column![].spacing(5);
        if cards.is_empty() {
            body = body.push(label(
                self.t("未发现网卡", "No adapters"),
                12.,
                design::muted,
            ));
        }
        for i in cards.into_iter().take(3) {
            let status = if active(i) {
                self.t("当前", "Active")
            } else if i.up {
                self.t("已连接", "Up")
            } else {
                self.t("未连接", "Down")
            };
            let info = if self.ips_revealed {
                i.ipv4.first().map(|ip| match i.dns.first() {
                    Some(dns) => format!("{ip} · DNS {dns}"),
                    None => ip.to_string(),
                })
            } else {
                None
            }
            .or_else(|| i.ssid.clone())
            .unwrap_or_else(|| {
                if i.virtual_adapter {
                    self.t("虚拟网卡", "Virtual")
                } else if i.wireless {
                    "Wi-Fi"
                } else {
                    self.t("以太网", "Ethernet")
                }
                .into()
            });
            body = body.push(column![
                row![
                    label(&i.name, 13., design::text).width(Length::Fill),
                    label(
                        status,
                        12.,
                        if active(i) {
                            design::success
                        } else {
                            design::muted
                        }
                    )
                ]
                .spacing(6),
                label(info, 12., design::muted).width(Length::Fill)
            ]);
        }
        section(
            self.t("网卡", "Adapters"),
            body.into(),
            wide(
                self.t("选择网卡与管理规则", "Adapters and rules"),
                Some(Message::Navigate(Page::Networks)),
            )
            .into(),
        )
    }

    fn probe_panel<'a>(&'a self, s: &'a Snapshot) -> Panel<'a> {
        let states = [
            &s.health.internet,
            &s.health.dns,
            &self.ipv6_health_for_view(s).ipv6,
        ];
        let passed = states.iter().filter(|v| ***v == Health::Healthy).count();
        let mut body = column![row![
            label(
                if states.iter().all(|v| **v == Health::Unknown) {
                    self.t("尚未检测", "Not checked").into()
                } else if self.english() {
                    format!("{passed}/3 passed")
                } else {
                    format!("{passed} 项正常")
                },
                12.,
                if passed == 3 {
                    design::success
                } else {
                    design::muted
                }
            ),
            gap(),
            label(self.relative_time(s.health.checked_at), 12., design::muted)
        ]]
        .spacing(8);
        for (name, health, detail) in [
            (
                self.t("互联网", "Internet"),
                &s.health.internet,
                HealthDetail::Internet,
            ),
            ("DNS", &s.health.dns, HealthDetail::Dns),
            (
                "IPv6",
                &self.ipv6_health_for_view(s).ipv6,
                HealthDetail::Ipv6,
            ),
        ] {
            let timing = match detail {
                HealthDetail::Internet => s.health.health_probes.first().map(|v| v.elapsed_ms),
                HealthDetail::Dns => s.health.dns_probe.as_ref().map(|v| v.elapsed_ms),
                HealthDetail::Ipv6 => self
                    .ipv6_health_for_view(s)
                    .ipv6_probes
                    .first()
                    .map(|v| v.elapsed_ms),
            };
            body = body.push(
                row![
                    label(name, 13., design::text),
                    gap(),
                    label(
                        timing.map(|ms| format!("{ms} ms")).unwrap_or_default(),
                        12.,
                        design::muted
                    ),
                    gap(),
                    self.health_badge(health, detail, 100.)
                ]
                .align_y(alignment::Vertical::Center),
            );
        }
        section(
            self.t("网络检测", "Network health"),
            body.into(),
            wide(
                self.t("查看诊断报告", "Diagnostics"),
                Some(Message::Navigate(Page::Diagnostics)),
            )
            .into(),
        )
    }

    fn account_panel<'a>(&'a self, s: &'a Snapshot) -> Panel<'a> {
        let mut body = column![].spacing(5);
        let mut accounts = s.accounts.iter().collect::<Vec<_>>();
        accounts.sort_by_key(|a| Some(&a.id) != s.settings.selected_account.as_ref());
        for a in accounts.into_iter().take(3) {
            let selected = Some(&a.id) == s.settings.selected_account.as_ref();
            let active = s.session.auth == AuthState::Authenticated
                && s.session.username.as_deref() == Some(&a.username);
            let name = label(
                &a.username,
                13.,
                if active {
                    design::success
                } else {
                    design::text
                },
            )
            .width(Length::Fill);
            let target = SavedAccountTarget::capture(s, &a.id);
            let action: Panel =
                if selected && (active || s.session.auth != AuthState::Authenticated) {
                    label(
                        if active {
                            self.t("当前", "Current")
                        } else {
                            self.t("已选", "Selected")
                        },
                        12.,
                        design::success,
                    )
                    .into()
                } else {
                    item(
                        self.t("切换", "Switch"),
                        target.filter(|_| !self.busy).map(Message::SwitchAccount),
                        false,
                    )
                    .into()
                };
            body = body.push(
                row![
                    column![
                        name,
                        label(
                            if selected {
                                self.t("默认账号", "Selected")
                            } else if active {
                                self.t("已登录", "Online")
                            } else {
                                self.t("已保存", "Saved")
                            },
                            12.,
                            design::muted
                        )
                    ]
                    .width(Length::Fill),
                    action
                ]
                .spacing(4)
                .align_y(alignment::Vertical::Center),
            );
        }
        if s.accounts.is_empty() {
            body = body.push(label(
                self.t("暂无已保存账号", "No saved accounts"),
                12.,
                design::muted,
            ));
        }
        section(
            self.t("账号", "Accounts"),
            body.into(),
            row![
                wide(
                    self.t("添加账号", "Add"),
                    (!self.busy).then_some(Message::AccountAdd)
                ),
                wide(
                    self.t("管理账号", "Manage"),
                    Some(Message::Navigate(Page::Accounts))
                )
            ]
            .spacing(6)
            .into(),
        )
    }

    fn event_panel(&self) -> Panel<'_> {
        let mut body = column![].spacing(12);
        if self.dashboard.events.is_empty() {
            body = body.push(label(
                if self.dashboard.history_error {
                    self.t("读取事件失败", "Events unavailable")
                } else {
                    self.t("暂无事件", "No recent events")
                },
                12.,
                design::muted,
            ));
        }
        for event in &self.dashboard.events {
            let title = match event.kind.as_str() {
                "network_change" => self.t("网络已切换", "Network changed"),
                "network_trust" => self.t("网络信任已更新", "Network trust updated"),
                "account_saved" => self.t("账号已保存", "Account saved"),
                "account_selected" => self.t("已切换账号", "Account selected"),
                "account_deleted" => self.t("账号已删除", "Account deleted"),
                "account_verification_failed" => self.t("账号验证失败", "Verification failed"),
                "profile_saved" => self.t("认证环境已保存", "Profile saved"),
                "profile_selected" => self.t("认证环境已切换", "Profile selected"),
                "profile_deleted" => self.t("认证环境已删除", "Profile deleted"),
                "paused" => self.t("自动认证已暂停", "Auto sign-in paused"),
                "logout" => self.t("已注销", "Signed out"),
                "reconnect" => self.t("已重新连接", "Reconnected"),
                "login_success" => self.t("登录成功", "Signed in"),
                "login_failure" => self.t("登录失败", "Sign-in failed"),
                "environment_observed" => self.t("网络状态已更新", "Network updated"),
                "online_segment" => self.t("在线时段已记录", "Session recorded"),
                "session_lost" => self.t("连接中断", "Session lost"),
                "health_degraded" => self.t("网络异常", "Network issue"),
                "error" => self.t("后台异常", "Engine error"),
                _ => self.t("后台活动", "Engine activity"),
            };
            let ink = if matches!(
                event.kind.as_str(),
                "login_failure" | "session_lost" | "error" | "health_degraded"
            ) {
                design::danger as Ink
            } else {
                design::text
            };
            body = body.push(
                row![
                    label(
                        "●",
                        10.,
                        if matches!(event.kind.as_str(), "login_success" | "reconnect") {
                            design::success
                        } else {
                            ink
                        }
                    ),
                    label(title, 12., ink).width(Length::Fill),
                    label(self.relative_time(Some(event.at)), 12., design::muted)
                ]
                .spacing(4),
            );
        }
        section(
            self.t("最近事件", "Recent events"),
            body.into(),
            wide(
                self.t("全部日志", "Open logs"),
                (!self.log_viewer_busy).then_some(Message::WebLogs(WebAction::Open)),
            )
            .into(),
        )
    }

    fn stats_panel(&self) -> Panel<'_> {
        let mut body = column![].spacing(7);
        if let Some(stats) = &self.statistics {
            let metric = |v: u64, title| {
                column![
                    label(v.to_string(), 19., design::success),
                    label(title, 12., design::muted)
                ]
                .width(Length::Fill)
            };
            body = body.push(row![
                metric(stats.login_successes, self.t("登录成功", "Sign-ins")),
                metric(stats.reconnects, self.t("重连成功", "Reconnects"))
            ]);
            for (name, value) in [
                (
                    self.t("登录失败", "Failures"),
                    stats.login_failures.to_string(),
                ),
                (
                    self.t("中断", "Interruptions"),
                    stats.session_interruptions.to_string(),
                ),
                (
                    self.t("累计在线", "Online time"),
                    format_duration(stats.observed_online_seconds),
                ),
            ] {
                body = body.push(row![
                    label(name, 12., design::muted),
                    gap(),
                    label(value, 12., design::text)
                ]);
            }
        } else {
            body = body.push(label(
                if self.dashboard.updated.is_some() {
                    self.t("读取统计失败", "Statistics unavailable")
                } else {
                    self.t("正在读取统计", "Loading statistics")
                },
                12.,
                design::muted,
            ));
        }
        let mut actions = row![wide(
            self.t("刷新统计", "Refresh"),
            (!self.busy).then_some(Message::Run(Command::Statistics))
        )]
        .spacing(5);
        {
            actions = actions.push(wide(
                self.t("详情", "Details"),
                Some(Message::Navigate(Page::Statistics)),
            ));
        }
        section(
            self.t("运行统计", "Statistics"),
            body.into(),
            actions.into(),
        )
    }
}
