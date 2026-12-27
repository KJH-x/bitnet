//! Headless layout preview for the proposed 0.3.0 shell.
//!
//! Prototype only: fixed-size panels rendered through the real iced backend so
//! the new "single panel / surrounding panels" structure can be reviewed.

#[path = "../activity.rs"]
mod activity;

use std::time::Duration;

use iced::{
    widget::{button, column, container, row, text, Space},
    window, Alignment, Background, Border, Color, Element, Font, Length, Shadow, Task, Theme,
};

const BG: Color = Color::from_rgb(0.078, 0.086, 0.102);
const SURFACE: Color = Color::from_rgb(0.106, 0.118, 0.137);
const CHROME: Color = Color::from_rgb(0.090, 0.102, 0.118);
const TEXT: Color = Color::from_rgb(0.906, 0.914, 0.925);
const MUTED: Color = Color::from_rgb(0.596, 0.635, 0.702);
const LINE: Color = Color::from_rgb(0.25, 0.29, 0.34);
const ACCENT: Color = Color::from_rgb(0.431, 0.545, 1.0);
const SUCCESS: Color = Color::from_rgb(0.235, 0.796, 0.573);
const WARN: Color = Color::from_rgb(0.961, 0.620, 0.357);
const DANGER: Color = Color::from_rgb(0.976, 0.439, 0.400);
const NEUTRAL: Color = Color::from_rgb(0.639, 0.702, 0.851);
const PAUSED: Color = Color::from_rgb(0.788, 0.741, 0.545);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    SingleOk,
    SingleWarn,
    SingleMixed,
    SingleErr,
    SingleAuthless,
    SingleBlocked,
    SinglePaused,
    SingleLongtext,
    SingleNarrow,
    SingleBusy,
    SingleStopping,
    SingleNotice,
    DashOk,
    DashWarn,
    DashMixed,
    DashEmpty,
    DashErr,
    DashProbeUnknown,
    Settings,
    SettingsUpdates,
    SettingsStates,
    SettingsAbsent,
    SettingsMaintenance,
    SettingsUnconfigured,
    Diag,
}

impl Screen {
    fn all() -> [Self; 25] {
        [
            Self::SingleOk,
            Self::SingleWarn,
            Self::SingleMixed,
            Self::SingleErr,
            Self::SingleAuthless,
            Self::SingleBlocked,
            Self::SinglePaused,
            Self::SingleLongtext,
            Self::SingleNarrow,
            Self::SingleBusy,
            Self::SingleStopping,
            Self::SingleNotice,
            Self::DashOk,
            Self::DashWarn,
            Self::DashMixed,
            Self::DashEmpty,
            Self::DashErr,
            Self::DashProbeUnknown,
            Self::Settings,
            Self::SettingsUpdates,
            Self::SettingsStates,
            Self::SettingsAbsent,
            Self::SettingsMaintenance,
            Self::SettingsUnconfigured,
            Self::Diag,
        ]
    }

    fn from_env() -> Self {
        match std::env::var("BITNET_PREVIEW_SCREEN").as_deref() {
            Ok("single-mixed") => Self::SingleMixed,
            Ok("single-warn") => Self::SingleWarn,
            Ok("single-err") => Self::SingleErr,
            Ok("single-authless") => Self::SingleAuthless,
            Ok("single-blocked") => Self::SingleBlocked,
            Ok("single-paused") => Self::SinglePaused,
            Ok("single-longtext") => Self::SingleLongtext,
            Ok("single-narrow") => Self::SingleNarrow,
            Ok("single-busy") => Self::SingleBusy,
            Ok("single-stopping") => Self::SingleStopping,
            Ok("single-notice") => Self::SingleNotice,
            Ok("dash-ok") => Self::DashOk,
            Ok("dash-warn") => Self::DashWarn,
            Ok("dash-mixed") => Self::DashMixed,
            Ok("dash-empty") => Self::DashEmpty,
            Ok("dash-err") => Self::DashErr,
            Ok("dash-probe-unknown") => Self::DashProbeUnknown,
            Ok("settings") => Self::Settings,
            Ok("settings-updates") => Self::SettingsUpdates,
            Ok("settings-states") => Self::SettingsStates,
            Ok("settings-absent") => Self::SettingsAbsent,
            Ok("settings-maintenance") => Self::SettingsMaintenance,
            Ok("settings-unconfigured") => Self::SettingsUnconfigured,
            Ok("diag") => Self::Diag,
            _ => Self::SingleOk,
        }
    }

    fn size(self) -> iced::Size {
        match self {
            Self::SingleNarrow => iced::Size::new(280.0, 224.0),
            Self::SingleOk | Self::SingleAuthless => iced::Size::new(320.0, 224.0),
            Self::SinglePaused => iced::Size::new(320.0, 224.0),
            Self::SingleBlocked => iced::Size::new(320.0, 270.0),
            Self::SingleBusy | Self::SingleStopping => iced::Size::new(320.0, 224.0),
            Self::SingleWarn | Self::SingleMixed | Self::SingleErr => iced::Size::new(320.0, 270.0),
            Self::SingleLongtext => iced::Size::new(320.0, 270.0),
            Self::SingleNotice => iced::Size::new(320.0, 262.0),
            Self::DashEmpty => iced::Size::new(320.0, 286.0),
            Self::DashOk
            | Self::DashWarn
            | Self::DashMixed
            | Self::DashErr
            | Self::DashProbeUnknown => iced::Size::new(860.0, 480.0),
            Self::Settings
            | Self::SettingsUpdates
            | Self::SettingsStates
            | Self::SettingsAbsent
            | Self::SettingsMaintenance
            | Self::SettingsUnconfigured => iced::Size::new(520.0, 470.0),
            Self::Diag => iced::Size::new(520.0, 400.0),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::SingleOk => "single-ok",
            Self::SingleWarn => "single-warn",
            Self::SingleMixed => "single-mixed",
            Self::SingleErr => "single-err",
            Self::SingleAuthless => "single-authless",
            Self::SingleBlocked => "single-blocked",
            Self::SinglePaused => "single-paused",
            Self::SingleLongtext => "single-longtext",
            Self::SingleNarrow => "single-narrow",
            Self::SingleBusy => "single-busy",
            Self::SingleStopping => "single-stopping",
            Self::SingleNotice => "single-notice",
            Self::DashOk => "dash-ok",
            Self::DashWarn => "dash-warn",
            Self::DashMixed => "dash-mixed",
            Self::DashEmpty => "dash-empty",
            Self::DashErr => "dash-err",
            Self::DashProbeUnknown => "dash-probe-unknown",
            Self::Settings => "settings",
            Self::SettingsUpdates => "settings-updates",
            Self::SettingsStates => "settings-states",
            Self::SettingsAbsent => "settings-absent",
            Self::SettingsMaintenance => "settings-maintenance",
            Self::SettingsUnconfigured => "settings-unconfigured",
            Self::Diag => "diag",
        }
    }
}

#[derive(Debug, Clone)]
enum Msg {
    QuickCheck,
    TogglePanel,
    Privacy,
    Open(Screen),
    Back,
    Tick,
    Shot(window::Screenshot),
}

struct Preview {
    screen: Screen,
    requested: bool,
    counterpart: Option<Screen>,
    previous: Option<Screen>,
    capture: bool,
    masked: bool,
}

fn family() -> Font {
    Font {
        family: iced::font::Family::Name("BitNet Han Sans SC"),
        ..Font::DEFAULT
    }
}

fn mono() -> Font {
    Font::MONOSPACE
}

fn t(value: impl Into<String>, size: f32, color: Color) -> Element<'static, Msg> {
    let value: String = value.into();
    text(value)
        .size(size)
        .font(family())
        .style(move |_| iced::widget::text::Style { color: Some(color) })
        .into()
}

fn tm(value: impl Into<String>, size: f32, color: Color) -> Element<'static, Msg> {
    let value: String = value.into();
    text(value)
        .size(size)
        .font(mono())
        .style(move |_| iced::widget::text::Style { color: Some(color) })
        .into()
}

fn t_bold(value: impl Into<String>, size: f32, color: Color) -> Element<'static, Msg> {
    let value: String = value.into();
    text(value)
        .size(size)
        .font(Font {
            family: iced::font::Family::Name("BitNet Han Sans SC Medium"),
            ..Font::DEFAULT
        })
        .style(move |_| iced::widget::text::Style { color: Some(color) })
        .into()
}

fn fill_spacer() -> Element<'static, Msg> {
    Space::new().width(Length::Fill).into()
}

fn bar_vertical(width: f32, height: f32, color: Color) -> Element<'static, Msg> {
    container(
        Space::new()
            .width(Length::Fixed(width))
            .height(Length::Fixed(height)),
    )
    .style(move |_| container::Style {
        background: Some(Background::Color(color)),
        ..container::Style::default()
    })
    .into()
}

fn dot(color: Color) -> Element<'static, Msg> {
    container(
        Space::new()
            .width(Length::Fixed(6.0))
            .height(Length::Fixed(6.0)),
    )
    .style(move |_| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            color,
            width: 0.0,
            radius: 3.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn surface_style() -> container::Style {
    container::Style {
        background: Some(Background::Color(SURFACE)),
        border: Border {
            color: LINE,
            width: 1.0,
            radius: 6.0.into(),
        },
        ..container::Style::default()
    }
}

fn card<'a>(content: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
    container(content).style(|_| surface_style()).into()
}

fn anchor_card<'a>(content: impl Into<Element<'a, Msg>>) -> Element<'a, Msg> {
    container(content)
        .padding(1.5)
        .style(|_| container::Style {
            background: Some(Background::Color(SURFACE)),
            border: Border {
                color: ACCENT,
                width: 1.5,
                radius: 6.0.into(),
            },
            shadow: Shadow {
                color: Color { a: 0.18, ..ACCENT },
                offset: iced::Vector::new(0.0, 4.0),
                blur_radius: 12.0,
            },
            ..container::Style::default()
        })
        .into()
}

fn panel_head<'a>(title: &'a str, meta: Element<'a, Msg>) -> Element<'a, Msg> {
    container(
        row![t_bold(title, 13.0, TEXT), fill_spacer(), meta]
            .align_y(Alignment::Center)
            .spacing(6),
    )
    .padding([5.0, 10.0])
    .style(|_| container::Style {
        background: Some(Background::Color(CHROME)),
        border: Border {
            color: LINE,
            width: 1.0,
            radius: iced::border::Radius {
                top_left: 5.0,
                top_right: 5.0,
                bottom_left: 0.0,
                bottom_right: 0.0,
            },
        },
        ..container::Style::default()
    })
    .into()
}

fn pill<'a>(label: &'a str, active: bool) -> Element<'a, Msg> {
    let (fg, bg, border) = if active {
        (
            Color::from_rgb(0.86, 0.9, 1.0),
            Color::from_rgb(0.14, 0.19, 0.32),
            ACCENT,
        )
    } else {
        (TEXT, Color::from_rgb(0.12, 0.14, 0.18), LINE)
    };
    container(t(label, 12.0, fg))
        .padding([2.0, 6.0])
        .style(move |_| container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: border,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn nav(label: &'static str, msg: Msg) -> Element<'static, Msg> {
    button(t(label, 12.0, TEXT))
        .padding([3, 7])
        .style(|_, state| Btn::Normal.style(state))
        .on_press(msg)
        .into()
}

fn action<'a>(label: &'a str, kind: Btn) -> Element<'a, Msg> {
    button(t(label, 12.0, kind.text()))
        .padding([3.0, 8.0])
        .style(move |_, status| kind.style(status))
        .into()
}

fn action_disabled<'a>(label: &'a str) -> Element<'a, Msg> {
    button(t(label, 12.0, Color { a: 0.65, ..MUTED }))
        .padding([3.0, 8.0])
        .style(|_, _| button::Style {
            background: Some(Background::Color(Color::from_rgb(0.10, 0.11, 0.13))),
            text_color: Color { a: 0.65, ..MUTED },
            border: Border {
                color: LINE,
                width: 1.0,
                radius: 4.0.into(),
            },
            shadow: Shadow::default(),
            snap: false,
        })
        .into()
}

fn disabled<'a>(label: &'a str) -> Element<'a, Msg> {
    container(t(label, 12.0, Color { a: 0.65, ..MUTED }))
        .padding([3.0, 8.0])
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgb(0.1, 0.11, 0.13))),
            border: Border {
                color: LINE,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

#[derive(Clone, Copy)]
enum Btn {
    Normal,
    Primary,
    Warn,
    Danger,
}

impl Btn {
    fn text(self) -> Color {
        match self {
            Self::Normal => TEXT,
            Self::Primary => Color::from_rgb(0.04, 0.06, 0.1),
            Self::Warn | Self::Danger => Color::from_rgb(0.08, 0.08, 0.09),
        }
    }

    fn style(self, status: button::Status) -> button::Style {
        let base = match self {
            Self::Normal => (Color::from_rgb(0.125, 0.145, 0.18), LINE),
            Self::Primary => (ACCENT, ACCENT),
            Self::Warn => (WARN, WARN),
            Self::Danger => (DANGER, DANGER),
        };
        let (bg, border) = match status {
            button::Status::Hovered => (lighten(base.0, 1.12), base.1),
            button::Status::Pressed => (lighten(base.0, 0.9), base.1),
            _ => base,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: self.text(),
            border: Border {
                color: border,
                width: 1.0,
                radius: 4.0.into(),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

fn lighten(color: Color, factor: f32) -> Color {
    Color::from_rgb(
        (color.r * factor).min(1.0),
        (color.g * factor).min(1.0),
        (color.b * factor).min(1.0),
    )
}

fn bar(right: Element<'static, Msg>) -> Element<'static, Msg> {
    let strip = container(
        row![
            row![
                t_bold("BitNet", 15.0, TEXT),
                container(t("0.3", 12.0, MUTED)).padding(iced::Padding::default().top(2)),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
            fill_spacer(),
            right,
        ]
        .align_y(Alignment::Center)
        .spacing(4),
    )
    .center_y(36.0)
    .padding([0.0, 6.0])
    .style(|_| container::Style {
        background: Some(Background::Color(CHROME)),
        ..container::Style::default()
    });
    let divider = container(
        container(Space::new().width(Length::Fill).height(Length::Fixed(1.0))).style(|_| {
            container::Style {
                background: Some(Background::Color(LINE)),
                ..container::Style::default()
            }
        }),
    )
    .padding([0.0, 6.0]);
    column![strip, divider].into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Ok,
    Warn,
    Err,
    Neutral,
    Paused,
    Busy,
}

fn tone_colors(tone: Tone) -> (Color, Color, Color) {
    match tone {
        Tone::Ok => (
            Color::from_rgb(0.07, 0.19, 0.15),
            Color::from_rgb(0.12, 0.29, 0.23),
            SUCCESS,
        ),
        Tone::Warn => (
            Color::from_rgb(0.21, 0.15, 0.08),
            Color::from_rgb(0.38, 0.27, 0.14),
            WARN,
        ),
        Tone::Err => (
            Color::from_rgb(0.22, 0.10, 0.10),
            Color::from_rgb(0.36, 0.15, 0.15),
            DANGER,
        ),
        Tone::Neutral => (
            Color::from_rgb(0.10, 0.13, 0.19),
            Color::from_rgb(0.18, 0.23, 0.33),
            NEUTRAL,
        ),
        Tone::Paused => (
            Color::from_rgb(0.16, 0.15, 0.10),
            Color::from_rgb(0.28, 0.26, 0.17),
            PAUSED,
        ),
        Tone::Busy => (
            Color::from_rgb(0.09, 0.12, 0.20),
            Color::from_rgb(0.17, 0.24, 0.40),
            ACCENT,
        ),
    }
}

fn status_header(
    tone: Tone,
    title: &'static str,
    ssid: &'static str,
    micro: &'static str,
) -> Element<'static, Msg> {
    let (bg, line, main) = tone_colors(tone);
    let header = container(
        column![
            row![
                t_bold(title, 18.0, main),
                fill_spacer(),
                t(ssid, 12.0, TEXT),
            ]
            .align_y(Alignment::Center)
            .spacing(6),
            t(micro, 12.0, Color { a: 0.9, ..TEXT }),
        ]
        .spacing(3),
    )
    .padding([9.0, 10.0])
    .style(move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: Border {
            color: line,
            width: 1.0,
            radius: iced::border::Radius {
                top_left: 5.0,
                top_right: 5.0,
                bottom_left: 0.0,
                bottom_right: 0.0,
            },
        },
        ..container::Style::default()
    })
    .into();
    activity::divider(header, tone == Tone::Busy, main)
}

struct Fix<'a> {
    tone: Tone,
    title: &'a str,
    body: &'a str,
    action: &'a str,
    target: Option<Msg>,
}

fn degraded_summary(mixed: bool) -> &'static str {
    if mixed {
        "校园网已登录 · 双栈检测失败"
    } else {
        "校园网已登录 · IPv6 超时"
    }
}

fn recovery_strip(mixed: bool) -> Fix<'static> {
    let (title, body, action) = if mixed {
        ("IPv4 和 IPv6 均可单独访问", "重新检查双栈连接", "重新检测")
    } else {
        ("检查 IPv6 地址和路由", "需要时续租当前网卡地址", "尝试修复")
    };
    Fix {
        tone: Tone::Warn,
        title,
        body,
        action,
        target: Some(Msg::QuickCheck),
    }
}

fn fix_strip(fix: Fix<'static>) -> Element<'static, Msg> {
    let (_, border, label) = tone_colors(fix.tone);
    let kind = if fix.tone == Tone::Warn {
        Btn::Warn
    } else {
        Btn::Danger
    };
    container(
        row![
            bar_vertical(3.0, 30.0, label),
            column![t_bold(fix.title, 12.0, label), t(fix.body, 12.0, TEXT)].spacing(2),
            fill_spacer(),
            button(t(fix.action, 12.0, kind.text()))
                .padding([3, 8])
                .style(move |_, status| kind.style(status))
                .on_press_maybe(fix.target),
        ]
        .align_y(Alignment::Center)
        .spacing(8),
    )
    .padding([6.0, 8.0])
    .style(move |_| container::Style {
        background: Some(Background::Color(Color::from_rgb(0.105, 0.115, 0.135))),
        border: Border {
            color: border,
            width: 1.0,
            radius: 4.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn account_strip(
    account: Option<(&'static str, &'static str)>,
    note: Option<&'static str>,
    buttons: Vec<Element<'static, Msg>>,
    stacked: bool,
    masked: bool,
) -> Element<'static, Msg> {
    let (id, sub) = match account {
        Some((id, sub)) => (
            t_bold(id, 13.0, TEXT),
            t(if masked { "自动认证已暂停" } else { sub }, 12.0, MUTED),
        ),
        None => (
            t_bold("未添加账号", 13.0, MUTED),
            t("登录后可按需保存", 12.0, MUTED),
        ),
    };
    let mut info = column![id, sub].spacing(1).width(Length::Fill);
    if let Some(note) = note {
        info = info.push(t(note, 12.0, DANGER));
    }
    let content: Element<'static, Msg> = if stacked {
        column![info, row(buttons).spacing(4)].spacing(6).into()
    } else {
        row![info, row(buttons).spacing(4)]
            .align_y(Alignment::Center)
            .spacing(6)
            .into()
    };
    container(content)
        .padding([7.0, 10.0])
        .style(|_| container::Style {
            background: Some(Background::Color(SURFACE)),
            border: Border {
                color: LINE,
                width: 1.0,
                radius: 0.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn stats_line(tone: Tone, narrow: bool, empty: bool) -> Element<'static, Msg> {
    let color = if tone == Tone::Paused || tone == Tone::Neutral {
        MUTED
    } else {
        TEXT
    };
    let item = move |label: &'static str, value: &'static str| {
        row![t(label, 12.0, MUTED), t_bold(value, 12.0, color)]
            .spacing(3)
            .align_y(Alignment::Center)
    };
    let (traffic, online, balance) = if empty {
        ("—", "—", "—")
    } else {
        ("14.2 GB", if narrow { "42h" } else { "42h 18m" }, "¥36.50")
    };
    let mut line = row![item("流量", traffic), fill_spacer()];
    line = line.push(item("在线", online));
    if !narrow {
        line = line.push(fill_spacer());
        line = line.push(item("余额", balance));
    }
    container(line.align_y(Alignment::Center))
        .padding([6.0, 10.0])
        .style(|_| container::Style {
            background: Some(Background::Color(BG)),
            border: Border {
                color: LINE,
                width: 1.0,
                ..Default::default()
            },
            ..container::Style::default()
        })
        .into()
}

fn footer(
    left: &'static str,
    link: &'static str,
    trailing: Option<Element<'static, Msg>>,
) -> Element<'static, Msg> {
    container(
        row![
            t(left, 12.0, MUTED),
            fill_spacer(),
            trailing.unwrap_or_else(|| if matches!(link, "查看设置" | "打开设置") {
                nav(link, Msg::Open(Screen::Settings))
            } else {
                t(link, 12.0, Color::from_rgb(0.55, 0.68, 1.0))
            }),
        ]
        .align_y(Alignment::Center)
        .spacing(6),
    )
    .center_y(34)
    .padding([0.0, 10.0])
    .style(|_| container::Style {
        background: Some(Background::Color(SURFACE)),
        border: Border {
            color: LINE,
            width: 1.0,
            radius: iced::border::Radius {
                top_left: 0.0,
                top_right: 0.0,
                bottom_left: 5.0,
                bottom_right: 5.0,
            },
        },
        ..container::Style::default()
    })
    .into()
}

struct Single {
    tone: Tone,
    title: &'static str,
    ssid: &'static str,
    micro: &'static str,
    fix: Option<Fix<'static>>,
    account: Option<(&'static str, &'static str)>,
    note: Option<&'static str>,
    buttons: Vec<Element<'static, Msg>>,
    footer_left: &'static str,
    footer_link: &'static str,
    trailing: Option<Element<'static, Msg>>,
    notice: Option<&'static str>,
    masked: bool,
    stacked: bool,
    narrow: bool,
}

fn single(s: Single) -> Element<'static, Msg> {
    let mut body = column![status_header(s.tone, s.title, s.ssid, s.micro)].spacing(0);
    if let Some(fix) = s.fix {
        body = body.push(fix_strip(fix));
    }
    let buttons = s.buttons;
    body = body.push(account_strip(
        s.account, s.note, buttons, s.stacked, s.masked,
    ));
    body = body.push(stats_line(
        s.tone,
        s.narrow,
        s.account.is_none() || s.tone == Tone::Err,
    ));
    body = body.push(footer(s.footer_left, s.footer_link, s.trailing));
    let mut shell = column![bar(row![
        nav("诊断", Msg::Open(Screen::Diag)),
        if s.account.is_none() {
            Space::new().into()
        } else {
            nav("看板", Msg::TogglePanel)
        },
        nav("设置", Msg::Open(Screen::Settings))
    ]
    .align_y(Alignment::Center)
    .spacing(5)
    .into())];
    if let Some(notice) = s.notice {
        shell = shell.push(
            container(
                row![bar_vertical(3.0, 26.0, DANGER), t(notice, 12.0, DANGER)]
                    .align_y(Alignment::Center)
                    .spacing(8),
            )
            .width(Length::Fill)
            .padding([6.0, 10.0])
            .style(|_| container::Style {
                background: Some(Background::Color(Color::from_rgb(0.24, 0.11, 0.11))),
                ..container::Style::default()
            }),
        );
    }
    shell
        .push(container(body).padding(6.0))
        .height(Length::Fill)
        .into()
}

fn single_scene(screen: Screen) -> Element<'static, Msg> {
    let base = |tone, title, ssid, micro| Single {
        tone,
        title,
        ssid,
        micro,
        fix: None,
        account: Some(("1120230418", "自动认证运行中")),
        note: None,
        buttons: vec![action("切换", Btn::Normal), action("注销", Btn::Normal)],
        footer_left: "后台运行中 · 10 秒前",
        footer_link: "立即检测",
        trailing: None,
        notice: None,
        masked: false,
        stacked: false,
        narrow: false,
    };
    match screen {
        Screen::SingleOk => single(base(
            Tone::Ok,
            "已连接",
            "BIT-Web · en0",
            "校园网已登录 · 互联网可用",
        )),
        Screen::SingleWarn | Screen::SingleMixed => {
            let mixed = screen == Screen::SingleMixed;
            single(Single {
                fix: Some(recovery_strip(mixed)),
                footer_left: "后台运行中 · 刚刚",
                footer_link: "查看设置",
                ..base(
                    Tone::Warn,
                    "连接受限",
                    "BIT-Web · en0",
                    degraded_summary(mixed),
                )
            })
        }
        Screen::SingleErr => single(Single {
            fix: Some(Fix {
                tone: Tone::Err,
                title: "当前网卡未连接",
                body: "可改用其他已连接的网卡",
                action: "切换网卡",
                target: None,
            }),
            account: Some(("1120230418", "等待网络恢复")),
            buttons: vec![action_disabled("重新认证")],
            footer_left: "后台运行中 · 已暂停",
            footer_link: "重新检测",
            ..base(
                Tone::Err,
                "无法连接",
                "en0 无链路",
                "请先连接 Wi-Fi 或插入网线",
            )
        }),
        Screen::SingleAuthless => single(Single {
            account: None,
            buttons: vec![action("登录", Btn::Primary)],
            footer_left: "未登录 · 个人模式",
            footer_link: "选择网络",
            ..base(
                Tone::Neutral,
                "未认证",
                "BIT-web · en0",
                "校园网未登录 · 互联网可用",
            )
        }),
        Screen::SingleBlocked => single(Single {
            fix: Some(Fix {
                tone: Tone::Err,
                title: "请检查账号和密码",
                body: "也可以使用其他账号登录",
                action: "更换账号",
                target: None,
            }),
            account: Some(("1120230418", "自动认证已暂停")),
            buttons: vec![action("修改密码", Btn::Normal)],
            footer_left: "后台运行中 · 已暂停",
            footer_link: "重新检测",
            ..base(
                Tone::Err,
                "登录失败",
                "BIT-Web · en0",
                "账号 1120230418 · 密码错误",
            )
        }),
        Screen::SinglePaused => single(Single {
            account: Some(("1120230418", "自动认证已暂停")),

            buttons: vec![action("恢复", Btn::Primary), disabled("切换")],
            footer_left: "已暂停 · 由用户发起",
            footer_link: "查看设置",
            trailing: None,
            ..base(Tone::Paused, "已暂停", "BIT-Web · en0", "当前连接保持在线")
        }),
        Screen::SingleLongtext => single(Single {
            ssid: "BIT-Web · Wi-Fi 6E (en0)",
            micro: "已登录校园网 · 请核对网关",
            stacked: true,
            account: Some(("1120230418", "自动认证运行中 · 上次成功 2 分钟前")),
            note: Some("网关已变更为 10.0.0.55，请确认网络"),
            footer_left: "后台运行中 · 3 分钟前更新",
            footer_link: "查看详细诊断与事件",
            trailing: Some(t("事件 128", 12.0, MUTED)),
            ..base(Tone::Ok, "已连接", "BIT-Web · en0", "")
        }),
        Screen::SingleNarrow => single(Single {
            ssid: "BIT-Web",
            micro: "校园网已登录",
            buttons: vec![action("切换", Btn::Normal)],
            footer_link: "检测",
            narrow: true,
            ..base(Tone::Ok, "已连接", "BIT-Web", "")
        }),
        Screen::SingleBusy => single(Single {
            account: Some(("1120230418", "正在登录校园网")),
            buttons: vec![action_disabled("登录"), action_disabled("取消")],
            footer_left: "正在处理 · 请稍候",
            footer_link: "查看详情",
            ..base(
                Tone::Busy,
                "认证中",
                "BIT-Web · en0",
                "正在登录 · 已等待 3 秒",
            )
        }),
        Screen::SingleStopping => single(Single {
            account: Some(("1120230418", "等待系统后台停止")),
            buttons: vec![action_disabled("停止"), action_disabled("取消")],
            footer_left: "正在停止 · 1s",
            footer_link: "查看详情",
            ..base(
                Tone::Busy,
                "正在停止",
                "系统后台 · BitNet",
                "个人引擎保持运行",
            )
        }),
        Screen::SingleNotice => single(Single {
            notice: Some("账号保存失败，请检查系统设置后重试"),
            account: Some(("1120230418", "自动认证运行中")),
            masked: true,
            buttons: vec![action("重试", Btn::Primary)],
            footer_left: "后台运行中 · 刚刚",
            footer_link: "打开设置",
            ..base(
                Tone::Neutral,
                "未保存账号",
                "BIT-Web · en0",
                "当前网络连接正常",
            )
        }),
        _ => single(base(
            Tone::Ok,
            "已连接",
            "BIT-Web · en0",
            "校园网已登录 · 互联网可用",
        )),
    }
}

fn nic_row(
    name: &'static str,
    detail: &'static str,
    active: bool,
    right: Element<'static, Msg>,
) -> Element<'static, Msg> {
    let title = t_bold(name, 13.0, if active { TEXT } else { MUTED });
    let content = row![
        column![
            title,
            t(
                detail,
                12.0,
                if active {
                    MUTED
                } else {
                    Color::from_rgb(0.42, 0.46, 0.52)
                }
            )
        ]
        .spacing(1),
        fill_spacer(),
        right,
    ]
    .align_y(Alignment::Center)
    .spacing(6);
    let mut line = row![].spacing(0);
    if active {
        line = line.push(bar_vertical(3.0, 46.0, ACCENT));
    }
    line = line.push(
        container(content)
            .padding([6.0, if active { 7.0 } else { 10.0 }])
            .width(Length::Fill),
    );
    container(line)
        .style(move |_| container::Style {
            background: Some(Background::Color(if active {
                Color::from_rgb(0.095, 0.12, 0.19)
            } else {
                SURFACE
            })),
            border: Border {
                color: LINE,
                width: 1.0,
                radius: 0.0.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn probe_pill(label: &'static str, value: &'static str, tone: Tone) -> Element<'static, Msg> {
    let (bg, _, color) = tone_colors(tone);
    let alert = matches!(tone, Tone::Warn | Tone::Err);
    container(
        row![
            row![dot(color), t(label, 12.0, TEXT)]
                .spacing(5)
                .align_y(Alignment::Center),
            fill_spacer(),
            t_bold(value, 12.0, if alert { color } else { TEXT }),
        ]
        .align_y(Alignment::Center)
        .spacing(4),
    )
    .padding([6.0, 7.0])
    .style(move |_| container::Style {
        background: Some(Background::Color(if alert { bg } else { BG })),
        border: Border {
            color: LINE,
            width: 0.0,
            radius: 4.0.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn timeline_node(
    time: &'static str,
    body: &'static str,
    tone: Tone,
    last: bool,
) -> Element<'static, Msg> {
    let (_, _, color) = tone_colors(tone);
    let rail = container(
        Space::new()
            .width(Length::Fixed(1.0))
            .height(Length::Fixed(if last { 5.0 } else { 14.0 })),
    )
    .style(move |_| container::Style {
        background: Some(Background::Color(if last {
            Color::TRANSPARENT
        } else {
            LINE
        })),
        ..container::Style::default()
    });
    row![
        column![Space::new().height(5), dot(color), rail]
            .spacing(2)
            .align_x(Alignment::Center),
        t(time, 12.0, MUTED),
        t(body, 12.0, TEXT),
    ]
    .spacing(6)
    .align_y(Alignment::Start)
    .into()
}

fn panel_actions(items: Vec<(&'static str, Btn)>) -> Element<'static, Msg> {
    action_bar(items, None)
}

fn action_bar(items: Vec<(&'static str, Btn)>, target: Option<Msg>) -> Element<'static, Msg> {
    let cells = items
        .into_iter()
        .map(|(label, kind)| {
            container(
                button(container(t(label, 12.0, kind.text())).center_x(Length::Fill))
                    .width(Length::Fill)
                    .on_press_maybe(target.clone())
                    .padding([3.0, 8.0])
                    .style(move |_, status| kind.style(status)),
            )
            .width(Length::Fill)
            .into()
        })
        .collect::<Vec<Element<'static, Msg>>>();
    container(row(cells).spacing(6).align_y(Alignment::Center))
        .padding([6.0, 10.0])
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgb(0.095, 0.105, 0.125))),
            border: Border {
                color: LINE,
                width: 1.0,
                radius: iced::border::Radius {
                    top_left: 0.0,
                    top_right: 0.0,
                    bottom_left: 5.0,
                    bottom_right: 5.0,
                },
            },
            ..container::Style::default()
        })
        .into()
}

struct Dash {
    warn: bool,
    mixed: bool,
    empty: bool,
    err: bool,
    unknown: bool,
}

fn dashboard(d: Dash, masked: bool) -> Element<'static, Msg> {
    if d.empty {
        let step = |number, title, hint, label, target: Option<Msg>| {
            let active = target.is_some();
            let kind = if active { Btn::Primary } else { Btn::Normal };
            let color = if active { kind.text() } else { MUTED };
            container(
                row![
                    t_bold(number, 15.0, if active { ACCENT } else { MUTED }),
                    column![
                        t_bold(title, 13.0, if active { TEXT } else { MUTED }),
                        t(hint, 12.0, MUTED)
                    ]
                    .spacing(3)
                    .width(Length::Fill),
                    button(container(t(label, 12.0, color)).center_x(Length::Fill))
                        .width(78)
                        .padding([4, 6])
                        .on_press_maybe(target)
                        .style(move |_, state| kind.style(state))
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([11, 10])
        };
        let start = card(column![
            status_header(
                Tone::Neutral,
                "连接校园网",
                "首次使用",
                "先连接校园网络，再登录校园账号。"
            ),
            step(
                "01",
                "连接 Wi-Fi 或插入网线",
                "尚未检测到网络",
                "检查连接",
                Some(Msg::Open(Screen::Diag))
            ),
            step("02", "登录校园账号", "联网后即可登录", "登录账号", None),
            step("03", "自动登录（可选）", "仅在信任的网络生效", "设置", None)
        ]);
        return column![
            bar(nav("服务与设置", Msg::Open(Screen::Settings))),
            container(start).padding(6)
        ]
        .into();
    }
    let unknown = d.unknown;
    let adapter_rows: Element<'static, Msg> = if d.err {
        column![nic_row(
            "en0",
            "无链路 · 未分配网关",
            false,
            tm("—", 12.0, MUTED)
        )]
        .into()
    } else {
        column![
            nic_row(
                if d.unknown {
                    "Wi-Fi 6E (en0 · 长名称测试)"
                } else {
                    "Wi-Fi (en0)"
                },
                if masked {
                    "IP 与 DNS 已隐藏"
                } else {
                    "10.62.14.88 · DNS 10.0.0.1"
                },
                true,
                pill("当前", true),
            ),
            nic_row(
                "USB Eth (en7)",
                "请插入网线",
                false,
                t("未连接", 12.0, MUTED)
            ),
            nic_row("utun4", "虚拟网卡", false, t("已忽略", 12.0, MUTED)),
        ]
        .into()
    };
    let adapters = card(column![
        panel_head("网卡", t("规则 3", 12.0, Color::from_rgb(0.55, 0.68, 1.0))),
        adapter_rows,
        panel_actions(vec![("备选网卡", Btn::Normal), ("编辑规则", Btn::Normal)]),
    ]);

    let internet = if d.err {
        ("超时", Tone::Err)
    } else if unknown {
        ("—", Tone::Neutral)
    } else {
        ("18 ms", Tone::Ok)
    };
    let dns = if d.err {
        ("失败", Tone::Err)
    } else if unknown {
        ("—", Tone::Neutral)
    } else {
        ("6 ms", Tone::Ok)
    };
    let ipv6 = if d.err {
        ("不可用", Tone::Err)
    } else if unknown {
        ("—", Tone::Neutral)
    } else if d.warn {
        ("超时", Tone::Warn)
    } else {
        ("正常", Tone::Ok)
    };
    let dual = if d.err {
        ("失败", Tone::Err)
    } else if unknown {
        ("—", Tone::Neutral)
    } else if d.warn {
        ("不完整", Tone::Warn)
    } else if d.mixed {
        ("失败", Tone::Err)
    } else {
        ("通过", Tone::Ok)
    };
    let probes = container(
        column![
            panel_head(
                "网络检测",
                t(
                    if unknown {
                        "等待检测"
                    } else if d.err {
                        "上次检测"
                    } else {
                        "10 秒前"
                    },
                    12.0,
                    MUTED
                )
            ),
            container(t_bold(
                if d.err {
                    "IPv4 和 IPv6 均已断开"
                } else if unknown {
                    "等待检测结果"
                } else if d.warn {
                    "IPv4 仍可上网"
                } else if d.mixed {
                    "双栈连接异常"
                } else {
                    "全部 6 项检测通过"
                },
                13.0,
                if d.warn || d.mixed {
                    WARN
                } else if d.err {
                    DANGER
                } else if unknown {
                    MUTED
                } else {
                    SUCCESS
                }
            ))
            .padding([5, 10]),
            container(
                column![
                    row![
                        probe_pill("互联网", internet.0, internet.1),
                        probe_pill("DNS", dns.0, dns.1),
                    ]
                    .spacing(5),
                    row![
                        probe_pill("IPv6", ipv6.0, ipv6.1),
                        probe_pill("双栈", dual.0, dual.1),
                    ]
                    .spacing(5),
                    row![
                        probe_pill(
                            "教育网",
                            if d.err || unknown { "—" } else { "24 ms" },
                            if d.err || unknown {
                                Tone::Neutral
                            } else {
                                Tone::Ok
                            }
                        ),
                        probe_pill(
                            "大包",
                            if d.err || unknown { "—" } else { "1280 B" },
                            if d.err || unknown {
                                Tone::Neutral
                            } else {
                                Tone::Ok
                            }
                        ),
                    ]
                    .spacing(5),
                ]
                .spacing(5),
            )
            .padding([6.0, 10.0]),
            Space::new().height(Length::Fill),
            action_bar(
                vec![("查看诊断报告", Btn::Normal)],
                Some(Msg::Open(Screen::Diag))
            ),
        ]
        .height(Length::Fill),
    )
    .height(Length::Fill)
    .style(|_| surface_style());
    let left = column![adapters, probes]
        .spacing(6)
        .width(Length::Fixed(262.0))
        .height(Length::Fill);

    let (tone, title, micro) = if d.err {
        (Tone::Err, "无法连接", "请先连接 Wi-Fi 或插入网线")
    } else if d.warn || d.mixed {
        (Tone::Warn, "连接受限", degraded_summary(d.mixed))
    } else if d.unknown {
        (Tone::Busy, "正在检测", "校园网已登录 · 检查网络连接")
    } else {
        (Tone::Ok, "已连接", "校园网已登录 · 互联网可用")
    };
    let iface = if d.err { "en0" } else { "BIT-Web · en0" };
    let mut anchor_body = column![status_header(tone, title, iface, micro)].spacing(0);
    if d.err {
        anchor_body = anchor_body.push(fix_strip(Fix {
            tone: Tone::Err,
            title: "当前网卡未连接",
            body: "可改用其他已连接的网卡",
            action: "切换网卡",
            target: None,
        }));
    } else if d.warn || d.mixed {
        anchor_body = anchor_body.push(fix_strip(recovery_strip(d.mixed)));
    }
    anchor_body = anchor_body
        .push(account_strip(
            if d.err {
                Some(("1120230418", "等待网络恢复"))
            } else {
                Some((
                    "1120230418",
                    if masked {
                        "自动认证 · IP 已隐藏"
                    } else {
                        "自动认证 · 10.62.14.88"
                    },
                ))
            },
            None,
            if d.err {
                vec![action("切换账号", Btn::Normal)]
            } else {
                vec![action("注销", Btn::Normal)]
            },
            false,
            false,
        ))
        .push(stats_line(tone, false, d.err))
        .push(footer(
            "后台运行中",
            "",
            Some(
                row![
                    if d.err {
                        action_disabled("重新认证")
                    } else {
                        action("重新认证", Btn::Normal)
                    },
                    if d.unknown {
                        action_disabled("检测中")
                    } else if d.mixed {
                        action("切换账号", Btn::Normal)
                    } else {
                        action(
                            "立即检测",
                            if d.warn || d.err {
                                Btn::Normal
                            } else {
                                Btn::Primary
                            },
                        )
                    }
                ]
                .spacing(4)
                .into(),
            ),
        ));

    let events = container(
        column![
            panel_head("最近事件", t("系统后台", 12.0, MUTED)),
            container(
                column![
                    timeline_node(
                        "05:02",
                        if d.err {
                            "网卡连接中断"
                        } else if d.warn {
                            "IPv6 检测超时"
                        } else if d.mixed {
                            "双栈检测失败"
                        } else if unknown {
                            "开始检测网络"
                        } else {
                            "互联网连接正常 · 18 ms"
                        },
                        tone,
                        false
                    ),
                    timeline_node("03:41", "唤醒后已重连 · 用时 1.2 秒", Tone::Warn, false),
                    timeline_node(
                        "22:15",
                        if d.err {
                            "登录失败 · 网关不可达"
                        } else if d.mixed {
                            "双栈探测失败"
                        } else {
                            "后台已启动"
                        },
                        if d.err || d.mixed {
                            Tone::Err
                        } else {
                            Tone::Ok
                        },
                        false,
                    ),
                    timeline_node("22:14", "已连接到受信任的网络", Tone::Ok, true),
                ]
                .spacing(4),
            )
            .padding([8.0, 10.0]),
            Space::new().height(Length::Fill),
            panel_actions(vec![("全部日志", Btn::Normal), ("复制报告", Btn::Normal)]),
        ]
        .height(Length::Fill),
    )
    .height(Length::Fill)
    .style(|_| surface_style());
    let center = column![anchor_card(anchor_body), events]
        .spacing(6)
        .width(Length::Fixed(304.0))
        .height(Length::Fill);

    let accounts = card(column![
        panel_head(
            "账号",
            t("认证环境", 12.0, Color::from_rgb(0.55, 0.68, 1.0))
        ),
        container(
            row![
                column![
                    t_bold("1120230418", 13.0, Color::from_rgb(0.78, 0.84, 1.0)),
                    t(
                        if masked {
                            "BIT-Web"
                        } else {
                            "BIT-Web · 10.0.0.55"
                        },
                        12.0,
                        MUTED
                    )
                ]
                .spacing(1),
                fill_spacer(),
                pill("当前", true),
            ]
            .align_y(Alignment::Center),
        )
        .padding([6.0, 10.0])
        .style(|_| container::Style {
            background: Some(Background::Color(Color::from_rgb(0.12, 0.16, 0.26))),
            border: Border {
                color: Color::from_rgb(0.25, 0.34, 0.6),
                width: 1.0,
                radius: 4.0.into(),
            },
            ..container::Style::default()
        }),
        container(nic_row(
            "3120240901",
            "BIT-Web · 自动选网卡",
            false,
            action("切换", Btn::Normal)
        )),
        panel_actions(vec![("添加账号", Btn::Normal), ("保存环境", Btn::Normal)]),
    ]);

    let kpi = move |value: &'static str, label: &'static str, color: Color| {
        container(column![t_bold(value, 19.0, color), t(label, 12.0, MUTED)].spacing(2))
            .padding([12.0, 10.0])
            .width(Length::Fill)
    };
    let sub_item = |label: &'static str, value: &'static str| {
        row![t(label, 12.0, MUTED), fill_spacer(), t(value, 12.0, TEXT)]
            .align_y(Alignment::Center)
            .spacing(6)
    };
    let stats = container(
        column![
            panel_head(
                "运行统计",
                t("刷新", 12.0, Color::from_rgb(0.55, 0.68, 1.0))
            ),
            row![
                kpi("28", "登录成功", SUCCESS).width(Length::Fill),
                bar_vertical(1.0, 64.0, LINE),
                kpi("1.4 秒", "平均恢复时间", TEXT).width(Length::Fill)
            ]
            .align_y(Alignment::Center),
            container(
                row![
                    column![
                        sub_item("重连", "2"),
                        sub_item("中断", "2"),
                        sub_item("最长在线", "19h40m"),
                    ]
                    .spacing(9)
                    .width(Length::Fill),
                    bar_vertical(1.0, 64.0, LINE),
                    column![
                        sub_item("失败", "1"),
                        sub_item("异常", "1"),
                        sub_item("累计在线", "41h50m"),
                    ]
                    .spacing(9)
                    .width(Length::Fill),
                ]
                .spacing(10)
                .align_y(Alignment::Start)
            )
            .padding([0.0, 10.0]),
            Space::new().height(Length::Fill),
            container(footer(
                "上次登录 3 小时前",
                "",
                Some(t("事件 46", 12.0, MUTED)),
            ))
            .center_y(34),
        ]
        .height(Length::Fill),
    )
    .height(Length::Fill)
    .style(|_| surface_style());
    let right = column![accounts, stats]
        .spacing(6)
        .width(Length::Fixed(262.0))
        .height(Length::Fill);

    let grid = row![left, center, right].spacing(6).height(Length::Fill);

    column![
        bar(row![
            nav(if masked { "显示 IP" } else { "隐藏 IP" }, Msg::Privacy),
            nav("收起看板", Msg::TogglePanel),
            nav("服务与设置", Msg::Open(Screen::Settings))
        ]
        .align_y(Alignment::Center)
        .spacing(5)
        .into()),
        container(grid).padding(6.0).height(Length::Fill),
    ]
    .height(Length::Fill)
    .into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ServiceState {
    Running,
    Stopped,
    Absent,
    Maintenance,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UpdateState {
    Current,
    Available,
    Checking,
    Unconfigured,
}

fn settings_screen(service: ServiceState, update: UpdateState) -> Element<'static, Msg> {
    let section = |busy: bool, title: &'static str, rows: Vec<Element<'static, Msg>>| {
        card(column![
            activity::divider(panel_head(title, t("", 12.0, MUTED)), busy, ACCENT),
            container(column(rows).spacing(8)).padding([10.0, 10.0]),
        ])
    };
    let field = |label: &'static str, value: Element<'static, Msg>| -> Element<'static, Msg> {
        row![t(label, 13.0, TEXT), fill_spacer(), value]
            .align_y(Alignment::Center)
            .into()
    };
    let toggle = |label: &'static str, on: bool| -> Element<'static, Msg> {
        row![
            t(label, 13.0, TEXT),
            fill_spacer(),
            pill(if on { "已开启" } else { "已关闭" }, on),
        ]
        .align_y(Alignment::Center)
        .into()
    };
    let service_rows = match service {
        ServiceState::Running => vec![
            field("状态", t("运行中 · 系统后台", 12.0, SUCCESS)),
            field("开机启动", pill("已开启", true)),
            row![
                fill_spacer(),
                action("重启服务", Btn::Normal),
                action("停止", Btn::Normal)
            ]
            .spacing(4)
            .into(),
        ],
        ServiceState::Stopped => vec![
            field("状态", t("已停止 · 个人后台", 12.0, WARN)),
            field("开机启动", pill("已关闭", false)),
            row![
                fill_spacer(),
                action("启动", Btn::Primary),
                action("修复", Btn::Normal)
            ]
            .spacing(4)
            .into(),
        ],
        ServiceState::Absent => vec![
            field("状态", t("未安装 · 个人模式", 12.0, MUTED)),
            field("开机启动", pill("不可用", false)),
            row![fill_spacer(), action("安装系统后台", Btn::Primary)]
                .spacing(4)
                .into(),
        ],
        ServiceState::Maintenance => vec![
            field("状态", t("维护进行中", 12.0, NEUTRAL)),
            row![fill_spacer(), disabled("重启服务"), disabled("停止")]
                .spacing(4)
                .into(),
        ],
    };
    let update_rows = match update {
        UpdateState::Current => vec![
            toggle("自动检查新版本", true),
            toggle("个人版自动安装", false),
            field("当前版本", t("0.3.0 · 已是最新", 12.0, TEXT)),
        ],
        UpdateState::Available => vec![
            toggle("自动检查新版本", true),
            toggle("个人版自动安装", true),
            field("新版本", t_bold("0.3.1 · 已验证签名", 13.0, SUCCESS)),
            row![
                fill_spacer(),
                action("立即更新", Btn::Primary),
                action("稍后", Btn::Normal)
            ]
            .spacing(4)
            .into(),
        ],
        UpdateState::Checking => vec![
            toggle("自动检查新版本", true),
            field("状态", t("正在检查…", 12.0, ACCENT)),
            row![fill_spacer(), disabled("检查更新")].spacing(4).into(),
        ],
        UpdateState::Unconfigured => vec![
            toggle("自动检查新版本", false),
            field("状态", t("更新源未配置", 12.0, MUTED)),
        ],
    };
    let body = column![
        section(false, "后台服务", service_rows),
        section(update == UpdateState::Checking, "更新", update_rows),
        section(
            false,
            "界面",
            vec![
                field("主题", pill("深色", true)),
                field("语言", pill("简体中文", true)),
                toggle("默认隐藏 IP", true),
            ]
        ),
    ]
    .spacing(6);

    column![
        bar(row![nav("返回", Msg::Back), pill("服务与设置", true)]
            .align_y(Alignment::Center)
            .spacing(5)
            .into()),
        container(body).padding(6.0),
    ]
    .height(Length::Fill)
    .into()
}

fn settings_states() -> Element<'static, Msg> {
    let section = |title: &'static str, rows: Vec<Element<'static, Msg>>| {
        card(column![
            panel_head(title, t("", 12.0, MUTED)),
            container(column(rows).spacing(5)).padding([8.0, 10.0]),
        ])
    };
    let row = |label: &'static str, value: Element<'static, Msg>| -> Element<'static, Msg> {
        row![t(label, 13.0, TEXT), fill_spacer(), value]
            .align_y(Alignment::Center)
            .into()
    };
    let body = column![
        section(
            "后台服务四态",
            vec![
                row("运行中", t("系统后台 · 已启用", 12.0, SUCCESS)),
                row("已停止", t("个人后台 · 开机自启关闭", 12.0, WARN)),
                row("未安装", t("个人模式 · 无系统服务", 12.0, MUTED)),
                row("维护中", t("维护进行中 · 按钮禁用", 12.0, NEUTRAL)),
            ]
        ),
        section(
            "更新四态",
            vec![
                row("已是最新", t("0.3.0 · 已校验", 12.0, SUCCESS)),
                row("有更新", t("0.3.1 · 已签名 · 可安装", 12.0, SUCCESS)),
                row("检查中", t("正在检查…", 12.0, NEUTRAL)),
                row("未配置", t("更新源未配置", 12.0, MUTED)),
            ]
        ),
        section(
            "控件状态",
            vec![
                row("禁用按钮", disabled("暂不可用")),
                row("危险按钮", action("更换账号", Btn::Danger)),
                row("主按钮", action("立即更新", Btn::Primary)),
            ]
        ),
    ]
    .spacing(6);
    column![
        bar(row![nav("返回", Msg::Back), pill("状态清单", true)]
            .align_y(Alignment::Center)
            .spacing(5)
            .into()),
        container(body).padding(6.0),
    ]
    .height(Length::Fill)
    .into()
}

fn diag_screen(previous: Option<Screen>, masked: bool) -> Element<'static, Msg> {
    use Screen::*;
    let (tone, title, advice, ipv4, ipv6, dns, summary) = match previous {
        Some(
            SingleOk | SingleNarrow | DashOk | SinglePaused | SingleNotice | SingleAuthless
            | SingleLongtext | SingleBlocked | SingleBusy | SingleStopping,
        ) => (
            Tone::Ok,
            "网络正常",
            "IPv4 和 IPv6 均可访问互联网。",
            "18 ms",
            "24 ms",
            "6 ms",
            "全部通过",
        ),
        Some(SingleErr | DashErr | DashEmpty) => (
            Tone::Err,
            "未连接网络",
            "请先连接 Wi-Fi 或插入网线。",
            "未检测",
            "未检测",
            "未检测",
            "等待网络连接",
        ),
        Some(DashProbeUnknown) => (
            Tone::Busy,
            "正在检测",
            "正在检查当前网络的连接情况。",
            "检测中",
            "检测中",
            "检测中",
            "等待结果",
        ),
        Some(DashMixed | SingleMixed) => (
            Tone::Warn,
            "双栈检测失败",
            "两种地址都能单独访问，请检查双栈连接。",
            "18 ms",
            "24 ms",
            "6 ms",
            "双栈异常",
        ),
        _ => (
            Tone::Warn,
            "IPv6 暂时不可用",
            "IPv4 仍可上网。请检查当前网卡的 IPv6 设置。",
            "18 ms",
            "检测超时",
            "6 ms",
            "IPv6 超时",
        ),
    };
    let (_, _, color) = tone_colors(tone);
    let pending = matches!(tone, Tone::Busy | Tone::Err);
    let section = |title: &'static str, rows: Vec<Element<'static, Msg>>| {
        card(column![
            panel_head(title, t("", 12.0, MUTED)),
            container(column(rows).spacing(5)).padding([8.0, 10.0]),
        ])
    };
    let row = |label: &'static str, value: Element<'static, Msg>| -> Element<'static, Msg> {
        row![t(label, 13.0, TEXT), fill_spacer(), value]
            .align_y(Alignment::Center)
            .into()
    };
    let body = column![
        status_header(
            tone,
            title,
            if pending { "" } else { "Wi-Fi · en0" },
            advice
        ),
        section(
            "检测详情",
            vec![
                row(
                    "本机地址",
                    tm(
                        if pending {
                            "—"
                        } else if masked {
                            "已隐藏"
                        } else {
                            "2001:db8::12"
                        },
                        12.0,
                        TEXT
                    )
                ),
                row("IPv4 连接", t(ipv4, 12.0, TEXT)),
                row(
                    "IPv6 连接",
                    t(ipv6, 12.0, if ipv6 == "检测超时" { WARN } else { TEXT })
                ),
                row("域名解析", t(dns, 12.0, TEXT)),
            ]
        ),
        section(
            "诊断报告",
            vec![
                row(
                    "状态",
                    t(
                        if pending {
                            "等待检测"
                        } else {
                            "已生成 · 2 分钟前"
                        },
                        12.0,
                        TEXT
                    )
                ),
                row("范围", t("接口 / 路由 / DNS / 双栈", 12.0, TEXT)),
                row("上次运行", t(summary, 12.0, color)),
                row(
                    "动作",
                    row![
                        if tone == Tone::Busy {
                            action_disabled("诊断中")
                        } else {
                            action("重新诊断", Btn::Primary)
                        },
                        action("复制报告", Btn::Normal),
                        action("在浏览器查看", Btn::Normal)
                    ]
                    .spacing(4)
                    .into(),
                ),
            ]
        ),
    ]
    .spacing(6);
    column![
        bar(row![nav("返回", Msg::Back), pill("诊断", true)]
            .align_y(Alignment::Center)
            .spacing(5)
            .into()),
        container(body).padding(6.0),
    ]
    .height(Length::Fill)
    .into()
}

fn scene(screen: Screen, masked: bool, previous: Option<Screen>) -> Element<'static, Msg> {
    match screen {
        Screen::DashOk => dashboard(
            Dash {
                warn: false,
                mixed: false,
                empty: false,
                err: false,
                unknown: false,
            },
            masked,
        ),
        Screen::DashWarn => dashboard(
            Dash {
                warn: true,
                mixed: false,
                empty: false,
                err: false,
                unknown: false,
            },
            masked,
        ),
        Screen::DashMixed => dashboard(
            Dash {
                warn: false,
                mixed: true,
                empty: false,
                err: false,
                unknown: false,
            },
            masked,
        ),
        Screen::DashEmpty => dashboard(
            Dash {
                warn: false,
                mixed: false,
                empty: true,
                err: false,
                unknown: false,
            },
            masked,
        ),
        Screen::DashErr => dashboard(
            Dash {
                warn: false,
                mixed: false,
                empty: false,
                err: true,
                unknown: false,
            },
            masked,
        ),
        Screen::DashProbeUnknown => dashboard(
            Dash {
                warn: false,
                mixed: false,
                empty: false,
                err: false,
                unknown: true,
            },
            masked,
        ),
        Screen::Settings => settings_screen(ServiceState::Running, UpdateState::Current),
        Screen::SettingsUpdates => settings_screen(ServiceState::Stopped, UpdateState::Available),
        Screen::SettingsStates => settings_states(),
        Screen::SettingsAbsent => settings_screen(ServiceState::Absent, UpdateState::Current),
        Screen::SettingsMaintenance => {
            settings_screen(ServiceState::Maintenance, UpdateState::Checking)
        }
        Screen::SettingsUnconfigured => {
            settings_screen(ServiceState::Stopped, UpdateState::Unconfigured)
        }
        Screen::Diag => diag_screen(previous, masked),
        other => single_scene(other),
    }
}

impl Preview {
    fn new() -> (Self, Task<Msg>) {
        (
            Self {
                screen: Screen::from_env(),
                requested: false,
                counterpart: None,
                previous: (std::env::var("BITNET_PREVIEW_FROM").as_deref()
                    == Ok("dash-probe-unknown"))
                .then_some(Screen::DashProbeUnknown),
                capture: capturing(),
                masked: false,
            },
            Task::none(),
        )
    }

    fn theme(&self) -> Theme {
        Theme::Dark
    }

    fn view(&self) -> Element<'_, Msg> {
        container(scene(self.screen, self.masked, self.previous))
            .style(|_| container::Style {
                background: Some(Background::Color(BG)),
                ..Default::default()
            })
            .into()
    }

    fn subscription(&self) -> iced::Subscription<Msg> {
        if !self.capture || self.requested {
            return iced::Subscription::none();
        }
        iced::time::every(Duration::from_millis(250)).map(|_| Msg::Tick)
    }

    fn update(&mut self, message: Msg) -> Task<Msg> {
        match message {
            Msg::QuickCheck => {
                // Preview the successful outcome locally. No system or IPC calls.
                let next = match self.screen {
                    Screen::SingleWarn | Screen::SingleMixed => Screen::SingleOk,
                    Screen::DashWarn | Screen::DashMixed => Screen::DashOk,
                    _ => return Task::none(),
                };
                self.counterpart = None;
                self.screen = next;
                window::latest().and_then(move |id| window::resize(id, next.size()))
            }
            Msg::Privacy => {
                self.masked = !self.masked;
                Task::none()
            }
            Msg::Open(_) | Msg::Back | Msg::TogglePanel => {
                use Screen::*;
                self.screen = match message {
                    Msg::Open(next) => {
                        self.previous = Some(self.screen);
                        next
                    }
                    Msg::Back => self.previous.take().unwrap_or(DashOk),
                    _ => self
                        .counterpart
                        .replace(self.screen)
                        .unwrap_or(match self.screen {
                            SingleWarn => DashWarn,
                            SingleErr => DashErr,
                            SingleMixed => DashMixed,
                            DashWarn => SingleWarn,
                            DashMixed => SingleMixed,
                            DashErr => SingleErr,
                            DashEmpty | SingleAuthless => self.screen,
                            DashOk | DashProbeUnknown => SingleOk,
                            _ => DashOk,
                        }),
                };
                let size = self.screen.size();
                window::latest().and_then(move |id| window::resize(id, size))
            }
            Msg::Tick => {
                if self.requested {
                    return Task::none();
                }
                self.requested = true;
                window::latest().and_then(|id| window::screenshot(id).map(Msg::Shot))
            }
            Msg::Shot(shot) => {
                let dir =
                    std::env::var("BITNET_PREVIEW_OUT").unwrap_or_else(|_| ".local/ui030".into());
                let dir = std::path::PathBuf::from(dir);
                let _ = std::fs::create_dir_all(&dir);
                let base = dir.join(self.screen.name());
                let _ = std::fs::write(base.with_extension("rgba"), &shot.rgba);
                let meta = format!(
                    "{{\"width\":{},\"height\":{},\"scale\":{}}}\n",
                    shot.size.width, shot.size.height, shot.scale_factor
                );
                let _ = std::fs::write(base.with_extension("json"), meta);
                iced::exit()
            }
        }
    }
}

fn animation_snapshot() -> Option<Duration> {
    capturing().then(|| {
        Duration::from_millis(
            std::env::var("BITNET_PREVIEW_PHASE_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(675),
        )
    })
}

fn capturing() -> bool {
    std::env::var_os("BITNET_PREVIEW_OUT").is_some()
}

fn main() -> iced::Result {
    let screen = Screen::from_env();
    let _ = Screen::all();
    iced::application(Preview::new, Preview::update, Preview::view)
        .theme(Preview::theme)
        .subscription(Preview::subscription)
        .window(window::Settings {
            size: screen.size(),
            position: if capturing() {
                window::Position::Specific(iced::Point::new(4200.0, 120.0))
            } else {
                window::Position::Centered
            },
            resizable: false,
            ..window::Settings::default()
        })
        .font(family())
        .fonts([
            include_bytes!("../../assets/fonts/BitNetHanSansSC-Regular-3755.otf").as_slice(),
            include_bytes!("../../assets/fonts/BitNetHanSansSC-Medium-3755.otf").as_slice(),
        ])
        .antialiasing(true)
        .run()
}
