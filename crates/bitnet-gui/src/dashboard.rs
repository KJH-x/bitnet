//! Window density and read-only dashboard data. Authentication stays in the engine.
use super::*;

#[derive(Default)]
pub(super) struct State {
    pub compact: bool,
    pub reading: bool,
    pub history_error: bool,
    pub events: Vec<bitnet_core::HistoryEvent>,
    pub updated: Option<Instant>,
    applied: Option<(window::Id, LayoutMode)>,
    pub board_size: Option<iced::Size>,
    pub workspace_size: Option<iced::Size>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LayoutMode {
    Compact,
    Welcome,
    Board,
    Workspace,
}

impl LayoutMode {
    fn minimum(self) -> iced::Size {
        match self {
            Self::Compact => iced::Size::new(320., 224.),
            Self::Welcome => iced::Size::new(320., 286.),
            Self::Board => iced::Size::new(840., 480.),
            Self::Workspace => iced::Size::new(840., 600.),
        }
    }
}

impl App {
    fn unobstructed_home(&self) -> bool {
        self.page == Page::Dashboard
            && self.quick_login.is_none()
            && self.confirmation.is_none()
            && self.health_detail.is_none()
            && self.network_prompt.is_none()
            && !self.account_editing
            && self.health_editor.is_none()
    }

    pub(crate) fn first_use(&self) -> bool {
        self.snapshot_current
            && self.snapshot.as_ref().is_some_and(|s| {
                s.accounts.is_empty()
                    && s.session.auth != AuthState::Authenticated
                    && !bitnet_runtime::engine::uses_system_authentication(s)
            })
    }
    fn layout_mode(&self) -> LayoutMode {
        if !self.unobstructed_home() {
            LayoutMode::Workspace
        } else if self.first_use() {
            LayoutMode::Welcome
        } else if self.dashboard.compact {
            LayoutMode::Compact
        } else {
            LayoutMode::Board
        }
    }
    pub(crate) fn compact_dashboard(&self) -> bool {
        matches!(
            self.layout_mode(),
            LayoutMode::Compact | LayoutMode::Welcome
        )
    }

    pub(crate) fn remember_size(&mut self, id: window::Id, size: iced::Size) {
        if self.window != Some(id) || size.width < 840. {
            return;
        }
        match self.layout_mode() {
            LayoutMode::Board if size.height >= 480. => self.dashboard.board_size = Some(size),
            LayoutMode::Workspace if size.height >= 600. => {
                self.dashboard.workspace_size = Some(size)
            }
            _ => {}
        }
    }

    pub(crate) fn sync_dashboard_size(&mut self) -> Task<Message> {
        let Some(id) = self
            .window
            .filter(|_| self.window_ready && self.desktop_exit == DesktopExit::Visible)
        else {
            return Task::none();
        };
        let mode = self.layout_mode();
        if self.dashboard.applied == Some((id, mode)) {
            return Task::none();
        }
        let previous = self.dashboard.applied.replace((id, mode));
        let min = mode.minimum();
        let fixed = self.compact_dashboard();
        let size = match mode {
            LayoutMode::Workspace => self
                .dashboard
                .workspace_size
                .unwrap_or(iced::Size::new(900., 620.)),
            LayoutMode::Board => self
                .dashboard
                .board_size
                .unwrap_or(iced::Size::new(860., 480.)),
            _ => min,
        };
        let bounds = window::set_max_size(id, None).chain(window::set_min_size(id, Some(min)));
        if previous.is_none() && !fixed {
            return bounds;
        }
        let prepare = if fixed {
            window::maximize(id, false)
        } else {
            Task::none()
        };
        prepare
            .chain(bounds)
            .chain(window::resize(id, size))
            .chain(window::set_max_size(id, fixed.then_some(size)))
    }

    pub(crate) fn read_dashboard(&mut self) -> Task<Message> {
        if self.page != Page::Dashboard
            || self.compact_dashboard()
            || !self.snapshot_current
            || self.dashboard.reading
            || self.busy
            || self.desktop_exit != DesktopExit::Visible
            || self
                .dashboard
                .updated
                .is_some_and(|t| t.elapsed() < Duration::from_secs(10))
        {
            return Task::none();
        }
        let Some(snapshot) = self.snapshot.as_ref() else {
            return Task::none();
        };
        let scope = snapshot.scope;
        let epoch = self.request_epoch;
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
                (stats, events)
            },
            move |(stats, events)| Message::PanelRead(epoch, scope, stats, events),
        )
    }
}
