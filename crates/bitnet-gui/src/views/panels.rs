//! Live panels share the same messages, confirmation dialogs and IPC as detail pages.
mod back;
use super::*;
use iced::widget::column;
type Panel<'a> = Element<'a, Message>;
type Ink = fn(&Theme) -> Color;

const SIDE_WIDTH: f32 = 264.;
const PANEL_BORDER: f32 = 1.;
const BODY_INSET: f32 = 10.;
#[cfg(test)]
pub(super) const ACCOUNT_FLIP_LAYOUT_ID: &str = "account-panel-flip";

pub(super) fn event_ink(event: &bitnet_core::HistoryEvent) -> Ink {
    match event.kind.as_str() {
        "health_degraded" => design::warning,
        "health_recovered" => design::success,
        "login_failure" | "session_lost" | "error" => design::danger,
        _ if dashboard::abnormal(event) => design::warning,
        _ => design::text,
    }
}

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

pub(super) fn probe_row<'a>(
    name: &'static str,
    value: String,
    badge: Element<'a, Message>,
) -> Element<'a, Message> {
    row![
        label(name, 13., design::text).width(Length::Fill),
        label(value, 12., design::muted)
            .align_x(alignment::Horizontal::Right)
            .width(68),
        Space::new().width(12),
        badge,
    ]
    .align_y(alignment::Vertical::Center)
    .into()
}

pub(super) fn probe_badge_width(health: &Health, english: bool) -> f32 {
    if *health == Health::Healthy {
        48.
    } else if english {
        86.
    } else {
        64.
    }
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
        design::bare_button
    })
}
fn quick<'a>(name: &'static str, msg: Option<Message>) -> iced::widget::Button<'a, Message> {
    item(name, msg, false).padding([4, 6])
}

fn link<'a>(title: &'static str, page: Page) -> Panel<'a> {
    item(title, Some(Message::Navigate(page)), false).into()
}
struct Stripes;
impl iced::widget::canvas::Program<Message> for Stripes {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::{
            widget::canvas::{Frame, Path, Stroke},
            Point,
        };
        let mut frame = Frame::new(renderer, bounds.size());
        frame.fill_rectangle(
            Point::new(0., 0.),
            bounds.size(),
            Color::from_rgba(0.45, 0.56, 0.78, 0.12),
        );
        let lines = Path::new(|p| {
            let mut x = 0.;
            let radius = design::get().card.radius;
            while x < bounds.width + bounds.height {
                let right = x.min(bounds.width - 1.);
                let left = (x - bounds.height).max(1.);
                let inset = if right > bounds.width - radius {
                    radius
                } else {
                    0.
                };
                let start = right.min(x - inset);
                if start > left && x > radius {
                    p.move_to(Point::new(start, x - start));
                    p.line_to(Point::new(left, x - left));
                }
                x += 7.;
            }
        });
        frame.stroke(
            &lines,
            Stroke::default()
                .with_color(design::text(theme).scale_alpha(0.07))
                .with_width(2.),
        );
        vec![frame.into_geometry()]
    }
}

fn section<'a>(title: &'static str, body: Panel<'a>, footer: Panel<'a>) -> Panel<'a> {
    panel_frame(label(title, 14., design::text).into(), body, footer, false)
}
fn panel_header<'a>(title: Panel<'a>, back: bool) -> Panel<'a> {
    let head = container(title)
        .width(Length::Fill)
        .padding([6, 10])
        .style(design::panel_header);
    if back {
        stack![
            head,
            iced::widget::canvas(Stripes)
                .width(Length::Fill)
                .height(Length::Fill)
        ]
        .into()
    } else {
        head.into()
    }
}
fn panel_frame<'a>(title: Panel<'a>, body: Panel<'a>, footer: Panel<'a>, back: bool) -> Panel<'a> {
    container(
        column![
            panel_header(title, back),
            App::rule(false),
            container(body)
                .padding([7., BODY_INSET])
                .width(Length::Fill),
            grow(),
            App::rule(false),
            container(footer)
                .width(Length::Fill)
                .center_y(FOOTER_HEIGHT)
                .padding(iced::Padding {
                    right: 32.,
                    left: 8.,
                    ..Default::default()
                })
                .style(design::panel_footer)
        ]
        .height(Length::Fill),
    )
    .padding(PANEL_BORDER)
    .clip(true)
    .style(move |theme| {
        let mut style = design::panel_tone(theme, if back { -4. } else { 0. });
        if back {
            style.border.color = iced::Color::from_rgb(0.93, 0.75, 0.38);
            style.border.width = 1.5;
        }
        style
    })
    .into()
}

struct TrayBadge(&'static [u8]);

#[derive(Default)]
struct BadgeState {
    pixels: std::cell::Cell<&'static [u8]>,
    geometry: iced::widget::canvas::Cache,
}

impl iced::widget::canvas::Program<Message> for TrayBadge {
    type State = BadgeState;
    fn draw(
        &self,
        state: &BadgeState,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::Point;
        let pixels = self.0;
        // The tray returns a static RGBA slice per status. Reuse the geometry
        // during animation frames and unrelated dashboard updates.
        if !std::ptr::eq(state.pixels.replace(pixels), pixels) {
            state.geometry.clear();
        }
        vec![state.geometry.draw(renderer, bounds.size(), |frame| {
            let w = bounds.width / 32.0;
            let h = bounds.height / 32.0;
            for y in 0..32 {
                for x in 0..32 {
                    let i = (y * 32 + x) * 4;
                    let alpha = pixels[i + 3];
                    if alpha > 0 {
                        frame.fill_rectangle(
                            Point::new(x as f32 * w, y as f32 * h),
                            Size::new(w, h),
                            Color::from_rgba8(
                                pixels[i],
                                pixels[i + 1],
                                pixels[i + 2],
                                alpha as f32 / 255.0,
                            ),
                        );
                    }
                }
            }
        })]
    }
}
fn tray_badge_icon(app: &App) -> &'static [u8] {
    match &app.snapshot {
        Some(snapshot) if app.snapshot_current => {
            bitnet_desktop::tray::badge_icon(snapshot, app.english())
        }
        Some(_) => bitnet_desktop::tray::stale_badge_icon(),
        None if app.connection_error.is_some() => bitnet_desktop::tray::stale_badge_icon(),
        None => bitnet_desktop::tray::checking_badge_icon(),
    }
}

impl App {
    pub(super) fn home(&self) -> Panel<'_> {
        let compact = self.compact_dashboard();
        let snap = self.snapshot.as_ref().filter(|_| self.snapshot_current);
        let first = self.first_use();
        let toolbar = |title: &'static str, zh: f32, en: f32, msg| {
            toolbar_control(
                text(title).size(12).wrapping(text::Wrapping::None),
                if self.english() { en } else { zh },
                msg,
            )
        };
        let toolbar_icon = |icon: Glyph, title: &'static str, zh: f32, en: f32, msg| {
            toolbar_control(
                row![
                    icon.icon(),
                    text(title).size(12).wrapping(text::Wrapping::None)
                ]
                .spacing(4)
                .align_y(alignment::Vertical::Center),
                if self.english() { en } else { zh },
                msg,
            )
        };
        let mut bar = row![
            iced::widget::canvas(TrayBadge(tray_badge_icon(self)))
                .width(20)
                .height(20),
            label(
                if self.portable && (first || snap.is_none()) {
                    self.t("便捷模式", "Portable")
                } else if preview_only() {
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
            if !compact {
                bar = bar.push(ips_eye_button(self.ips_revealed));
            }
            {
                let (glyph, title) = if compact {
                    (Glyph::Expand, self.t("展开看板", "Expand"))
                } else {
                    (Glyph::Collapse, self.t("收起看板", "Compact"))
                };
                bar = bar.push(toolbar_control(
                    row![
                        glyph.icon(),
                        text(title).size(12).wrapping(text::Wrapping::None)
                    ]
                    .spacing(4)
                    .align_y(alignment::Vertical::Center),
                    match (compact, self.english()) {
                        (true, true) => 68.,
                        (true, false) => 82.,
                        (false, _) => 88.,
                    },
                    Message::TogglePanel,
                ));
            }
            bar = bar.push(toolbar_icon(
                if self.dashboard.back & 1 == 0 {
                    Glyph::Settings
                } else {
                    Glyph::Home
                },
                if self.dashboard.back & 1 == 0 {
                    self.t(
                        "转到设置页",
                        if compact { "Settings" } else { "Open settings" },
                    )
                } else {
                    self.t(
                        "回到主面板",
                        if compact {
                            "Home"
                        } else {
                            "Back to main panel"
                        },
                    )
                },
                94.,
                if compact { 74. } else { 132. },
                Message::Turn(0),
            ));
        } else {
            if !self.portable {
                bar = bar.push(toolbar(
                    self.t("后台", "Service"),
                    40.,
                    60.,
                    Message::Navigate(Page::Service),
                ));
            }
            bar = bar.push(toolbar_icon(
                Glyph::Settings,
                self.t(
                    "转到设置页",
                    if compact { "Settings" } else { "Open settings" },
                ),
                96.,
                if compact { 74. } else { 132. },
                Message::EditSetting(SettingsTab::General),
            ));
        }
        bar = bar.push(toolbar(
            self.t("隐藏", "Hide"),
            36.,
            if compact && self.english() { 36. } else { 40. },
            Message::HideWindow,
        ));
        let body: Panel = match snap {
            None => container(scroller(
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
                    .spacing(6),
                    container(self.browser_detection_entry()).width(Length::Fill.max(230)),
                ]
                // Connection failures persist. Give them their own space below
                // the browser check and beneath any open diagnostic dialog.
                .extend(self.connection_error.as_ref().map(|error| {
                    self.message_banner(
                        true,
                        &error.message,
                        (!self.portable).then_some((
                            self.t("后台服务", "Background service"),
                            Message::Navigate(Page::Service),
                        )),
                    )
                }))
                .spacing(12)
                .width(Length::Fill)
                .align_x(alignment::Horizontal::Center),
            ))
            .center(Length::Fill)
            .into(),
            Some(s) if first => self.onboarding(s),
            Some(s) if compact => self.tile(1, self.identity(s)),
            Some(s) => {
                let side = |a, b| {
                    column![a, b]
                        .spacing(5)
                        .width(SIDE_WIDTH)
                        .height(Length::Fill)
                };
                let core = column![
                    self.tile(1, self.identity(s)),
                    self.tile(2, self.event_panel())
                ]
                .spacing(5)
                .width(Length::Fill)
                .height(Length::Fill);
                row![
                    side(
                        self.tile(4, self.adapter_panel(s)),
                        self.tile(8, self.probe_panel(s))
                    ),
                    core,
                    side(
                        self.tile(16, self.account_panel(s)),
                        self.tile(32, self.stats_panel())
                    )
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

    fn tile<'a>(&'a self, bit: u8, front: Panel<'a>) -> Panel<'a> {
        let reversed = self.dashboard.back & bit != 0;
        let body = if !reversed {
            front
        } else {
            self.reverse(bit, self.snapshot.as_ref().expect("dashboard snapshot"))
        };
        let flip = button(
            (if reversed {
                Glyph::FlipBack
            } else {
                Glyph::Flip
            })
            .icon(),
        )
        .on_press(Message::Turn(bit))
        .padding(0)
        .style(design::bare_button);
        let flip = container(flip)
            .padding(iced::Padding {
                right: 7.,
                bottom: 9.,
                ..Default::default()
            })
            .align_right(Length::Fill)
            .align_bottom(Length::Fill);
        #[cfg(test)]
        let flip = if bit == 16 {
            flip.id(iced::widget::Id::new(ACCOUNT_FLIP_LAYOUT_ID))
        } else {
            flip
        };
        let tile = stack![
            container(body)
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true),
            flip
        ]
        .into();
        self.reveal_tile(tile, bit)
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
        .style(design::panel_header)];
        let interface = s
            .active_binding
            .as_ref()
            .and_then(|b| s.interfaces.iter().find(|i| i.id == b.interface_id));
        let selected = interface.map_or_else(
            || self.t("等待连接", "Waiting for network").to_owned(),
            |i| {
                format!(
                    "{} · {}",
                    if s.settings.interface_id.is_none() {
                        self.t("自动", "Auto")
                    } else {
                        self.t("手动", "Manual")
                    },
                    i.name
                )
            },
        );
        let tint = if ready {
            design::muted as Ink
        } else {
            design::accent
        };
        steps = steps
            .push(
                container(
                    row![
                        label("0", 14., tint),
                        column![
                            label(self.t("选择网卡", "Network adapter"), 13., design::text),
                            label(selected, 12., design::muted).width(Length::Fill)
                        ]
                        .width(Length::Fill),
                        quick(
                            self.t("选择网卡", "Select adapter"),
                            Some(Message::Navigate(Page::Networks))
                        )
                    ]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                )
                .padding([7, 10]),
            )
            .push(
                container(
                    row![
                        column![
                            row![
                                label("1", 14., design::accent),
                                label(self.t("登录校园账号", "Campus account"), 13., design::text),
                            ]
                            .spacing(8)
                            .align_y(alignment::Vertical::Center),
                            label("", 12., design::muted),
                        ]
                        .width(Length::Fill),
                        item(
                            self.t("登录", "Sign in"),
                            (!self.busy && ready).then_some(Message::OpenQuickLogin),
                            ready
                        ),
                    ]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                )
                .padding([7, 10]),
            );
        container(
            container(steps)
                .width(Length::Fill.max(460))
                .style(design::panel),
        )
        .center(Length::Fill)
        .into()
    }

    fn identity<'a>(&'a self, s: &'a Snapshot) -> Panel<'a> {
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
            (self.t("连接受限", "Limited"), design::warning)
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
            if !s.health.health_probes.is_empty()
                && s.health
                    .health_probes
                    .iter()
                    .all(|p| p.outcome == ProbeOutcome::Timeout)
            {
                self.t(
                    "校园网已登录 · 外网检测超时",
                    "Signed in · Checks timed out",
                )
            } else {
                self.t(
                    "校园网已登录 · 外网检测未通过",
                    "Signed in · Site checks failed",
                )
            }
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
                    label(title, 17., ink),
                    label(iface, 12., design::text)
                        .width(Length::Fill)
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
        .style(move |theme| {
            let mut style = design::tint(ink, 0.12)(theme);
            style.border.radius = iced::border::top(design::get().card.radius - 1.);
            style
        });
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
                .style(design::danger_outline)
            } else {
                item(
                    if selected.is_some() {
                        self.t("用已存账号登录", "Use saved")
                    } else {
                        self.t("登录", "Sign in")
                    },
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
                    .map(|t| online_time(t, self.english()))
            )
        ];
        {
            metrics = metrics.push(gap()).push(val(
                self.t("余额", "Bal."),
                s.session.balance.map(|v| format!("¥{v:.2}")),
            ));
        }
        let metrics = container(metrics)
            .width(Length::Fill)
            .padding([5, 10])
            .style(design::chrome);
        body = body.push(metrics);
        let primary = if failed {
            link(self.t("管理账号", "Accounts"), Page::Accounts)
        } else if disconnected {
            link(self.t("选择网卡", "Select adapter"), Page::Networks)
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
        let bottom = row![
            quick(
                self.t("详情", "Details"),
                Some(Message::Navigate(Page::Status))
            ),
            quick(self.t("用量", "Usage"), Some(Message::Usage)),
            primary
        ]
        .spacing(5)
        .align_y(alignment::Vertical::Center);
        let scope = match (self.portable, s.scope) {
            (true, Scope::User) => self.t("便捷模式", "Portable"),
            (true, Scope::System) => self.t("便捷模式 · 系统后台", "Portable · Service"),
            (false, Scope::System) => self.t("系统后台", "Service"),
            (false, Scope::User) => self.t("个人后台", "Personal"),
        };
        let current = self.snapshot_current;
        let connection =
            text(scope)
                .size(12)
                .style(move |theme: &Theme| iced::widget::text::Style {
                    color: Some(if current {
                        design::success(theme).scale_alpha(0.68)
                    } else {
                        design::muted(theme)
                    }),
                });
        body = body
            .push(container(connection).padding([6, 10]))
            .push(grow())
            .push(App::rule(false));
        container(
            body.push(
                container(bottom)
                    .width(Length::Fill)
                    .center_y(FOOTER_HEIGHT)
                    .padding([0, 8])
                    .style(design::panel_footer),
            ),
        )
        .height(Length::Fill)
        .padding(1)
        .width(Length::Fill)
        .style(move |theme| {
            let mut style = design::panel_tone(theme, 4.);
            style.border.color = ink(theme).scale_alpha(0.30);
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
        let mut cards = s
            .interfaces
            .iter()
            .filter(|i| {
                !networks::is_loopback(i)
                    && (self.alternate_adapters || !networks::optional_adapter(s, i))
            })
            .collect::<Vec<_>>();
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
            let address = |caption: String, value: String| {
                iced::widget::mouse_area(label(caption, 12., design::muted))
                    .on_press(Message::CopyIp(value))
                    .interaction(mouse::Interaction::Pointer)
            };
            let info: Panel = if self.ips_revealed && !i.ipv4.is_empty() {
                let ip = i.ipv4[0].to_string();
                let mut line = row![address(ip.clone(), ip)].spacing(6);
                if let Some(dns) = i.dns.first() {
                    line = line.push(address(format!("DNS {dns}"), dns.to_string()));
                }
                line.into()
            } else {
                label(
                    i.ssid.clone().unwrap_or_else(|| {
                        if i.virtual_adapter {
                            self.t("虚拟网卡", "Virtual")
                        } else if i.wireless {
                            "Wi-Fi"
                        } else {
                            self.t("以太网", "Ethernet")
                        }
                        .into()
                    }),
                    12.,
                    design::muted,
                )
                .width(Length::Fill)
                .into()
            };
            body = body.push(column![
                networks::adapter_name(
                    &i.name,
                    SIDE_WIDTH - 2. * (PANEL_BORDER + BODY_INSET),
                    design::family_medium(),
                    13.,
                ),
                row![
                    container(info).width(Length::Fill),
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
                .spacing(6)
            ]);
        }
        section(
            self.t("网卡", "Adapters"),
            body.into(),
            quick(
                self.t("选择网卡", "Select adapter"),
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
                    format!("Network {passed}/3 OK")
                } else {
                    format!("网络 {passed}/3 正常")
                },
                12.,
                if passed == 3 {
                    design::success
                } else {
                    design::muted
                }
            ),
            gap(),
            label(
                s.health
                    .checked_at
                    .max(self.ipv6_health_for_view(s).ipv6_checked_at)
                    .map_or_else(
                        || self.t("暂无记录", "No result").into(),
                        |at| self.relative_time(Some(at))
                    ),
                12.,
                design::muted
            )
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
            body = body.push(probe_row(
                name,
                timing.map_or_else(|| "—".into(), |ms| format!("{ms} ms")),
                self.health_badge(health, detail, probe_badge_width(health, self.english())),
            ));
        }
        section(
            self.t("网络检测", "Network health"),
            body.push(self.browser_detection_entry()).into(),
            quick(
                self.t("诊断", "Diagnostics"),
                Some(Message::Navigate(Page::Diagnostics)),
            )
            .into(),
        )
    }

    fn account_panel<'a>(&'a self, s: &'a Snapshot) -> Panel<'a> {
        let mut body = column![].spacing(5);
        let mut accounts = s.accounts.iter().collect::<Vec<_>>();
        let online = |username: &str| {
            s.session.auth == AuthState::Authenticated
                && s.session.username.as_deref() == Some(username)
        };
        accounts.sort_by_key(|a| {
            (
                !online(&a.username),
                Some(&a.id) != s.settings.selected_account.as_ref(),
            )
        });
        for a in accounts.into_iter().take(3) {
            let selected = Some(&a.id) == s.settings.selected_account.as_ref();
            let active = online(&a.username);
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
            let target = SavedAccountTarget::capture(s, &a.id)
                .filter(|_| self.snapshot_current && !self.busy);
            let action: Panel =
                if selected && (active || s.session.auth != AuthState::Authenticated) {
                    container(label(self.t("已选", "Selected"), 12., design::success))
                        .padding([4, 8])
                        .into()
                } else {
                    item(
                        self.saved_account_action(active),
                        target.map(Message::SwitchAccount),
                        false,
                    )
                    .into()
                };
            body = body.push(
                row![
                    column![
                        name,
                        label(
                            if active {
                                self.t("已登录", "Online")
                            } else if selected && s.session.auth == AuthState::Authenticated {
                                self.t("已选", "Selected")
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
            let unavailable = s.credential_store_available == Some(false);
            body = body.push(label(
                if unavailable {
                    self.t("无法读取已保存账号", "Saved accounts unavailable")
                } else {
                    self.t("暂无已保存账号", "No saved accounts")
                },
                12.,
                if unavailable {
                    design::warning
                } else {
                    design::muted
                },
            ));
        }
        section(
            self.t("账号", "Accounts"),
            body.into(),
            row![
                quick(
                    self.t("添加校园账号", "Add account"),
                    (!self.busy && s.credential_store_available != Some(false))
                        .then_some(Message::AccountAdd)
                )
                .clip(true),
                quick(
                    self.t("管理账号", "Manage accounts"),
                    Some(Message::Navigate(Page::Accounts))
                )
                .clip(true)
            ]
            .spacing(6)
            .into(),
        )
    }

    pub(super) fn event_filters(&self) -> Panel<'_> {
        let tab = |all: bool, title: &'static str| {
            button(text(title).size(12))
                .padding([1, 5])
                .style(move |theme, status| {
                    let mut style = design::bare_button(theme, status);
                    style.text_color = if self.dashboard.show_all == all {
                        design::accent(theme)
                    } else {
                        design::muted(theme)
                    };
                    style
                })
                .on_press(Message::FilterEvents(all))
        };
        row![
            tab(false, self.t("异常", "Issues")),
            tab(true, self.t("完整", "All"))
        ]
        .spacing(2)
        .into()
    }
    fn event_panel(&self) -> Panel<'_> {
        let capacity = self.recent_event_capacity();
        let now = bitnet_core::now_secs();
        let mut body = column![].spacing(4);
        if self.dashboard.events.is_empty() {
            body = body.push(label(
                if self
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.history_available == Some(false))
                {
                    self.t("历史数据库不可用", "History unavailable")
                } else if self.dashboard.events_read.failed {
                    self.t("读取事件失败", "Events unavailable")
                } else if !self.dashboard.events_read.loaded {
                    self.t("加载中…", "Loading…")
                } else if !self.dashboard.show_all {
                    self.t("暂无异常", "No recent issues")
                } else {
                    self.t("暂无事件", "No recent events")
                },
                12.,
                design::muted,
            ));
        }
        for event in self.dashboard.events.iter().take(capacity) {
            let base = self.event_title(event);
            let title = match self.event_tag(event) {
                Some(tag) if !base.contains(tag) => format!("{base} · {tag}"),
                _ => base.to_owned(),
            };
            let dot_ink = event_ink(event);
            let stale = now.saturating_sub(event.at) >= 86400;
            let ink = if stale { design::muted } else { dot_ink };
            let dot = if dashboard::abnormal(event) {
                label("●", 10., dot_ink)
            } else {
                label("", 10., design::muted)
            };
            body = body.push(
                row![
                    dot.width(12),
                    label(title, 12., ink).width(Length::Fill),
                    label(self.relative_time(Some(event.at)), 12., design::muted)
                ]
                .spacing(4),
            );
        }
        panel_frame(
            row![
                label(
                    if self.dashboard.events_read.failed && !self.dashboard.events.is_empty() {
                        self.t("最近事件 · 更新延迟", "Recent events · Delayed")
                    } else {
                        self.t("最近事件", "Recent events")
                    },
                    14.,
                    design::text
                )
                .width(Length::Fill),
                self.event_filters()
            ]
            .align_y(alignment::Vertical::Center)
            .into(),
            body.into(),
            quick(
                self.t("软件日志", "Software log"),
                Some(Message::Navigate(Page::Logs)),
            )
            .into(),
            false,
        )
    }

    fn stats_panel(&self) -> Panel<'_> {
        let mut body = column![].spacing(7);
        if !self.supports_daily_statistics() {
            body = body.push(label(
                self.t(
                    "更新后台后可查看最近 24 小时统计",
                    "Update the engine for 24-hour statistics",
                ),
                12.,
                design::muted,
            ));
        } else if let Some(stats) = &self.statistics {
            let metric = |v: u64, title, ink: Ink| {
                column![
                    label(v.to_string(), 19., ink),
                    label(title, 12., design::muted)
                ]
                .width(Length::Fill)
            };
            body = body.push(row![
                metric(
                    stats.today_login_successes,
                    self.t("登录成功", "Sign-ins"),
                    design::success
                ),
                metric(
                    stats.today_reconnects,
                    self.t("重连成功", "Reconnects"),
                    if stats.today_reconnects > 0 {
                        design::warning
                    } else {
                        design::text
                    }
                )
            ]);
            let mut details = column![].spacing(1);
            for (name, value, warn) in [
                (
                    self.t("登录失败", "Failures"),
                    stats.today_login_failures.to_string(),
                    stats.today_login_failures > 0,
                ),
                (
                    self.t("中断", "Interruptions"),
                    stats.today_session_interruptions.to_string(),
                    stats.today_session_interruptions > 0,
                ),
                (
                    self.t("网络异常", "Health anomalies"),
                    stats.today_health_anomalies.to_string(),
                    stats.today_health_anomalies > 0,
                ),
                (
                    self.t("累计在线", "Online time"),
                    format_duration(stats.today_observed_online_seconds),
                    false,
                ),
            ] {
                details = details.push(row![
                    label(name, 12., design::muted).width(Length::Fill),
                    label(
                        value,
                        12.,
                        if warn { design::warning } else { design::text }
                    )
                    .width(Length::Fill)
                ]);
            }
            body = body.push(details);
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
        let actions = row![
            quick(
                self.t("统计详情", "Stats details"),
                Some(Message::Navigate(Page::Statistics)),
            ),
            quick(self.t("用量", "Usage"), Some(Message::Usage)),
        ]
        .spacing(5);
        section(
            if self.dashboard.stats_read.failed && self.statistics.is_some() {
                self.t("最近 24 小时统计 · 更新延迟", "24 h statistics · Delayed")
            } else {
                self.t("最近 24 小时统计", "Last 24 h statistics")
            },
            body.into(),
            actions.into(),
        )
    }
}

const FOOTER_HEIGHT: f32 = 36.;
enum Glyph {
    Expand,
    Collapse,
    Flip,
    FlipBack,
    Settings,
    Home,
}
impl Glyph {
    fn icon(self) -> Panel<'static> {
        iced::widget::canvas(self).width(16).height(16).into()
    }
}

impl iced::widget::canvas::Program<Message> for Glyph {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::{
            widget::canvas::{Frame, Path, Stroke},
            Point,
        };
        let mut frame = Frame::new(renderer, bounds.size());
        let n = bounds.width.min(bounds.height);
        let ink = if matches!(self, Self::FlipBack) || cursor.is_over(bounds) {
            design::accent(theme)
        } else {
            design::muted(theme).scale_alpha(0.68)
        };
        let arrow = Path::new(|p| {
            let pt = |x: f32, y: f32| Point::new(n * x / 24., n * y / 24.);
            match self {
                Self::Expand | Self::Collapse => {
                    let corners: &[(f32, f32, f32, f32)] = match self {
                        Self::Expand => &[
                            (21., 3., -1., 1.),
                            (3., 21., 1., -1.),
                            (3., 3., 1., 1.),
                            (21., 21., -1., -1.),
                        ],
                        _ => &[(10., 14., -1., 1.), (14., 10., 1., -1.)],
                    };
                    for &(x, y, dx, dy) in corners {
                        p.move_to(pt(x + 6. * dx, y));
                        p.line_to(pt(x, y));
                        p.line_to(pt(x, y + 6. * dy));
                        p.move_to(pt(x, y));
                        p.line_to(pt(x + 7. * dx, y + 7. * dy));
                    }
                }
                Self::Flip | Self::FlipBack => {
                    for (x, y, d) in [(21., 8., 1.), (3., 16., -1.)] {
                        p.move_to(pt(x - 18. * d, y));
                        p.line_to(pt(x, y));
                        p.line_to(pt(x - 4. * d, y - 4. * d));
                    }
                }
                Self::Settings => {
                    for (y, knob) in [(6., 9.), (12., 15.), (18., 7.)] {
                        p.move_to(pt(3., y));
                        p.line_to(pt(21., y));
                        p.move_to(pt(knob, y - 3.));
                        p.line_to(pt(knob, y + 3.));
                    }
                }
                Self::Home => {
                    for (x, y, w, h) in [
                        (3., 3., 7., 7.),
                        (14., 3., 7., 7.),
                        (3., 14., 7., 7.),
                        (14., 14., 7., 7.),
                    ] {
                        p.move_to(pt(x, y));
                        p.line_to(pt(x + w, y));
                        p.line_to(pt(x + w, y + h));
                        p.line_to(pt(x, y + h));
                        p.line_to(pt(x, y));
                    }
                }
            }
        });
        use iced::widget::canvas::{LineCap, LineJoin};
        frame.stroke(
            &arrow,
            Stroke::default()
                .with_color(ink)
                .with_width(2. * n / 24.)
                .with_line_cap(LineCap::Round)
                .with_line_join(LineJoin::Round),
        );
        vec![frame.into_geometry()]
    }
}

impl App {
    pub(super) fn event_title(&self, event: &bitnet_core::HistoryEvent) -> &'static str {
        match event.kind.as_str() {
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
            "health_recovered" => self.t("外网检测已恢复", "Site checks recovered"),
            "health_degraded" => match event
                .details
                .as_ref()
                .and_then(|d| d.pointer("/health/common_outcome"))
                .and_then(serde_json::Value::as_str)
            {
                Some("timeout") => self.t("外网检测超时", "Site checks timed out"),
                Some("unexpected_status") => self.t("HTTP 状态码不符", "Unexpected HTTP status"),
                Some("unexpected_body") => self.t("站点内容不符", "Unexpected site content"),
                Some("request_failed") => self.t("站点请求失败", "Site requests failed"),
                _ => self.t("外网检测未通过", "Site checks failed"),
            },
            "error" => self.t("后台异常", "Engine error"),
            _ => self.t("后台活动", "Engine activity"),
        }
    }
}

fn online_time(t: u64, en: bool) -> String {
    let (d, h, m) = if en {
        ("d", "h", "m")
    } else {
        ("天", "时", "分")
    };
    match t {
        0..3600 => format!("{}{m}", t / 60),
        3600..86400 => format!("{}{h}{}{m}", t / 3600, t / 60 % 60),
        _ => format!("{}{d}{}{h}", t / 86400, t / 3600 % 24),
    }
}

#[test]
fn dashboard_time_uses_two_adjacent_units() {
    for (seconds, zh, en) in [
        (0, "0分", "0m"),
        (3599, "59分", "59m"),
        (3600, "1时0分", "1h0m"),
        (86399, "23时59分", "23h59m"),
        (86400, "1天0时", "1d0h"),
    ] {
        assert_eq!(online_time(seconds, false), zh);
        assert_eq!(online_time(seconds, true), en);
    }
}
