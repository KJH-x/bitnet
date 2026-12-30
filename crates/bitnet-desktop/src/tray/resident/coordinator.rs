//! One GUI owner at a time. Only the latest target is retained while the
//! coordinator is waiting on a process or a bounded activation exchange.
use super::{Update, Work};
use crate::{
    activation::{exchange, Reply},
    activation_retryable, launch_sibling, lifecycle, no_endpoint, preview_only, Intent, Role,
};
use std::{
    io,
    process::{Child, ExitStatus},
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_millis(30);
const CALL: Duration = Duration::from_millis(170);
const OPEN: Duration = Duration::from_millis(2860); // Reserve 140 ms to confirm process exit.
const CLOSE: Duration = Duration::from_millis(1800);
const GRACE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug)]
struct Goal {
    seq: u64,
    since: Instant,
    intent: Intent,
    system: bool,
}

#[derive(Default)]
struct Mailbox {
    seq: u64,
    pending: Option<Goal>,
    stopped: bool,
    maintenance_until: Option<Instant>,
}

impl Mailbox {
    fn submit(&mut self, intent: Intent, system: bool) -> bool {
        if self.stopped || self.pending.is_some_and(|g| g.intent == Intent::Quit) {
            return intent == Intent::Quit;
        }
        if self.maintenance_until.is_some_and(|t| t > Instant::now()) && intent != Intent::Quit {
            return false;
        }
        let old = self.pending;
        let intent = match (intent, old.map(|g| g.intent)) {
            (Intent::Toggle, Some(Intent::Toggle)) => {
                // Neither toggle was resolved yet, so leave the window alone.
                self.pending = None;
                return true;
            }
            (Intent::Toggle, Some(Intent::Show | Intent::EnableAutomatic)) => Intent::Hide,
            (Intent::Toggle, Some(Intent::Hide)) => Intent::Show,
            (Intent::Show, Some(Intent::EnableAutomatic)) => Intent::EnableAutomatic,
            (intent, _) => intent,
        };
        // Repeated idempotent requests must not restart the startup budget
        // or replay a protective close while settings are being saved.
        if old.is_some_and(|g| g.intent == intent && (g.system || !system)) {
            return true;
        }
        self.seq = self.seq.wrapping_add(1);
        let since = old
            .filter(|g| g.intent == intent)
            .map_or_else(Instant::now, |g| g.since);
        self.pending = Some(Goal {
            seq: self.seq,
            since,
            intent,
            system: system || old.is_some_and(|g| g.system),
        });
        true
    }

    fn current(&self, seq: u64) -> bool {
        !self.stopped && self.pending.is_some_and(|g| g.seq == seq)
    }
}

#[derive(Clone)]
pub(super) struct Controller {
    mailbox: Arc<Mutex<Mailbox>>,
    wake: mpsc::SyncSender<()>,
}

impl Controller {
    pub(super) fn start(
        updates: tokio::sync::mpsc::Sender<Update>,
        actions: tokio::sync::mpsc::Sender<Work>,
    ) -> Self {
        let (wake, receiver) = mpsc::sync_channel(1);
        let mailbox = Arc::new(Mutex::new(Mailbox::default()));
        let mut owner = Owner {
            mailbox: mailbox.clone(),
            child: None,
            last_peer: None,
        };
        thread::Builder::new()
            .name("bitnet-window-owner".into())
            .spawn(move || loop {
                if owner.reap().is_err() {
                    lifecycle("gui_wait_error", "idle");
                }
                match receiver.recv_timeout(Duration::from_millis(250)) {
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Ok(()) => {}
                }
                let current = {
                    let state = owner.mailbox.lock().unwrap();
                    if state.stopped {
                        break;
                    }
                    state.pending
                };
                let Some(goal) = current else { continue };
                let result = owner.drive(goal);
                lifecycle(
                    "gui_result",
                    format_args!(
                        "seq={} result={result:?} elapsed_ms={}",
                        goal.seq,
                        goal.since.elapsed().as_millis()
                    ),
                );
                let mut state = owner.mailbox.lock().unwrap();
                if !state.current(goal.seq) {
                    continue;
                }
                state.pending = None;
                if result == Outcome::Done && goal.intent == Intent::Quit {
                    state.stopped = true;
                    drop(state);
                    let _ = updates.blocking_send(Update::Quit);
                    break;
                }
                if result == Outcome::Failed {
                    let _ = actions.try_send(Work::WindowError);
                }
            })
            .expect("window coordinator");
        Self { mailbox, wake }
    }

    pub(super) fn submit(&self, intent: Intent, system: bool) -> bool {
        let mut state = self.mailbox.lock().unwrap();
        if !state.submit(intent, system) {
            return false;
        }
        lifecycle(
            "gui_intent",
            format_args!(
                "seq={} received={intent:?} target={:?}",
                state.seq,
                state.pending.map(|g| g.intent)
            ),
        );
        !matches!(
            self.wake.try_send(()),
            Err(mpsc::TrySendError::Disconnected(()))
        )
    }

    pub(super) fn stop(&self) {
        self.mailbox.lock().unwrap().stopped = true;
        let _ = self.wake.try_send(());
    }

    pub(super) fn installing(&self) {
        let mut state = self.mailbox.lock().unwrap();
        if state.pending.is_none_or(|g| g.intent != Intent::Quit) {
            state.pending = None;
        }
        state.maintenance_until = Some(Instant::now() + GRACE);
    }
}

#[derive(PartialEq, Eq, Debug)]
enum Outcome {
    Done,
    Cancelled,
    Superseded,
    Failed,
}

struct Gui {
    process: Child,
    started: Instant,
    ready: bool,
    protected: bool,
    peer: Option<u32>,
    #[cfg(windows)]
    birth: Option<u64>,
}

impl Gui {
    fn new(goal: Goal) -> io::Result<Self> {
        let mut args = vec!["--show", "--tray-child"];
        if goal.system {
            args.push("--system");
        }
        if goal.intent == Intent::EnableAutomatic {
            args.push("--enable-automatic");
        }
        let started = Instant::now();
        let process = launch_sibling("bitnet-gui", &args)?;
        #[cfg(windows)]
        let birth = {
            use std::os::windows::io::AsRawHandle;
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(process.id());
            }
            crate::lifecycle::recovery::birth(process.as_raw_handle())
        };
        lifecycle(
            "gui_started",
            format_args!("seq={} pid={}", goal.seq, process.id()),
        );
        Ok(Self {
            process,
            started,
            ready: false,
            protected: false,
            peer: None,
            #[cfg(windows)]
            birth,
        })
    }

    fn may_recover(&self) -> bool {
        #[cfg(windows)]
        let permit = {
            use crate::lifecycle::recovery;
            use std::os::windows::io::AsRawHandle;
            let Some(created) = self.birth else {
                return false;
            };
            if recovery::birth(self.process.as_raw_handle()) != Some(created) {
                return false;
            }
            recovery::allowed(self.process.id(), created)
        };
        #[cfg(not(windows))]
        let permit = None;
        recovery_allowed(
            self.process.id(),
            self.peer,
            self.ready,
            self.protected,
            permit,
        )
    }
}

fn recovery_allowed(
    pid: u32,
    peer: Option<u32>,
    ready: bool,
    protected: bool,
    permit: Option<bool>,
) -> bool {
    !protected
        && peer.is_none_or(|p| p == pid)
        && if ready {
            peer == Some(pid) && permit == Some(true)
        } else {
            permit != Some(false)
        }
}

struct Owner {
    mailbox: Arc<Mutex<Mailbox>>,
    child: Option<Gui>,
    last_peer: Option<u32>,
}

impl Owner {
    fn current(&self, goal: Goal) -> bool {
        #[cfg(windows)]
        if crate::restart::tray_suspending() && goal.intent != Intent::Quit {
            return false;
        }
        self.mailbox.lock().unwrap().current(goal.seq)
    }

    fn reap(&mut self) -> io::Result<Option<ExitStatus>> {
        if let Some(child) = &mut self.child {
            if let Some(status) = child.process.try_wait()? {
                lifecycle(
                    "gui_exited",
                    format_args!(
                        "pid={} status={status} elapsed_ms={}",
                        child.process.id(),
                        child.started.elapsed().as_millis()
                    ),
                );
                self.child = None;
                return Ok(Some(status));
            }
        }
        Ok(None)
    }

    fn send(&mut self, intent: Intent, budget: Duration) -> io::Result<Reply> {
        let mut peer = None;
        let result = exchange(
            Role::Gui,
            intent,
            preview_only(),
            CALL.min(budget),
            &mut peer,
        );
        self.last_peer = peer;
        if intent != Intent::Probe || result.is_err() && peer.is_some() {
            lifecycle(
                "gui_exchange",
                format_args!(
                    "peer={peer:?} intent={intent:?} result={:?}",
                    result.as_ref().map_err(io::Error::kind)
                ),
            );
        }
        if let Some(child) = &mut self.child {
            if peer.is_some() {
                child.peer = peer;
            }
            // Some Unix kernels omit the peer PID. Treat a ready response
            // there conservatively as a window with unknown ownership.
            if peer.is_none_or(|pid| pid == child.process.id()) {
                if let Ok(reply) = result {
                    if intent == Intent::Probe && reply.accepted() {
                        child.ready = true;
                    }
                    match reply {
                        Reply::Waiting | Reply::Protected | Reply::Cancelled => {
                            child.protected = true
                        }
                        Reply::Accepted if intent == Intent::Probe => child.protected = false,
                        _ => {}
                    }
                }
            }
        }
        result
    }

    fn recover(&mut self, goal: Goal) -> bool {
        if !self.current(goal) {
            return false;
        }
        let Some(child) = &mut self.child else {
            return false;
        };
        // Never reopen a process by pid. Child owns the original handle. A
        // foreign endpoint, dirty draft, or missing ownership evidence vetoes
        // recovery, even when the service keeps the same pipe name.
        if !child.may_recover() {
            lifecycle(
                "gui_recovery_veto",
                format_args!(
                    "seq={} pid={} peer={:?} ready={} protected={}",
                    goal.seq,
                    child.process.id(),
                    child.peer,
                    child.ready,
                    child.protected
                ),
            );
            return false;
        }
        lifecycle(
            "gui_force",
            format_args!("seq={} pid={}", goal.seq, child.process.id()),
        );
        {
            let state = self.mailbox.lock().unwrap();
            if !state.current(goal.seq) || !child.may_recover() || child.process.kill().is_err() {
                return false;
            }
        }
        let until = Instant::now() + Duration::from_millis(140);
        loop {
            match self.reap() {
                Ok(Some(_)) => return true,
                Ok(None) if Instant::now() < until => thread::sleep(Duration::from_millis(5)),
                _ => return false,
            }
        }
    }

    fn resolve(&mut self, mut goal: Goal) -> Goal {
        if goal.intent == Intent::Toggle {
            let visible = match self.send(Intent::Probe, CALL) {
                Ok(reply) => reply.accepted(),
                Err(error) => !no_endpoint(&error),
            };
            let minimized = self.last_peer.is_some_and(is_minimized);
            goal.intent = if visible && !minimized {
                Intent::Hide
            } else {
                Intent::Show
            };
            let mut state = self.mailbox.lock().unwrap();
            if state.current(goal.seq) {
                state.pending = Some(goal);
            }
        }
        goal
    }

    fn drive(&mut self, goal: Goal) -> Outcome {
        let goal = self.resolve(goal);
        lifecycle(
            "gui_target",
            format_args!("seq={} intent={:?}", goal.seq, goal.intent),
        );
        match goal.intent {
            Intent::Hide | Intent::Quit => self.close(goal),
            Intent::Show | Intent::EnableAutomatic => self.open(goal),
            _ => Outcome::Failed,
        }
    }

    fn close(&mut self, goal: Goal) -> Outcome {
        let quitting = goal.intent == Intent::Quit;
        let mut until = goal.since + if quitting { GRACE } else { CLOSE };
        let mut accepted = false;
        let mut saving = false;
        while self.current(goal) {
            match self.reap() {
                Ok(Some(_)) if accepted => return Outcome::Done,
                Err(_) => return Outcome::Failed,
                _ => {}
            }
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return if !quitting && !saving && self.recover(goal) {
                    Outcome::Done
                } else {
                    Outcome::Failed
                };
            }
            let intent = if accepted { Intent::Probe } else { goal.intent };
            let result = self.send(intent, remaining);
            if !self.current(goal) {
                return Outcome::Superseded;
            }
            match result {
                Ok(Reply::Cancelled) => return Outcome::Cancelled,
                Ok(Reply::Accepted | Reply::Protected) if accepted => return Outcome::Cancelled,
                Ok(Reply::Accepted) => {
                    lifecycle("gui_hide_accepted", format_args!("seq={}", goal.seq));
                    accepted = true;
                }
                Ok(Reply::Waiting) => {
                    accepted = true;
                    saving = true;
                    until = goal.since + GRACE;
                }
                Ok(Reply::Busy) if accepted && saving => {
                    saving = false;
                    until = Instant::now() + CLOSE;
                }
                Ok(Reply::Busy | Reply::Protected) => {}
                Err(error) if no_endpoint(&error) => {
                    if self.child.is_none() {
                        return Outcome::Done;
                    }
                }
                Err(error) if activation_retryable(&error) => {}
                Err(_) => return Outcome::Failed,
            }
            thread::sleep(POLL.min(until.saturating_duration_since(Instant::now())));
        }
        Outcome::Superseded
    }

    fn open(&mut self, goal: Goal) -> Outcome {
        let mut attempts = 0;
        let mut until = goal.since + CLOSE;
        let mut spawned = false;
        while self.current(goal) {
            let launched_peer = self
                .child
                .as_ref()
                .is_some_and(|g| g.peer == Some(g.process.id()));
            match self.reap() {
                Err(_) => return Outcome::Failed,
                // A normal exit after this launch had bound the endpoint
                // means the user closed it before our first readiness poll.
                Ok(Some(status)) if spawned && status.success() && launched_peer => {
                    return Outcome::Cancelled
                }
                Ok(Some(_)) => {
                    spawned = false;
                    until = Instant::now() + CLOSE;
                }
                _ => {}
            }
            if let Some(gui) = self.child.as_ref().filter(|g| !g.ready) {
                until = gui.started + OPEN;
            }
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                if !self.recover(goal) {
                    return Outcome::Failed;
                }
                spawned = false;
                until = Instant::now() + CLOSE;
                continue;
            }
            let result = self.send(Intent::Probe, remaining);
            if !self.current(goal) {
                return Outcome::Superseded;
            }
            match result {
                Ok(Reply::Accepted | Reply::Protected) => {
                    let own_launch = spawned
                        && self
                            .child
                            .as_ref()
                            .is_some_and(|gui| gui.peer == Some(gui.process.id()));
                    if own_launch
                        || self
                            .send(goal.intent, until.saturating_duration_since(Instant::now()))
                            .is_ok_and(Reply::accepted)
                    {
                        return Outcome::Done;
                    }
                }
                Ok(Reply::Waiting) => {
                    if self
                        .send(goal.intent, until.saturating_duration_since(Instant::now()))
                        .is_ok_and(Reply::accepted)
                    {
                        // The cancellation ACK may precede a new WindowOpened.
                        spawned = true;
                    }
                }
                Ok(Reply::Cancelled | Reply::Busy) => {}
                Err(error) if no_endpoint(&error) => {
                    if self.child.is_none() {
                        if attempts == 2 {
                            return Outcome::Failed;
                        }
                        attempts += 1;
                        match Gui::new(goal) {
                            Ok(gui) => {
                                self.child = Some(gui);
                                spawned = true;
                            }
                            Err(_) if attempts < 2 => {}
                            Err(_) => return Outcome::Failed,
                        }
                    }
                }
                Err(error) if activation_retryable(&error) => {}
                Err(_) => return Outcome::Failed,
            }
            thread::sleep(POLL.min(until.saturating_duration_since(Instant::now())));
        }
        Outcome::Superseded
    }
}

#[cfg(windows)]
fn is_minimized(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::{
            EnumWindows, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        },
    };
    unsafe extern "system" fn visit(window: HWND, parameter: LPARAM) -> i32 {
        let state = unsafe { &mut *(parameter as *mut (u32, bool)) };
        let mut owner = 0;
        unsafe {
            GetWindowThreadProcessId(window, &mut owner);
        }
        if owner == state.0 && unsafe { IsWindowVisible(window) != 0 && IsIconic(window) != 0 } {
            state.1 = true;
            return 0;
        }
        1
    }
    let mut state = (pid, false);
    unsafe {
        EnumWindows(Some(visit), std::ptr::from_mut(&mut state) as LPARAM);
    }
    state.1
}

#[cfg(not(windows))]
fn is_minimized(_: u32) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bursts_preserve_only_final_goal_and_invalidate_obsolete_work() {
        let mut state = Mailbox::default();
        state.submit(Intent::Show, true);
        let first = state.pending.unwrap();
        for _ in 0..101 {
            assert!(state.submit(Intent::Toggle, false));
        }
        let last = state.pending.unwrap();
        assert_eq!(last.intent, Intent::Hide);
        assert!(last.system);
        assert!(!state.current(first.seq));
        assert!(state.current(last.seq));
        state.submit(Intent::Show, false);
        state.submit(Intent::EnableAutomatic, false);
        state.submit(Intent::Show, false);
        assert_eq!(state.pending.unwrap().intent, Intent::EnableAutomatic);
    }

    #[test]
    fn paired_unresolved_toggles_cancel_and_repeated_hide_preserves_deadline() {
        let mut state = Mailbox::default();
        state.submit(Intent::Toggle, false);
        state.submit(Intent::Toggle, false);
        assert!(state.pending.is_none());
        state.submit(Intent::Hide, false);
        let first = state.pending.unwrap();
        state.submit(Intent::Hide, false);
        assert_eq!(state.pending.unwrap().since, first.since);
        assert!(state.current(first.seq));
    }

    #[test]
    fn quit_fences_startup_and_recovery_during_maintenance() {
        let mut state = Mailbox::default();
        state.submit(Intent::Show, false);
        let opening = state.pending.unwrap();
        state.submit(Intent::Quit, false);
        assert!(!state.current(opening.seq));
        for intent in [
            Intent::Toggle,
            Intent::Show,
            Intent::Hide,
            Intent::EnableAutomatic,
        ] {
            assert!(!state.submit(intent, false));
        }
        assert_eq!(state.pending.unwrap().intent, Intent::Quit);
        state.pending = None;
        state.maintenance_until = Some(Instant::now() + GRACE);
        assert!(!state.submit(Intent::Show, false));
        assert!(state.submit(Intent::Quit, false));
    }

    #[test]
    fn only_owned_children_without_unsaved_work_are_recoverable() {
        assert!(recovery_allowed(3, Some(3), true, false, Some(true)));
        assert!(recovery_allowed(3, None, false, false, None));
        for ready in [false, true] {
            assert!(!recovery_allowed(3, Some(4), ready, false, Some(true)));
            assert!(!recovery_allowed(3, Some(3), ready, true, Some(true)));
            assert!(!recovery_allowed(3, Some(3), ready, false, Some(false)));
        }
        assert!(!recovery_allowed(3, None, true, false, Some(true)));
        assert!(!recovery_allowed(3, Some(3), true, false, None));
    }
}
