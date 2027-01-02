mod browser_detection;
mod traffic_switch;
mod viewers;
const NARROW: u32 = 548;
const WIDE: u32 = 812;
mod networks;
mod panels;
mod reveal;
mod settings;
pub(crate) use settings::level_name;

#[cfg(test)]
mod tests;

use super::*;
use bitnet_core::{
    education_network_ipv6, EducationNetworkV6, Health, Ipv6AddressInfo, Ipv6EchoKind,
    LocalIpv6Status, ProbeOutcome,
};
use iced::{
    advanced::{layout, mouse, renderer, widget::Tree, Layout, Widget},
    alignment,
    widget::{button, checkbox, column, container, pick_list, row, stack, text, text_input, Space},
    Color, Length, Rectangle, Size,
};

fn scroller<'a>(content: impl Into<Element<'a, Message>>) -> iced::widget::Scrollable<'a, Message> {
    use iced::widget::scrollable::{self, Direction, Scrollbar};
    iced::widget::scrollable(content)
        .direction(Direction::Vertical(
            Scrollbar::new().width(6).scroller_width(6).spacing(6),
        ))
        .style(|theme, status| {
            let mut style = scrollable::default(theme, status);
            for rail in [&mut style.vertical_rail, &mut style.horizontal_rail] {
                rail.border.radius = 4.into();
                rail.scroller.border.radius = 4.into();
            }
            style
        })
}

pub(super) fn action_style(theme: &Theme, status: button::Status) -> button::Style {
    design::bare_button(theme, status)
}

fn field_row<'a>(label: &'a str, control: Element<'a, Message>) -> Element<'a, Message> {
    let d = design::get();
    row![
        text(label)
            .size(d.typography.body)
            .width(Length::Fixed(84.0))
            .style(design::text_style(design::muted)),
        control,
    ]
    .spacing(d.space.md)
    .align_y(alignment::Vertical::Center)
    .into()
}

struct EyeIcon {
    open: bool,
}

impl<Message> iced::widget::canvas::Program<Message> for EyeIcon {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::widget::canvas::{Frame, Path, Stroke};

        let mut frame = Frame::new(renderer, bounds.size());
        let scale = (bounds.width.min(bounds.height) / 16.0).max(0.5);
        let pt = |x: f32, y: f32| iced::Point::new(x * scale, y * scale);
        let tone = if self.open {
            design::accent(theme)
        } else {
            design::muted(theme)
        };
        let stroke = Stroke::default().with_color(tone).with_width(1.25 * scale);

        let lens = Path::new(|p| {
            p.move_to(pt(1.5, 8.0));
            p.quadratic_curve_to(pt(8.0, 2.0), pt(14.5, 8.0));
            p.quadratic_curve_to(pt(8.0, 14.0), pt(1.5, 8.0));
        });
        frame.stroke(&lens, stroke);
        frame.fill(&Path::circle(pt(8.0, 8.0), 2.1 * scale), tone);

        if !self.open {
            let slash = Path::new(|p| {
                p.move_to(pt(2.0, 2.5));
                p.line_to(pt(14.0, 13.5));
            });
            frame.stroke(&slash, stroke);
        }

        vec![frame.into_geometry()]
    }
}

/// Square icon button: the icon is centred on both axes regardless of padding.
fn icon_button<'a>(
    icon: Element<'a, Message>,
    message: Message,
    width: f32,
) -> iced::widget::button::Button<'a, Message> {
    button(
        container(icon)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
    )
    .on_press(message)
    .width(Length::Fixed(width))
    .height(Length::Fixed(26.0))
    .padding([0.0, 0.0])
}

fn eye_button<'a>(open: bool) -> Element<'a, Message> {
    icon_button(
        iced::widget::canvas(EyeIcon { open })
            .width(Length::Fixed(15.0))
            .height(Length::Fixed(15.0))
            .into(),
        Message::TogglePassword,
        30.0,
    )
    .style(design::bare_button)
    .into()
}

fn eye_button_height<'a>(open: bool, height: f32) -> Element<'a, Message> {
    button(
        container(
            iced::widget::canvas(EyeIcon { open })
                .width(Length::Fixed(15.0))
                .height(Length::Fixed(15.0)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill),
    )
    .on_press(Message::TogglePassword)
    .width(Length::Fixed(30.0))
    .height(Length::Fixed(height))
    .padding([0.0, 0.0])
    .style(design::bare_button)
    .into()
}

const TOOLBAR_HEIGHT: f32 = 26.;
fn toolbar_control<'a>(
    body: impl Into<Element<'a, Message>>,
    width: f32,
    msg: Message,
) -> Element<'a, Message> {
    button(container(body).center(Length::Fill))
        .width(width)
        .height(TOOLBAR_HEIGHT)
        .padding(0)
        .style(design::bare_button)
        .on_press(msg)
        .into()
}
fn ips_eye_button<'a>(open: bool) -> Element<'a, Message> {
    toolbar_control(
        iced::widget::canvas(EyeIcon { open }).width(16).height(16),
        TOOLBAR_HEIGHT,
        Message::ToggleIps,
    )
}

fn remove_target<'a>(label: &'static str, action: Message) -> Element<'a, Message> {
    iced::widget::tooltip(
        icon_button(trash_icon(14.), action, 30.).style(design::delete_button),
        text(label),
        iced::widget::tooltip::Position::Left,
    )
    .into()
}
struct TrashIcon;

impl<Message> iced::widget::canvas::Program<Message> for TrashIcon {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::widget::canvas::{Frame, Path, Stroke};

        let mut frame = Frame::new(renderer, bounds.size());
        let scale = (bounds.width.min(bounds.height) / 16.0).max(0.5);
        let tone = design::danger(theme);
        let stroke = Stroke::default().with_color(tone).with_width(1.25 * scale);
        let pt = |x: f32, y: f32| iced::Point::new(x * scale, y * scale);

        let path = Path::new(|p| {
            p.move_to(pt(2.6, 4.4));
            p.line_to(pt(13.4, 4.4));

            p.move_to(pt(6.2, 4.4));
            p.line_to(pt(6.2, 2.2));
            p.line_to(pt(9.8, 2.2));
            p.line_to(pt(9.8, 4.4));

            p.move_to(pt(4.2, 6.0));
            p.line_to(pt(5.0, 14.0));
            p.line_to(pt(11.0, 14.0));
            p.line_to(pt(11.8, 6.0));

            p.move_to(pt(6.9, 7.6));
            p.line_to(pt(6.9, 12.4));
            p.move_to(pt(9.1, 7.6));
            p.line_to(pt(9.1, 12.4));
        });
        frame.stroke(&path, stroke);

        vec![frame.into_geometry()]
    }
}

fn trash_icon<'a>(size: f32) -> Element<'a, Message> {
    iced::widget::canvas(TrashIcon)
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

fn card<'a>(content: impl Into<Element<'a, Message>>) -> iced::widget::Container<'a, Message> {
    container(content)
        .padding(design::get().card.pad)
        .width(Length::Fill)
        .style(design::panel)
}
pub(super) fn badge<'a>(label: &'a str, role: fn(&Theme) -> Color) -> Element<'a, Message> {
    let d = design::get();
    container(
        text(label)
            .size(d.typography.meta)
            .wrapping(text::Wrapping::None),
    )
    .padding([1.0, 6.0])
    .style(design::badge(role))
    .into()
}

/// Badge stretched to a fixed width so labels of different length keep the same
/// box size.
pub(super) fn badge_cell<'a>(
    label: impl text::IntoFragment<'a>,
    role: fn(&Theme) -> Color,
    width: f32,
) -> Element<'a, Message> {
    container(
        text(label)
            .size(12)
            .style(design::text_style(role))
            .wrapping(text::Wrapping::None)
            .width(Length::Fill)
            .align_x(alignment::Horizontal::Center),
    )
    .width(Length::Fixed(width))
    .center_y(20)
    .style(design::badge(role))
    .into()
}

pub(super) fn auth_role(state: &AuthState) -> fn(&Theme) -> Color {
    match state {
        AuthState::Authenticated => design::success,
        AuthState::Unauthenticated => design::muted,
        AuthState::Unknown => design::physical,
    }
}

const IPV4_CHIP_TEXT: &str = "255.255.255.255";
const IPV6_CHIP_TEXT: &str = "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff";
const IP_CHIP_PAD: f32 = 8.0;

fn ip_chip_width(ipv6: bool) -> f32 {
    use iced::advanced::text::{self as paragraph, Paragraph};
    type Para = <iced::Renderer as paragraph::Renderer>::Paragraph;
    static V4: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    static V6: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    let (cache, sample, size) = if ipv6 {
        (&V6, IPV6_CHIP_TEXT, 12.)
    } else {
        (&V4, IPV4_CHIP_TEXT, 12.)
    };
    *cache.get_or_init(|| {
        let measure = |content: &str| {
            Para::with_text(paragraph::Text {
                content,
                bounds: Size::INFINITE,
                size: iced::Pixels(size),
                line_height: paragraph::LineHeight::default(),
                font: Font::MONOSPACE,
                align_x: paragraph::Alignment::Left,
                align_y: alignment::Vertical::Center,
                shaping: paragraph::Shaping::Advanced,
                wrapping: paragraph::Wrapping::None,
                ellipsis: paragraph::Ellipsis::None,
                hint_factor: None,
            })
            .min_width()
        };
        (measure(sample).max(measure(&"•".repeat(sample.len()))) + IP_CHIP_PAD * 2.0).ceil()
    })
}

fn education_network_label(address: std::net::Ipv6Addr) -> &'static str {
    match education_network_ipv6(address) {
        Some(EducationNetworkV6::Cernet) => "CERNET",
        Some(EducationNetworkV6::Cernet2) => "CERNET2",
        Some(EducationNetworkV6::Fiti) => "FITI",
        None => "",
    }
}

fn health_badge_label(state: &Health, english: bool) -> &'static str {
    match (state, english) {
        (Health::Healthy, false) => "正常",
        (Health::Healthy, true) => "OK",
        (Health::Degraded, false) => "部分异常",
        (Health::Degraded, true) => "Degraded",
        (Health::Unavailable, false) => "不可用",
        (Health::Unavailable, true) => "Unavailable",
        (Health::Unknown, false) => "未知",
        (Health::Unknown, true) => "Unknown",
    }
}

fn health_badge_role(state: &Health) -> fn(&Theme) -> Color {
    match state {
        Health::Healthy => design::success,
        Health::Degraded => design::warning,
        Health::Unavailable => design::danger,
        Health::Unknown => design::muted,
    }
}

/// Centred label for fixed-width buttons. Symmetric padding does the vertical
/// centring, exactly like the header refresh button.
fn button_label(label: &str, size: f32) -> iced::widget::Text<'_> {
    text(label)
        .size(size)
        .wrapping(text::Wrapping::None)
        .width(Length::Fill)
        .align_x(alignment::Horizontal::Center)
}

/// Token-styled text field used everywhere in the interface.
pub(super) fn input<'a>(
    placeholder: &'a str,
    value: &'a str,
) -> iced::widget::text_input::TextInput<'a, Message> {
    text_input(placeholder, value).style(design::input)
}

fn action_button<'a>(
    label: &'a str,
    width: impl Into<Length>,
) -> iced::widget::button::Button<'a, Message> {
    let d = design::get();
    button(button_label(label, d.typography.body))
        .width(width)
        .padding([d.space.xs + 2.0, d.space.md])
}

fn service_status(
    label: &str,
    width: Length,
    size: f32,
    padding: [f32; 2],
) -> Element<'_, Message> {
    container(button_label(label, size).style(design::text_style(design::success)))
        .width(width)
        .padding(padding)
        .into()
}

fn labelled_row<'a>(
    label: &'a str,
    value: Element<'a, Message>,
    label_width: f32,
) -> Element<'a, Message> {
    let d = design::get();
    row![
        text(label)
            .size(d.typography.meta)
            .style(design::text_style(design::muted))
            .width(Length::Fixed(label_width)),
        value,
    ]
    .spacing(d.space.sm)
    .align_y(alignment::Vertical::Center)
    .into()
}

/// Compact chip for adapter tables and other lists.
pub(super) fn ip_chip<'a>(value: &str, revealed: Option<&str>) -> Element<'a, Message> {
    sized_chip(
        value,
        revealed,
        false,
        value.contains("::") || value.matches(':').count() >= 2,
        false,
    )
}

fn fixed_ip_chip<'a>(value: &str, revealed: Option<&str>, ipv6: bool) -> Element<'a, Message> {
    sized_chip(value, revealed, true, ipv6, false)
}

fn masked_address(v6: bool) -> String {
    "•".repeat(if v6 {
        IPV6_CHIP_TEXT.len()
    } else {
        IPV4_CHIP_TEXT.len()
    })
}

fn content_font(value: &str) -> Font {
    if value.is_ascii() {
        Font::MONOSPACE
    } else {
        design::family()
    }
}

fn sized_chip<'a>(
    value: &str,
    revealed: Option<&str>,
    fixed: bool,
    v6: bool,
    preferred: bool,
) -> Element<'a, Message> {
    if value == "—" {
        return text("—")
            .size(12)
            .style(design::text_style(design::muted))
            .width(if fixed {
                Length::Fixed(ip_chip_width(v6))
            } else {
                Length::Shrink
            })
            .into();
    }
    let revealed = revealed.is_some_and(|held| held.is_empty() || held == value);
    let shown = if revealed {
        value.to_owned()
    } else {
        masked_address(v6)
    };
    let chip: Element<'a, Message> = container(
        text(shown)
            .size(12)
            .wrapping(text::Wrapping::None)
            .font(if revealed {
                content_font(value)
            } else {
                Font::MONOSPACE
            })
            .shaping(text::Shaping::Advanced)
            .style(design::text_style(if preferred {
                design::success
            } else {
                design::code_text
            })),
    )
    .width(if fixed {
        Length::Fixed(ip_chip_width(v6))
    } else {
        Length::Shrink
    })
    .padding([2.0, IP_CHIP_PAD])
    .style(move |theme| {
        if preferred {
            design::tint(design::success, 0.14)(theme)
        } else {
            design::address(theme)
        }
    })
    .into();
    iced::widget::mouse_area(chip)
        .on_press(Message::PressIp(value.to_owned()))
        .interaction(mouse::Interaction::Pointer)
        .into()
}
fn zebra<'a>() -> impl FnMut(&'a str, String, bool) -> Element<'a, Message> {
    let mut alternate = false;
    move |label, value, warn| {
        alternate = !alternate;
        container(
            row![
                text(label)
                    .size(13)
                    .width(Length::Fill)
                    .style(design::text_style(design::muted)),
                text(value)
                    .size(13)
                    .width(Length::Fill)
                    .style(design::text_style(if warn {
                        design::warning
                    } else {
                        design::text
                    }))
            ]
            .align_y(alignment::Vertical::Center),
        )
        .padding([6, 10])
        .style(move |theme| {
            if alternate {
                design::chrome(theme)
            } else {
                design::address(theme)
            }
        })
        .into()
    }
}

fn zebra_stats<'a>(
    daily: bool,
    value_width: f32,
) -> impl FnMut(&'a str, String, String, (bool, bool)) -> Element<'a, Message> {
    let mut alternate = false;
    move |label, today, total, warn| {
        alternate = !alternate;
        container(
            row![
                text(label)
                    .size(13)
                    .width(Length::Fill)
                    .style(design::text_style(design::muted)),
                text(if daily { today } else { "—".to_owned() })
                    .size(13)
                    .width(Length::Fixed(value_width))
                    .align_x(alignment::Horizontal::Right)
                    .style(design::text_style(if daily && warn.0 {
                        design::warning
                    } else {
                        design::text
                    })),
                text(total)
                    .size(13)
                    .width(Length::Fixed(value_width))
                    .align_x(alignment::Horizontal::Right)
                    .style(design::text_style(if warn.1 {
                        design::warning
                    } else {
                        design::text
                    }))
            ]
            .spacing(12)
            .align_y(alignment::Vertical::Center),
        )
        .padding([6, 10])
        .style(move |theme| {
            if alternate {
                design::chrome(theme)
            } else {
                design::address(theme)
            }
        })
        .into()
    }
}

fn pair<'a>(label: &'a str, value: impl ToString) -> iced::widget::Row<'a, Message> {
    pair_node(label, text(value.to_string()).width(Length::Fill).into())
}

fn pair_node<'a>(label: &'a str, value: Element<'a, Message>) -> iced::widget::Row<'a, Message> {
    let d = design::get();
    row![
        text(label)
            .size(d.typography.body)
            .width(Length::Fixed(150.0))
            .style(design::text_style(design::muted)),
        value,
    ]
    .spacing(d.space.md)
    .align_y(alignment::Vertical::Center)
}

// Preserve the underlying page and its widget state while a modal owns input.
struct ViewLayer<'a> {
    window_root: bool,
    content: Element<'a, Message>,
    inactive: bool,
}

impl Widget<Message, Theme, iced::Renderer> for ViewLayer<'_> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<ViewLayer<'static>>()
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if self.window_root {
            renderer.set_window_radius(design::get().card.radius + 5.0);
        }
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            if self.inactive {
                mouse::Cursor::Unavailable
            } else {
                cursor
            },
            viewport,
        );
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if !self.inactive {
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout,
                cursor,
                renderer,
                shell,
                viewport,
            );
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        if !self.inactive {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                viewport,
                renderer,
                operation,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if self.inactive {
            mouse::Interaction::None
        } else {
            self.content.as_widget().mouse_interaction(
                &tree.children[0],
                layout,
                cursor,
                viewport,
                renderer,
            )
        }
    }

    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: iced::Vector,
        window: Size,
    ) -> Vec<iced::advanced::overlay::Element<'a, Message, Theme, iced::Renderer>> {
        if self.inactive {
            Vec::new()
        } else {
            self.content.as_widget_mut().overlay(
                &mut tree.children[0],
                layout,
                renderer,
                viewport,
                translation,
                window,
            )
        }
    }
}

fn layer<'a>(content: Element<'a, Message>, inactive: bool) -> Element<'a, Message> {
    Element::new(ViewLayer {
        content,
        inactive,
        window_root: false,
    })
}

fn scrim(_: &Theme) -> container::Style {
    container::Style::default().background(Color::from_rgba(0.0, 0.0, 0.0, 0.58))
}

fn relative_age(elapsed: u64, english: bool) -> String {
    let (n, zh, en) = match elapsed {
        0..60 => return if english { "Just now" } else { "刚刚" }.into(),
        60..3600 => (elapsed / 60, "分钟", "minute"),
        3600..86400 => (elapsed / 3600, "小时", "hour"),
        _ => (elapsed / 86400, "天", "day"),
    };
    if english {
        format!("{n} {en}{} ago", if n == 1 { "" } else { "s" })
    } else {
        format!("{n} {zh}前")
    }
}

fn page_capacity(height: f32, reserved: f32, row_height: f32, maximum: usize) -> usize {
    (((height - reserved) / row_height).floor() as usize).clamp(1, maximum)
}

fn page_window(total: usize, offset: usize, capacity: usize) -> std::ops::Range<usize> {
    let start = (offset.min(total.saturating_sub(1)) / capacity) * capacity;
    start..(start + capacity).min(total)
}

impl App {
    fn page_controls(
        &self,
        total: usize,
        shown: std::ops::Range<usize>,
        capacity: usize,
        navigate: impl Fn(usize) -> Message,
    ) -> Element<'_, Message> {
        // Paging chrome only earns its space when there is more than one page.
        if total <= capacity.max(1) {
            return Space::new().into();
        }
        row![
            button(self.t("上一页", "Previous"))
                .on_press_maybe(
                    (shown.start > 0).then(|| navigate(shown.start.saturating_sub(capacity)))
                )
                .style(action_style),
            text(format!(
                "{} / {}",
                shown.start / capacity + 1,
                total.div_ceil(capacity).max(1)
            ))
            .size(12),
            button(self.t("下一页", "Next"))
                .on_press_maybe((shown.end < total).then(|| navigate(shown.end)))
                .style(action_style),
        ]
        .spacing(6)
        .align_y(alignment::Vertical::Center)
        .into()
    }

    fn relative_time(&self, timestamp: Option<u64>) -> String {
        timestamp.map_or_else(
            || "—".into(),
            |at| relative_age(bitnet_core::now_secs().saturating_sub(at), self.english()),
        )
    }

    fn network_prompt_dialog(&self, prompt: &NetworkPrompt) -> Element<'_, Message> {
        let d = design::get();
        let decision = |allow| Message::NetworkDecision {
            fingerprint: prompt.fingerprint.clone(),
            allow,
        };
        let body = column![
            text(self.t(
                "请确认这是校园网。信任后，BitNet 会在此网络用已保存的账号登录。",
                "Make sure this is your campus network. Once trusted, BitNet can sign in here with a saved account.",
            ))
            .size(d.typography.body)
            .style(design::text_style(design::muted)),
            text(prompt.label.clone()).size(d.typography.section_title),
            row![
                button(
                    text(self.t("信任并登录", "Trust and sign in")).size(d.typography.body)
                )
                .on_press_maybe((!self.busy).then(|| decision(Some(true))))
                .padding([d.space.xs + 2.0, d.space.md])
                .style(design::solid),
                button(
                    text(self.t("不再询问", "Never ask for this network"))
                        .size(d.typography.body)
                )
                .on_press_maybe((!self.busy).then(|| decision(Some(false))))
                .padding([d.space.xs + 2.0, d.space.md])
                .style(design::danger_outline),
                button(text(self.t("本次忽略", "Ignore once")).size(d.typography.body))
                    .on_press(decision(None))
                    .padding([d.space.xs + 2.0, d.space.md])
                    .style(design::bare_button),
            ]
            .spacing(d.space.sm)
            .align_y(alignment::Vertical::Center)
            .wrap(),
        ]
        .spacing(d.card.gap);
        self.dialog(
            self.t(
                "对此网络采用自动登录吗？",
                "Automatic sign-in for this network?",
            ),
            body.into(),
            decision(None),
            WIDE,
            None,
        )
    }

    pub(super) fn shell(&self) -> Element<'_, Message> {
        let content = if self.health_detail.is_some() {
            self.home()
        } else {
            self.main_shell()
        };
        let settings_dialog = self.settings_extra_dialog();
        let detail_dialog = self
            .health_detail
            .map(|detail| self.health_detail_dialog(detail));
        let confirmation = self.confirmation.as_ref();
        let health_editor = self.health_editor.as_deref();
        let prompt = self.visible_network_prompt();
        let overlay_open = self.quick_login.is_some()
            || confirmation.is_some()
            || health_editor.is_some()
            || self.account_editing
            || settings_dialog.is_some()
            || detail_dialog.is_some()
            || self.browser_detection_open
            || self.traffic_editor.is_some()
            || prompt.is_some();
        let mut layers = stack([Element::new(ViewLayer {
            window_root: true,
            content,
            inactive: overlay_open,
        })]);
        let covered =
            self.browser_detection_open || self.traffic_editor.is_some() || confirmation.is_some();
        if let Some(entries) = health_editor {
            layers = layers.push(layer(self.health_editor_view(entries), covered));
        }
        if self.account_editing {
            layers = layers.push(layer(self.add_account_dialog(), covered));
        }
        if let Some(prompt) = prompt {
            layers = layers.push(layer(self.network_prompt_dialog(prompt), covered));
        }
        if let Some(draft) = &self.quick_login {
            layers = layers.push(layer(self.quick_login_view(draft), covered));
        }
        if let Some(dialog) = settings_dialog {
            layers = layers.push(layer(dialog, covered));
        }
        if let Some(dialog) = detail_dialog {
            layers = layers.push(layer(dialog, covered));
        }
        if let Some(editor) = &self.traffic_editor {
            layers = layers.push(layer(self.traffic_dialog(editor), confirmation.is_some()));
        }
        if self.browser_detection_open {
            layers = layers.push(layer(
                self.browser_detection_dialog(),
                confirmation.is_some(),
            ));
        }
        if let Some(confirmation) = confirmation {
            layers = layers.push(self.confirmation_view(confirmation));
        }
        if let Some(banner) = self.notice_banner() {
            layers = layers.push(
                container(iced::widget::opaque(banner))
                    .padding(iced::Padding {
                        bottom: if overlay_open || self.page != Page::Dashboard {
                            58.
                        } else {
                            48.
                        },
                        left: 10.,
                        right: 10.,
                        top: 8.,
                    })
                    .center_x(Length::Fill)
                    .align_bottom(Length::Fill),
            );
        }
        use mouse::Interaction::{
            ResizingDiagonallyDown, ResizingDiagonallyUp, ResizingHorizontally, ResizingVertically,
        };
        use window::Direction::*;
        let area = iced::widget::mouse_area(layers);
        let mut surface = stack![if self.page == Page::Dashboard && !overlay_open {
            area.on_press(Message::Drag)
        } else {
            area
        }];
        for (direction, x, y, cursor) in [
            (North, 0, -1, ResizingVertically),
            (South, 0, 1, ResizingVertically),
            (East, 1, 0, ResizingHorizontally),
            (West, -1, 0, ResizingHorizontally),
            (NorthWest, -1, -1, ResizingDiagonallyDown),
            (SouthEast, 1, 1, ResizingDiagonallyDown),
            (NorthEast, 1, -1, ResizingDiagonallyUp),
            (SouthWest, -1, 1, ResizingDiagonallyUp),
        ] {
            let edge = if x * y == 0 { 4. } else { 7. };
            let span = |axis| {
                if axis == 0 {
                    Length::Fill
                } else {
                    Length::Fixed(edge)
                }
            };
            let grip = iced::widget::mouse_area(Space::new().width(span(x)).height(span(y)))
                .interaction(cursor)
                .on_press(Message::Resize(direction));
            surface = surface.push(
                container(grip)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(if x > 0 {
                        alignment::Horizontal::Right
                    } else {
                        alignment::Horizontal::Left
                    })
                    .align_y(if y > 0 {
                        alignment::Vertical::Bottom
                    } else {
                        alignment::Vertical::Top
                    }),
            );
        }
        surface.into()
    }

    fn dialog<'a>(
        &'a self,
        title: &'a str,
        content: Element<'a, Message>,
        close: Message,
        max_width: u32,
        extra: Option<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let d = design::get();
        let can_close = !self.busy || matches!(close, Message::BrowserDetectionOpen(false));
        let fixed_layout = matches!(
            close,
            Message::Navigate(Page::Dashboard | Page::Diagnostics)
        );
        let footer: Option<Element<'_, Message>> = match &close {
            Message::Cancel => self
                .quick_login
                .as_ref()
                .map(|draft| self.quick_login_actions(draft)),
            Message::AccountCancel => Some(self.add_account_actions()),
            Message::TrafficOpen(false) => self
                .traffic_editor
                .as_ref()
                .map(|editor| self.traffic_actions(editor)),
            Message::BrowserDetectionOpen(false) => Some(self.browser_detection_refresh()),
            Message::CancelHealthEditor
            | Message::SettingsAction(SettingsAction::CloseIpv6Editor) => {
                Some(self.editor_footer(close.clone()))
            }

            Message::HealthDetail(None) if self.health_detail == Some(HealthDetail::Ipv6) => Some(
                row![
                    button(
                        text(self.t(
                            "IPv6 管理",
                            if self.compact_dashboard() {
                                "Manage IPv6"
                            } else {
                                "IPv6 management"
                            }
                        ))
                        .size(d.typography.body)
                    )
                    .on_press(Message::EditNetwork(NetworkSection::Ipv6))
                    .style(design::bare_button),
                    button(
                        text(self.t(
                            "诊断与修复",
                            if self.compact_dashboard() {
                                "Diagnose"
                            } else {
                                "Diagnose and repair"
                            }
                        ))
                        .size(d.typography.body)
                    )
                    .on_press(Message::OpenIpv6Diagnostics)
                    .style(design::solid),
                ]
                .spacing(6)
                .align_y(alignment::Vertical::Center)
                .into(),
            ),
            Message::Navigate(_) if fixed_layout => match self.page {
                Page::Report => Some(
                    button(self.t("复制报告", "Copy report"))
                        .on_press(Message::CopyDiagnostics)
                        .style(action_style)
                        .into(),
                ),
                Page::Diagnostics => Some(self.diagnostic_actions()),
                Page::Settings => self.settings_footer(),
                _ => None,
            },
            _ => None,
        };
        let heading = row![text(title)
            .size(d.typography.page_title)
            .font(design::family_medium())
            .width(Length::Fill)];
        let size = self
            .dashboard
            .size
            .unwrap_or_else(|| crate::dashboard::minimum(self.compact_dashboard()));
        let separate_tools = fixed_layout && self.page == Page::Logs && size.width < 540.;
        let (heading, tools) = match extra {
            Some(extra) if !separate_tools => (heading.push(extra), None),
            tools => (heading, tools),
        };
        let heading = heading
            .push(
                button(
                    container(
                        text(
                            if fixed_layout
                                && self.page == Page::Settings
                                && self.settings_tab == SettingsTab::Transfer
                                && !self.import_content.text().trim().is_empty()
                            {
                                self.t("放弃草稿并关闭", "Discard draft and close")
                            } else {
                                self.t("关闭", "Close")
                            },
                        )
                        .size(12),
                    )
                    .center_y(TOOLBAR_HEIGHT),
                )
                .padding([0, 8])
                .height(TOOLBAR_HEIGHT)
                .on_press_maybe(can_close.then_some(close.clone()))
                .style(design::bare_button),
            )
            .spacing(d.space.sm)
            .align_y(alignment::Vertical::Center);
        let mut heading = column![heading].spacing(4);
        if let Some(tools) = tools {
            heading = heading.push(tools);
        }
        let heading = heading.push(Self::rule(false));
        let dialog = column![heading].spacing(d.card.gap);
        let content = if fixed_layout
            && self.page == Page::Settings
            && self.settings_tab == SettingsTab::Transfer
        {
            // The editor manages its own scroll position.
            content
        } else {
            // Shrink measures the body first. Reserve the fixed footer before that pass.
            let footer_height = if footer.is_none() {
                0.
            } else if fixed_layout && self.page == Page::Diagnostics && size.width < 520. {
                78.
            } else {
                34.
            };
            let chrome = 16.
                + 2. * d.card.pad
                + TOOLBAR_HEIGHT
                + if separate_tools { 32. } else { 0. }
                + 5.
                + d.card.gap
                + if footer.is_some() {
                    footer_height + d.card.gap
                } else {
                    0.
                };
            let mut available = (size.height - chrome).max(42.);
            if !fixed_layout && self.health_detail.is_some() {
                available = available.min(330.);
            }
            let scroll = scroller(content).height(Length::Shrink.max(available));
            scroll.into()
        };
        let mut dialog = dialog.push(content);
        if let Some(action) = footer {
            dialog = dialog.push(container(action).align_right(Length::Fill));
        }
        iced::widget::mouse_area(
            container(
                iced::widget::mouse_area(
                    container(dialog)
                        .width(Length::Fill.max(max_width))
                        .padding(d.card.pad)
                        .style(design::elevated),
                )
                .on_press(Message::IgnoreEnter),
            )
            .padding(8)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(scrim),
        )
        .on_press(if can_close {
            close
        } else {
            Message::IgnoreEnter
        })
        .into()
    }

    fn notice_banner(&self) -> Option<Element<'_, Message>> {
        if let Some((error, message)) = &self.notice {
            let dismiss = if self.compact_dashboard() {
                "×"
            } else {
                self.t("关闭", "Dismiss")
            };
            return Some(self.message_banner(
                *error,
                message,
                Some((dismiss, Message::DismissNotice)),
            ));
        }
        let activity = if self.connecting && self.snapshot_current {
            self.t("正在连接本机引擎…", "Connecting to the local engine…")
        } else if self.busy && (!self.compact_dashboard() || self.page != Page::Dashboard) {
            self.t("正在处理…", "Working…")
        } else {
            return None;
        };
        Some(
            container(text(activity).size(design::get().typography.meta))
                .padding([6, 12])
                .style(design::panel)
                .into(),
        )
    }

    fn message_banner<'a>(
        &self,
        is_error: bool,
        message: &'a str,
        action: Option<(&'static str, Message)>,
    ) -> Element<'a, Message> {
        let ink = if is_error {
            design::danger
        } else {
            design::success
        };
        let limit = if self.compact_dashboard() {
            if matches!(action, Some((_, Message::DismissNotice)) | None) {
                248.
            } else {
                154.
            }
        } else {
            395.
        };
        let mut banner = row![text(message)
            .width(Length::Shrink.max(limit))
            .line_height(text::LineHeight::Relative(1.2))
            .size(12)
            .style(design::text_style(ink))]
        .spacing(4)
        .align_y(alignment::Vertical::Center);
        if let Some((label, message)) = action {
            banner = banner.push(
                button(text(label).size(12))
                    .padding([2, 4])
                    .on_press(message)
                    .style(design::bare_button),
            );
        }
        container(banner)
            .padding([5, 8])
            .width(Length::Shrink.max(NARROW))
            .style(design::panel)
            .into()
    }

    fn rule<'a>(vertical: bool) -> Element<'a, Message> {
        let space = if vertical {
            Space::new().width(Length::Fixed(1.0)).height(Length::Fill)
        } else {
            Space::new().width(Length::Fill).height(Length::Fixed(1.0))
        };
        container(space).style(design::hairline).into()
    }

    fn main_shell(&self) -> Element<'_, Message> {
        let home = self.home();
        if self.page == Page::Dashboard || (self.portable && self.page == Page::Service) {
            return home;
        }
        let width = match self.page {
            Page::Settings
                if matches!(
                    self.settings_tab,
                    SettingsTab::General
                        | SettingsTab::Transfer
                        | SettingsTab::Diagnostics
                        | SettingsTab::Updates
                ) =>
            {
                NARROW
            }
            Page::Statistics
            | Page::Service
            | Page::Logs
            | Page::Status
            | Page::Accounts
            | Page::Health
            | Page::Usage
            | Page::Diagnostics => NARROW,
            Page::Networks
                if matches!(
                    self.network_section,
                    NetworkSection::Profiles
                        | NetworkSection::Rules
                        | NetworkSection::RuleEditor
                        | NetworkSection::Ipv6
                ) =>
            {
                NARROW
            }
            _ => WIDE,
        };
        let height = match self.page {
            Page::Settings if self.settings_tab == SettingsTab::Transfer => 260.,
            Page::Settings if self.settings_tab == SettingsTab::General => 340.,
            _ => 516.,
        };
        let window = self
            .dashboard
            .size
            .unwrap_or_else(|| crate::dashboard::minimum(self.compact_dashboard()));
        let size = Size::new(
            (width as f32).min(window.width - 16.) - 2. * design::get().card.pad,
            window.height.min(height),
        );
        let body = match self.page {
            Page::Logs => self.logs_view(),
            Page::Report => self.report_view(),

            Page::Networks => self.networks_workspace(size),
            Page::Accounts => self.accounts_view(size),
            Page::Service => self.service_view(),
            Page::Settings => self.settings_workspace(size),
            Page::Health => self.connection_details(),
            Page::Usage => match self.active_usage() {
                Ok(session) => card(self.usage_rows(session)).into(),
                Err(message) => text(message).into(),
            },
            Page::Statistics => self.statistics_view(),
            Page::Diagnostics => self.diagnostics_view(),
            _ => self.status_view(size),
        };
        let title = match self.page {
            Page::Settings => self.settings_tab.label(self),
            Page::Networks if self.network_section == NetworkSection::RuleEditor => {
                if self.rule.index.is_some() {
                    self.t("编辑规则", "Edit rule")
                } else {
                    self.t("添加规则", "Add rule")
                }
            }
            Page::Networks => networks::section_label(self.network_section, self.english()),
            _ => self.page.label(self.english()),
        };
        let close = self.page_close_action();
        let dialog = self.dialog(
            title,
            container(body)
                .width(Length::Fill)
                .height(
                    if self.page == Page::Settings && self.settings_tab == SettingsTab::Transfer {
                        Length::Fill.max(size.height)
                    } else {
                        Length::Shrink
                    },
                )
                .into(),
            close,
            width,
            match self.page {
                Page::Networks if self.network_section == NetworkSection::Adapters => {
                    Some(self.adapter_tools(size.height))
                }
                Page::Logs => Some(
                    row![
                        self.event_filters(),
                        button(
                            text(if size.width < 385. {
                                self.t("导出全部", "Export all")
                            } else {
                                self.t("导出全部事件", "Export all events")
                            })
                            .size(12)
                        )
                        .padding([3, 4])
                        .on_press_maybe(
                            (self.snapshot_current
                                && !self.busy
                                && !self.settings_actions.export_pending)
                                .then_some(Message::SettingsAction(SettingsAction::ExportHistory))
                        )
                        .style(design::bare_button),
                        button(
                            text(if size.width < 385. {
                                self.t("日志目录", "Log folder")
                            } else {
                                self.t("打开日志文件夹", "Open log folder")
                            })
                            .size(12)
                        )
                        .padding([3, 4])
                        .on_press(Message::SettingsAction(SettingsAction::OpenLogFolder))
                        .style(design::bare_button),
                    ]
                    .spacing(6)
                    .align_y(alignment::Vertical::Center)
                    .into(),
                ),
                Page::Status => Some(ips_eye_button(self.ips_revealed)),
                _ => None,
            },
        );
        stack![layer(home, true), dialog].into()
    }

    fn status_view(&self, size: Size) -> Element<'_, Message> {
        let Some(snapshot) = &self.snapshot else {
            return card(
                column![
                    text(self.t("请先连接后台", "Connect to the engine first")).size(21),
                    button(self.t("连接 / 重试", "Connect / retry"))
                        .on_press_maybe((!self.connecting).then_some(Message::Refresh)),
                ]
                .spacing(10),
            )
            .into();
        };
        let connected = self.snapshot_current && !self.busy;
        let system_auth = bitnet_runtime::engine::uses_system_authentication(snapshot);
        let portal_controls = connected && !system_auth;
        let offline = snapshot.session.auth != AuthState::Authenticated;
        let auth = match snapshot.session.auth {
            AuthState::Authenticated => self.t("已认证", "Authenticated"),
            AuthState::Unauthenticated => self.t("尚未认证", "Not authenticated"),
            AuthState::Unknown => self.t("状态待确认", "Authentication unknown"),
        };
        let d = design::get();
        let english = self.english();
        let compact = self.compact_dashboard();
        let label_width = if english { 116.0 } else { 100.0 };
        let health_label_width = if compact {
            label_width
        } else if english {
            52.0
        } else {
            56.0
        };
        let badge_width = if english { 88.0 } else { 64.0 };
        let badge_x = label_width + 2.0 * d.space.sm + ip_chip_width(true);
        let health_x = badge_x - d.space.sm - health_label_width;
        let revealed = self.address_visible();

        let authenticated_ip = snapshot
            .session
            .ip
            .map_or_else(|| "—".to_string(), |ip| ip.to_string());
        let local_ip = snapshot
            .active_binding
            .as_ref()
            .map(|binding| binding.source_ip.to_string())
            .unwrap_or_else(|| "—".into());

        let account: Element<'_, Message> = if let Some(username) = &snapshot.session.username {
            text(username).size(d.typography.body).into()
        } else {
            text("—").size(d.typography.body).into()
        };
        let left = column![
            labelled_row(
                self.t("当前校园账号", "Campus account"),
                account,
                label_width
            ),
            labelled_row(
                self.t("认证 IP", "Authenticated IP"),
                fixed_ip_chip(&authenticated_ip, revealed, authenticated_ip.contains(':')),
                label_width,
            ),
            labelled_row(
                self.t("本机 IP", "Local IP"),
                fixed_ip_chip(&local_ip, revealed, local_ip.contains(':')),
                label_width
            ),
        ]
        .spacing(d.card.gap)
        .width(if compact {
            Length::Fill
        } else {
            Length::Fixed(health_x - d.space.xl)
        });

        let local = &snapshot.connection_ipv6;
        let address = local.addresses.first();

        let right = column![
            row![
                text(self.t("互联网", "Internet"))
                    .size(d.typography.meta)
                    .style(design::text_style(design::muted))
                    .width(Length::Fixed(health_label_width)),
                self.health_badge(
                    &snapshot.health.internet,
                    HealthDetail::Internet,
                    badge_width
                ),
            ]
            .spacing(d.space.sm)
            .align_y(alignment::Vertical::Center),
            row![
                text("DNS")
                    .size(d.typography.meta)
                    .style(design::text_style(design::muted))
                    .width(Length::Fixed(health_label_width)),
                self.health_badge(&snapshot.health.dns, HealthDetail::Dns, badge_width),
            ]
            .spacing(d.space.sm)
            .align_y(alignment::Vertical::Center),
        ]
        .spacing(d.card.gap);
        let compact_title = if english || size.height < 390.0 {
            d.typography.section_title
        } else {
            d.typography.page_title
        };
        let mut summary = column![
            row![
                text(self.state_label(&snapshot.state))
                    .font(design::family_medium())
                    .size(compact_title)
                    .wrapping(text::Wrapping::None)
                    .width(Length::Shrink),
                badge(auth, auth_role(&snapshot.session.auth)),
            ]
            .spacing(d.space.sm)
            .align_y(alignment::Vertical::Center),
            if compact {
                Element::from(column![left, right].spacing(d.card.gap))
            } else {
                row![left, right].spacing(d.space.xl).into()
            },
        ]
        .spacing(d.card.gap);
        let (ipv6_caption, role): (_, fn(&Theme) -> Color) = match local.status {
            LocalIpv6Status::Normal => (self.t("正常", "Normal"), design::success),
            LocalIpv6Status::Pending => (self.t("待定", "Pending"), design::muted),
            LocalIpv6Status::Disabled => (self.t("未启用", "Disabled"), design::muted),
        };
        let address_chip = |info: Option<&Ipv6AddressInfo>| {
            let address = info.map_or_else(|| "—".into(), |i| i.address.to_string());
            sized_chip(
                &address,
                revealed,
                true,
                true,
                info.is_some_and(Ipv6AddressInfo::is_preferred),
            )
        };
        let caption = text(self.t("本机 IPv6", "Local IPv6"))
            .size(d.typography.meta)
            .style(design::text_style(design::muted))
            .width(label_width);
        let status = self.detail_badge(ipv6_caption, role, HealthDetail::Ipv6, badge_width);
        let mut ipv6 = if compact {
            column![
                row![caption, status]
                    .spacing(d.space.sm)
                    .align_y(alignment::Vertical::Center),
                address_chip(address)
            ]
        } else {
            column![row![caption, address_chip(address), status]
                .spacing(d.space.sm)
                .align_y(alignment::Vertical::Center)]
        }
        .spacing(d.space.xs);
        for info in local
            .addresses
            .iter()
            .take(if self.ips_revealed { 4 } else { 1 })
            .skip(1)
        {
            ipv6 = ipv6.push(container(address_chip(Some(info))).padding(iced::Padding {
                left: if compact {
                    0.
                } else {
                    label_width + d.space.sm
                },
                ..Default::default()
            }));
        }
        if system_auth {
            summary = summary.push(
                text(self.t(
                    "BIT-mobile 由系统完成认证",
                    "Your system handles BIT-mobile sign-in",
                ))
                .size(d.typography.meta),
            );
        } else if snapshot.settings.automatic
            && (snapshot.settings.paused || snapshot.verification_hold)
        {
            summary = summary.push(
                text(self.t(
                    "自动认证已暂停，可在「常规设置」恢复。",
                    "Automatic sign-in is paused. Resume it in Preferences.",
                ))
                .size(d.typography.meta)
                .style(design::text_style(design::muted)),
            );
        } else if snapshot.settings.automatic
            && !snapshot.network_trusted
            && snapshot.active_binding.is_some()
            && snapshot.environment != Environment::NonCampus
            && snapshot.session.auth != AuthState::Unknown
            && !bitnet_runtime::engine::network_permission_denied(snapshot)
            && snapshot
                .capabilities
                .iter()
                .any(|capability| capability == "network_trust")
        {
            summary = summary.push(
                text(self.t(
                    "自动认证需要先信任当前网络",
                    "Automatic authentication needs a trusted network",
                ))
                .size(d.typography.meta)
                .style(design::text_style(design::physical)),
            );
        }

        let control = |label: &'static str, width: Length| {
            if compact {
                action_button(label, Length::Fill).padding([5, 3])
            } else {
                action_button(label, width)
            }
        };
        let mut actions = row![]
            .spacing(d.space.sm)
            .align_y(alignment::Vertical::Center);
        if offline {
            actions = actions.push(
                control(
                    if snapshot.accounts.is_empty() {
                        self.t("登录", "Sign in")
                    } else {
                        self.t("输入账号", "Enter ID")
                    },
                    Length::Fill,
                )
                .on_press_maybe(portal_controls.then_some(Message::OpenQuickLogin))
                .style(design::solid),
            );
            if !snapshot.accounts.is_empty() {
                actions = actions.push(
                    control(
                        if compact {
                            self.t("已存账号", "Use saved")
                        } else {
                            self.t("用已存账号登录", "Use saved")
                        },
                        Length::Fill,
                    )
                    .on_press_maybe(portal_controls.then_some(Self::login_message(snapshot)))
                    .style(design::bare_button),
                );
            }
        } else {
            actions = actions.push(
                control(self.t("注销", "Sign out"), Length::Fixed(84.))
                    .on_press_maybe(portal_controls.then_some(Message::Ask(Confirmation::Logout)))
                    .style(design::danger_outline),
            );
        }
        if !offline {
            if !compact {
                actions = actions.push(Space::new().width(Length::Fill));
            }
            actions = actions.push(
                control(
                    if compact {
                        self.t("重新认证", "Re-login")
                    } else {
                        self.t("重新认证", "Reauthenticate")
                    },
                    Length::Fixed(if self.english() { 148. } else { 108. }),
                )
                .on_press_maybe(
                    (portal_controls && !snapshot.accounts.is_empty())
                        .then_some(Message::Ask(Confirmation::ForceLogin)),
                )
                .style(design::bare_button),
            );
        }
        actions = actions.push(
            control(
                self.t("立即检测", if compact { "Check" } else { "Check now" }),
                if offline {
                    Length::Fill
                } else {
                    Length::Fixed(120.)
                },
            )
            .on_press_maybe(portal_controls.then_some(Message::Run(Command::Check)))
            .style(design::solid),
        );
        let mut summary = summary.push(Self::rule(false)).push(ipv6);
        if compact {
            summary = summary.push(self.browser_detection_entry());
        }
        summary.push(Self::rule(false)).push(actions).into()
    }
    fn detail_badge<'a>(
        &'a self,
        label: &'a str,
        role: fn(&Theme) -> Color,
        detail: HealthDetail,
        width: f32,
    ) -> Element<'a, Message> {
        button(badge_cell(label, role, width))
            .padding(0)
            .on_press(Message::HealthDetail(Some(detail)))
            .style(design::bare_button)
            .into()
    }

    fn health_badge<'a>(
        &'a self,
        health: &Health,
        detail: HealthDetail,
        width: f32,
    ) -> Element<'a, Message> {
        self.detail_badge(
            health_badge_label(health, self.english()),
            health_badge_role(health),
            detail,
            width,
        )
    }

    fn probe_outcome(
        &self,
        outcome: bitnet_core::ProbeOutcome,
        status: Option<u16>,
    ) -> &'static str {
        use bitnet_core::ProbeOutcome::*;
        match outcome {
            Match => self.t("符合预期", "Expected response"),
            UnexpectedStatus => self.t("响应状态与预期不同", "Unexpected status"),
            UnexpectedBody => self.t("响应内容与预期不同", "Unexpected response body"),
            InvalidTarget => self.t("地址无效", "Invalid address"),
            Timeout => self.t("超时", "Timed out"),
            RequestFailed if status.is_some() => self.t("响应读取失败", "Response read failed"),
            RequestFailed => self.t("连接失败", "Connection failed"),
            BodyLimit => self.t("响应内容过大", "Response too large"),
        }
    }

    fn address_visible(&self) -> Option<&str> {
        if self.ips_revealed {
            Some("")
        } else {
            self.held_ip.as_ref().map(|(value, _)| value.as_str())
        }
    }
    fn probe_card<'a>(
        &self,
        title: &str,
        target: &str,
        status: String,
        ok: bool,
        result: (&str, &str),
        elapsed_ms: u64,
    ) -> Element<'a, Message> {
        let check = row![
            iced::widget::canvas(Globe).width(16).height(16),
            text(title.to_owned())
                .font(design::family_medium())
                .size(15)
        ]
        .spacing(8)
        .align_y(alignment::Vertical::Center);
        let host = text(target.to_owned())
            .size(13)
            .width(Length::Fill)
            .wrapping(text::Wrapping::WordOrGlyph)
            .style(design::text_style(design::muted));
        let state = text(format!("● {status}"))
            .size(13)
            .style(design::text_style(if ok {
                design::success
            } else {
                design::danger
            }));
        let outcome = container(text(result.0.to_owned()).size(12))
            .padding([2, 7])
            .style(design::badge(design::muted));
        let note = text(result.1.to_owned()).size(13).width(Length::Fill);
        let time = text(format!("◷  {elapsed_ms} ms")).size(13);
        let content = if self.compact_dashboard() {
            let mut lines = column![
                row![container(check).width(Length::Fill), state]
                    .spacing(6)
                    .align_y(alignment::Vertical::Center),
                host,
                row![container(outcome).width(Length::Fill), time]
                    .spacing(6)
                    .align_y(alignment::Vertical::Center)
            ]
            .spacing(5);
            if !result.1.is_empty() {
                lines = lines.push(note);
            }
            lines
        } else {
            column![
                row![check, host, state]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center),
                row![outcome, note, time]
                    .spacing(8)
                    .align_y(alignment::Vertical::Center)
            ]
            .spacing(10)
        };
        card(content).into()
    }

    fn detail_value<'a>(
        &self,
        label: &'a str,
        value: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let d = design::get();
        if self.compact_dashboard() {
            column![
                text(label)
                    .size(12.)
                    .style(design::text_style(design::muted)),
                value,
            ]
            .spacing(3)
            .into()
        } else {
            row![
                text(label)
                    .size(d.typography.body)
                    .width(Length::Fixed(150.0))
                    .style(design::text_style(design::muted)),
                container(value)
                    .width(Length::Fill)
                    .align_x(alignment::Horizontal::Right),
            ]
            .spacing(d.space.md)
            .align_y(alignment::Vertical::Center)
            .into()
        }
    }

    fn health_detail_dialog(&self, detail: HealthDetail) -> Element<'_, Message> {
        use bitnet_core::{DnsMode, DnsProbeResult, Ipv6ProbeKind};
        let title = match detail {
            HealthDetail::Internet => self.t("互联网检测详情", "Internet check"),
            HealthDetail::Dns => self.t("DNS 检测详情", "DNS check"),
            HealthDetail::Ipv6 => self.t("IPv6 检测详情", "IPv6 check"),
        };
        let d = design::get();
        let detail_pair =
            |label: &'static str, value: String| self.detail_value(label, text(value).into());
        let mut evidence = column![].spacing(d.space.sm);
        if let Some(snapshot) = &self.snapshot {
            let health = match detail {
                HealthDetail::Ipv6 => self.ipv6_health_for_view(snapshot),
                _ => &snapshot.health,
            };
            let checked_at = match detail {
                HealthDetail::Ipv6 => health.ipv6_checked_at,
                _ => health.checked_at,
            };
            let checked_at = checked_at.map_or_else(
                || self.t("尚未检测", "Not checked yet").into(),
                viewers::timestamp,
            );
            evidence = evidence.push(detail_pair(
                self.t("最近检测时间", "Last checked"),
                checked_at,
            ));
            match detail {
                HealthDetail::Internet => {
                    let targets = snapshot.settings.configured_health_targets();
                    if health.health_probes.is_empty() {
                        evidence = evidence.push(
                            text(
                                health
                                    .internet_detail
                                    .as_deref()
                                    .unwrap_or(self.t("暂无站点检测记录", "No site results yet")),
                            )
                            .size(d.typography.meta),
                        );
                    }
                    for probe in &health.health_probes {
                        let name = targets
                            .get(probe.target.saturating_sub(1))
                            .map(|t| t.url.as_str())
                            .unwrap_or("—");
                        let status = probe
                            .status
                            .map_or_else(|| "—".into(), |code| format!("HTTP {code}"));
                        let transport = match probe.used_ipv6 {
                            Some(true) => self.t("本机连接 IPv6", "Local socket IPv6"),
                            Some(false) => self.t("本机连接 IPv4", "Local socket IPv4"),
                            None => "",
                        };
                        evidence = evidence.push(self.probe_card(
                            self.t("站点检测", "Site check"),
                            name.split_once("://").map_or(name, |(_, url)| url),
                            status,
                            probe.outcome == ProbeOutcome::Match,
                            (self.probe_outcome(probe.outcome, probe.status), transport),
                            probe.elapsed_ms,
                        ));
                    }
                }
                HealthDetail::Dns => {
                    let chips = |addresses: &[String]| -> Element<'_, Message> {
                        if addresses.is_empty() {
                            return text("—").into();
                        }
                        column(addresses.iter().map(|address| {
                            fixed_ip_chip(address, self.address_visible(), address.contains(':'))
                        }))
                        .spacing(d.space.xs)
                        .into()
                    };
                    let adapter = ipv6_adapter(snapshot);
                    let config = adapter.and_then(|adapter| adapter.dns_config.as_ref());
                    let mode = |mode| match mode {
                        Some(DnsMode::Automatic) => self.t("自动", "Automatic"),
                        Some(DnsMode::Manual) => self.t("手动", "Manual"),
                        None => self.t("未能读取", "Unavailable"),
                    };
                    let servers = config
                        .map(|config| {
                            config
                                .servers
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_else(|| {
                            adapter
                                .map(|item| item.dns.iter().map(ToString::to_string).collect())
                                .unwrap_or_default()
                        });
                    evidence = evidence
                        .push(detail_pair(
                            self.t("网卡", "Adapter"),
                            adapter.map_or("—", |item| item.name.as_str()).to_owned(),
                        ))
                        .push(detail_pair(
                            self.t("IPv4 DNS 设置", "IPv4 DNS mode"),
                            mode(config.and_then(|c| c.ipv4_mode)).to_owned(),
                        ))
                        .push(detail_pair(
                            self.t("IPv6 DNS 设置", "IPv6 DNS mode"),
                            mode(config.and_then(|c| c.ipv6_mode)).to_owned(),
                        ))
                        .push(self.detail_value(
                            self.t("当前 DNS 服务器", "Current DNS servers"),
                            chips(&servers),
                        ));
                    if let Some(probe) = &health.dns_probe {
                        let outcome = match probe.result {
                            DnsProbeResult::Ok => self.t("解析成功", "Resolved"),
                            DnsProbeResult::Timeout => self.t("查询超时", "Timed out"),
                            DnsProbeResult::Empty => self.t("未返回地址", "No addresses returned"),
                            DnsProbeResult::LookupFailed => self.t("查询失败", "Lookup failed"),
                        };
                        let count = format!("{} {}", probe.addresses, self.t("个地址", "IP(s)"));
                        evidence = evidence.push(self.probe_card(
                            self.t("域名解析", "DNS lookup"),
                            &probe.host,
                            outcome.to_owned(),
                            matches!(probe.result, DnsProbeResult::Ok),
                            (&count, ""),
                            probe.elapsed_ms,
                        ));
                        if !probe.resolved_addresses.is_empty() {
                            let answers: Vec<_> = probe
                                .resolved_addresses
                                .iter()
                                .map(ToString::to_string)
                                .collect();
                            evidence = evidence.push(self.detail_value(
                                self.t("返回地址", "Returned addresses"),
                                chips(&answers),
                            ));
                        }
                    }
                }
                HealthDetail::Ipv6 => {
                    let chip = |ip: Option<std::net::Ipv6Addr>,
                                local: bool|
                     -> Element<'_, Message> {
                        let value = ip.map_or_else(|| "—".into(), |ip| ip.to_string());
                        let preferred = local
                            && ip.is_some_and(|addr| {
                                snapshot
                                    .connection_ipv6
                                    .addresses
                                    .iter()
                                    .chain(snapshot.interfaces.iter().flat_map(|i| &i.ipv6_details))
                                    .find(|i| i.address == addr)
                                    .is_some_and(Ipv6AddressInfo::is_preferred)
                            });
                        let address =
                            sized_chip(&value, self.address_visible(), true, true, preferred);
                        let network = text(ip.map_or("", education_network_label))
                            .size(d.typography.meta)
                            .style(design::text_style(design::muted));
                        row![address, network]
                            .spacing(d.space.sm)
                            .align_y(alignment::Vertical::Center)
                            .wrap()
                            .into()
                    };
                    evidence = evidence.push(self.detail_value(
                        self.t("本机 IPv6", "Local IPv6"),
                        chip(health.local_ipv6, true),
                    ));
                    if let Some(adapter) = ipv6_adapter(snapshot) {
                        evidence = evidence
                            .push(detail_pair(self.t("网卡", "Adapter"), adapter.name.clone()))
                            .push(detail_pair(
                                self.t("地址状态", "Address status"),
                                self.ipv6_address_summary(adapter),
                            ));
                    }
                    evidence = evidence.push(self.detail_value(
                        self.t("站点所见出口 IPv6", "IPv6 seen by site"),
                        chip(health.confirmed_ipv6(), false),
                    ));
                    if let Some(reason) = health
                        .ipv6_detail
                        .as_ref()
                        .filter(|_| health.ipv6_status == health.observed_ipv6_status())
                    {
                        evidence = evidence.push(text(reason).size(d.typography.meta));
                    }
                    for probe in &health.ipv6_probes {
                        let check = match probe.kind {
                            Ipv6ProbeKind::Address => self.t("地址回显", "Address check"),
                            Ipv6ProbeKind::TestIpv6 => self.t("IPv6 连接", "IPv6 connectivity"),
                            Ipv6ProbeKind::DualStack => {
                                self.t("双栈连接", "Dual-stack connectivity")
                            }
                            Ipv6ProbeKind::LargePacket => self.t("大包测试", "Large packet check"),
                            Ipv6ProbeKind::Education => self.t("教育网测点", "Education check"),
                        };
                        // Results of a configured education point are joined to
                        // its settings entry by the stable identifier.
                        let configured = probe
                            .probe_id
                            .as_deref()
                            .and_then(|id| snapshot.settings.education_probe(id));
                        let provider = configured.map_or_else(
                            || {
                                snapshot
                                    .settings
                                    .ipv6_targets
                                    .get(probe.target.saturating_sub(1))
                                    .map_or("—", String::as_str)
                            },
                            |probe| probe.name.as_str(),
                        );
                        let direct_https = provider == bitnet_core::DNS_FREE_IPV6_TARGET;
                        let target = match probe.kind {
                            Ipv6ProbeKind::DualStack => "ds.test-ipv6.com".to_owned(),
                            Ipv6ProbeKind::LargePacket => format!("{provider} · 1600 B"),
                            _ if direct_https => self
                                .t("Cloudflare IPv6 直连", "Cloudflare IPv6 direct")
                                .into(),
                            _ => provider.to_owned(),
                        };
                        let transport = match probe.local_is_v6 {
                            Some(true) => self.t("本机连接 IPv6", "Local socket IPv6"),
                            Some(false) => self.t("本机连接 IPv4", "Local socket IPv4"),
                            None => "",
                        };
                        let outcome = if probe.echo == Some(Ipv6EchoKind::Challenge)
                            && configured.is_some_and(|probe| probe.needs_challenge)
                        {
                            self.t("挑战页（该测点需要挑战）", "Challenge page (expected)")
                        } else {
                            diagnostics::ipv6_probe_label(probe, self.english())
                        };
                        let progress = diagnostics::ipv6_read_progress(probe, self.english());
                        let note = match progress {
                            Some(bytes) if !transport.is_empty() => {
                                format!("{transport} · {bytes}")
                            }
                            Some(bytes) => bytes,
                            None => transport.to_owned(),
                        };
                        let status = probe
                            .status
                            .map_or_else(|| "—".into(), |code| format!("HTTP {code}"));
                        let host = target
                            .split_once("://")
                            .map_or(target.as_str(), |(_, rest)| {
                                rest.split('/').next().unwrap_or(rest)
                            });
                        let ok = probe.outcome == Some(ProbeOutcome::Match);
                        let host = if probe.kind == Ipv6ProbeKind::LargePacket
                            && !host.contains("1600 B")
                        {
                            format!("{host} · 1600 B")
                        } else {
                            host.to_owned()
                        };
                        evidence = evidence.push(self.probe_card(
                            check,
                            &host,
                            status,
                            ok,
                            (outcome, &note),
                            probe.elapsed_ms,
                        ));
                    }
                }
            }
        }
        let mut content = evidence;
        if detail == HealthDetail::Ipv6 {
            if let Some(adapter) = self
                .snapshot
                .as_ref()
                .filter(|snapshot| ipv6_maintenance_available(snapshot))
                .and_then(ipv6_adapter)
                .filter(|adapter| ipv6_maintenance_target(adapter).is_some())
            {
                content = content.push(self.ipv6_actions(adapter));
            }
        }
        self.dialog(
            title,
            content.spacing(d.space.sm).into(),
            Message::HealthDetail(None),
            NARROW,
            matches!(detail, HealthDetail::Ipv6 | HealthDetail::Dns)
                .then(|| ips_eye_button(self.ips_revealed)),
        )
    }

    fn usage_rows(
        &self,
        session: &bitnet_core::GatewaySession,
    ) -> iced::widget::Column<'_, Message> {
        let entry = |name: &'static str, value: Option<String>| {
            row![
                text(name)
                    .size(13)
                    .width(Length::Fill)
                    .style(design::text_style(design::muted)),
                text(value.unwrap_or_else(|| "—".into()))
                    .size(13)
                    .align_x(alignment::Horizontal::Right)
                    .width(Length::Fill)
            ]
            .spacing(8)
            .align_y(alignment::Vertical::Center)
        };
        column![
            entry(
                self.t("当前校园账号", "Campus account"),
                session.username.clone()
            ),
            entry(
                self.t("网关统计流量", "Gateway usage"),
                session.bytes_used.map(format_bytes)
            ),
            entry(
                self.t("网关累计在线时长", "Gateway online total"),
                session.online_seconds.map(format_duration)
            ),
            entry(
                self.t("账号余额", "Balance"),
                session
                    .balance
                    .filter(|n| n.is_finite())
                    .map(|value| format!("¥ {value:.2}"))
            )
        ]
        .spacing(9)
    }

    fn connection_details(&self) -> Element<'_, Message> {
        let Some(snapshot) = &self.snapshot else {
            return card(text(self.t("尚未连接后台", "Engine disconnected"))).into();
        };
        let mut details = self.usage_rows(&snapshot.session);
        details = details
            .push(pair(
                self.t("最近成功认证", "Last successful login"),
                self.relative_time(snapshot.last_success_at),
            ))
            .push(pair(
                self.t("重试次数", "Retry attempts"),
                snapshot.retry_count,
            ))
            .push(
                row![
                    button(self.t("诊断", "Diagnose"))
                        .on_press(Message::Navigate(Page::Diagnostics))
                        .style(action_style),
                    button(self.t("管理账号", "Manage accounts"))
                        .on_press(Message::Navigate(Page::Accounts))
                        .style(action_style),
                ]
                .spacing(8)
                .wrap(),
            );
        if let Some(error) = &snapshot.last_error {
            details = details.push(
                container(text(&error.message).size(12))
                    .clip(true)
                    .height(42)
                    .width(Length::Fill),
            );
        }
        card(details).into()
    }

    fn quick_login_warns_about_sign_out(&self) -> bool {
        !self.snapshot_current
            || self
                .snapshot
                .as_ref()
                .is_none_or(|snapshot| snapshot.session.auth != AuthState::Unauthenticated)
    }

    fn quick_login_messages(&self, draft: &AccountDraft) -> (Option<Message>, Option<Message>) {
        let username = draft.username.trim();
        if self.busy || !self.snapshot_current || username.is_empty() || draft.password.is_empty() {
            return (None, None);
        }
        let Some(snapshot) = &self.snapshot else {
            return (None, None);
        };
        let Some((network, _)) = confirmation_target(snapshot) else {
            return (None, None);
        };
        let once =
            (snapshot.session.auth != AuthState::Authenticated).then(|| Message::TemporaryLogin {
                expected_network: network.clone(),
                username: username.to_owned(),
            });
        let verify = Message::AccountSave {
            expected_network: network,
            allow_sign_out: self.quick_login_warns_about_sign_out(),
        };
        (once, Some(verify))
    }

    fn quick_login_actions(&self, draft: &AccountDraft) -> Element<'_, Message> {
        let (once, verify) = self.quick_login_messages(draft);
        row![
            action_button(self.t("单次登录", "Sign in once"), 128.0)
                .on_press_maybe(once)
                .style(design::solid),
            action_button(self.t("验证并保存", "Verify & save"), 128.0)
                .on_press_maybe(verify)
                .style(design::bare_button),
        ]
        .spacing(design::get().space.sm)
        .into()
    }

    fn quick_login_view<'a>(&'a self, draft: &'a AccountDraft) -> Element<'a, Message> {
        let editable = !self.busy;
        let (once, _) = self.quick_login_messages(draft);
        let mut body = column![
            input(self.t("校园账号", "Username"), &draft.username)
                .id("quick-login-username")
                .on_input_maybe(editable.then_some(Message::UsernameChanged))
                .on_submit_maybe(editable.then_some(Message::MoveFocus(false)))
                .padding(10),
            row![
                input(self.t("密码", "Password"), &draft.password)
                    .id("quick-login-password")
                    .secure(!self.password_visible())
                    .on_input_maybe(editable.then_some(Message::PasswordChanged))
                    .on_submit(once.unwrap_or(Message::IgnoreEnter))
                    .padding(10)
                    .width(Length::Fill),
                eye_button(self.password_visible()),
            ]
            .spacing(design::get().space.xs)
            .align_y(alignment::Vertical::Center),
        ]
        .spacing(design::get().card.gap);
        if self
            .snapshot
            .as_ref()
            .and_then(confirmation_target)
            .is_none()
        {
            body = body.push(
                text(self.t(
                    "请先连接校园网，或在「网络」中选择网卡。",
                    "Connect to the campus network or choose an adapter under Network.",
                ))
                .size(12),
            );
        } else if self.quick_login_warns_about_sign_out() {
            body = body.push(
                text(self.t(
                    "验证并保存可能中断当前登录和远程桌面。",
                    "Verify & save may interrupt your session and Remote Desktop.",
                ))
                .size(12),
            );
        }
        self.dialog(
            self.t("登录校园网", "Campus sign-in"),
            body.into(),
            Message::Cancel,
            NARROW,
            None,
        )
    }

    fn accounts_view(&self, size: Size) -> Element<'_, Message> {
        let d = design::get();
        let accounts = self
            .snapshot
            .as_ref()
            .map_or(&[][..], |s| s.accounts.as_slice());
        let selected = self
            .snapshot
            .as_ref()
            .and_then(|s| s.settings.selected_account.as_deref());
        let store_available = self
            .snapshot
            .as_ref()
            .is_none_or(|s| s.credential_store_available != Some(false));
        let available = !self.busy && self.snapshot_current && store_available;

        let mut rows = column![].spacing(0.0);
        if accounts.is_empty() {
            rows = rows.push(
                container(
                    text(if store_available {
                        self.t("尚未保存账号", "No saved accounts")
                    } else {
                        self.t(
                            "无法读取已保存账号，请检查后台服务。",
                            "Saved accounts unavailable. Check the background service.",
                        )
                    })
                    .size(d.typography.body)
                    .style(design::text_style(if store_available {
                        design::muted
                    } else {
                        design::warning
                    })),
                )
                .padding([d.space.lg, 0.0]),
            );
        }
        let capacity = page_capacity(size.height, 160.0, 44.0, 12);
        let range = page_window(accounts.len(), self.account_offset, capacity);
        for item in &accounts[range.clone()] {
            let is_selected = selected == Some(item.id.as_str());
            let target = self
                .snapshot
                .as_ref()
                .filter(|_| available)
                .and_then(|snapshot| SavedAccountTarget::capture(snapshot, &item.id));
            let is_online = self.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot.session.auth == AuthState::Authenticated
                    && snapshot.session.username.as_deref() == Some(item.username.as_str())
            });
            let cell_width = 96.0;
            let actionable = target.is_some() && !(is_selected && is_online);
            let state: Element<'_, Message> = if !actionable && (is_selected || is_online) {
                container(
                    text(if is_online {
                        self.t("已登录", "Online")
                    } else {
                        self.t("已选", "Selected")
                    })
                    .size(d.typography.meta)
                    .style(design::text_style(design::success))
                    .width(Length::Fill)
                    .align_x(alignment::Horizontal::Center),
                )
                .width(Length::Fixed(cell_width))
                .padding([3.0, 0.0])
                .style(design::tint(design::success, 0.14))
                .into()
            } else {
                let label = self.saved_account_action(is_online);
                button(button_label(label, d.typography.meta))
                    .on_press_maybe(target.map(Message::SwitchAccount))
                    .width(Length::Fixed(cell_width))
                    .padding([3.0, 0.0])
                    .style(design::bare_button)
                    .into()
            };

            rows = rows.push(
                row![
                    container({
                        let mut name = column![text(&item.username)
                            .size(d.typography.body)
                            .wrapping(text::Wrapping::None)
                            .ellipsis(text::Ellipsis::End)];
                        if actionable && (is_online || is_selected) {
                            name = name.push(
                                text(if is_online {
                                    self.t("已登录", "Online")
                                } else {
                                    self.t("已选", "Selected")
                                })
                                .size(d.typography.meta)
                                .style(design::text_style(design::muted)),
                            );
                        }
                        name
                    })
                    .width(Length::Fill)
                    .clip(true),
                    state,
                    icon_button(
                        trash_icon(14.0),
                        Message::Ask(Confirmation::DeleteAccount {
                            id: item.id.clone(),
                            unlock_at: None,
                            logout: None,
                        }),
                        30.0,
                    )
                    .style(design::bare_button),
                ]
                .spacing(d.space.sm)
                .align_y(alignment::Vertical::Center)
                .padding([d.space.sm, d.space.md]),
            );
        }

        let add = button(text(self.t("添加校园账号", "Add account")).size(d.typography.body))
            .on_press_maybe((!self.busy && self.snapshot_current).then_some(Message::AccountAdd))
            .padding([d.space.xs + 2.0, d.space.md])
            .style(design::solid);
        let mut content = column![rows].spacing(d.card.gap);
        if accounts.len() > capacity {
            content = content.push(self.page_controls(
                accounts.len(),
                range,
                capacity,
                Message::AccountPage,
            ));
        }
        content.push(Self::rule(false)).push(row![add]).into()
    }

    fn account_verify_message(&self) -> Option<Message> {
        let ready = !self.busy
            && self.snapshot_current
            && self.snapshot.as_ref().and_then(selected_binding).is_some()
            && !self.account.username.trim().is_empty()
            && !self.account.password.is_empty();
        ready
            .then(|| self.snapshot.as_ref().and_then(confirmation_target))
            .flatten()
            .map(|(expected_network, _)| Message::AccountSave {
                expected_network,
                allow_sign_out: true,
            })
    }
    fn add_account_actions(&self) -> Element<'_, Message> {
        let d = design::get();
        let verifying = self.credential_request == Some(CredentialRequest::VerifyAccount);
        let verify = self.account_verify_message();
        Element::from(
            row![
                Space::new().width(Length::Fill),
                button(text(self.t("取消", "Cancel")).size(d.typography.body))
                    .on_press_maybe((!verifying).then_some(Message::AccountCancel))
                    .padding([d.space.xs + 2.0, d.space.md])
                    .style(design::bare_button),
                button(
                    text(if verifying {
                        self.t("正在验证登录…", "Verifying sign-in…")
                    } else {
                        self.t("验证并保存", "Verify and save")
                    })
                    .size(d.typography.body)
                )
                .on_press_maybe(verify)
                .padding([d.space.xs + 2.0, d.space.md])
                .style(design::solid),
            ]
            .spacing(d.space.sm),
        )
    }
    fn add_account_dialog(&self) -> Element<'_, Message> {
        let d = design::get();
        let mut adapters = Vec::new();
        let mut current = None;
        if let Some(snapshot) = &self.snapshot {
            adapters.extend(snapshot.interfaces.iter().filter(|interface| {
                interface.binding().is_some() && !is_alternate_adapter(interface)
            }));
            current = selected_binding(snapshot).and_then(|binding| {
                adapters
                    .iter()
                    .copied()
                    .find(|interface| interface.id == binding.interface_id)
            });
            if current.is_none() {
                current = selected_binding(snapshot).and_then(|binding| {
                    snapshot
                        .interfaces
                        .iter()
                        .find(|interface| interface.id == binding.interface_id)
                });
                if let Some(interface) = current {
                    adapters.push(interface);
                }
            }
        }
        let label = |interface: &&bitnet_core::NetworkInterface| match &interface.ssid {
            Some(ssid) => format!("{} ({ssid})", interface.name),
            None => interface.name.clone(),
        };
        let verify = self.account_verify_message();
        let compact = self.compact_dashboard();
        let padding = if compact {
            [3., 6.]
        } else {
            [d.space.sm, d.space.md]
        };
        let verifying = self.credential_request == Some(CredentialRequest::VerifyAccount);
        let body = column![
            field_row(
                self.t(
                    "校园账号",
                    if compact { "Account" } else { "Campus account" }
                ),
                input(
                    self.t(
                        "学号或账号",
                        if compact {
                            "Student ID"
                        } else {
                            "Student ID or username"
                        }
                    ),
                    &self.account.username
                )
                .id("add-account-username")
                .on_input_maybe((!verifying).then_some(Message::UsernameChanged))
                .on_submit_maybe((!verifying).then_some(Message::MoveFocus(false)))
                .padding(padding)
                .into(),
            ),
            field_row(
                self.t("密码", "Password"),
                row![
                    input(
                        self.t(
                            "校园网密码",
                            if compact {
                                "Password"
                            } else {
                                "Campus password"
                            }
                        ),
                        &self.account.password
                    )
                    .secure(!self.password_visible())
                    .on_input_maybe((!verifying).then_some(Message::PasswordChanged))
                    .on_submit(verify.clone().unwrap_or(Message::IgnoreEnter))
                    .padding(padding)
                    .width(Length::Fill),
                    eye_button_height(
                        self.password_visible(),
                        padding[0] * 2.0 + d.typography.body * d.typography.line_height
                    ),
                ]
                .spacing(d.space.xs)
                .align_y(alignment::Vertical::Center)
                .into(),
            ),
            field_row(
                self.t("认证网络", "Network"),
                pick_list(current, adapters, label)
                    .on_select(move |interface| Message::InterfaceSelected(Some((
                        interface.id.clone(),
                        interface.ssid.clone(),
                    ))))
                    .style(design::picker)
                    .padding(padding)
                    .text_size(d.typography.body)
                    .width(Length::Fill)
                    .into(),
            ),
            Element::from(
                text(self.t(
                    "网卡选择立即保存。验证会退出当前账号，远程桌面可能断开。验证通过后保存账号。",
                    "Adapter changes are saved immediately. Verification signs out first and may disconnect Remote Desktop. The account is saved on success."
                ))
                .size(12)
                .style(design::text_style(design::warning))
            ),
        ]
        .spacing(if compact { 4. } else { d.card.gap });

        self.dialog(
            self.t("添加校园账号", "Add account"),
            body.into(),
            Message::AccountCancel,
            NARROW,
            None,
        )
    }

    fn editor_footer(&self, cancel: Message) -> Element<'_, Message> {
        let save = if matches!(cancel, Message::CancelHealthEditor) {
            Message::SaveHealthEditor
        } else {
            Message::SettingsAction(SettingsAction::SaveIpv6Targets)
        };
        let mut actions = row![].spacing(5).align_y(alignment::Vertical::Center);
        if let Some(Err(error)) = &self.settings_actions.editor_result {
            actions = actions.push(
                text(if self.english() {
                    "Check URLs and matching rules"
                } else {
                    error.as_str()
                })
                .size(12)
                .style(design::text_style(design::danger))
                .width(Length::Fill),
            );
        }
        if matches!(&cancel, Message::CancelHealthEditor) {
            actions = actions.push(
                button(text(self.t("添加地址", "Add URL")).size(design::get().typography.body))
                    .on_press_maybe(
                        self.health_editor
                            .as_ref()
                            .is_some_and(|entries| entries.len() < MAX_HEALTH_TARGETS)
                            .then_some(Message::HealthEntryAdded),
                    )
                    .padding([design::get().space.xs + 2.0, design::get().space.md])
                    .style(design::bare_button),
            );
        }
        actions
            .push(
                button(self.t("取消", "Cancel"))
                    .on_press(cancel)
                    .style(design::bare_button),
            )
            .push(
                button(self.t("保存", "Save"))
                    .on_press_maybe(
                        (!self.busy && matches!(self.settings_actions.editor_result, Some(Ok(()))))
                            .then_some(save),
                    )
                    .style(design::solid),
            )
            .into()
    }
    fn health_editor_view<'a>(&'a self, entries: &'a [HealthTarget]) -> Element<'a, Message> {
        let d = design::get();
        let english = self.english();
        let mut content = column![text(self.t(
            "设置每个地址的成功条件，最多添加 8 个地址。",
            "Set a success condition for each URL. You can add up to 8 URLs.",
        ))
        .size(d.typography.meta)
        .style(design::text_style(design::muted)),]
        .spacing(d.space.sm);

        for (index, entry) in entries.iter().enumerate() {
            let placeholder = match entry.condition {
                HealthCondition::AnySuccess => None,
                HealthCondition::Status => Some(self.t("例如 204", "e.g. 204")),
                HealthCondition::BodyEquals | HealthCondition::BodyContains => {
                    Some(self.t("输入文字", "Expected text"))
                }
            };
            let narrow = self.compact_dashboard();
            let address = input("https://…", &entry.url)
                .on_input(move |v| Message::HealthEntryChanged(index, v))
                .size(d.typography.meta)
                .padding([d.space.xs, d.space.sm])
                .width(Length::Fill);
            let condition = pick_list(
                Some(entry.condition),
                HealthCondition::ALL,
                move |c: &HealthCondition| c.label(english).to_owned(),
            )
            .on_select(move |v| Message::HealthEntryExpectChanged(index, v))
            .style(design::picker)
            .text_size(d.typography.meta)
            .padding([d.space.xs, d.space.sm])
            .width(if narrow {
                Length::Fill
            } else {
                Length::Fixed(if english { 170. } else { 132. })
            });
            let value: Element<'_, Message> = match placeholder {
                Some(hint) => input(hint, &entry.value)
                    .on_input(move |v| Message::HealthEntryValueChanged(index, v))
                    .size(d.typography.meta)
                    .padding([d.space.xs, d.space.sm])
                    .width(if narrow {
                        Length::Fill
                    } else {
                        Length::Fixed(158.)
                    })
                    .into(),
                None => Space::new().width(if narrow { 0. } else { 158. }).into(),
            };
            let remove = remove_target(
                self.t("删除地址", "Remove URL"),
                Message::HealthEntryRemoved(index),
            );
            content = if narrow {
                content
                    .push(
                        row![address, remove]
                            .spacing(4)
                            .align_y(alignment::Vertical::Center),
                    )
                    .push(
                        row![condition, value]
                            .spacing(4)
                            .align_y(alignment::Vertical::Center),
                    )
            } else {
                content.push(
                    row![address, condition, value, remove]
                        .spacing(d.space.sm)
                        .align_y(alignment::Vertical::Center),
                )
            };
        }

        self.dialog(
            self.t("修改健康探测地址", "Edit health check URLs"),
            content.into(),
            Message::CancelHealthEditor,
            WIDE,
            None,
        )
    }

    fn service_view(&self) -> Element<'_, Message> {
        let d = design::get();
        let service = self.observed_service();
        let installed = service.is_some_and(|service| service.installed);
        let running = service.is_some_and(|service| service.running);
        let startup = service.is_some_and(|service| service.enabled);
        let idle = !self.busy && !self.connecting;
        let maintenance_ready = idle && !preview_only();
        let known = service.is_some_and(|service| service.detail.is_none());

        let compact = self.compact_dashboard();
        let width = if compact {
            86.
        } else if self.english() {
            124.
        } else {
            104.
        };
        let status_width = if compact { 72. } else { 100. };
        let control = |label: &'static str,
                       message: Option<Message>,
                       style: fn(&Theme, button::Status) -> button::Style| {
            action_button(label, width)
                .padding([if compact { 4. } else { d.space.xs + 2.0 }, d.space.sm])
                .style(if message.is_some() {
                    style
                } else {
                    design::disabled_button
                })
                .on_press_maybe(message)
        };
        let maintenance = |action, enabled: bool| {
            (maintenance_ready && enabled)
                .then_some(Message::Ask(Confirmation::Maintenance(action)))
        };
        let status = |label| {
            service_status(
                label,
                Length::Fixed(status_width),
                13.,
                [if compact { 4. } else { d.space.xs + 2.0 }, d.space.sm],
            )
        };

        let install = if installed {
            let mut actions = row![
                status(self.t("已安装", "Installed")),
                control(
                    self.t("修复安装", "Repair"),
                    maintenance(MaintenanceAction::Repair, true),
                    design::bare_button,
                )
            ];
            {
                actions = actions.push(control(
                    self.t(
                        "卸载后台",
                        if compact { "Remove" } else { "Remove service" },
                    ),
                    maintenance(MaintenanceAction::ServiceRemove { purge: false }, true),
                    design::danger_outline,
                ));
            }
            actions
        } else if known {
            row![control(
                self.t(
                    "安装系统后台",
                    if compact {
                        "Install"
                    } else {
                        "Install system service"
                    }
                ),
                maintenance(MaintenanceAction::ServiceInstall, known),
                design::solid,
            )]
        } else {
            row![text(if known {
                self.t("未安装", "Not installed")
            } else {
                self.t("状态不可用", "Status unavailable")
            })]
        };
        let state = |on: bool, yes, no| -> Element<'_, Message> {
            if !known {
                text("—").width(status_width).center().into()
            } else if on {
                status(yes)
            } else {
                text(no)
                    .size(13)
                    .width(status_width)
                    .align_x(alignment::Horizontal::Center)
                    .style(design::text_style(design::muted))
                    .into()
            }
        };
        let run = row![
            state(
                running,
                self.t("正在运行", "Running"),
                self.t("未运行", "Stopped")
            ),
            control(
                self.t("启动后台", if compact { "Start" } else { "Start service" }),
                maintenance(
                    MaintenanceAction::ServiceStart,
                    installed && !running && self.can_start_service()
                ),
                design::bare_button
            ),
            control(
                self.t("停止后台", if compact { "Stop" } else { "Stop service" }),
                maintenance(MaintenanceAction::ServiceStop, running && known),
                design::bare_button
            )
        ];
        let boot = row![
            state(
                startup,
                self.t("已启用", "Enabled"),
                self.t("已停用", "Disabled")
            ),
            control(
                self.t("启用", "Enable"),
                (maintenance_ready && known && installed && !startup)
                    .then_some(Message::SetServiceAutostart(true)),
                design::bare_button
            ),
            control(
                self.t("停用", "Disable"),
                (maintenance_ready && known && installed && startup)
                    .then_some(Message::SetServiceAutostart(false)),
                design::bare_button
            )
        ];
        let field =
            |name: &'static str, actions: Element<'static, Message>| -> Element<'static, Message> {
                let label = text(name).size(13).width(Length::Fill);
                if compact {
                    column![label, actions].spacing(3).into()
                } else {
                    row![label, actions]
                        .align_y(alignment::Vertical::Center)
                        .into()
                }
            };
        let mut rows = if !installed && known {
            column![
                text(self.t("尚未安装", "Not installed"))
                    .font(design::family_medium())
                    .size(17),
                text(self.t(
                    "开机后即可自动连接校园网，适合需要远程桌面的电脑。",
                    "Connect before sign-in, including when you need Remote Desktop."
                ))
                .size(12)
                .style(design::text_style(design::muted)),
                Self::rule(false),
                field(
                    self.t("需要管理员权限", "Administrator required"),
                    install.into()
                )
            ]
            .spacing(if compact { 6 } else { 10 })
        } else {
            column![
                field(
                    self.t("服务安装", "Installation"),
                    install
                        .spacing(6)
                        .align_y(alignment::Vertical::Center)
                        .into()
                ),
                Self::rule(false),
                field(
                    self.t("服务运行", "Service status"),
                    run.spacing(6).align_y(alignment::Vertical::Center).into()
                ),
                Self::rule(false),
                field(
                    self.t("开机启动", "Start at boot"),
                    boot.spacing(6).align_y(alignment::Vertical::Center).into()
                ),
            ]
            .spacing(if compact { 6 } else { 10 })
        };
        if let Some(detail) = service.and_then(|s| s.detail.as_deref()) {
            rows = rows.push(text(detail).size(12));
        }
        rows.into()
    }
    fn supports_daily_statistics(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_some_and(|s| s.capabilities.iter().any(|c| c == "statistics_24h"))
    }

    fn statistics_view(&self) -> Element<'_, Message> {
        let d = design::get();
        let value_width = if self.compact_dashboard() { 76. } else { 104. };
        let daily = self.supports_daily_statistics();
        let mut stripe = zebra_stats(daily, value_width);
        macro_rules! stripe {
            ($k:expr,$t:expr,$v:expr $(,)?) => {
                stripe($k, ($t).to_string(), ($v).to_string(), (false, false))
            };
        }
        let mut content = column![].spacing(d.content.gap);
        if let Some(statistics) = &self.statistics {
            if !daily {
                content = content.push(
                    text(self.t(
                        "更新后台后可查看最近 24 小时统计",
                        "Update the engine for 24-hour statistics",
                    ))
                    .size(12)
                    .style(design::text_style(design::muted)),
                );
            }
            let header = container(
                row![
                    text("").width(Length::Fill),
                    text(self.t("最近 24 小时", "Last 24 h"))
                        .size(13)
                        .width(Length::Fixed(value_width))
                        .align_x(alignment::Horizontal::Right)
                        .style(design::text_style(design::muted)),
                    text(self.t("总计", "Total"))
                        .size(13)
                        .width(Length::Fixed(value_width))
                        .align_x(alignment::Horizontal::Right)
                        .style(design::text_style(design::muted)),
                ]
                .spacing(12)
                .align_y(alignment::Vertical::Center),
            )
            .padding([6, 10]);
            content = content.push(column![
                header,
                stripe!(
                    self.t("登录成功", "Successful logins"),
                    statistics.today_login_successes,
                    statistics.login_successes
                ),
                stripe!(
                    self.t("登录失败", "Failed logins"),
                    statistics.today_login_failures,
                    statistics.login_failures
                ),
                stripe(
                    self.t("恢复连接", "Reconnections"),
                    statistics.today_reconnects.to_string(),
                    statistics.reconnects.to_string(),
                    (statistics.today_reconnects > 0, statistics.reconnects > 0)
                ),
                stripe!(
                    self.t("事件总数", "Activity events"),
                    statistics.today_events,
                    statistics.events
                ),
                stripe!(
                    self.t("累计在线时间", "Observed online duration"),
                    format_duration(statistics.today_observed_online_seconds),
                    format_duration(statistics.observed_online_seconds)
                ),
                stripe!(
                    self.t("最长连续在线", "Longest observed online segment"),
                    format_duration(statistics.today_longest_observed_online_seconds),
                    format_duration(statistics.longest_observed_online_seconds)
                ),
                stripe(
                    self.t("掉线次数", "Disconnections"),
                    statistics.today_session_interruptions.to_string(),
                    statistics.session_interruptions.to_string(),
                    (
                        statistics.today_session_interruptions > 0,
                        statistics.session_interruptions > 0
                    )
                ),
                stripe(
                    self.t("网络异常次数", "Health anomalies"),
                    statistics.today_health_anomalies.to_string(),
                    statistics.health_anomalies.to_string(),
                    (
                        statistics.today_health_anomalies > 0,
                        statistics.health_anomalies > 0
                    )
                ),
                stripe!(
                    self.t("最近成功", "Last success"),
                    self.relative_time(statistics.today_last_success_at),
                    self.relative_time(statistics.last_success_at)
                ),
                stripe!(
                    self.t("平均恢复时间", "Average recovery time"),
                    statistics
                        .today_average_recovery_ms
                        .map(|ms| format!("{:.1} s", ms as f64 / 1000.0))
                        .unwrap_or_else(|| "—".into()),
                    statistics
                        .average_recovery_ms
                        .map(|ms| format!("{:.1} s", ms as f64 / 1000.0))
                        .unwrap_or_else(|| "—".into())
                ),
            ]);
        } else {
            content = content.push(text(if self.dashboard.stats_read.failed {
                self.t("读取统计失败", "Statistics unavailable")
            } else {
                self.t("正在读取统计", "Loading statistics")
            }));
        }
        content.into()
    }

    fn diagnostic_actions(&self) -> Element<'_, Message> {
        let d = design::get();
        let ready = self.diagnostics.is_some();
        let actions = row![
            button(
                text(if ready {
                    self.t("重新检测", "Check again")
                } else {
                    self.t("诊断网络", "Diagnose network")
                })
                .size(d.typography.body)
            )
            .on_press_maybe(
                self.can_run_diagnostics()
                    .then_some(Message::RunDiagnostics)
            )
            .padding([d.space.xs + 2.0, d.space.md])
            .style(design::solid),
            button(text(self.t("完整报告", "Full report")).size(d.typography.body))
                .on_press_maybe(ready.then_some(Message::Navigate(Page::Report)))
                .padding([d.space.xs + 2.0, d.space.md])
                .style(design::bare_button),
            button(if self.ipv6_repair.show_evidence {
                self.t("收起依据", "Hide evidence")
            } else {
                self.t("查看依据", "Show evidence")
            })
            .on_press_maybe(ready.then_some(Message::ToggleDiagnosticEvidence))
            .padding([d.space.xs + 2.0, d.space.md])
            .style(design::bare_button)
        ]
        .spacing(d.space.sm)
        .align_y(alignment::Vertical::Center)
        .wrap();
        actions.into()
    }
    fn diagnostics_view(&self) -> Element<'_, Message> {
        let d = design::get();
        let mut results = column![].spacing(d.space.sm);
        if let Some(status) = &self.ipv6_repair.result {
            results = results.push(self.repair_result_view(status));
        }
        let report: Element<'_, Message> = match &self.diagnostics {
            None => text(if self.diagnostics_running {
                self.t("正在收集网络信息…", "Collecting network information…")
            } else {
                self.t(
                    "诊断当前网络，然后查看检测过程和网络出口。",
                    "Run diagnostics to inspect network checks and egress.",
                )
            })
            .size(d.typography.meta)
            .style(design::text_style(design::muted))
            .into(),
            Some(report) => {
                let assessment = &report.ipv6;
                let mut content = column![row![
                    text(self.t("本次检测", "Current checks"))
                        .font(design::family_medium())
                        .size(d.typography.section_title)
                        .width(Length::Fill),
                    text(viewers::timestamp(report.checked_at))
                        .size(d.typography.meta)
                        .style(design::text_style(design::muted)),
                ]
                .align_y(alignment::Vertical::Center)]
                .spacing(d.space.sm);
                for finding in &report.findings {
                    content = content.push(
                        text(finding)
                            .size(d.typography.body)
                            .style(design::text_style(design::warning)),
                    );
                }
                for (name, value) in &report.summary {
                    content = content.push(pair(name, value));
                }
                if assessment.recommendation.is_some() {
                    content = content.push(Self::rule(false));
                }
                if let Some(adapter) = assessment
                    .target
                    .as_ref()
                    .filter(|_| !assessment.recovered)
                    .and_then(|target| {
                        assessment
                            .adapters
                            .iter()
                            .find(|adapter| &adapter.target == target)
                    })
                {
                    content =
                        content.push(pair(self.t("修复网卡", "Repair adapter"), &adapter.name));
                } else if !assessment.recovered && !assessment.adapters.is_empty() {
                    let entries = (0..assessment.adapters.len()).collect::<Vec<_>>();
                    let adapters = &assessment.adapters;
                    content = content.push(
                        pick_list(None::<usize>, entries, move |index| {
                            adapters[*index].name.clone()
                        })
                        .placeholder(self.t("选择需要检查的网卡", "Choose an adapter to check"))
                        .on_select(move |index| {
                            Message::SelectRepairAdapter(adapters[index].target.clone())
                        })
                        .style(design::picker),
                    );
                }
                let mut repair_actions = row![].spacing(d.space.sm);
                if let Some(label) = self.guided_repair_label(false) {
                    repair_actions = repair_actions.push(
                        button(label)
                            .style(design::solid)
                            .on_press(Message::AskIpv6Repair(false)),
                    );
                }
                if let Some(label) = self.guided_repair_label(true) {
                    repair_actions = repair_actions.push(
                        button(label)
                            .style(design::danger_outline)
                            .on_press(Message::AskIpv6Repair(true)),
                    );
                }
                if self.guided_repair_label(false).is_some()
                    || self.guided_repair_label(true).is_some()
                {
                    content = content.push(repair_actions.wrap());
                }
                if self.ipv6_repair.show_evidence {
                    let mut evidence = column![].spacing(d.space.xs);
                    if let Some(before) = self.ipv6_repair.before() {
                        evidence = evidence.push(pair(self.t("修复前", "Before repair"), before));
                    }
                    for (label, value) in &assessment.evidence {
                        evidence = evidence.push(pair(label, value));
                    }
                    content = content.push(evidence);
                }
                content.into()
            }
        };

        results = results.push(report);
        card(results).into()
    }

    fn repair_result_view<'a>(&'a self, result: &'a RepairResult) -> Element<'a, Message> {
        let (message, path, role): (&str, Option<&std::path::Path>, fn(&Theme) -> Color) =
            match result {
                RepairResult::Applying => (
                    self.t("正在修复…", "Applying repair…"),
                    None,
                    design::accent,
                ),
                RepairResult::Rechecking => (
                    self.t("正在复测 IPv6…", "Checking IPv6 again…"),
                    None,
                    design::accent,
                ),
                RepairResult::Recovered => (
                    self.t("IPv6 已恢复", "IPv6 is working again"),
                    None,
                    design::success,
                ),
                RepairResult::StillUnavailable => (
                    self.t(
                        "复测仍未收到公网 IPv6 回显",
                        "Still no public IPv6 echo after repair",
                    ),
                    None,
                    design::physical,
                ),
                RepairResult::Cancelled => (
                    self.t("已取消修复", "Repair cancelled"),
                    None,
                    design::muted,
                ),
                RepairResult::Failed(error) => (error.message.as_str(), None, design::danger),
                RepairResult::RebootRequired(path, interrupted) => (
                    if *interrupted {
                        self.t(
                            "重置未完整结束，重启后检查网络",
                            "Reset was interrupted. Check the network after restart.",
                        )
                    } else {
                        self.t(
                            "等待用户重启，重新打开 BitNet 后会复测",
                            "Restart Windows, then reopen BitNet to recheck IPv6.",
                        )
                    },
                    Some(path.as_path()),
                    design::physical,
                ),
                RepairResult::AfterReboot {
                    recovered,
                    interrupted,
                    backup_dir,
                } => (
                    match (*recovered, *interrupted) {
                        (true, _) => {
                            self.t("重启后已确认 IPv6 可用", "IPv6 verified after restart")
                        }
                        (false, true) => self.t(
                            "重置未完整结束，重启后仍无法确认 IPv6",
                            "Reset was interrupted. IPv6 is still unconfirmed after restart.",
                        ),
                        (false, false) => self.t(
                            "重启后仍未收到公网 IPv6 回显",
                            "No public IPv6 echo after restart",
                        ),
                    },
                    Some(backup_dir.as_path()),
                    if *recovered {
                        design::success
                    } else {
                        design::physical
                    },
                ),
            };
        let after_reboot = matches!(result, RepairResult::AfterReboot { .. });
        let mut result = column![badge(message, role)].spacing(design::get().space.xs);
        if let Some(path) = path.filter(|path| !path.as_os_str().is_empty()) {
            result = result.push(pair(self.t("本地备份", "Local backup"), path.display()));
        }
        if after_reboot && self.ipv6_repair.acknowledged() == Some(false) {
            result = result.push(
                text(self.t(
                    "本次完成状态未能写入；下次打开 BitNet 会再次复测，届时可重新确认。",
                    "This completion could not be recorded. The next launch rechecks and can acknowledge again.",
                ))
                .size(12)
                .style(design::text_style(design::muted)),
            );
        }
        result.into()
    }

    fn network_facts_line(&self) -> Element<'_, Message> {
        let Some(snapshot) = &self.snapshot else {
            return Space::new().into();
        };
        let Some(interface) = ipv6_adapter(snapshot) else {
            return Space::new().into();
        };
        let virtual_adapter = interface.virtual_adapter;
        let name = match &interface.ssid {
            Some(ssid) => format!("{}-{ssid}", interface.name),
            None => interface.name.clone(),
        };
        let d = design::get();
        row![
            text(name).size(d.typography.body),
            badge(
                if virtual_adapter {
                    self.t("虚拟", "Virtual")
                } else {
                    self.t("物理", "Physical")
                },
                design::muted,
            ),
        ]
        .spacing(d.space.sm)
        .align_y(alignment::Vertical::Center)
        .into()
    }

    fn switch_account_detail(&self, target: &SavedAccountTarget) -> String {
        let current = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| {
                snapshot.session.username.clone().or_else(|| {
                    snapshot
                        .settings
                        .selected_account
                        .as_deref()
                        .and_then(|id| {
                            snapshot
                                .accounts
                                .iter()
                                .find(|account| account.id == id)
                                .map(|account| account.username.clone())
                        })
                })
            })
            .unwrap_or_else(|| "—".into());
        let adapter = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| {
                let binding = selected_binding(snapshot)?;
                let interface = snapshot
                    .interfaces
                    .iter()
                    .find(|interface| interface.id == binding.interface_id)?;
                Some(match &interface.ssid {
                    Some(ssid) => format!("{}-{ssid}", interface.name),
                    None => interface.name.clone(),
                })
            })
            .unwrap_or_else(|| "—".into());
        if self.english() {
            format!(
                "Switching from {current} to {} on adapter {adapter}.\nRemote Desktop may disconnect briefly.",
                target.username
            )
        } else {
            format!(
                "将从{current}切换为{}，在网卡{adapter}上操作。\n远程桌面可能短暂断连",
                target.username
            )
        }
    }

    fn saved_account_action(&self, online: bool) -> &'static str {
        if online {
            self.t("选用", "Select")
        } else if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.session.auth == AuthState::Unauthenticated)
        {
            self.t("登录", "Sign in")
        } else {
            self.t("切换", "Switch")
        }
    }

    fn delete_target<'a>(
        &'a self,
        confirmation: &'a Confirmation,
    ) -> Option<(&'static str, &'a str)> {
        let snapshot = self.snapshot.as_ref();
        match confirmation {
            Confirmation::DeleteAccount { id, .. } => Some((
                self.t("账号", "Account"),
                snapshot
                    .and_then(|s| s.accounts.iter().find(|a| a.id == *id))
                    .map_or(id.as_str(), |a| a.username.as_str()),
            )),
            Confirmation::DeleteProfile(id) => Some((
                self.t("认证环境", "Profile"),
                snapshot
                    .and_then(|s| s.settings.profiles.iter().find(|p| p.id == *id))
                    .map_or(id.as_str(), |p| p.name.as_str()),
            )),
            Confirmation::DeleteRule(id) => Some((
                self.t("网络规则", "Rule"),
                self.draft
                    .settings
                    .rules
                    .iter()
                    .find(|r| r.id == *id)
                    .map_or(id.as_str(), |r| r.name.as_str()),
            )),
            _ => None,
        }
    }

    fn confirmation_view(&self, confirmation: &Confirmation) -> Element<'_, Message> {
        let (title, detail) = match confirmation {
            Confirmation::SwitchAccount(target) => (
                self.t("切换校园账号？", "Switch campus account?"),
                self.switch_account_detail(target),
            ),
            other => {
                let (title, detail) = match other {
                    Confirmation::Ipv6Repair(request) => (
                self.ipv6_repair_label(&request.action),
                self.ipv6_repair_confirmation(&request.action),
            ),
            Confirmation::DeleteProfile(_) => (self.t("删除保存的认证环境？", "Delete this authentication profile?"), self.t("删除该环境快照，不删除账号密码。实际使用的认证目标和当前会话由引擎按统一规则处理。", "Remove this saved profile without deleting account passwords. The engine applies its shared rules to the active configuration and session.")),
            Confirmation::LoginOnce => (self.t("确认单次使用已存账号？", "Use saved account once?"), self.t("仅授权在此网络登录一次，自动登录仍需信任此网络。", "Allow one sign-in on this network. Automatic sign-in requires network trust.")),
            Confirmation::EnableAutomatic { .. } => (self.t("信任当前网络并启用自动认证？", "Trust this network and enable automatic authentication?"), self.t("BITNET将会主动对此网络尝试自动登录", "BITNET will actively try automatic sign-in on this network.")),
            Confirmation::SwitchAccount(_) => unreachable!(),
            Confirmation::Logout => (self.t("确认注销校园网？", "Disconnect the campus session?"), self.t("可能影响共享这个认证会话的设备。注销后自动认证保持暂停，直到你主动恢复。", "Devices sharing this session may lose connectivity. Automatic authentication stays paused until you resume it.")),
            Confirmation::DisableTraffic => (
                self.t("停用自动切换？", "Disable auto-switch?"),
                self.t("已保存的账号及当前连接保持不变。", "Your saved accounts and current connection will stay the same."),
            ),
            Confirmation::ForceLogin => (self.t("强制重新认证？", "Force reauthentication?"), self.t("将执行完整的重新认证流程，可能影响共享连接。", "A full reauthentication may affect devices sharing this connection.")),
            Confirmation::DeleteAccount { unlock_at: Some(_), .. } => (
                self.t("删除正在使用的账号？", "Delete an account in use?"),
                self.t(
                    "此账号已选中或已登录。删除账号和保存的密码可能中断连接，建议先切换账号。\n5 秒后可继续删除。",
                    "This account is selected or signed in. Deleting it and its saved password may interrupt the connection. Consider switching accounts first.\nYou can delete it after 5 seconds.",
                ),
            ),
            Confirmation::DeleteAccount { .. } => (self.t("删除已保存的账号？", "Delete the saved account?"), self.t("账号及保存的密码将被删除。", "The account and saved password will be deleted.")),
            Confirmation::DeleteRule(_) => (self.t("删除网络规则？", "Delete this network rule?"), self.t("更改将立即保存，之后的自动认证使用剩余规则。", "This change is saved immediately. Future authentication uses the remaining rules.")),
            Confirmation::ClearLogs { .. } => (self.t("清除诊断日志？", "Clear diagnostic logs?"), self.t("清除已写入本机的诊断日志。连接历史和运行统计仍可查看。", "Clear the diagnostic log files on this computer. Connection history and statistics stay available.")),
            Confirmation::Maintenance(action) => match action {
                MaintenanceAction::ServiceInstall => (self.t("安装系统后台？", "Install system service?"), self.t("需要管理员确认。安装后，BitNet 可在系统登录前自动连接校园网。", "Administrator approval is required. Once installed, BitNet can connect to the campus network before you sign in to this computer.")),
                MaintenanceAction::ServiceStart => (self.t("启动后台服务？", "Start service?"), self.t("此操作可能请求管理员确认，之后将重新连接后台。", "Administrator approval may be requested before the interface reconnects to the service.")),
                MaintenanceAction::ServiceStop => (
                    self.t("停止后台服务？", "Stop service?"),
                    self.t(
                        "暂停所有本机用户的自动登录和连接检测。已登录的校园网会话会保留；开机启动设置保持不变。",
                        "Automatic sign-in and connection checks stop for everyone on this computer. The current campus session and the start-at-boot setting are kept.",
                    ),
                ),
                MaintenanceAction::ServiceRemove { .. } => (
                    self.t("卸载后台服务？", "Remove service?"),
                    self.t(
                        "系统后台会停止并卸载。保留已有设置和已保存的账号。此操作需要管理员确认。",
                        "The system service will be stopped and removed. Your settings and saved accounts are kept. This change requires administrator approval.",
                    ),
                ),
                MaintenanceAction::Repair => (self.t("修复安装 BitNet？", "Repair the BitNet installation?"), self.t("使用受信任的安装包修复文件和后台注册。系统级更改需要管理员确认。", "A trusted installer repairs files and service registration. System changes require administrator approval.")),
                MaintenanceAction::InstallUpdate | MaintenanceAction::InstallCheckedUpdate { .. } => (self.t("安装软件更新？", "Install the software update?"), self.t("将验证发布签名并运行更新安装。后台升级需要本次管理员确认，取消后保留当前版本。", "The release signature is verified before installation. Updating the service requires administrator approval for this update. Cancelling keeps the current version.")),
                MaintenanceAction::RollbackUpdate => (self.t("恢复上一已验证版本？", "Restore the previous verified version?"), self.t("只允许使用本机上次验签且 API/schema 兼容的缓存版本，执行前会再次验证。没有可用缓存时操作会明确失败，不从未知来源下载旧版。系统后台回滚需本次管理员确认。", "Only a previously verified local cache with a compatible API and schema can be restored, and it is verified again before use. If no usable cache exists, this operation reports unavailable. Service rollback requires administrator approval for this operation.")),
                MaintenanceAction::EnableIpv6 { .. }
                | MaintenanceAction::DisableIpv6 { .. }
                | MaintenanceAction::ResetIpv6 { .. }
                | MaintenanceAction::RenewDhcpv6 { .. }
                | MaintenanceAction::RefreshSlaac { .. }
                | MaintenanceAction::RestartIpv6Adapter { .. }
                | MaintenanceAction::FlushDnsCache
                | MaintenanceAction::ResetIpv6Stack => (
                    self.ipv6_repair_label(action),
                    self.ipv6_repair_confirmation(action),
                ),
                MaintenanceAction::CheckUpdate | MaintenanceAction::SetAutostart { .. } | MaintenanceAction::SetGuiAutostart { .. } => (self.t("应用维护操作？", "Apply this maintenance operation?"), self.t("将通过统一维护流程应用更改。", "The shared maintenance workflow will apply this change.")),
            },
                };
                (title, detail.to_owned())
            }
        };
        let d = design::get();
        let heading = row![text(title)
            .size(d.typography.page_title)
            .font(design::family_medium())
            .width(Length::Fill)]
        .align_y(alignment::Vertical::Center);
        let heading = if matches!(confirmation, Confirmation::SwitchAccount(_)) {
            heading.push(
                button(container(text(self.t("关闭", "Close")).size(12)).center_y(TOOLBAR_HEIGHT))
                    .padding([0, 8])
                    .height(TOOLBAR_HEIGHT)
                    .on_press_maybe((!self.busy).then_some(Message::Cancel))
                    .style(design::bare_button),
            )
        } else {
            heading
        };
        let mut contents = column![heading];
        if let Some((label, name)) = self.delete_target(confirmation) {
            contents = contents.push(
                text(format!("{label} · {name}"))
                    .size(d.typography.body)
                    .wrapping(text::Wrapping::WordOrGlyph),
            );
        }
        if let Confirmation::DeleteAccount {
            id,
            logout,
            unlock_at: Some(_),
        } = confirmation
        {
            if let Some(target) = logout.clone().or_else(|| self.logout_target(id)) {
                contents = contents.push(
                    checkbox(logout.is_some())
                        .label(self.t("登出账号并删除", "Sign out and delete"))
                        .text_size(d.typography.body)
                        .on_toggle(move |checked| {
                            Message::LogoutOnDelete(checked.then(|| target.clone()))
                        }),
                );
            }
        }
        if let Confirmation::Ipv6Repair(request) = confirmation {
            if let Some(name) = &request.adapter_name {
                contents = contents.push(pair(self.t("网卡", "Adapter"), name));
            }
        }
        if let Confirmation::Maintenance(action) = confirmation {
            if let Some(adapter) = action
                .ipv6_target()
                .and_then(|target| self.ipv6_maintenance_adapter(target))
            {
                contents = contents.push(pair(self.t("网卡", "Adapter"), &adapter.name));
            }
        }
        if let Confirmation::ClearLogs { scope, bytes } = confirmation {
            let source = match scope {
                Scope::System => self.t("系统后台", "System service"),
                Scope::User => self.t("个人后台", "Personal background"),
            };
            contents = contents.push(
                text(format!("{} · {}", source, format_log_size(*bytes))).size(d.typography.body),
            );
        }
        if matches!(
            confirmation,
            Confirmation::LoginOnce | Confirmation::EnableAutomatic { .. }
        ) {
            contents = contents.push(self.network_facts_line());
        }

        iced::widget::mouse_area(
            container(
                iced::widget::mouse_area(
                    container(scroller(
                        container(
                            contents
                                .push(text(detail).size(d.typography.body))
                                .push(
                                    row![
                                        button(text(
                                            if matches!(
                                                confirmation,
                                                Confirmation::EnableAutomatic { .. }
                                                    | Confirmation::LoginOnce
                                            ) {
                                                self.t("上一步", "Back")
                                            } else {
                                                self.t("取消", "Cancel")
                                            }
                                        ))
                                        .on_press(Message::Cancel)
                                        .padding([d.space.xs + 2.0, d.space.md])
                                        .style(design::bare_button),
                                        button(match confirmation {
                                            Confirmation::DisableTraffic =>
                                                self.t("停用并隐藏", "Disable and hide"),
                                            Confirmation::LoginOnce =>
                                                self.t("确认登录", "Sign in"),
                                            Confirmation::ClearLogs { .. } =>
                                                self.t("清除日志", "Clear logs"),
                                            Confirmation::DeleteAccount {
                                                unlock_at: Some(_),
                                                ..
                                            } => self.t("仍要删除", "Delete anyway"),
                                            Confirmation::DeleteAccount { .. }
                                            | Confirmation::DeleteProfile(_)
                                            | Confirmation::DeleteRule(_) =>
                                                self.t("删除", "Delete"),
                                            Confirmation::SwitchAccount(_) =>
                                                self.t("切换并登录", "Switch and sign in"),
                                            _ => self.t("确认继续", "Confirm"),
                                        })
                                        .on_press_maybe(
                                            (!self.busy
                                                && !confirmation.is_locked()
                                                && (!matches!(
                                                    confirmation,
                                                    Confirmation::LoginOnce
                                                ) || self.snapshot_current))
                                                .then_some(Message::Confirm)
                                        )
                                        .padding([d.space.xs + 2.0, d.space.md])
                                        .style(design::danger_outline)
                                    ]
                                    .spacing(10)
                                    .wrap(),
                                )
                                .spacing(
                                    if self.dashboard.compact
                                        && matches!(
                                            confirmation,
                                            Confirmation::DeleteAccount { .. }
                                        )
                                    {
                                        6
                                    } else {
                                        12
                                    },
                                ),
                        )
                        .padding(iced::Padding {
                            right: 12.,
                            ..Default::default()
                        }),
                    ))
                    .padding(design::get().card.pad)
                    .style(design::elevated)
                    .width(Length::Fill.max(NARROW)),
                )
                .on_press(Message::IgnoreEnter),
            )
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(8)
            .style(scrim),
        )
        .on_press(Message::Cancel)
        .into()
    }
}

struct Globe;
impl iced::widget::canvas::Program<Message> for Globe {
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
        let mut f = Frame::new(renderer, bounds.size());
        let stroke = Stroke::default()
            .with_color(design::muted(theme))
            .with_width(1.2);
        f.stroke(&Path::circle(Point::new(8., 8.), 6.), stroke);
        f.stroke(&Path::line(Point::new(2., 8.), Point::new(14., 8.)), stroke);
        let meridian = Path::new(|p| {
            p.move_to(Point::new(8., 2.));
            p.bezier_curve_to(Point::new(4., 5.), Point::new(4., 11.), Point::new(8., 14.));
            p.bezier_curve_to(
                Point::new(12., 11.),
                Point::new(12., 5.),
                Point::new(8., 2.),
            );
        });
        f.stroke(&meridian, stroke);
        vec![f.into_geometry()]
    }
}
