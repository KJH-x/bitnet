//! The GUI owns exactly one window. Hiding commits a process exit only
//! after every user write has completed. All earlier stages are reversible.
use super::{gui_preferences::Geometry, App, DesktopExit, Incoming, Intent, Message};
use bitnet_runtime::client::Client;
use iced::{window, Task};
use std::time::{Duration, Instant};

const QUERY_LIMIT: Duration = Duration::from_millis(300);
const SAVE_LIMIT: Duration = Duration::from_millis(1_500);
const OPEN_LIMIT: Duration = Duration::from_secs(2);
const CHILD_LIMIT: Duration = Duration::from_millis(2_900);

#[derive(Clone, Copy)]
pub(super) enum Event {
    OpenTimeout(window::Id),
    Closed(window::Id),
    Toggle(u64, Option<bool>),
    Geometry(Attempt, Option<Geometry>),
    CaptureTimeout(Attempt),
    #[cfg(windows)]
    CloseAfterExport(Attempt),
    SaveTimeout(Attempt),
    ExitReady(Attempt),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Attempt {
    epoch: u64,
    owner: Option<window::Id>,
}

pub(super) struct State {
    attempt: Attempt,
    started: Instant,
    startup_deadline: Option<Instant>,
    pub(super) retried: bool,
    #[cfg(not(test))]
    watchdog_armed: bool,
    toggle: Option<(u64, window::Id, Incoming)>,
    sequence: u64,
    geometry: Option<Geometry>,
    pub(super) service_checked: Instant,
    pub(super) tray_missed: bool,
}

impl State {
    pub(super) fn new(now: Instant, tray_child: bool) -> Self {
        Self {
            attempt: Attempt {
                epoch: 0,
                owner: None,
            },
            started: now,
            startup_deadline: tray_child.then_some(now + CHILD_LIMIT),
            retried: false,
            #[cfg(not(test))]
            watchdog_armed: false,
            toggle: None,
            sequence: 0,
            geometry: None,
            service_checked: now,
            tray_missed: false,
        }
    }

    fn invalidate(&mut self, owner: Option<window::Id>) {
        self.attempt.epoch = self.attempt.epoch.wrapping_add(1);
        self.attempt.owner = owner;
        self.geometry = None;
        self.reject_toggle();
    }

    fn reject_toggle(&mut self) {
        if let Some((_, _, request)) = self.toggle.take() {
            request.reply(false);
        }
    }
}

fn log(event: &'static str, details: impl std::fmt::Display) {
    #[cfg(not(test))]
    bitnet_desktop::lifecycle(event, details);
    #[cfg(test)]
    let _ = (event, details);
}

fn after(delay: Duration, event: Event) -> Task<Message> {
    Task::perform(async move { tokio::time::sleep(delay).await }, move |_| {
        Message::Lifecycle(event)
    })
}

impl App {
    fn transition(&mut self, state: DesktopExit) {
        self.desktop_exit = state;
        log(
            "gui_exit",
            format_args!(
                "epoch={} window={:?} state={state:?} elapsed_ms={}",
                self.lifecycle.attempt.epoch,
                self.lifecycle.attempt.owner,
                self.lifecycle.started.elapsed().as_millis()
            ),
        );
    }

    pub(super) fn watch_window_open(&self, id: window::Id) -> Task<Message> {
        let timeout = self
            .lifecycle
            .startup_deadline
            .map_or(OPEN_LIMIT, |deadline| {
                OPEN_LIMIT.min(deadline.saturating_duration_since(Instant::now()))
            });
        log(
            "gui_open",
            format_args!(
                "window={id:?} retry={} limit_ms={}",
                self.lifecycle.retried,
                timeout.as_millis()
            ),
        );
        after(timeout, Event::OpenTimeout(id))
    }

    pub(super) fn window_opened(&mut self, id: window::Id) -> Task<Message> {
        if self.window != Some(id) || self.desktop_exit != DesktopExit::Visible {
            if self.window == Some(id) {
                self.window = None;
                self.window_ready = false;
                self.lifecycle.reject_toggle();
            }
            return window::close(id);
        }
        self.lifecycle.startup_deadline = None;
        self.lifecycle.retried = false;
        self.window_ready = true;
        log(
            "gui_ready",
            format_args!(
                "window={id:?} elapsed_ms={}",
                self.lifecycle.started.elapsed().as_millis()
            ),
        );
        Task::batch([Self::focus_window(id), self.check_browsers(false)])
    }

    fn open_timed_out(&mut self, id: window::Id) -> Task<Message> {
        if self.window != Some(id) || self.window_ready || self.desktop_exit != DesktopExit::Visible
        {
            return Task::none();
        }
        self.window = None;
        log(
            "gui_open_timeout",
            format_args!("window={id:?} retry={}", self.lifecycle.retried),
        );
        if !self.lifecycle.retried
            && self
                .lifecycle
                .startup_deadline
                .is_none_or(|end| Instant::now() < end)
        {
            self.lifecycle.retried = true;
            return Task::batch([window::close(id), self.open_window()]);
        }
        // No usable event target remains. A tray child must return failure,
        // never wait on an invisible error dialog.
        self.lifecycle.reject_toggle();
        self.transition(DesktopExit::Exiting);
        #[cfg(not(test))]
        std::process::exit(1);
        #[cfg(test)]
        Task::none()
    }

    // The tray consults this veto even if the window thread stops processing
    // activation messages. Never publish a recovery event before first open.
    pub(super) fn guard_update(&self) {
        #[cfg(not(test))]
        if self.window_ready && self.desktop_exit != DesktopExit::Exiting {
            bitnet_desktop::allow_recovery(false);
        }
    }

    pub(super) fn finish_update(&mut self) {
        #[cfg(not(test))]
        if self.desktop_exit == DesktopExit::Exiting {
            // The activation reply is queued. Arm the guard synchronously,
            // even when no Tokio worker is available to poll another task.
            if !self.lifecycle.watchdog_armed {
                self.lifecycle.watchdog_armed = true;
                arm_exit_watchdog(self.lifecycle.attempt.epoch);
            }
            bitnet_desktop::allow_recovery(true);
        } else if self.window_ready {
            bitnet_desktop::allow_recovery(!self.protected());
        }
    }

    fn protected(&self) -> bool {
        self.busy
            || self.settings_actions.export_pending
            || self.pending_settings.is_some()
            || self.mode_switch_has_pending_changes()
    }

    pub(super) fn request_exit(&mut self) -> (bool, Task<Message>) {
        if self.desktop_exit != DesktopExit::Visible {
            return (false, Task::none());
        }
        self.lifecycle.invalidate(self.window);
        self.lifecycle.started = Instant::now();
        self.transition(DesktopExit::Capturing);
        self.password_revealed_until = None;
        let attempt = self.lifecycle.attempt;
        let Some(id) = self.window.filter(|_| self.window_ready) else {
            return (true, self.close_window_for_exit());
        };
        let compact = self.dashboard.compact;
        #[cfg(windows)]
        let capture = window::run(id, move |window| {
            super::window_placement::capture(window, compact)
        });
        // On other platforms iced exposes geometry through separate actions.
        // The same deadline covers a dropped oneshot at any point in the chain.
        #[cfg(not(windows))]
        let capture = window::position(id).then(move |position| {
            window::size(id).then(move |size| {
                window::is_maximized(id)
                    .map(move |maximized| Some(Geometry::new(position, size, maximized, compact)))
            })
        });
        (
            true,
            Task::batch([
                capture.map(move |geometry| Message::Lifecycle(Event::Geometry(attempt, geometry))),
                after(QUERY_LIMIT, Event::CaptureTimeout(attempt)),
            ]),
        )
    }

    pub(super) fn close_window_for_exit(&mut self) -> Task<Message> {
        // Keep the window and any dialog owner alive while writes are pending.
        self.transition(DesktopExit::Waiting);
        let task = self.advance_exit();
        if self.desktop_exit != DesktopExit::Waiting {
            return task;
        }
        let attempt = self.lifecycle.attempt;
        #[cfg(windows)]
        let task = Task::batch([
            task,
            self.cancel_export_before_close(attempt)
                .unwrap_or_else(Task::none),
        ]);
        Task::batch([task, after(SAVE_LIMIT, Event::SaveTimeout(attempt))])
    }

    pub(super) fn advance_exit(&mut self) -> Task<Message> {
        if self.desktop_exit != DesktopExit::Waiting
            || self.busy
            || self.pending_settings.is_some()
            || self.settings_actions.export_pending
        {
            return Task::none();
        }
        if self.draft.dirty {
            if self.snapshot_current {
                let save = self.save_settings();
                if self.pending_settings.is_some() {
                    return save;
                }
            } else {
                self.show_notice(
                    true,
                    self.t(
                        "设置尚未保存，请等待后台恢复连接",
                        "Settings are unsaved. Wait for the backend to reconnect.",
                    )
                    .into(),
                );
            }
            return self.cancel_exit();
        }
        // Deliberately do not submit account credentials or modal editors
        // on the user's behalf as a side effect of a tray click.
        if self.has_unsubmitted_input() {
            self.show_notice(
                true,
                self.t(
                    "请先保存或取消当前编辑，再关闭窗口",
                    "Save or cancel your edits before closing the window.",
                )
                .into(),
            );
            return self.cancel_exit();
        }
        self.transition(DesktopExit::Exiting);
        self.window_ready = false;
        let close = self.window.take().map_or_else(Task::none, window::close);
        let attempt = self.lifecycle.attempt;
        let geometry = self.lifecycle.geometry.take();
        // Give the activation listener time to flush the reply while saving
        // the last valid geometry. The terminal watchdog covers executor drop.
        let exit = Task::perform(
            async move {
                let grace = tokio::time::sleep(Duration::from_millis(40));
                if let Some(geometry) = geometry {
                    let result = tokio::task::spawn_blocking(move || {
                        super::gui_preferences::save_geometry(geometry)
                    })
                    .await;
                    if !matches!(result, Ok(Ok(()))) {
                        log(
                            "gui_geometry_failed",
                            format_args!("epoch={}", attempt.epoch),
                        );
                    }
                }
                grace.await;
            },
            move |_| Message::Lifecycle(Event::ExitReady(attempt)),
        );
        Task::batch([close, exit])
    }

    fn has_unsubmitted_input(&self) -> bool {
        (self.account_editing
            && (!self.account.username.is_empty() || !self.account.password.is_empty()))
            || self
                .quick_login
                .as_ref()
                .is_some_and(|draft| !draft.username.is_empty() || !draft.password.is_empty())
            || ((self.health_editor.is_some() || self.settings_actions.ipv6_editor.is_some())
                && !self
                    .validated_targets()
                    .is_ok_and(|next| next == self.draft.settings))
            || self.traffic_editor.as_ref().is_some_and(|draft| {
                let saved = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.settings.traffic_switch.as_ref());
                saved.is_none_or(|rule| {
                    draft.limit != rule.limit_gib.to_string() || draft.order != rule.order
                })
            })
            || (self.network_section == super::NetworkSection::RuleEditor
                && match self.rule.index {
                    Some(index) => !self
                        .validated_rule()
                        .is_ok_and(|rule| self.draft.settings.rules.get(index) == Some(&rule)),
                    None => self.rule != super::RuleDraft::default(),
                })
            || !self.import_content.text().trim().is_empty()
            || (!self.profile_name.trim().is_empty()
                && !self.snapshot.as_ref().is_some_and(|s| {
                    s.settings
                        .profiles
                        .iter()
                        .any(|profile| profile.name.trim() == self.profile_name.trim())
                }))
    }

    pub(super) fn cancel_exit(&mut self) -> Task<Message> {
        if self.desktop_exit == DesktopExit::Exiting {
            return Task::none();
        }
        self.lifecycle.invalidate(None);
        self.transition(DesktopExit::Visible);
        self.open_window()
    }

    fn reply_hide(&mut self, request: Incoming) -> Task<Message> {
        let task = self.request_exit().1;
        match self.desktop_exit {
            DesktopExit::Visible => request.cancelled(),
            DesktopExit::Capturing | DesktopExit::Waiting if self.protected() => request.waiting(),
            _ => request.reply(true),
        }
        task
    }

    pub(super) fn activation(&mut self, request: Incoming) -> Task<Message> {
        let intent = request.intent;
        log(
            "gui_activation",
            format_args!(
                "intent={intent:?} state={:?} epoch={}",
                self.desktop_exit, self.lifecycle.attempt.epoch
            ),
        );
        match intent {
            Intent::Probe => {
                match self.desktop_exit {
                    DesktopExit::Visible if self.window.is_some() && self.window_ready => {
                        if self.protected() {
                            request.protected();
                        } else {
                            request.reply(true);
                        }
                    }
                    DesktopExit::Capturing | DesktopExit::Waiting if self.protected() => {
                        request.waiting()
                    }
                    _ => request.reply(false),
                }
                Task::none()
            }
            Intent::Hide | Intent::Quit => self.reply_hide(request),
            Intent::Show | Intent::EnableAutomatic if self.desktop_exit != DesktopExit::Exiting => {
                let show = self.cancel_exit();
                request.reply(true);
                if intent == Intent::EnableAutomatic {
                    if self.snapshot_current && !self.busy {
                        return Task::batch([show, self.update(Message::AutomaticChanged(true))]);
                    }
                    self.startup_automatic = true;
                }
                show
            }
            Intent::Toggle
                if matches!(
                    self.desktop_exit,
                    DesktopExit::Capturing | DesktopExit::Waiting
                ) =>
            {
                request.reply(true);
                self.cancel_exit()
            }
            Intent::Toggle
                if self.desktop_exit == DesktopExit::Visible
                    && self.window_ready
                    && self.window.is_some()
                    && self.lifecycle.toggle.is_none() =>
            {
                let id = self.window.expect("ready window");
                self.lifecycle.sequence = self.lifecycle.sequence.wrapping_add(1);
                let seq = self.lifecycle.sequence;
                self.lifecycle.toggle = Some((seq, id, request));
                Task::batch([
                    window::is_minimized(id).map(move |m| {
                        Message::Lifecycle(Event::Toggle(seq, Some(m.unwrap_or(false))))
                    }),
                    after(QUERY_LIMIT, Event::Toggle(seq, None)),
                ])
            }
            _ => {
                request.reply(false);
                Task::none()
            }
        }
    }

    pub(super) fn lifecycle_event(&mut self, event: Event) -> Task<Message> {
        let current = self.lifecycle.attempt;
        match event {
            Event::OpenTimeout(id) => self.open_timed_out(id),
            Event::Closed(id) if self.window == Some(id) => {
                self.window = None;
                self.window_ready = false;
                self.lifecycle.reject_toggle();
                match self.desktop_exit {
                    DesktopExit::Visible => self.request_exit().1,
                    DesktopExit::Capturing => self.close_window_for_exit(),
                    _ => Task::none(),
                }
            }
            Event::Toggle(sequence, minimized)
                if self
                    .lifecycle
                    .toggle
                    .as_ref()
                    .is_some_and(|(seq, _, _)| *seq == sequence) =>
            {
                let (_, id, request) = self.lifecycle.toggle.take().expect("pending toggle");
                if self.window != Some(id)
                    || !self.window_ready
                    || self.desktop_exit != DesktopExit::Visible
                    || minimized.is_none()
                {
                    request.reply(false);
                    Task::none()
                } else if minimized == Some(true) {
                    request.reply(true);
                    Self::focus_window(id)
                } else {
                    self.reply_hide(request)
                }
            }
            Event::Geometry(attempt, geometry)
                if current == attempt
                    && self.desktop_exit == DesktopExit::Capturing
                    && self.window == attempt.owner =>
            {
                self.lifecycle.geometry = geometry;
                self.close_window_for_exit()
            }
            Event::CaptureTimeout(attempt)
                if current == attempt && self.desktop_exit == DesktopExit::Capturing =>
            {
                log(
                    "gui_capture_timeout",
                    format_args!("epoch={}", attempt.epoch),
                );
                self.close_window_for_exit()
            }
            #[cfg(windows)]
            Event::CloseAfterExport(attempt)
                if current == attempt
                    && self.desktop_exit == DesktopExit::Waiting
                    && self.window == attempt.owner =>
            {
                self.cancel_export_before_close(attempt)
                    .unwrap_or_else(Task::none)
            }
            Event::SaveTimeout(attempt)
                if current == attempt && self.desktop_exit == DesktopExit::Waiting =>
            {
                log("gui_save_timeout", format_args!("epoch={}", attempt.epoch));
                self.show_notice(
                    true,
                    self.t(
                        "正在等待操作完成，窗口已保留",
                        "An operation is still pending. The window will stay open.",
                    )
                    .into(),
                );
                self.cancel_exit()
            }
            Event::ExitReady(attempt)
                if current == attempt && self.desktop_exit == DesktopExit::Exiting =>
            {
                iced::exit()
            }
            _ => Task::none(),
        }
    }

    pub(super) fn observe_tray(&mut self) -> Task<Message> {
        if self.tray_probe_pending || self.desktop_exit != DesktopExit::Visible {
            return Task::none();
        }
        self.tray_probe_pending = true;
        Task::perform(
            async {
                // The activation client runs a dedicated current-thread runtime.
                // Keep it off iced's Tokio workers and its shutdown join set.
                let (tx, rx) = tokio::sync::oneshot::channel();
                if std::thread::Builder::new()
                    .name("bitnet-tray-probe".into())
                    .spawn(move || {
                        let _ = tx.send(
                            bitnet_desktop::probe_tray(super::preview_only()).unwrap_or(false),
                        );
                    })
                    .is_err()
                {
                    return false;
                }
                rx.await.unwrap_or(false)
            },
            Message::TrayObserved,
        )
    }

    pub(super) fn should_observe_service(&self) -> bool {
        if self.busy || self.polling || self.connecting {
            return false;
        }
        // A paused daemon can retain the last service sample for a long time.
        // Refresh explicitly on transitions and otherwise bound native polling.
        let scope = self.mode.into();
        !self.snapshot_current
            || self
                .snapshot
                .as_ref()
                .is_none_or(|s| Client::observed_scope(Some(scope), &s.service) != scope)
            || self.lifecycle.service_checked.elapsed() >= Duration::from_secs(30)
    }
}

#[cfg(not(test))]
fn arm_exit_watchdog(epoch: u64) {
    // Only called after all writes have settled. This process owns a single
    // terminal transition and never re-enters Visible after committing it.
    if std::thread::Builder::new()
        .name("bitnet-exit-watchdog".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_millis(475));
            log("gui_exit_timeout", format_args!("epoch={epoch}"));
            std::process::exit(0);
        })
        .is_err()
    {
        log("gui_watchdog_failed", format_args!("epoch={epoch}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{tests::fixture, AppError, ErrorCode, ReplyData, Scope, Snapshot};

    fn visible() -> App {
        let mut app = fixture();
        app.window = Some(window::Id::unique());
        app.window_ready = true;
        app
    }

    fn capture(app: &mut App) -> Attempt {
        assert!(app.request_exit().0);
        assert_eq!(app.desktop_exit, DesktopExit::Capturing);
        app.lifecycle.attempt
    }

    #[test]
    fn missing_geometry_callback_exits_once_and_ignores_late_geometry() {
        let mut app = visible();
        let attempt = capture(&mut app);
        let _ = app.update(Message::Lifecycle(Event::CaptureTimeout(attempt)));
        assert_eq!(app.desktop_exit, DesktopExit::Exiting);
        assert!(app.window.is_none() && !app.window_ready);
        let stale = Geometry::new(None, iced::Size::new(320., 262.), false, true);
        let _ = app.update(Message::Lifecycle(Event::Geometry(attempt, Some(stale))));
        assert!(app.lifecycle.geometry.is_none());
        let _ = app.cancel_exit();
        assert_eq!(app.desktop_exit, DesktopExit::Exiting);
    }

    #[test]
    fn cancellation_invalidates_each_previous_close_callback_on_same_window() {
        let mut app = visible();
        let first = capture(&mut app);
        let _ = app.cancel_exit();
        let second = capture(&mut app);
        assert_ne!(first.epoch, second.epoch);
        assert_eq!(first.owner, second.owner);
        for stale in [
            Event::Geometry(first, None),
            Event::CaptureTimeout(first),
            Event::SaveTimeout(first),
            Event::ExitReady(first),
            #[cfg(windows)]
            Event::CloseAfterExport(first),
        ] {
            assert_eq!(app.update(Message::Lifecycle(stale)).units(), 0);
            assert_eq!(app.desktop_exit, DesktopExit::Capturing);
        }
        let _ = app.update(Message::Lifecycle(Event::Geometry(second, None)));
        assert_eq!(app.desktop_exit, DesktopExit::Exiting);
        assert_eq!(
            app.update(Message::Lifecycle(Event::ExitReady(first)))
                .units(),
            0
        );
        assert!(
            app.update(Message::Lifecycle(Event::ExitReady(second)))
                .units()
                > 0
        );
    }

    #[test]
    fn failure_and_timeout_keep_the_same_draft_open_and_do_not_resubmit() {
        let mut app = visible();
        app.draft.status_interval = "60".into();
        app.mark_settings_dirty();
        let first = capture(&mut app);
        let _ = app.update(Message::Lifecycle(Event::Geometry(first, None)));
        assert!(app.busy && app.pending_settings.is_some());
        assert_eq!(app.desktop_exit, DesktopExit::Waiting);
        assert_eq!(app.window, first.owner);
        let command = app.request_epoch;
        let _ = app.update(Message::Lifecycle(Event::SaveTimeout(first)));
        assert_eq!(app.desktop_exit, DesktopExit::Visible);
        let second = capture(&mut app);
        let _ = app.update(Message::Lifecycle(Event::Geometry(second, None)));
        assert_eq!(app.request_epoch, command);
        let _ = app.update(Message::Completed(
            command,
            Err(AppError::new(ErrorCode::Unavailable, "offline")),
        ));
        assert_eq!(app.desktop_exit, DesktopExit::Visible);
        assert!(app.draft.dirty && !app.busy && !app.settings_due);
        assert_eq!(app.draft.status_interval, "60");
        assert_eq!(app.window, first.owner);
        let third = capture(&mut app);
        let _ = app.update(Message::Lifecycle(Event::Geometry(third, None)));
        let _ = app.update(Message::Completed(
            command,
            Ok(ReplyData::Snapshot(Box::new(Snapshot::new(Scope::User)))),
        ));
        assert!(app.busy && app.draft.dirty);
        let _ = app.update(Message::Completed(
            app.request_epoch,
            Ok(ReplyData::Snapshot(Box::new(Snapshot::new(Scope::User)))),
        ));
        assert_eq!(app.desktop_exit, DesktopExit::Exiting);
        assert!(!app.draft.dirty);
    }

    #[test]
    fn invalid_or_offline_draft_cancels_close_without_replacing_input() {
        for current in [true, false] {
            let mut app = visible();
            app.snapshot_current = current;
            app.draft.status_interval = "invalid".into();
            app.mark_settings_dirty();
            let attempt = capture(&mut app);
            let _ = app.update(Message::Lifecycle(Event::CaptureTimeout(attempt)));
            assert_eq!(app.desktop_exit, DesktopExit::Visible);
            assert_eq!(app.window, attempt.owner);
            assert!(app.window_ready && app.draft.dirty && !app.busy);
            assert_eq!(app.draft.status_interval, "invalid");
            assert!(app.notice.is_some());
        }
    }

    #[test]
    fn export_wait_times_out_safely_and_late_completion_keeps_the_window() {
        let mut app = visible();
        app.settings_actions.export_pending = true;
        assert!(app.protected());
        let attempt = capture(&mut app);
        let _ = app.update(Message::Lifecycle(Event::Geometry(attempt, None)));
        assert_eq!(app.desktop_exit, DesktopExit::Waiting);
        let _ = app.update(Message::Lifecycle(Event::SaveTimeout(attempt)));
        let _ = app.update(Message::SettingsAction(
            crate::SettingsAction::HistoryExportSaved(Ok(false)),
        ));
        assert_eq!(app.desktop_exit, DesktopExit::Visible);
        assert_eq!(app.window, attempt.owner);
        assert!(!app.settings_actions.export_pending);
    }

    #[test]
    fn window_retry_rejects_stale_events_and_stops_after_two_attempts() {
        let mut app = fixture();
        let first = window::Id::unique();
        app.window = Some(first);
        let _ = app.update(Message::Lifecycle(Event::OpenTimeout(first)));
        let second = app.window.unwrap();
        assert_ne!(first, second);
        assert!(!app.window_ready && app.lifecycle.retried);
        let _ = app.update(Message::WindowOpened(first));
        let _ = app.update(Message::Lifecycle(Event::Closed(first)));
        assert_eq!(app.window, Some(second));
        assert!(!app.window_ready);
        let _ = app.update(Message::Lifecycle(Event::OpenTimeout(second)));
        assert!(app.window.is_none());
        assert_eq!(app.desktop_exit, DesktopExit::Exiting);
    }

    #[test]
    fn only_matching_opened_window_becomes_ready_while_visible() {
        let mut app = fixture();
        let id = window::Id::unique();
        app.window = Some(id);
        let _ = app.update(Message::WindowOpened(id));
        let _ = app.update(Message::Lifecycle(Event::OpenTimeout(id)));
        assert!(app.window_ready);
        let _ = app.update(Message::WindowOpened(window::Id::unique()));
        assert_eq!(app.window, Some(id));
        assert!(app.window_ready);
        let _ = capture(&mut app);
        let _ = app.update(Message::WindowOpened(id));
        assert!(app.window.is_none() && !app.window_ready);
    }

    #[test]
    fn service_uses_snapshot_and_tray_requires_two_consecutive_misses() {
        let mut app = visible();
        assert!(!app.should_observe_service());
        app.snapshot.as_mut().unwrap().service.running = true;
        assert!(app.should_observe_service());
        app.connecting = true;
        assert!(!app.should_observe_service());
        let _ = app.update(Message::TrayObserved(true));
        assert!(app.observe_tray().units() > 0);
        assert_eq!(app.observe_tray().units(), 0);
        let _ = app.update(Message::TrayObserved(false));
        assert!(app.tray.is_some());
        let _ = app.update(Message::TrayObserved(true));
        let _ = app.update(Message::TrayObserved(false));
        assert!(app.tray.is_some());
        let _ = app.update(Message::TrayObserved(false));
        assert!(app.tray.is_none());
    }
}
