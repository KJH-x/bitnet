#![cfg_attr(
    not(any(target_os = "windows", target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]

#[derive(Debug, Clone, Copy)]
pub enum Action {
    Open,
    #[cfg(windows)]
    Toggle,
    Check,
    Pause,
    Resume,
    Exit,
}

const MENU: [(Action, &str, &str, &str); 5] = [
    (Action::Open, "open", "打开 BitNet", "Open BitNet"),
    (Action::Check, "check", "立即检查", "Check now"),
    (
        Action::Pause,
        "pause",
        "暂停自动认证",
        "Pause automatic sign-in",
    ),
    (
        Action::Resume,
        "resume",
        "恢复自动认证",
        "Resume automatic sign-in",
    ),
    (Action::Exit, "exit", "退出界面", "Quit desktop app"),
];

fn localized(english: bool, chinese: &'static str, english_text: &'static str) -> &'static str {
    if english {
        english_text
    } else {
        chinese
    }
}

const ICON_SIZE: i32 = 32;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Stale,
    Authenticated,
    Paused,
    Attention,
    Disconnected,
    Checking,
}

impl Status {
    fn rgba(self) -> &'static [u8; (ICON_SIZE * ICON_SIZE * 4) as usize] {
        match self {
            Self::Stale => include_bytes!("../icons/engine-stale.rgba"),
            Self::Authenticated => include_bytes!("../icons/all-good.rgba"),
            Self::Paused => include_bytes!("../icons/off.rgba"),
            Self::Attention => include_bytes!("../icons/degraded.rgba"),
            Self::Disconnected => include_bytes!("../icons/not-connected.rgba"),
            Self::Checking => include_bytes!("../icons/trying.rgba"),
        }
    }
}

/// The same 32 × 32 RGBA status badge used by the native tray.
pub fn badge_icon(snapshot: &bitnet_core::Snapshot, english: bool) -> &'static [u8] {
    Appearance::from_snapshot(snapshot, english).status.rgba()
}

pub fn stale_badge_icon() -> &'static [u8] {
    Status::Stale.rgba()
}

pub fn checking_badge_icon() -> &'static [u8] {
    Status::Checking.rgba()
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Appearance {
    status: Status,
    paused: bool,
    english: bool,
}

impl Appearance {
    const CHECKING: Self = Self {
        status: Status::Checking,
        paused: false,
        english: false,
    };

    fn from_snapshot(snapshot: &bitnet_core::Snapshot, english: bool) -> Self {
        use bitnet_core::{AuthState, EngineState, Health};

        let paused = snapshot.settings.paused || snapshot.verification_hold;
        let status = if snapshot.session.auth == AuthState::Authenticated {
            if snapshot.health.internet == Health::Degraded {
                Status::Attention
            } else {
                Status::Authenticated
            }
        } else if matches!(
            snapshot.state,
            EngineState::AuthError | EngineState::CredentialsUnavailable
        ) {
            Status::Attention
        } else if paused {
            Status::Paused
        } else if matches!(
            snapshot.state,
            EngineState::Initializing | EngineState::Checking | EngineState::LoggingIn
        ) {
            Status::Checking
        } else {
            Status::Disconnected
        };
        Self {
            status,
            paused,
            english,
        }
    }

    fn pixels(self) -> Vec<u8> {
        self.status.rgba().to_vec()
    }
    fn tooltip(self) -> String {
        let label = match (self.status, self.english) {
            (Status::Stale, false) => "后台连接中断",
            (Status::Stale, true) => "Engine unavailable",
            (Status::Authenticated, false) => "已认证",
            (Status::Authenticated, true) => "Authenticated",
            (Status::Paused, false) => "自动认证已暂停",
            (Status::Paused, true) => "Automatic authentication paused",
            (Status::Attention, false) => "连接需要关注",
            (Status::Attention, true) => "Connection needs attention",
            (Status::Disconnected, false) => "尚未认证",
            (Status::Disconnected, true) => "Not authenticated",
            (Status::Checking, false) => "正在检查",
            (Status::Checking, true) => "Checking",
        };
        let suffix = if self.status == Status::Authenticated && self.paused {
            if self.english {
                " · automatic authentication paused"
            } else {
                " · 自动认证已暂停"
            }
        } else {
            ""
        };
        format!("BitNet · {label}{suffix}")
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub struct Tray {
    icon: tray_icon::TrayIcon,
    items: [tray_icon::menu::MenuItem; MENU.len()],
    appearance: Appearance,
    #[cfg(windows)]
    registered: bool,
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl Tray {
    pub fn new() -> Result<Self, String> {
        use tray_icon::{
            menu::{Menu, MenuItem},
            Icon, TrayIconBuilder,
        };

        let menu = Menu::new();
        let appearance = Appearance::CHECKING;
        let items = MENU.map(|(_, id, zh, en)| {
            MenuItem::with_id(id, localized(appearance.english, zh, en), true, None)
        });
        for item in &items {
            menu.append(item).map_err(|e| e.to_string())?;
        }
        let icon = Icon::from_rgba(appearance.pixels(), ICON_SIZE as u32, ICON_SIZE as u32)
            .map_err(|e| e.to_string())?;
        let builder = TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip(appearance.tooltip())
            .with_menu(Box::new(menu));
        #[cfg(windows)]
        let builder = builder.with_menu_on_left_click(false);
        let icon = builder.build().map_err(|e| e.to_string())?;
        #[cfg(windows)]
        crate::restart::observe_tray(icon.window_handle());
        #[cfg(windows)]
        let registered = icon.set_tooltip(Some(appearance.tooltip())).is_ok();
        Ok(Self {
            icon,
            items,
            appearance,
            #[cfg(windows)]
            registered,
        })
    }

    pub fn is_starting(&self) -> bool {
        false
    }

    pub fn is_available(&self) -> bool {
        #[cfg(windows)]
        return self.registered;
        #[cfg(target_os = "macos")]
        return true;
    }

    #[cfg(windows)]
    fn recheck_registration(&mut self) {
        let registered = self
            .icon
            .set_tooltip(Some(self.appearance.tooltip()))
            .is_ok();
        if registered && !self.registered {
            if let Ok(icon) = tray_icon::Icon::from_rgba(
                self.appearance.pixels(),
                ICON_SIZE as u32,
                ICON_SIZE as u32,
            ) {
                let _ = self.icon.set_icon(Some(icon));
            }
        }
        self.registered = registered;
    }

    pub fn update(&mut self, snapshot: &bitnet_core::Snapshot, english: bool) {
        self.apply_appearance(Appearance::from_snapshot(snapshot, english));
    }
    pub fn stale(&mut self) {
        self.apply_appearance(Appearance {
            status: Status::Stale,
            ..self.appearance
        });
    }

    pub fn set_language(&mut self, english: bool) {
        self.apply_appearance(Appearance {
            english,
            ..self.appearance
        });
    }

    fn apply_appearance(&mut self, appearance: Appearance) {
        if appearance == self.appearance {
            return;
        }
        if appearance.english != self.appearance.english {
            for (item, (_, _, zh, en)) in self.items.iter().zip(MENU) {
                item.set_text(localized(appearance.english, zh, en));
            }
        }
        if appearance.status != self.appearance.status {
            if let Ok(icon) =
                tray_icon::Icon::from_rgba(appearance.pixels(), ICON_SIZE as u32, ICON_SIZE as u32)
            {
                let _ = self.icon.set_icon(Some(icon));
            }
        }
        self.appearance = appearance;
        let _ = self.icon.set_tooltip(Some(appearance.tooltip()));
    }

    pub fn poll(&self) -> Option<Action> {
        while let Ok(event) = tray_icon::menu::MenuEvent::receiver().try_recv() {
            if let Some(action) = MENU
                .iter()
                .find(|(_, id, _, _)| *id == event.id.as_ref())
                .map(|(action, _, _, _)| *action)
            {
                return Some(action);
            }
        }
        while let Ok(event) = tray_icon::TrayIconEvent::receiver().try_recv() {
            if event.id() != self.icon.id() {
                continue;
            }
            if let Some(action) = icon_action(event) {
                return Some(action);
            }
        }
        None
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn icon_action(event: tray_icon::TrayIconEvent) -> Option<Action> {
    use tray_icon::{MouseButton, TrayIconEvent};
    match event {
        #[cfg(windows)]
        TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        } => Some(Action::Toggle),
        #[cfg(target_os = "macos")]
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: tray_icon::MouseButtonState::Up,
            ..
        } => Some(Action::Open),
        _ => None,
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::{icon_action, Action};
    use tray_icon::{MouseButton, MouseButtonState, Rect, TrayIconEvent, TrayIconId};

    #[test]
    fn only_left_double_click_changes_visibility() {
        let id = TrayIconId::new("test");
        let rect = Rect::default();
        let up = TrayIconEvent::Click {
            id: id.clone(),
            position: rect.position,
            rect,
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
        };
        let double = |button| TrayIconEvent::DoubleClick {
            id: id.clone(),
            position: rect.position,
            rect,
            button,
        };
        assert!(icon_action(up.clone()).is_none());
        assert!(matches!(
            icon_action(double(MouseButton::Left)),
            Some(Action::Toggle)
        ));
        assert!(icon_action(up).is_none());
        assert!(icon_action(double(MouseButton::Right)).is_none());
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{localized, Action, Appearance, ICON_SIZE, MENU};
    use ksni::TrayMethods;
    use std::{
        sync::mpsc::{self, Receiver, SyncSender},
        time::Duration,
    };
    use tokio::sync::watch;
    use tokio::time::{self, timeout};

    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    const HOST_CHECK_INTERVAL: Duration = Duration::from_secs(1);

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Availability {
        Starting,
        Available,
        Unavailable,
    }

    pub struct Tray {
        actions: Receiver<Action>,
        appearance: watch::Sender<Appearance>,
        availability: watch::Receiver<Availability>,
    }

    struct StatusItem {
        actions: SyncSender<Action>,
        appearance: Appearance,
        watcher_online: watch::Sender<bool>,
    }

    impl ksni::Tray for StatusItem {
        fn id(&self) -> String {
            "bitnet".into()
        }

        fn title(&self) -> String {
            "BitNet".into()
        }

        fn activate(&mut self, _: i32, _: i32) {
            let _ = self.actions.try_send(Action::Open);
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let mut bytes = self.appearance.pixels();
            // StatusNotifierItem expects ARGB32 in network byte order.
            for pixel in bytes.as_chunks_mut::<4>().0 {
                pixel.rotate_right(1);
            }
            vec![ksni::Icon {
                width: ICON_SIZE,
                height: ICON_SIZE,
                data: bytes,
            }]
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: "BitNet".into(),
                description: self.appearance.tooltip(),
                ..Default::default()
            }
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            MENU.iter()
                .map(|&(action, _, zh, en)| {
                    ksni::menu::StandardItem {
                        label: localized(self.appearance.english, zh, en).into(),
                        activate: Box::new(move |item: &mut Self| {
                            let _ = item.actions.try_send(action);
                        }),
                        ..Default::default()
                    }
                    .into()
                })
                .collect()
        }

        fn watcher_online(&self) {
            self.watcher_online.send_replace(true);
        }

        fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
            self.watcher_online.send_replace(false);
            true
        }
    }

    impl Tray {
        pub fn new() -> Result<Self, String> {
            let (action_tx, actions) = mpsc::sync_channel(16);
            let (appearance, mut changes) = watch::channel(Appearance::CHECKING);
            let (availability_tx, availability) = watch::channel(Availability::Starting);
            std::thread::Builder::new()
                .name("bitnet-desktop-tray".into())
                .spawn(move || {
                    if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        runtime.block_on(async {
                            loop {
                                run(&action_tx, &mut changes, &availability_tx).await;
                                availability_tx.send_replace(Availability::Unavailable);
                                if changes.has_changed().is_err() {
                                    break;
                                }
                                time::sleep(HOST_CHECK_INTERVAL).await;
                            }
                        });
                    }
                    availability_tx.send_replace(Availability::Unavailable);
                })
                .map_err(|error| error.to_string())?;
            Ok(Self {
                actions,
                appearance,
                availability,
            })
        }

        pub fn is_starting(&self) -> bool {
            self.availability.has_changed().is_ok()
                && *self.availability.borrow() == Availability::Starting
        }

        pub fn is_available(&self) -> bool {
            self.availability.has_changed().is_ok()
                && *self.availability.borrow() == Availability::Available
        }

        pub fn update(&mut self, snapshot: &bitnet_core::Snapshot, english: bool) {
            let appearance = Appearance::from_snapshot(snapshot, english);
            self.send(appearance);
        }
        pub fn stale(&mut self) {
            let mut a = *self.appearance.borrow();
            a.status = super::Status::Stale;
            self.send(a);
        }
        fn send(&self, appearance: Appearance) {
            self.appearance.send_if_modified(|current| {
                if *current == appearance {
                    return false;
                }
                *current = appearance;
                true
            });
        }

        pub fn set_language(&mut self, english: bool) {
            self.appearance.send_if_modified(|current| {
                let changed = current.english != english;
                current.english = english;
                changed
            });
        }

        pub fn poll(&self) -> Option<Action> {
            self.actions.try_recv().ok()
        }
    }

    async fn run(
        actions: &SyncSender<Action>,
        changes: &mut watch::Receiver<Appearance>,
        availability: &watch::Sender<Availability>,
    ) {
        let Ok(Ok(proxy)) = timeout(Duration::from_secs(2), watcher_proxy()).await else {
            return;
        };
        let (watcher_online, mut online) = watch::channel(true);
        let item = StatusItem {
            actions: actions.clone(),
            appearance: *changes.borrow_and_update(),
            watcher_online,
        };
        let Ok(Ok(handle)) = timeout(
            Duration::from_secs(3),
            item.assume_sni_available(true).spawn(),
        )
        .await
        else {
            return;
        };
        let mut host_checks = time::interval(HOST_CHECK_INTERVAL);
        host_checks.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                changed = online.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let watcher_returned = *online.borrow_and_update();
                    if watcher_returned {
                        // ksni reports watcher_online before attempting to register
                        // again. Its service acknowledges updates after that attempt.
                        if !matches!(timeout(HOST_CHECK_INTERVAL, handle.update(|_| ())).await,
                            Ok(Some(()))) {
                            break;
                        }
                    } else {
                        availability.send_replace(Availability::Unavailable);
                    }
                    host_checks.reset_immediately();
                }
                changed = changes.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let appearance = *changes.borrow_and_update();
                    if !matches!(timeout(Duration::from_secs(2), handle.update(|item| {
                        item.appearance = appearance;
                    })).await, Ok(Some(()))) {
                        break;
                    }
                }
                _ = host_checks.tick() => {
                    if handle.is_closed() {
                        break;
                    }
                    // ksni keeps the item registered through watcher restarts, but
                    // registration alone does not guarantee a visible host.
                    let host = timeout(HOST_CHECK_INTERVAL, proxy.get_property::<bool>(
                        "IsStatusNotifierHostRegistered",
                    )).await;
                    if matches!(host, Ok(Err(zbus::Error::InputOutput(_)))) {
                        break;
                    }
                    let ready = matches!(host, Ok(Ok(true))) && *online.borrow();
                    availability.send_replace(if ready {
                        Availability::Available
                    } else {
                        Availability::Unavailable
                    });
                }
            }
        }

        availability.send_replace(Availability::Unavailable);
        let _ = timeout(Duration::from_secs(1), handle.shutdown()).await;
    }

    async fn watcher_proxy() -> zbus::Result<zbus::Proxy<'static>> {
        let connection = zbus::Connection::session().await?;
        zbus::proxy::Builder::new(&connection)
            .destination(WATCHER)?
            .path("/StatusNotifierWatcher")?
            .interface(WATCHER)?
            // Some hosts do not emit PropertiesChanged when their presence changes.
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await
    }
}

#[cfg(target_os = "linux")]
pub use linux::Tray;

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub struct Tray;

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
impl Tray {
    pub fn new() -> Result<Self, String> {
        Err("System tray integration is unavailable".into())
    }

    pub fn is_starting(&self) -> bool {
        false
    }

    pub fn is_available(&self) -> bool {
        false
    }

    pub fn stale(&mut self) {}
    pub fn update(&mut self, _: &bitnet_core::Snapshot, _: bool) {}

    pub fn set_language(&mut self, _: bool) {}

    pub fn poll(&self) -> Option<Action> {
        None
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod resident;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub use resident::run as run_resident;
