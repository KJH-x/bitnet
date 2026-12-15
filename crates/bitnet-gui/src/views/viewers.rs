use super::*;

use iced::widget::column;

fn timestamp(at: u64) -> String {
    let Some(dt) = i64::try_from(at)
        .ok()
        .and_then(|t| time::OffsetDateTime::from_unix_timestamp(t).ok())
    else {
        return "—".into();
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        dt.year(),
        dt.month() as u8,
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second()
    )
}
impl App {
    pub(super) fn report_view(&self) -> Element<'_, Message> {
        let Some(report) = &self.diagnostics else {
            return text(self.t("暂无报告", "No report")).into();
        };
        let mut sections = column![].spacing(8);
        let heading = |title| {
            text(title)
                .size(15)
                .font(design::family_medium())
                .style(design::text_style(design::text))
        };
        let title = report.text.lines().next().unwrap_or_default();
        let mut intro = column![
            heading(title),
            text(timestamp(report.checked_at))
                .size(12)
                .style(design::text_style(design::muted))
        ]
        .spacing(4);
        for finding in &report.findings {
            intro = intro.push(text(finding).size(13));
        }
        sections = sections.push(card(intro).padding(8));
        for part in &report.sections {
            let mut section = column![heading(part.title)].spacing(6);
            if part.rows.is_empty() {
                section = section.push(
                    text(self.t("未取得记录。", "No records collected."))
                        .size(12)
                        .style(design::text_style(design::muted)),
                );
            } else {
                let widths: Vec<_> = part
                    .columns
                    .iter()
                    .enumerate()
                    .map(|(idx, col)| {
                        let longest = part
                            .rows
                            .iter()
                            .filter_map(|r| r.get(idx))
                            .map(|v| {
                                v.chars()
                                    .map(|c| if c.is_ascii() { 1 } else { 2 })
                                    .sum::<usize>()
                            })
                            .max()
                            .unwrap_or_default();
                        (longest.max(col.len()) as f32 * 7.5 + 8.).clamp(56., 248.)
                    })
                    .collect();
                let mut header = row![].spacing(10);
                for (name, w) in part.columns.iter().zip(&widths) {
                    header = header.push(
                        text(*name)
                            .size(12)
                            .width(*w)
                            .font(design::family_medium())
                            .style(design::text_style(design::muted)),
                    );
                }
                let mut table = column![header].spacing(5);
                for cells in &part.rows {
                    let mut line = row![].spacing(10);
                    for (i, cell) in cells.iter().enumerate() {
                        line = line.push(
                            text(cell)
                                .font(content_font(cell))
                                .size(12)
                                .width(widths.get(i).copied().unwrap_or(140.))
                                .wrapping(text::Wrapping::WordOrGlyph),
                        );
                    }
                    table = table.push(line);
                }
                let required =
                    widths.iter().sum::<f32>() + 10. * widths.len().saturating_sub(1) as f32;
                if required <= 730. {
                    section = section.push(table);
                } else {
                    section = section.push(
                        iced::widget::scrollable(table.padding(iced::Padding {
                            bottom: 10.,
                            ..Default::default()
                        }))
                        .direction(iced::widget::scrollable::Direction::Horizontal(
                            Default::default(),
                        ))
                        .width(Length::Fill),
                    );
                }
            }
            sections = sections.push(card(section).padding(8).width(Length::Fill));
        }
        iced::widget::scrollable(sections.padding(iced::Padding {
            right: 14.,
            ..Default::default()
        }))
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
                let mut info = format!("{} · {}", timestamp(event.at), self.event_title(event));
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
