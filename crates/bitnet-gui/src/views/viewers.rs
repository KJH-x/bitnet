use super::*;

use crate::dashboard::{LogDetail, LogField};
use iced::widget::{column, keyed, text_editor};

fn selectable<'a>(
    id: i64,
    field: LogField,
    content: &'a text_editor::Content,
    font: Font,
) -> Element<'a, Message> {
    use text_editor::Binding;
    text_editor(content)
        .height(Length::Shrink)
        .padding(0)
        .size(12)
        .font(font)
        .wrapping(text::Wrapping::WordOrGlyph)
        .key_binding(|key| {
            Binding::from_key_press(key).filter(|binding| {
                matches!(
                    binding,
                    Binding::Copy
                        | Binding::Move(_)
                        | Binding::Select(_)
                        | Binding::SelectAll
                        | Binding::SelectWord
                        | Binding::SelectLine
                        | Binding::Unfocus
                )
            })
        })
        .on_action(move |action| Message::SelectLog(id, field, action))
        .style(move |theme, status| {
            let mut style = text_editor::default(theme, status);
            style.background = Color::TRANSPARENT.into();
            style.border = Default::default();
            style.value = match field {
                LogField::Summary => design::muted(theme),
                LogField::Json => design::code_text(theme),
            };
            style
        })
        .into()
}

pub(super) fn timestamp(at: u64) -> String {
    let Some(dt) = i64::try_from(at)
        .ok()
        .and_then(|t| time::OffsetDateTime::from_unix_timestamp(t).ok())
    else {
        return "—".into();
    };
    let (dt, zone) = time::UtcOffset::local_offset_at(dt)
        .map(|offset| (dt.to_offset(offset), ""))
        .unwrap_or((dt, " UTC"));
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}{zone}",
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
        let mut intro = column![
            heading(report.title),
            text(report.versions.as_str())
                .size(13)
                .style(design::text_style(design::text)),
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
                        scroller(table.padding(iced::Padding {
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
        scroller(sections).height(Length::Shrink.max(340.)).into()
    }

    pub(crate) fn toggle_log(&mut self, id: i64) {
        if self.dashboard.expanded.remove(&id).is_some() {
            return;
        }
        let Some(event) = self.dashboard.logs.iter().find(|event| event.id == id) else {
            return;
        };
        let mut summary = format!("{} · {}", timestamp(event.at), self.event_title(event));
        if let Some(ms) = event.duration_ms {
            summary.push_str(&format!(" · {ms} ms"));
        }
        if !event.message.is_empty() {
            summary.push('\n');
            summary.push_str(&event.message);
        }
        let json = event
            .details
            .as_ref()
            .and_then(|value| serde_json::to_string_pretty(value).ok());
        self.dashboard.expanded.insert(
            id,
            LogDetail {
                summary: text_editor::Content::with_text(&summary),
                font: json.as_deref().map_or_else(design::family, content_font),
                json: json.as_deref().map(text_editor::Content::with_text),
            },
        );
    }

    pub(super) fn event_tag(&self, e: &bitnet_core::HistoryEvent) -> Option<&'static str> {
        let data = e.details.as_ref();
        if data.is_some_and(|d| {
            d["error_code"] == "timeout"
                || d["health"]["probes"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|r| r["outcome"] == "timeout"))
        }) {
            return Some(self.t("超时", "Timeout"));
        }
        match e.kind.as_str() {
            "health_recovered" | "reconnect" => Some(self.t("恢复", "Recovered")),
            "session_lost" => Some(self.t("掉线", "Offline")),
            _ => None,
        }
    }
    pub(super) fn logs_view(&self) -> Element<'_, Message> {
        // Iced's keyed column calls child.diff directly. Keep every child behind
        // ViewLayer so replacement checks the inner widget tag through Tree::diff.
        // Stable keys preserve an expanded event's text selection on inserts.
        let mut rows = keyed::Column::new().spacing(6).width(Length::Fill);
        if self.dashboard.logs.is_empty() {
            rows = rows.push(
                None,
                layer(
                    text(
                        if self
                            .snapshot
                            .as_ref()
                            .is_some_and(|s| s.history_available == Some(false))
                        {
                            self.t(
                                "无法读取历史数据库，请检查后台服务。",
                                "History database unavailable. Check the background service.",
                            )
                        } else if self.dashboard.page_read.failed {
                            self.t("日志读取延迟，正在重试…", "Log updates delayed. Retrying…")
                        } else if !self.dashboard.page_read.loaded {
                            self.t("加载中…", "Loading…")
                        } else {
                            self.t("暂无记录", "No events")
                        },
                    )
                    .into(),
                    false,
                ),
            );
        }
        for event in &self.dashboard.logs {
            let detail = self.dashboard.expanded.get(&event.id);
            let header = row![
                text(if detail.is_some() { "▼" } else { "▶" }).size(12),
                text(self.event_title(event))
                    .width(Length::Fill)
                    .size(14)
                    .style(design::text_style(panels::event_ink(event))),
                text(if self.compact_dashboard() {
                    self.relative_time(Some(event.at))
                } else {
                    format!(
                        "{} · {}",
                        timestamp(event.at),
                        self.relative_time(Some(event.at))
                    )
                })
                .size(12)
                .style(design::text_style(design::muted))
            ]
            .align_y(alignment::Vertical::Center)
            .spacing(6);
            let mut body = column![header].spacing(4);
            if self.compact_dashboard() {
                body = body.push(
                    text(timestamp(event.at))
                        .size(12)
                        .style(design::text_style(design::muted)),
                );
            }
            if let Some(tag) = self.event_tag(event) {
                body = body.push(text(tag).size(12).style(design::text_style(design::muted)));
            }
            let bar = button(body)
                .width(Length::Fill)
                .on_press(Message::ExpandLog(event.id))
                .padding(8)
                .style(action_style);
            let mut entry = column![bar].spacing(2);
            if let Some(detail) = detail {
                let mut summary = row![selectable(
                    event.id,
                    LogField::Summary,
                    &detail.summary,
                    design::family()
                )]
                .align_y(alignment::Vertical::Center)
                .spacing(6);
                if detail.json.is_some() {
                    summary = summary.push(
                        button(text(self.t("复制 JSON", "Copy JSON")).size(12))
                            .padding([3, 6])
                            .style(action_style)
                            .on_press(Message::CopyLogJson(event.id)),
                    );
                }
                let mut fields = column![summary].spacing(6);
                if let Some(json) = &detail.json {
                    fields = fields.push(selectable(event.id, LogField::Json, json, detail.font));
                }
                entry = entry.push(
                    container(fields)
                        .padding(8)
                        .width(Length::Fill)
                        .style(design::code),
                );
            }
            rows = rows.push(Some(event.id), layer(entry.into(), false));
        }
        // Keep the pagination control outside the keyed event state.
        let mut content = column![rows].spacing(6);
        if self.dashboard.more_logs {
            content = content.push(
                button(self.t("加载更早记录", "Load older events"))
                    .on_press_maybe(
                        (!self.busy && !self.dashboard.page_read.loading())
                            .then_some(Message::MoreLogs),
                    )
                    .style(action_style),
            );
        }
        content.into()
    }
}
