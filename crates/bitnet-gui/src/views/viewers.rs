use super::*;

use iced::widget::column;

impl App {
    pub(super) fn report_view(&self) -> Element<'_, Message> {
        let Some(report) = &self.diagnostics else {
            return text(self.t("暂无报告", "No report")).into();
        };
        let mut sections = column![].spacing(8);
        for block in report
            .text
            .split("\n\n")
            .filter(|block| !block.trim().is_empty())
        {
            let (title, body) = block.trim().split_once('\n').unwrap_or((block, ""));
            let section = column![
                text(title)
                    .size(15)
                    .font(design::family_medium())
                    .style(design::text_style(design::accent)),
                text(body)
                    .font(content_font(body))
                    .size(12)
                    .width(Length::Fill)
                    .wrapping(text::Wrapping::WordOrGlyph)
            ]
            .spacing(5);
            sections = sections.push(card(section).padding(8));
        }
        iced::widget::scrollable(sections)
            .height(Length::Shrink.max(340.))
            .into()
    }

    pub(super) fn logs_view(&self) -> Element<'_, Message> {
        let mut rows = column![].spacing(6);
        if self.dashboard.logs.is_empty() {
            rows = rows.push(text(if self.busy {
                self.t("正在读取…", "Loading…")
            } else {
                self.t("暂无记录", "No events")
            }));
        }
        for event in &self.dashboard.logs {
            let expanded = self.dashboard.expanded.contains(&event.id);
            let header = row![
                text(if expanded { "▼" } else { "▶" }).size(12),
                text(self.event_title(event)).width(Length::Fill).size(14),
                text(self.relative_time(Some(event.at)))
                    .size(12)
                    .style(design::text_style(design::muted))
            ]
            .align_y(alignment::Vertical::Center)
            .spacing(6);
            let mut body = column![header].spacing(4);
            if !event.message.is_empty() {
                body = body.push(text(&event.message).size(12));
            }
            if expanded {
                let mut info = format!("#{} · {}", event.id, event.kind);
                if let Some(ms) = event.duration_ms {
                    info.push_str(&format!(" · {ms} ms"));
                }
                if let Some(detail) = &event.details {
                    info.push('\n');
                    info.push_str(&serde_json::to_string_pretty(detail).unwrap_or_default());
                }
                let info_font = content_font(&info);
                body = body.push(
                    container(
                        text(info)
                            .size(12)
                            .font(info_font)
                            .wrapping(text::Wrapping::WordOrGlyph),
                    )
                    .padding(6)
                    .width(Length::Fill)
                    .style(design::code),
                );
            }
            rows = rows.push(
                button(body)
                    .width(Length::Fill)
                    .on_press(Message::ExpandLog(event.id))
                    .padding(8)
                    .style(action_style),
            );
        }
        if self.dashboard.more_logs {
            rows = rows.push(
                button(self.t("加载更早记录", "Load older events"))
                    .on_press_maybe((!self.busy).then_some(Message::MoreLogs))
                    .style(action_style),
            );
        }
        rows.into()
    }
}
