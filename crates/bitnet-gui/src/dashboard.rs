//! Window density and read-only dashboard data. Authentication stays in the engine.
use super::*;

#[derive(Default)]
pub(super) struct State {
    pub compact: bool,
    pub transition: Option<Instant>,
    pub reading: bool,
    pub watching: bool,
    pub history_error: bool,
    pub logs: Vec<bitnet_core::HistoryEvent>,
    pub expanded: std::collections::HashSet<i64>,
    pub more_logs: bool,
    pub events: Vec<bitnet_core::HistoryEvent>,
    pub updated: Option<Instant>,
    pub back: u8,
    pub turning: u8,
    pub swapped: bool,
    pub size: Option<iced::Size>,
    pub moving: bool,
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
        let min = if self.dashboard.compact {
            iced::Size::new(320., 262.)
        } else {
            iced::Size::new(860., 480.)
        };
        #[cfg(windows)]
        {
            let _ = (size, p);
            window::scale_factor(id).then(move |scale| {
                window::set_min_size(id, None)
                    .chain(
                        window::run(id, move |w| {
                            crate::window_placement::anchored(w, dir, scale)
                        })
                        .discard(),
                    )
                    .chain(window::set_min_size(id, Some(min)))
            })
        }
        #[cfg(not(windows))]
        {
            let new = iced::Size::new(
                (size.width + 540. * dir).max(min.width),
                (size.height + 256. * dir).max(min.height),
            );
            let position = p.map(|p| iced::Point::new(p.x - 270. * dir, p.y));
            window::set_min_size(id, None)
                .chain(window::resize(id, new))
                .chain(position.map_or_else(Task::none, |p| window::move_to(id, p)))
                .chain(window::set_min_size(id, Some(min)))
        }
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
            || self.dashboard.reading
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
        let read_logs = self.dashboard.back & 2 != 0 && self.can_read_log_size();
        let client = self.client.clone();
        self.dashboard.reading = true;
        Task::perform(
            async move {
                let stats = match client.command(Command::Statistics).await {
                    Ok(ReplyData::Statistics(value)) => Some(value),
                    _ => None,
                };
                let events = match client.command(Command::History { limit: 4 }).await {
                    Ok(ReplyData::History(mut rows)) => {
                        rows.sort_by_key(|r| std::cmp::Reverse(r.id));
                        rows.truncate(4);
                        Some(rows)
                    }
                    _ => None,
                };
                let log_bytes = if read_logs {
                    match client.command(Command::LogSize).await {
                        Ok(ReplyData::LogSize {
                            scope: source,
                            bytes,
                        }) if scope == source => Some(bytes),
                        _ => None,
                    }
                } else {
                    None
                };
                (stats, events, log_bytes)
            },
            move |(stats, events, log_bytes)| {
                Message::PanelRead(epoch, scope, stats, events, log_bytes)
            },
        )
    }
}
