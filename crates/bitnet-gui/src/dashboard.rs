//! Window density and read-only dashboard data. Authentication stays in the engine.
use super::*;

pub(crate) fn minimum(compact: bool) -> iced::Size {
    if compact {
        iced::Size::new(320., 262.)
    } else {
        iced::Size::new(860., 480.)
    }
}

fn switched_size(size: iced::Size, compact: bool, scale: f32) -> iced::Size {
    let old = minimum(!compact);
    let new = minimum(compact);
    // Preserve the extra physical pixels, not the fractional remainder of
    // the minimum size. At 125% the compact minimum is 327.5 physical pixels.
    let extra = |actual: f32, minimum: f32| {
        ((actual * scale).round() - (minimum * scale).round()).max(0.) / scale
    };
    iced::Size::new(
        new.width + extra(size.width, old.width),
        new.height + extra(size.height, old.height),
    )
}

#[test]
fn density_switch_keeps_the_minimum_and_extra_space() {
    for (expanded, compact) in [
        (minimum(false), minimum(true)),
        (iced::Size::new(930., 530.), iced::Size::new(390., 312.)),
    ] {
        assert_eq!(switched_size(expanded, true, 1.), compact);
        assert_eq!(switched_size(compact, false, 1.), expanded);
    }
    assert_eq!(
        switched_size(iced::Size::new(320., 224.), false, 1.),
        minimum(false)
    );
}

#[test]
fn repeated_switches_preserve_physical_size_at_fractional_scale() {
    for scale in [1.25_f32, 1.5, 1.75, 2.] {
        let physical = |size: iced::Size| {
            iced::Size::new((size.width * scale).round(), (size.height * scale).round())
        };
        let logical = |size: iced::Size| iced::Size::new(size.width / scale, size.height / scale);
        for surplus in [0., 17.] {
            let expected = |compact| {
                let base = physical(minimum(compact));
                iced::Size::new(base.width + surplus, base.height + surplus)
            };
            let mut current = expected(false);
            for i in 0..100 {
                let compact = i % 2 == 0;
                current = physical(switched_size(logical(current), compact, scale));
                assert_eq!(current, expected(compact), "{scale}x at step {i}");
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum PanelRead {
    Stats(Option<Statistics>),
    Events(Option<Vec<bitnet_core::HistoryEvent>>),
    LogSize(Option<u64>),
    LogPage {
        before: Option<i64>,
        rows: Option<Vec<bitnet_core::HistoryEvent>>,
    },
}

#[derive(Default)]
pub(super) struct Read {
    pending: Option<u64>,
    pub failed: bool,
}

impl Read {
    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }

    fn start(&mut self, epoch: u64) -> bool {
        if self.pending.is_some() {
            return false;
        }
        self.pending = Some(epoch);
        true
    }
}

#[derive(Clone, Copy)]
pub(super) enum LogField {
    Summary,
    Json,
}

pub(super) struct LogDetail {
    pub summary: text_editor::Content,
    pub json: Option<text_editor::Content>,
    pub font: Font,
}

impl LogDetail {
    pub fn select(&mut self, field: LogField, action: text_editor::Action) {
        // Clipboard, IME and pointer input all reach this same boundary.
        if action.is_edit() {
            return;
        }
        let content = match field {
            LogField::Summary => Some(&mut self.summary),
            LogField::Json => self.json.as_mut(),
        };
        if let Some(content) = content {
            content.perform(action);
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    pub compact: bool,
    pub transition: Option<Instant>,
    pub stats_read: Read,
    pub events_read: Read,
    pub size_read: Read,
    pub page_read: Read,
    pub watching: bool,
    pub logs: Vec<bitnet_core::HistoryEvent>,
    pub expanded: std::collections::HashMap<i64, LogDetail>,
    pub more_logs: bool,
    pub events: Vec<bitnet_core::HistoryEvent>,
    pub back: u8,
    pub turning: u8,
    pub swapped: bool,
    pub size: Option<iced::Size>,
    pub moving: bool,
}

impl State {
    pub fn reset_queries(&mut self) {
        self.stats_read = Read::default();
        self.events_read = Read::default();
        self.size_read = Read::default();
        self.page_read = Read::default();
        self.events.clear();
        self.logs.clear();
        self.expanded.clear();
        self.more_logs = false;
    }
}

impl App {
    pub(crate) fn first_use(&self) -> bool {
        self.snapshot_current
            && self.snapshot.as_ref().is_some_and(|s| {
                s.accounts.is_empty()
                    && s.session.auth != AuthState::Authenticated
                    && !bitnet_runtime::engine::uses_system_authentication(s)
            })
    }
    pub(crate) fn compact_dashboard(&self) -> bool {
        self.dashboard.compact
    }
    pub(crate) fn remember_size(&mut self, id: window::Id, size: iced::Size) {
        if self.window == Some(id) {
            self.dashboard.size = Some(size);
        }
    }
    pub(crate) fn toggle_density(&mut self) -> Task<Message> {
        let Some(id) = self.window else {
            self.dashboard.compact = !self.dashboard.compact;
            return Task::none();
        };
        if self.dashboard.moving {
            return Task::none();
        }
        self.dashboard.moving = true;
        window::position(id)
            .then(move |p| window::size(id).map(move |size| Message::Anchor(id, p, size)))
    }
    pub(crate) fn anchor(
        &mut self,
        id: window::Id,
        p: Option<iced::Point>,
        size: iced::Size,
    ) -> Task<Message> {
        self.dashboard.moving = false;
        if self.window != Some(id) {
            return Task::none();
        }
        let dir = if self.dashboard.compact { 1. } else { -1. };
        self.dashboard.compact = !self.dashboard.compact;
        let compact = self.dashboard.compact;
        let min = minimum(compact);
        window::scale_factor(id).then(move |scale| {
            let new = switched_size(size, compact, scale);
            #[cfg(windows)]
            let resize = {
                let _ = p;
                window::run(id, move |w| {
                    crate::window_placement::anchored(w, dir, scale, new)
                })
                .discard()
            };
            #[cfg(not(windows))]
            let resize = {
                let position = p.map(|p| iced::Point::new(p.x - 270. * dir, p.y));
                window::resize(id, new)
                    .chain(position.map_or_else(Task::none, |p| window::move_to(id, p)))
            };
            window::set_min_size(id, None)
                .chain(resize)
                .chain(window::set_min_size(id, Some(min)))
        })
    }
    pub(crate) fn follow_logs(&mut self) -> Task<Message> {
        if self.page != Page::Logs
            || self.dashboard.watching
            || self.busy
            || !self.snapshot_current
            || self.desktop_exit != DesktopExit::Visible
        {
            return Task::none();
        }
        let Some(s) = &self.snapshot else {
            return Task::none();
        };
        let scope = s.scope;
        let epoch = self.request_epoch;
        if self.dashboard.page_read.loading() {
            return Task::none();
        }
        if self.dashboard.page_read.failed && self.dashboard.logs.is_empty() {
            return self.load_logs(None);
        }
        let live = s.capabilities.iter().any(|v| v == "history_since");
        let after_id = self.dashboard.logs.first().map_or(0, |e| e.id);
        let client = self.client.clone();
        self.dashboard.watching = true;
        Task::perform(
            async move {
                let cmd = if live {
                    Command::HistorySince { after_id }
                } else {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    Command::History {
                        limit: LOG_BATCH as u32,
                    }
                };
                match client.command(cmd).await {
                    Ok(ReplyData::History(rows)) => Some(rows),
                    _ => None,
                }
            },
            move |rows| Message::NewLogs(epoch, scope, rows),
        )
    }
    pub(crate) fn read_dashboard(&mut self) -> Task<Message> {
        if self.page != Page::Dashboard
            || self.compact_dashboard()
            || !self.snapshot_current
            || self.busy
            || self.desktop_exit != DesktopExit::Visible
        {
            return Task::none();
        }
        let Some(snapshot) = self.snapshot.as_ref() else {
            return Task::none();
        };
        let scope = snapshot.scope;
        let epoch = self.request_epoch;
        // A slow statistic or log directory scan must not block an event,
        // even when connected to an engine without a separate WAL reader.
        let events = if self.dashboard.events_read.start(epoch) {
            let client = self.client.clone();
            Task::perform(
                async move {
                    match client.command(Command::History { limit: 4 }).await {
                        Ok(ReplyData::History(mut rows)) => {
                            rows.sort_by_key(|r| std::cmp::Reverse(r.id));
                            rows.truncate(4);
                            Some(rows)
                        }
                        _ => None,
                    }
                },
                move |rows| Message::PanelRead(epoch, scope, PanelRead::Events(rows)),
            )
        } else {
            Task::none()
        };
        let size = if self.dashboard.back & 2 != 0 {
            self.read_log_size()
        } else {
            Task::none()
        };
        Task::batch([events, self.read_statistics(), size])
    }

    pub(super) fn read_statistics(&mut self) -> Task<Message> {
        let Some(snapshot) = self
            .snapshot
            .as_ref()
            .filter(|_| self.snapshot_current && !self.busy)
        else {
            return Task::none();
        };
        let epoch = self.request_epoch;
        if !self.dashboard.stats_read.start(epoch) {
            return Task::none();
        }
        let scope = snapshot.scope;
        let client = self.client.clone();
        Task::perform(
            async move {
                match client.command(Command::Statistics).await {
                    Ok(ReplyData::Statistics(value)) => Some(value),
                    _ => None,
                }
            },
            move |value| Message::PanelRead(epoch, scope, PanelRead::Stats(value)),
        )
    }

    pub(super) fn read_log_size(&mut self) -> Task<Message> {
        let epoch = self.request_epoch;
        if !self.can_read_log_size() || !self.dashboard.size_read.start(epoch) {
            return Task::none();
        }
        let client = self.client.clone();
        let scope = client.scope;
        Task::perform(
            async move {
                match client.command(Command::LogSize).await {
                    Ok(ReplyData::LogSize {
                        scope: source,
                        bytes,
                    }) if scope == source => Some(bytes),
                    _ => None,
                }
            },
            move |value| Message::PanelRead(epoch, scope, PanelRead::LogSize(value)),
        )
    }

    pub(super) fn load_logs(&mut self, before: Option<i64>) -> Task<Message> {
        let epoch = self.request_epoch;
        if self.busy || !self.snapshot_current || !self.dashboard.page_read.start(epoch) {
            return Task::none();
        }
        let client = self.client.clone();
        let scope = client.scope;
        let limit = (LOG_BATCH + 1) as u32;
        let command = match before {
            Some(before_id) => Command::HistoryBefore { limit, before_id },
            None => Command::History { limit },
        };
        Task::perform(
            async move {
                match client.command(command).await {
                    Ok(ReplyData::History(rows)) => Some(rows),
                    _ => None,
                }
            },
            move |rows| Message::PanelRead(epoch, scope, PanelRead::LogPage { before, rows }),
        )
    }

    pub(super) fn panel_read(&mut self, epoch: u64, scope: Scope, result: PanelRead) {
        let read = match result {
            PanelRead::Stats(_) => &mut self.dashboard.stats_read,
            PanelRead::Events(_) => &mut self.dashboard.events_read,
            PanelRead::LogSize(_) => &mut self.dashboard.size_read,
            PanelRead::LogPage { .. } => &mut self.dashboard.page_read,
        };
        if read.pending != Some(epoch) {
            return;
        }
        read.pending = None;
        if epoch != self.request_epoch
            || !self.snapshot_current
            || !self.snapshot.as_ref().is_some_and(|s| s.scope == scope)
        {
            return;
        }
        if let PanelRead::LogPage { before, .. } = &result {
            if self.page != Page::Logs || *before != self.dashboard.logs.last().map(|e| e.id) {
                return;
            }
        }
        read.failed = false;
        match result {
            PanelRead::Stats(Some(stats)) => self.statistics = Some(stats),
            PanelRead::Events(Some(events)) => self.dashboard.events = events,
            PanelRead::LogSize(Some(bytes)) => self.log_size = Some((scope, bytes)),
            PanelRead::LogPage {
                rows: Some(mut rows),
                ..
            } => {
                self.dashboard.more_logs = rows.len() > LOG_BATCH;
                rows.truncate(LOG_BATCH);
                self.dashboard.logs.extend(rows);
            }
            _ => {
                read.failed = true;
                let warning = match result {
                    PanelRead::LogPage {
                        before: Some(_), ..
                    } => Some(self.t(
                        "读取较早记录失败，请重试",
                        "Could not load older events. Try again.",
                    )),
                    PanelRead::Stats(_) if self.page == Page::Statistics => Some(self.t(
                        "统计更新延迟，请稍后重试",
                        "Statistics delayed. Try again later.",
                    )),
                    PanelRead::LogSize(_) if self.page == Page::Settings => {
                        Some(self.t("暂时无法读取日志大小", "Log size unavailable"))
                    }
                    _ => None,
                };
                if let Some(message) = warning {
                    self.show_notice(true, message.into());
                }
            }
        }
    }
}
