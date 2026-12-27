use super::{Action, Tray};
use crate::{
    acquire, activation_retryable, launch_sibling, no_endpoint, notifications, preview_only,
    request, Incoming, Intent, Launch, Role,
};
use bitnet_core::{Command, Scope, Snapshot};
use bitnet_runtime::{
    client::Client,
    update_policy::{self, UpdateOutcome, UpdatePolicy},
};
use std::{
    io, thread,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

const EVENT_INTERVAL: Duration = Duration::from_millis(120);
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
    Activate(Intent),
    #[cfg(windows)]
    Startup(crate::StartupRequest),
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
    updates: mpsc::Receiver<Update>,
    #[cfg(windows)]
    registration_at: Instant,
    #[cfg(target_os = "linux")]
    tray_was_available: bool,
}

impl Resident {
    fn new(tray: Option<Tray>, inbox: mpsc::Receiver<Incoming>) -> Self {
        let (commands, actions) = mpsc::channel(16);
        let (updates, replies) = mpsc::channel(4);
        thread::spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                runtime.block_on(Worker::new(updates).run(actions));
            }
        });
        Self {
            tray,
            inbox,
            commands,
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
            || self.commands.try_send(Work::Startup(startup)).is_ok()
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
                Intent::Show | Intent::Toggle | Intent::Quit | Intent::EnableAutomatic => {
                    self.commands.try_send(Work::Activate(intent)).is_ok()
                }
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
            let _ = self.commands.try_send(Work::Action(action));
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
    updates: mpsc::Sender<Update>,
    snapshot: Option<Snapshot>,
    notification_gate: notifications::Gate,
    update_policy: UpdatePolicy,
    update_check: Option<tokio::task::JoinHandle<Result<UpdateOutcome, bitnet_core::AppError>>>,
    announced_release: Option<String>,
}

impl Worker {
    fn new(updates: mpsc::Sender<Update>) -> Self {
        Self {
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
        } else if let Some(preferred) = crate::preferred_scope() {
            preferred
        } else {
            let current = self.snapshot.as_ref().map(|s| s.scope);
            let service = Client::observe_service(current).await;
            Client::observed_scope(current, &service)
        };
        Client::frontend(scope)
    }

    async fn run(mut self, mut commands: mpsc::Receiver<Work>) {
        if !preview_only() {
            let _ = Client::retire_legacy_personal_autostart().await;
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
                    if !self.act(work).await { break; }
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

    async fn act(&mut self, work: Work) -> bool {
        let intent = match work {
            #[cfg(windows)]
            Work::Startup(startup) => {
                let intent = if startup.enable_automatic {
                    Intent::EnableAutomatic
                } else {
                    Intent::Show
                };
                activate_gui(intent, startup.system).await;
                return true;
            }
            #[cfg(target_os = "linux")]
            Work::RecoverWindow => {
                let needs_window = tokio::task::spawn_blocking(|| {
                    let preview = preview_only();
                    !request(Role::Tray, Intent::Probe, preview).unwrap_or(false)
                        && !request(Role::Gui, Intent::Probe, preview).unwrap_or(false)
                })
                .await
                .unwrap_or(false);
                if needs_window {
                    activate_gui(Intent::Show, false).await;
                }
                return true;
            }
            Work::Activate(intent) => intent,
            Work::Action(Action::Open) => Intent::Show,
            #[cfg(windows)]
            Work::Action(Action::Toggle) => Intent::Toggle,
            Work::Action(Action::Exit) => Intent::Quit,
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
                                activate_gui(Intent::EnableAutomatic, false).await;
                                return true;
                            }
                        }
                    }
                    _ => return true,
                };
                if let Ok(reply) = client.command(command).await {
                    if let Ok(snapshot) = reply.snapshot() {
                        self.publish(snapshot);
                    }
                }
                return true;
            }
        };
        if intent == Intent::Quit {
            if tokio::task::spawn_blocking(quit_gui).await.unwrap_or(false) {
                let _ = self.updates.send(Update::Quit).await;
                return false;
            }
        } else {
            activate_gui(intent, false).await;
        }
        true
    }
}

fn notify(kind: notifications::Kind, english: bool) {
    tokio::spawn(async move {
        let _ = notifications::show(kind, english).await;
    });
}

fn quit_gui() -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut accepted = false;
    while Instant::now() < deadline {
        let intent = if accepted {
            Intent::Probe
        } else {
            Intent::Quit
        };
        match request(Role::Gui, intent, preview_only()) {
            Err(error) if no_endpoint(&error) => return true,
            Err(error) if activation_retryable(&error) => {}
            Ok(false) => {}
            // The GUI reopened because a save or another in-progress operation
            // failed. Keep the tray available so the user can resolve it.
            Ok(true) if accepted => return false,
            Ok(true) => accepted = true,
            Err(_) => return false,
        }
        thread::sleep(Duration::from_millis(45));
    }
    false
}

async fn activate_gui(intent: Intent, system: bool) {
    let _ = tokio::task::spawn_blocking(move || {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut intent = intent;
        loop {
            match request(Role::Gui, intent, preview_only()) {
                Ok(true) => return,
                Err(error) if no_endpoint(&error) => break,
                Ok(false) => {}
                Err(error) if activation_retryable(&error) => {}
                Err(error)
                    if error.kind() == io::ErrorKind::InvalidData && intent == Intent::Toggle => {}
                _ => return,
            }
            // When the old window is closing or its acknowledgement was lost,
            // the outstanding action is to open a window. Replaying Toggle
            // could close the window of a replacement that just started.
            if intent == Intent::Toggle {
                intent = Intent::Show;
            }
            if Instant::now() >= deadline {
                return;
            }
            thread::sleep(Duration::from_millis(40));
        }
        let mut arguments = vec!["--show", "--tray-child"];
        if system {
            arguments.push("--system");
        }
        if intent == Intent::EnableAutomatic {
            arguments.push("--enable-automatic");
        }
        for _ in 0..2 {
            let Ok(mut child) = launch_sibling("bitnet-gui", &arguments) else {
                return;
            };
            #[cfg(windows)]
            unsafe {
                use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
                AllowSetForegroundWindow(child.id());
            }
            // Wait for WindowOpened before processing another tray action.
            let deadline = Instant::now() + Duration::from_secs(4);
            loop {
                if request(Role::Gui, Intent::Probe, preview_only()).unwrap_or(false)
                    || Instant::now() >= deadline
                {
                    // Leave a live instance in ownership of the window.
                    thread::spawn(move || {
                        let _ = child.wait();
                    });
                    return;
                }
                match child.try_wait() {
                    // A concurrent launch can briefly win the single-instance
                    // slot and exit before it has a window. Retry once.
                    Ok(Some(status)) if status.success() => break,
                    Ok(Some(_)) | Err(_) => return,
                    Ok(None) => {}
                }
                thread::sleep(Duration::from_millis(30));
            }
        }
    })
    .await;
}
