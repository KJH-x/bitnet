use crate::app::{display_text, scope_label, App, Page, Request};
use crate::management;
use bitnet_core::{now_secs, HistoryEvent};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph, Wrap},
    Frame,
};

const EMPHASIS: Style = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);

pub(super) fn draw(frame: &mut Frame<'_>, app: &App, request: Option<Request>) {
    let area = frame.area();
    if area.width < 30 || area.height < 8 {
        frame.render_widget(
            Paragraph::new("请放大终端 · q 退出").wrap(Wrap { trim: true }),
            area,
        );
        return;
    }
    let [header, content, footer] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(2),
    ])
    .areas(area);
    let english = app.english();
    let title = app.page.title(english);
    let simulation = app.status.as_ref().is_some_and(|status| status.simulation);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                match (app.portable, english) {
                    (true, true) => "BitNet · Portable",
                    (true, false) => "BitNet · 便捷模式",
                    _ => "BitNet",
                },
                EMPHASIS,
            ),
            Span::raw(format!("   {title}")),
            Span::styled(
                if simulation { "   模拟模式" } else { "" },
                Style::new().fg(Color::Yellow),
            ),
        ])),
        header,
    );
    let mut hint = match app.page {
        Page::Status => {
            let [summary, actions] =
                Layout::vertical([Constraint::Percentage(60), Constraint::Min(3)]).areas(content);
            status(frame, app, summary);
            menu(frame, app, actions);
            if english {
                "Tab pages · ↑↓ Enter actions · c check · l sign in · a pause/resume · q quit"
            } else {
                "Tab 切页 · ↑↓ Enter 操作 · c 检测 · l 登录 · a 暂停/恢复 · q 退出"
            }
        }
        Page::History => {
            history(frame, app, content);
            if app.filter_editing {
                "Enter / Esc 结束编辑"
            } else if app.history_detail {
                "Enter / Esc 返回日志 · q 退出"
            } else {
                "↑↓ 选择 · PgUp/PgDn 翻页 · Enter 详情 · w Web UI · r 刷新 · Tab 切页"
            }
        }
        _ => {
            menu(frame, app, content);
            if english {
                "Tab / Shift+Tab pages · ↑↓ select · Enter act · q quit"
            } else {
                "Tab / Shift+Tab 切页 · ↑↓ 选择 · Enter 操作 · q 退出"
            }
        }
    }
    .to_owned();
    if !app.filter_editing {
        hint.push_str(if app.addresses_revealed {
            " · p 隐藏 IP"
        } else {
            " · p 显示 IP"
        });
    }
    let notice = app
        .management
        .prompt()
        .or_else(|| {
            request
                .filter(|request| !request.is_status())
                .map(|request| format!("正在{}…", request.label()))
                .or_else(|| app.notice.clone())
        })
        .unwrap_or_default();
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(
                display_text(&notice, 200, app.addresses_revealed),
                EMPHASIS,
            )),
            Line::raw(hint),
        ]),
        footer,
    );
}

fn status(frame: &mut Frame<'_>, app: &App, content: Rect) {
    let lines = if let Some(status) = &app.status {
        status
            .fields
            .iter()
            .map(|(label, value)| {
                let style = if *label == "认证" && status.online {
                    Style::new().fg(Color::Green).add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                Line::from(vec![
                    Span::styled(*label, EMPHASIS),
                    Span::raw("  "),
                    Span::styled(display_text(value, 200, app.addresses_revealed), style),
                ])
            })
            .collect()
    } else {
        vec![
            Line::styled("引擎未连接", EMPHASIS),
            Line::raw(format!("请求范围  {}", scope_label(app.requested_scope))),
            Line::raw(display_text(
                app.status_error.as_deref().unwrap_or("正在读取状态…"),
                200,
                app.addresses_revealed,
            )),
            Line::raw("正在自动连接后台，可按 r 重试。"),
        ]
    };
    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::bordered().title(" 连接 "))
            .wrap(Wrap { trim: false }),
        content,
    );
}

fn menu(frame: &mut Frame<'_>, app: &App, area: Rect) {
    let entries = management::entries(app);
    let cursor = app.management.cursor.min(entries.len().saturating_sub(1));
    let title = match app.page {
        Page::Status => " 操作 ",
        _ => app.page.title(app.english()),
    };
    let height = usize::from(area.height.saturating_sub(2)).max(1);
    let mut lines = Vec::new();
    if app.page == Page::Status {
        if let Some(statistics) = &app.management.statistics {
            lines.push(Line::raw(format!(
                "成功 {} · 失败 {} · 重连 {} · 在线 {} 分钟",
                statistics.login_successes,
                statistics.login_failures,
                statistics.reconnects,
                statistics.observed_online_seconds / 60,
            )));
        }
        if let Some(finding) = app
            .management
            .report
            .as_ref()
            .and_then(|report| report.findings.first())
        {
            lines.push(Line::raw(display_text(
                finding,
                200,
                app.addresses_revealed,
            )));
        }
    }
    if app.page == Page::Service && !app.portable {
        if let Some(snapshot) = &app.snapshot {
            let service = &snapshot.service;
            lines.push(Line::raw(format!(
                "系统后台 · {} · {}",
                if !service.installed {
                    "未安装"
                } else if service.running {
                    "运行中"
                } else {
                    "已停止"
                },
                if service.enabled {
                    "开机启动已启用"
                } else {
                    "开机启动已停用"
                },
            )));
        }
    }
    let rows = height.saturating_sub(lines.len()).max(1);
    let start = cursor / rows * rows;
    lines.extend(
        entries
            .iter()
            .enumerate()
            .skip(start)
            .take(rows)
            .map(|(index, entry)| {
                let selected = index == cursor;
                let label = display_text(&entry.label, 200, app.addresses_revealed);
                Line::styled(
                    format!("{} {label}", if selected { "›" } else { " " }),
                    if selected { EMPHASIS } else { Style::default() },
                )
            }),
    );
    if lines.is_empty() {
        lines.push(Line::raw(if app.page == Page::Accounts {
            "暂无账号。可在 GUI 中验证新账号，或使用 bitnet-cli。"
        } else {
            "暂时没有可用操作。"
        }));
    }
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(title)),
        area,
    );
}

fn history(frame: &mut Frame<'_>, app: &App, content: Rect) {
    let [filter, list] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(content);
    let events = app.visible_history();
    let total = app.history.as_ref().map_or(0, Vec::len);
    let size = app.history_page_size();
    let page = app.history_cursor / size;
    let filter_label = if app.filter_editing {
        "筛选中"
    } else {
        "/ 筛选"
    };
    let filter_value = if app.filter.is_empty() {
        "全部".to_owned()
    } else {
        display_text(&app.filter, 64, app.addresses_revealed)
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(vec![
                Span::styled(filter_label, EMPHASIS),
                Span::raw(format!("  {filter_value}   ·   x 清除")),
            ]),
            Line::raw(format!(
                "匹配 {} / 最近 {} 条   ·   第 {} / {} 页",
                events.len(),
                total,
                page + 1,
                events.len().div_ceil(size).max(1),
            )),
        ]),
        filter,
    );
    if let Some(event) = events
        .get(app.history_cursor)
        .filter(|_| app.history_detail)
    {
        detail(frame, list, event, app.addresses_revealed);
        return;
    }
    let lines = if let Some(error) = app.history_error.as_ref() {
        vec![
            Line::raw(format!(
                "读取失败 · {}",
                display_text(error, 200, app.addresses_revealed)
            )),
            Line::raw("按 r 重试。"),
        ]
    } else if app.history.is_none() {
        vec![Line::raw("正在读取最近的日志…")]
    } else if events.is_empty() {
        vec![Line::raw("没有符合条件的日志。")]
    } else {
        events
            .iter()
            .enumerate()
            .skip(page * size)
            .take(size)
            .map(|(index, event)| {
                let label = format!(
                    "{} #{:<4} · {} · {}",
                    age(event.at),
                    event.id,
                    display_text(event_label(&event.kind), 32, app.addresses_revealed),
                    display_text(&event.message, 180, app.addresses_revealed)
                );
                if index == app.history_cursor {
                    Line::styled(format!("› {label}"), EMPHASIS)
                } else {
                    Line::raw(format!("  {label}"))
                }
            })
            .collect()
    };
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" 最近事件 ")),
        list,
    );
}

fn event_label(kind: &str) -> &str {
    match kind {
        "reconnect" => "会话重连成功",
        "login_success" => "校园网登录成功",
        "login_failure" => "校园网登录失败",
        "environment_observed" => "网络状态已更新",
        "online_segment" => "在线时段已记录",
        "session_lost" => "认证失效，等待重连",
        "health_degraded" => "外网检测未通过",
        "health_recovered" => "外网检测已恢复",
        _ => kind,
    }
}

fn detail(frame: &mut Frame<'_>, area: Rect, event: &HistoryEvent, addresses_revealed: bool) {
    let mut lines = vec![
        Line::from(vec![
            Span::styled(
                format!(
                    "#{}  {}",
                    event.id,
                    display_text(event_label(&event.kind), 48, addresses_revealed)
                ),
                EMPHASIS,
            ),
            Span::raw(format!("  ·  {}", age(event.at))),
        ]),
        Line::raw(display_text(&event.message, 1500, addresses_revealed)),
    ];
    if let Some(ms) = event.duration_ms {
        lines.push(Line::raw(format!("耗时 {ms} ms")));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .block(Block::bordered().title(" 事件详情 "))
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn age(at: u64) -> String {
    match now_secs().saturating_sub(at) / 60 {
        0 => "刚刚".into(),
        minutes => format!("{minutes} 分钟前"),
    }
}
