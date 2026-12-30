//! Read-only desktop checks run as the signed-in user, even for a system engine.
use crate::{preview_only, App, BrowserCheckOutcome, BrowserDetectionScan, DesktopExit, Message};
use bitnet_platform::browser_detection::{self, ProbeStatus, Report, Source};
use iced::Task;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, OnceLock,
};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(15);
const RETRY: Duration = Duration::from_secs(30);

pub(super) fn settings_read_counts(report: &Report) -> (usize, usize) {
    let mut readable = 0;
    let mut detected = 0;
    for browser in &report.browsers {
        if browser.status == ProbeStatus::Unsupported {
            continue;
        }
        let inputs = browser
            .observations
            .iter()
            .filter(|item| !matches!(item.source, Source::Runtime | Source::TargetRequest));
        let found = matches!(
            browser.status,
            ProbeStatus::Observed | ProbeStatus::PermissionDenied
        ) || inputs.clone().any(|item| {
            matches!(
                item.source,
                Source::Application
                    | Source::ProfileIndex
                    | Source::InstallIndex
                    | Source::LocalState
                    | Source::Preferences
                    | Source::UserPreferences
                    | Source::LaunchFlags
                    | Source::ProcessEnvironment
            ) && (matches!(item.status, ProbeStatus::Observed | ProbeStatus::Conflict)
                || item.modified.is_some()
                || item.profile.is_some())
        });
        if !found {
            continue;
        }
        detected += 1;
        let read = inputs.clone().any(|item| {
            !matches!(
                item.source,
                Source::Application | Source::ProfileIndex | Source::InstallIndex
            ) && (item.status == ProbeStatus::Observed
                || (item.status == ProbeStatus::Absent && item.modified.is_some()))
        });
        let incomplete = inputs.clone().any(|item| {
            matches!(
                item.status,
                ProbeStatus::PermissionDenied | ProbeStatus::Conflict | ProbeStatus::Stale // An empty, filtered command line is also reported as unknown.
            ) || (item.status == ProbeStatus::Unknown && item.source != Source::LaunchFlags)
        });
        readable += usize::from(read && !incomplete);
    }
    (readable, detected)
}

type Scan = Box<dyn FnOnce() -> Report + Send>;

struct Job {
    scan: Scan,
    reply: tokio::sync::oneshot::Sender<Report>,
}

struct BusyGuard(Arc<AtomicBool>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubmitError {
    Busy,
    Closed,
}

struct BrowserWorker {
    jobs: mpsc::Sender<Job>,
    busy: Arc<AtomicBool>,
}

impl BrowserWorker {
    fn start() -> Self {
        let (jobs, receiver) = mpsc::channel::<Job>();
        let busy = Arc::new(AtomicBool::new(false));
        let worker_busy = busy.clone();
        std::thread::Builder::new()
            .name("bitnet-browser-worker".into())
            .spawn(move || {
                while let Ok(job) = receiver.recv() {
                    let _guard = BusyGuard(worker_busy.clone());
                    let Job { scan, reply } = job;
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(scan));
                    if let Ok(report) = result {
                        let _ = reply.send(report);
                    }
                }
            })
            .expect("browser worker");
        Self { jobs, busy }
    }

    fn busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    fn submit(
        &self,
        scan: impl FnOnce() -> Report + Send + 'static,
    ) -> Result<tokio::sync::oneshot::Receiver<Report>, SubmitError> {
        if self
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(SubmitError::Busy);
        }
        let (reply, receiver) = tokio::sync::oneshot::channel();
        match self.jobs.send(Job {
            scan: Box::new(scan),
            reply,
        }) {
            Ok(()) => Ok(receiver),
            Err(_) => {
                self.busy.store(false, Ordering::Release);
                Err(SubmitError::Closed)
            }
        }
    }
}

fn browser_worker() -> &'static BrowserWorker {
    static WORKER: OnceLock<BrowserWorker> = OnceLock::new();
    WORKER.get_or_init(BrowserWorker::start)
}

// File and OS queries can outlive the window. A single worker keeps shutdown
// independent of Tokio's blocking pool; a busy worker leaves one scan pending
// and a late reply cannot replace a newer attempt.
async fn inspect(
    worker: &BrowserWorker,
    limit: Duration,
    scan: impl FnOnce() -> Report + Send + 'static,
) -> BrowserCheckOutcome {
    let receiver = match worker.submit(scan) {
        Ok(receiver) => receiver,
        Err(SubmitError::Busy) => return BrowserCheckOutcome::TimedOut,
        Err(SubmitError::Closed) => return BrowserCheckOutcome::Failed,
    };
    match tokio::time::timeout(limit, receiver).await {
        Ok(Ok(report)) => BrowserCheckOutcome::Complete(Arc::new(report)),
        Ok(Err(_)) => BrowserCheckOutcome::Failed,
        Err(_) => BrowserCheckOutcome::TimedOut,
    }
}

impl App {
    fn simulated_browsers(&self) -> bool {
        preview_only()
            || self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.capabilities.iter().any(|c| c == "simulation"))
    }

    pub(super) fn check_browsers(&mut self, force: bool) -> Task<Message> {
        use BrowserDetectionScan::*;
        if self.desktop_exit != DesktopExit::Visible || !self.window_ready {
            return Task::none();
        }
        if self.simulated_browsers() {
            if force || matches!(self.browser_detection_scan, Ready) || !preview_only() {
                self.browser_detection_scan = Preview;
            }
            return Task::none();
        }
        // Wait for initial capability negotiation, but allow an offline GUI.
        if (self.connecting && self.snapshot.is_none() && self.connection_error.is_none())
            || matches!(self.browser_detection_scan, Reading { .. })
        {
            return Task::none();
        }
        let worker = browser_worker();
        let slow = matches!(self.browser_detection_scan, Slow);
        if slow && worker.busy() {
            return Task::none();
        }
        let interval = self
            .snapshot
            .as_ref()
            .map_or(self.draft.settings.health_interval_secs, |s| {
                s.settings.health_interval_secs
            })
            .clamp(30, 86400);
        let due = if matches!(self.browser_detection_scan, Failed) {
            RETRY
        } else {
            Duration::from_secs(interval)
        };
        if !force
            && !slow
            && !matches!(self.browser_detection_scan, Preview)
            && self
                .browser_checked
                .is_some_and(|last| last.elapsed() < due)
        {
            return Task::none();
        }
        let previous = match &self.browser_detection_scan {
            Complete(report) => Some(report.clone()),

            _ => None,
        };
        let cached = match &self.browser_detection_scan {
            Ready => crate::gui_preferences::browser_counts(interval),

            _ => None,
        };
        self.browser_detection_scan = Reading { previous, cached };
        Task::perform(
            inspect(worker, DEADLINE, browser_detection::scan),
            Message::BrowserDetectionRead,
        )
    }

    pub(super) fn finish_browser_check(
        &mut self,
        outcome: BrowserCheckOutcome,
    ) -> Option<(usize, usize)> {
        let BrowserDetectionScan::Reading { .. } = &self.browser_detection_scan else {
            return None;
        };
        if self.desktop_exit != DesktopExit::Visible || !self.window_ready {
            self.browser_detection_scan = BrowserDetectionScan::Ready;
            return None;
        }
        if self.simulated_browsers() {
            self.browser_detection_scan = BrowserDetectionScan::Preview;
            return None;
        }
        match outcome {
            BrowserCheckOutcome::Complete(report) => {
                let counts = settings_read_counts(&report);
                self.browser_checked = Some(Instant::now());
                self.browser_detection_scan = BrowserDetectionScan::Complete(report);
                Some(counts)
            }
            BrowserCheckOutcome::TimedOut => {
                // A stalled worker must never leave a successful badge visible.
                self.browser_detection_scan = BrowserDetectionScan::Slow;
                None
            }
            BrowserCheckOutcome::Failed => {
                self.browser_checked = Some(Instant::now());
                self.browser_detection_scan = BrowserDetectionScan::Failed;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{tests::fixture, BrowserDetectionScan::*, Scope, Snapshot};
    use bitnet_platform::browser_detection::{Browser, BrowserReport, Observation};
    use std::time::Duration;

    #[test]
    fn browser_check_starts_when_visible_without_opening_the_dialog() {
        let mut app = fixture();
        app.window = Some(iced::window::Id::unique());
        assert_eq!(app.check_browsers(false).units(), 0);
        let _ = app.update(Message::WindowOpened(app.window.unwrap()));
        assert!(matches!(app.browser_detection_scan, Reading { .. }));
        assert!(!app.browser_detection_open && !app.busy);
        assert_eq!(app.check_browsers(true).units(), 0);
        let _ = app.update(Message::BrowserDetectionRead(
            BrowserCheckOutcome::Complete(Arc::default()),
        ));
        assert!(matches!(app.browser_detection_scan, Complete(_)));
        let _ = app.update(Message::Tick);
        assert!(matches!(app.browser_detection_scan, Complete(_)));
    }

    #[test]
    fn browser_checks_follow_saved_interval_and_retry_after_failure() {
        let mut app = fixture();
        app.window_ready = true;
        app.snapshot.as_mut().unwrap().settings.health_interval_secs = 120;
        app.draft.settings.health_interval_secs = 30;
        app.browser_detection_scan = Complete(Arc::default());
        app.browser_checked = Some(Instant::now() - Duration::from_secs(60));
        assert_eq!(app.check_browsers(false).units(), 0);
        app.browser_checked = Some(Instant::now() - Duration::from_secs(120));
        let _ = app.update(Message::Tick);
        assert!(matches!(
            app.browser_detection_scan,
            Reading {
                previous: Some(_),
                ..
            }
        ));
        app.finish_browser_check(BrowserCheckOutcome::Failed);
        assert!(matches!(app.browser_detection_scan, Failed));
        assert_eq!(app.check_browsers(false).units(), 0);
        app.browser_checked = Some(Instant::now() - RETRY);
        assert_eq!(app.check_browsers(false).units(), 1);
        app.finish_browser_check(BrowserCheckOutcome::Complete(Arc::default()));
        assert!(matches!(app.browser_detection_scan, Complete(_)));
        assert_eq!(app.check_browsers(false).units(), 0);
    }

    #[test]
    fn browser_checks_respect_simulation_offline_and_exit() {
        let mut app = fixture();
        app.window_ready = true;
        app.snapshot = None;
        app.connecting = true;
        assert_eq!(app.check_browsers(false).units(), 0);
        app.connecting = false;
        assert_eq!(app.check_browsers(false).units(), 1);
        let mut simulation = Snapshot::new(Scope::System);
        simulation.capabilities.push("simulation".into());
        app.snapshot = Some(simulation);
        app.finish_browser_check(BrowserCheckOutcome::Complete(Arc::default()));
        assert!(matches!(app.browser_detection_scan, Preview));
        assert_eq!(app.check_browsers(true).units(), 0);
        app.snapshot = Some(Snapshot::new(Scope::User));
        assert_eq!(app.check_browsers(false).units(), 1);
        app.finish_browser_check(BrowserCheckOutcome::Complete(Arc::default()));
        app.desktop_exit = DesktopExit::Exiting;
        assert_eq!(app.check_browsers(true).units(), 0);
    }

    #[test]
    fn timeout_discards_previous_counts_and_marks_the_check_as_slow() {
        let mut app = fixture();
        app.window_ready = true;
        app.browser_detection_scan = Complete(Arc::default());
        app.browser_checked = Some(Instant::now() - Duration::from_secs(3600));
        assert_eq!(app.check_browsers(true).units(), 1);
        assert!(matches!(
            app.browser_detection_scan,
            Reading {
                previous: Some(_),
                ..
            }
        ));
        assert_eq!(
            app.finish_browser_check(BrowserCheckOutcome::TimedOut),
            None
        );
        assert!(matches!(app.browser_detection_scan, Slow));
        assert_eq!(
            app.finish_browser_check(BrowserCheckOutcome::Complete(Arc::default())),
            None
        );
        assert!(matches!(app.browser_detection_scan, Slow));
    }

    #[test]
    fn only_an_accepted_real_completed_check_returns_counts_for_persistence() {
        let mut app = fixture();
        app.window_ready = true;
        app.browser_detection_scan = Reading {
            previous: None,
            cached: None,
        };
        assert_eq!(
            app.finish_browser_check(BrowserCheckOutcome::TimedOut),
            None
        );
        app.browser_detection_scan = Reading {
            previous: None,
            cached: None,
        };
        let report = Arc::new(Report {
            system: Vec::new(),
            browsers: vec![BrowserReport {
                browser: Browser::Firefox,
                status: ProbeStatus::Observed,
                observations: vec![Observation::new(Source::Preferences, ProbeStatus::Observed)],
            }],
        });
        assert_eq!(
            app.finish_browser_check(BrowserCheckOutcome::Complete(report)),
            Some((1, 1))
        );
        assert!(matches!(app.browser_detection_scan, Complete(_)));

        let mut simulation = Snapshot::new(Scope::System);
        simulation.capabilities.push("simulation".into());
        app.snapshot = Some(simulation);
        app.browser_detection_scan = Reading {
            previous: None,
            cached: None,
        };
        assert_eq!(
            app.finish_browser_check(BrowserCheckOutcome::Complete(Arc::default())),
            None
        );
        assert!(matches!(app.browser_detection_scan, Preview));

        app.snapshot = Some(Snapshot::new(Scope::User));
        app.desktop_exit = DesktopExit::Exiting;
        app.browser_detection_scan = Reading {
            previous: None,
            cached: None,
        };
        assert_eq!(
            app.finish_browser_check(BrowserCheckOutcome::Complete(Arc::default())),
            None
        );
        assert!(matches!(app.browser_detection_scan, Ready));
    }

    #[tokio::test]
    async fn browser_worker_returns_details_on_the_single_worker() {
        let worker = BrowserWorker::start();
        let outcome = inspect(&worker, DEADLINE, || Report {
            browsers: vec![BrowserReport {
                browser: Browser::Firefox,
                status: ProbeStatus::Observed,
                observations: vec![Observation::new(Source::Preferences, ProbeStatus::Observed)],
            }],
            system: Vec::new(),
        })
        .await;
        let BrowserCheckOutcome::Complete(report) = outcome else {
            panic!("expected completed report");
        };
        assert_eq!(settings_read_counts(&report), (1, 1));
        assert_eq!(report.browsers[0].browser, Browser::Firefox);
        assert!(!worker.busy());
    }

    #[tokio::test]
    async fn browser_timeout_discards_late_result_without_overlapping_workers() {
        let worker = BrowserWorker::start();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let outcome = inspect(&worker, Duration::from_millis(100), move || {
            let _ = started.send(());
            let _ = blocked.recv_timeout(Duration::from_secs(5));
            Report::default()
        });
        // The worker is submitted when the inspect future is first polled.
        let outcome = tokio::time::timeout(Duration::from_secs(2), outcome)
            .await
            .expect("timeout should finish");
        assert!(matches!(outcome, BrowserCheckOutcome::TimedOut));
        assert!(ready.await.is_ok());
        assert!(worker.busy());
        assert!(matches!(
            inspect(&worker, DEADLINE, Report::default).await,
            BrowserCheckOutcome::TimedOut
        ));
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while worker.busy() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!worker.busy());
        assert!(matches!(
            inspect(&worker, DEADLINE, Report::default).await,
            BrowserCheckOutcome::Complete(_)
        ));
    }

    #[tokio::test]
    async fn browser_worker_panic_clears_busy_state() {
        let worker = BrowserWorker::start();
        let outcome = inspect(&worker, DEADLINE, || panic!("fixture")).await;
        assert!(matches!(outcome, BrowserCheckOutcome::Failed));
        assert!(!worker.busy());
        assert!(matches!(
            inspect(&worker, DEADLINE, Report::default).await,
            BrowserCheckOutcome::Complete(_)
        ));
    }
}
