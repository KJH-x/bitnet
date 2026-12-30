mod coordinator;
use super::{Action, Tray};
use crate::{acquire, notifications, preview_only, Incoming, Intent, Launch, Role};
use bitnet_core::{Command, Scope, Snapshot};
use bitnet_runtime::{
    client::Client,
    update_policy::{self, UpdateOutcome, UpdatePolicy},
};
use coordinator::Controller;
#[cfg(any(windows, target_os = "macos"))]
use std::time::Instant;
use std::{thread, time::Duration};
use tokio::sync::mpsc;

const EVENT_INTERVAL: Duration = Duration::from_millis(70);
const STATUS_INTERVAL: Duration = Duration::from_secs(2);

pub fn run() {
    if preview_only()
        && !std::env::var_os("BITNET_DATA_DIR")
            .is_some_and(|path| std::path::Path::new(&path).is_absolute())
    {
        return;
    }
    #[cfg(windows)]
    let startup = startup_from_args(std::env::args_os().skip(1));
    #[cfg(windows)]
    let intent = startup.map_or(Intent::Probe, Intent::Startup);
    #[cfg(not(windows))]
    let intent = Intent::Probe;
    let Ok(Launch::Primary(_owner, inbox)) = acquire(Role::Tray, intent, preview_only()) else {
        return;
    };

    #[cfg(any(windows, target_os = "macos"))]
    run_native(
        inbox,
        #[cfg(windows)]
        startup,
    );
    #[cfg(target_os = "linux")]
    if let Ok(tray) = Tray::new() {
        let mut resident = Resident::new(Some(tray), inbox);
        loop {
            if !resident.tick() {
                break;
            }
            thread::sleep(EVENT_INTERVAL);
        }
    }
}

#[cfg(windows)]
fn startup_from_args(
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> Option<crate::StartupRequest> {
    let (mut show, mut hide, mut autostart) = (false, false, false);
    let (mut system, mut enable_automatic) = (false, false);
    for arg in args {
        match arg.to_str() {
            Some("--show") => show = true,
            Some("--hidden" | "--silent") => hide = true,
            Some("--autostart") => autostart = true,
            Some("--system") => system = true,
            Some("--enable-automatic") => enable_automatic = true,
            _ => {}
        }
    }
    (show || hide || autostart || enable_automatic).then(|| crate::StartupRequest {
        system,
        hidden: !show && (hide || (autostart && Client::desktop_start_hidden())),
        enable_automatic,
    })
}

enum Work {
    Action(Action),
    WindowError,
    #[cfg(target_os = "linux")]
    RecoverWindow,
}

enum Update {
    Stale,
    Snapshot(Box<Snapshot>),
    Quit,
}

struct Resident {
    tray: Option<Tray>,
    inbox: mpsc::Receiver<Incoming>,
    commands: mpsc::Sender<Work>,
    controller: Controller,
    updates: mpsc::Receiver<Update>,
    #[cfg(windows)]
    registration_at: Instant,
    #[cfg(target_os = "linux")]
    tray_was_available: bool,
}

impl Drop for Resident {
    fn drop(&mut self) {
        self.controller.stop();
    }
}

impl Resident {
    fn new(tray: Option<Tray>, inbox: mpsc::Receiver<Incoming>) -> Self {
        let (commands, actions) = mpsc::channel(16);
        let (updates, replies) = mpsc::channel(4);
        let controller = Controller::start(updates.clone(), commands.clone());
        let windows = controller.clone();
        thread::spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                runtime.block_on(Worker::new(updates, windows).run(actions));
            }
        });
        Self {
            tray,
            inbox,
            commands,
            controller,
            updates: replies,
            #[cfg(windows)]
            registration_at: Instant::now(),
            #[cfg(target_os = "linux")]
            tray_was_available: false,
        }
    }

    #[cfg(windows)]
    fn request_startup(&self, startup: crate::StartupRequest) -> bool {
        (startup.hidden && self.tray.as_ref().is_some_and(Tray::is_available))
            || self.controller.submit(
                if startup.enable_automatic {
                    Intent::EnableAutomatic
                } else {
                    Intent::Show
                },
                startup.system,
            )
    }

    fn tick(&mut self) -> bool {
        #[cfg(windows)]
        if crate::restart::tray_stopping() {
            return false;
        }
        #[cfg(windows)]
        if self.registration_at.elapsed() >= STATUS_INTERVAL {
            if let Some(tray) = &mut self.tray {
                tray.recheck_registration();
            } else {
                self.tray = Tray::new().ok();
            }
            self.registration_at = Instant::now();
        }
        while let Ok(incoming) = self.inbox.try_recv() {
            let intent = incoming.intent;
            let accepted = match intent {
                Intent::Probe => self.tray.as_ref().is_some_and(Tray::is_available),
                Intent::Show
                | Intent::Toggle
                | Intent::Hide
                | Intent::Quit
                | Intent::EnableAutomatic => self.controller.submit(intent, false),
                #[cfg(windows)]
                Intent::Startup(startup) => self.request_startup(startup),
            };
            incoming.reply(accepted);
        }
        while let Ok(update) = self.updates.try_recv() {
            match update {
                Update::Quit => return false,
                Update::Stale => {
                    if let Some(tray) = &mut self.tray {
                        tray.stale();
                    }
                }
                Update::Snapshot(snapshot) => {
                    let english = snapshot.settings.language == "en";
                    if let Some(tray) = &mut self.tray {
                        tray.update(&snapshot, english);
                    }
                }
            }
        }
        while let Some(action) = self.tray.as_ref().and_then(Tray::poll) {
            let intent = match action {
                Action::Open => Intent::Show,
                #[cfg(windows)]
                Action::Toggle => Intent::Toggle,
                Action::Exit => Intent::Quit,
                _ => {
                    let _ = self.commands.try_send(Work::Action(action));
                    continue;
                }
            };
            self.controller.submit(intent, false);
        }
        #[cfg(target_os = "linux")]
        if self.tray.as_ref().is_some_and(Tray::is_available) {
            self.tray_was_available = true;
        } else if self.tray_was_available && self.commands.try_send(Work::RecoverWindow).is_ok() {
            self.tray_was_available = false;
        }
        !self.commands.is_closed()
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn run_native(
    inbox: mpsc::Receiver<Incoming>,
    #[cfg(windows)] startup: Option<crate::StartupRequest>,
) {
    use winit::{
        application::ApplicationHandler,
        event::{StartCause, WindowEvent},
        event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
        window::WindowId,
    };

    struct Native {
        inbox: Option<mpsc::Receiver<Incoming>>,
        resident: Option<Resident>,
        #[cfg(windows)]
        startup: Option<crate::StartupRequest>,
    }

    impl ApplicationHandler for Native {
        fn new_events(&mut self, events: &ActiveEventLoop, reason: StartCause) {
            if reason == StartCause::Init {
                let Some(inbox) = self.inbox.take() else {
                    return;
                };
                let tray = Tray::new().ok();
                if cfg!(target_os = "macos") && tray.is_none() {
                    events.exit();
                    return;
                }
                let resident = Resident::new(tray, inbox);
                #[cfg(windows)]
                if let Some(startup) = self.startup.take() {
                    resident.request_startup(startup);
                }
                self.resident = Some(resident);
            }
        }

        fn resumed(&mut self, _events: &ActiveEventLoop) {}

        fn window_event(&mut self, _events: &ActiveEventLoop, _id: WindowId, _event: WindowEvent) {}

        fn about_to_wait(&mut self, events: &ActiveEventLoop) {
            if self
                .resident
                .as_mut()
                .is_some_and(|resident| !resident.tick())
            {
                events.exit();
            } else {
                events.set_control_flow(ControlFlow::WaitUntil(Instant::now() + EVENT_INTERVAL));
            }
        }
    }

    #[cfg(windows)]
    let event_loop = {
        crate::restart::register("");
        EventLoop::new()
    };
    #[cfg(target_os = "macos")]
    let event_loop = {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        EventLoop::builder()
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_default_menu(false)
            .build()
    };
    if let Ok(event_loop) = event_loop {
        let _ = event_loop.run_app(&mut Native {
            inbox: Some(inbox),
            resident: None,
            #[cfg(windows)]
            startup,
        });
    }
}

struct Worker {
    controller: Controller,
    updates: mpsc::Sender<Update>,
    snapshot: Option<Snapshot>,
    notification_gate: notifications::Gate,
    update_policy: UpdatePolicy,
    update_check: Option<tokio::task::JoinHandle<Result<UpdateOutcome, bitnet_core::AppError>>>,
    announced_release: Option<String>,
}

impl Worker {
    fn new(updates: mpsc::Sender<Update>, controller: Controller) -> Self {
        Self {
            controller,
            updates,
            snapshot: None,
            notification_gate: notifications::Gate::default(),
            update_policy: UpdatePolicy::new(),
            update_check: None,
            announced_release: None,
        }
    }

    async fn client(&self) -> Client {
        let scope = if preview_only() {
            Scope::User
        } else {
            // A stored preference can outlive the service. Use it only as the
            // last known scope when confirming transitions.
            let current = self
                .snapshot
                .as_ref()
                .map(|s| s.scope)
                .or_else(crate::preferred_scope);
            let service = Client::observe_service(current).await;
            Client::observed_scope(current, &service)
        };
        Client::frontend(scope)
    }

    async fn run(mut self, mut commands: mpsc::Receiver<Work>) {
        if !preview_only() {
            let _ = Client::refresh_personal_autostart().await;
        }
        let mut interval = tokio::time::interval(STATUS_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = interval.tick() => {
                    self.refresh().await;
                    self.check_updates().await;
                }
                work = commands.recv() => {
                    let Some(work) = work else { break };
                    self.act(work).await;
                }
            }
        }
    }

    async fn refresh(&mut self) {
        let client = self.client().await;
        let connecting = self
            .snapshot
            .as_ref()
            .is_none_or(|snapshot| snapshot.scope != client.scope);
        let result = if connecting {
            client.connect_frontend(false).await
        } else {
            client.poll_status().await
        };
        if let Ok(snapshot) = result {
            self.publish(snapshot);
        } else if self.snapshot.take().is_some() {
            let _ = self.updates.try_send(Update::Stale);
            self.snapshot = None;
        }
    }

    fn publish(&mut self, snapshot: Snapshot) {
        if !preview_only() {
            if let Some(kind) = self
                .notification_gate
                .observe(&snapshot, bitnet_core::now_secs())
            {
                notify(kind, snapshot.settings.language == "en");
            }
        }
        let _ = self
            .updates
            .try_send(Update::Snapshot(Box::new(snapshot.clone())));
        self.snapshot = Some(snapshot);
    }

    async fn check_updates(&mut self) {
        if preview_only() {
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        if self
            .update_check
            .as_ref()
            .is_some_and(|task| task.is_finished())
        {
            if let Some(task) = self.update_check.take() {
                let result = task.await;
                self.update_policy.complete(
                    result.as_ref().is_ok_and(Result::is_ok),
                    bitnet_core::now_secs(),
                );
                if matches!(&result, Ok(Ok(UpdateOutcome::InstallerStarted { .. }))) {
                    self.controller.installing();
                }
                if let Ok(Ok(UpdateOutcome::Available { version })) = result {
                    if self.announced_release.as_ref() != Some(&version) {
                        self.announced_release = Some(version);
                        notify(
                            notifications::Kind::Update,
                            snapshot.settings.language == "en",
                        );
                    }
                }
            }
        }
        if self
            .update_policy
            .due(&snapshot.settings, bitnet_core::now_secs())
        {
            let scope = snapshot.scope;
            let auto = snapshot.settings.auto_update;
            self.update_check = Some(tokio::spawn(update_policy::check_desktop(scope, auto)));
        }
    }

    async fn act(&mut self, work: Work) {
        match work {
            Work::WindowError => {
                let english = self
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.settings.language == "en");
                notify(notifications::Kind::WindowError, english);
            }
            #[cfg(target_os = "linux")]
            Work::RecoverWindow => {
                let needs_window = tokio::task::spawn_blocking(|| {
                    let preview = preview_only();
                    !crate::probe_tray(preview).unwrap_or(false)
                        && !crate::request(Role::Gui, Intent::Probe, preview).unwrap_or(false)
                })
                .await
                .unwrap_or(false);
                if needs_window {
                    self.controller.submit(Intent::Show, false);
                }
            }
            Work::Action(action) => {
                let client = self.client().await;
                let command = match action {
                    Action::Check => Command::Check,
                    Action::Pause => Command::Pause,
                    Action::Resume => {
                        // Enabling automatic sign-in can require an explicit
                        // network trust decision in the desktop window.
                        match client.status().await {
                            Ok(snapshot) if snapshot.settings.automatic => Command::Resume,
                            _ => {
                                self.controller.submit(Intent::EnableAutomatic, false);
                                return;
                            }
                        }
                    }
                    _ => return,
                };
                if let Ok(reply) = client.command(command).await {
                    if let Ok(snapshot) = reply.snapshot() {
                        self.publish(snapshot);
                    }
                }
            }
        }
    }
}

fn notify(kind: notifications::Kind, english: bool) {
    tokio::spawn(async move {
        let _ = notifications::show(kind, english).await;
    });
}
