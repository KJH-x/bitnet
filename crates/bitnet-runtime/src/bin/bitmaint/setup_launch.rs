//! Start the tray in the initiating desktop, then verify the visible GUI.
use super::{
    comparison_path, exchange, identify, process_handle, process_is_elevated, process_sid, session,
    ApprovedRoot, DesktopRequest, Role,
};
use std::{
    io,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use windows::{
    core::{Interface, BSTR},
    Win32::{
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch, IServiceProvider,
                CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED,
            },
            Variant::VARIANT,
        },
        UI::Shell::{
            IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows,
            SID_STopLevelBrowser, ShellWindows, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH,
        },
    },
};
use windows_sys::Win32::{
    System::{
        Pipes::GetNamedPipeServerProcessId,
        Threading::{GetCurrentProcess, CREATE_NO_WINDOW},
    },
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

fn spawn(root: &ApprovedRoot, role: Role, args: &[&str]) -> io::Result<()> {
    // Do not keep Setup's temporary directory or nsExec's output pipe open.
    Command::new(root.image(role)?)
        .current_dir(&root.path)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DesktopAction {
    Window,
    SystemWindow,
    TrayOnly,
    LegacyWindow,
    PersonalEngine,
}

impl DesktopAction {
    fn invocation(self) -> (Role, &'static [&'static str]) {
        match self {
            Self::Window => (Role::Tray, &["--show"]),
            Self::SystemWindow => (Role::Tray, &["--show", "--system"]),
            Self::TrayOnly => (Role::Tray, &[]),
            Self::LegacyWindow => (Role::Gui, &["--show"]),
            Self::PersonalEngine => (Role::Engine, &["--user"]),
        }
    }
}

pub(super) async fn start(root: &ApprovedRoot, action: DesktopAction) -> io::Result<()> {
    let sid = root
        .user_sid
        .as_ref()
        .ok_or(io::ErrorKind::PermissionDenied)?;
    let session_id = session(std::process::id())?;
    let (role, args) = action.invocation();
    if matches!(action, DesktopAction::Window | DesktopAction::SystemWindow) {
        root.image(Role::Gui)?;
    }
    if process_is_elevated(unsafe { GetCurrentProcess() })? {
        // Running the entire wizard as administrator leaves no unelevated
        // parent. Delegate only to the original user's desktop shell.
        let image = root.image(role)?;
        let dir = root.path.clone();
        let owner = sid.clone();
        // A stalled desktop must not hold up runtime shutdown after timeout.
        let (send, receive) = tokio::sync::oneshot::channel();
        std::thread::Builder::new().spawn(move || {
            let _ = send.send(open_from_shell(&image, args, &dir, &owner, session_id));
        })?;
        tokio::time::timeout(Duration::from_secs(5), receive)
            .await
            .map_err(|_| io::ErrorKind::TimedOut)?
            .map_err(io::Error::other)??;
    } else {
        spawn(root, role, args)?;
    }
    // Legacy clients predate the visible-window acknowledgement.
    if !matches!(action, DesktopAction::Window | DesktopAction::SystemWindow) {
        return Ok(());
    }
    let pipe = format!(r"\\.\pipe\BitNetGui-v1-{session_id}-{sid}");
    wait_visible(root, &pipe, session_id, Duration::from_secs(12)).await
}

// A short-lived second tray may successfully forward --show to the existing
// owner. The GUI accepts PING only after opening a visible window.
async fn wait_visible(
    root: &ApprovedRoot,
    pipe: &str,
    session_id: u32,
    limit: Duration,
) -> io::Result<()> {
    tokio::time::timeout(limit, async {
        loop {
            if let Ok(client) = ClientOptions::new().open(pipe) {
                if visible_gui(root, client, session_id).await? {
                    return Ok(());
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await?
}

async fn visible_gui(
    root: &ApprovedRoot,
    client: NamedPipeClient,
    session_id: u32,
) -> io::Result<bool> {
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(client.as_raw_handle(), &mut pid) } == 0 {
        return Ok(false);
    }
    let Some(process) = process_handle(pid, false)? else {
        return Ok(false);
    };
    let identity = identify(&process, pid, Role::Gui, std::slice::from_ref(root))?
        .filter(|id| id.session == session_id)
        .ok_or(io::ErrorKind::PermissionDenied)?;
    Ok(exchange(client, &identity, DesktopRequest::Ping)
        .await
        .unwrap_or(false))
}

fn open_from_shell(
    image: &Path,
    args: &[&str],
    dir: &Path,
    sid: &str,
    session_id: u32,
) -> io::Result<()> {
    with_desktop_shell(sid, session_id, |app| unsafe {
        app.ShellExecute(
            &BSTR::from_wide(&comparison_path(image)),
            &VARIANT::from(args.join(" ").as_str()),
            &VARIANT::from(BSTR::from_wide(&comparison_path(dir))),
            &VARIANT::from("open"),
            &VARIANT::from(1i32),
        )
        .map_err(io::Error::other)
    })
}

fn with_desktop_shell(
    sid: &str,
    session_id: u32,
    action: impl FnOnce(&IShellDispatch2) -> io::Result<()>,
) -> io::Result<()> {
    // All COM objects stay on this thread and drop before CoUninitialize.
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(io::Error::other)?;
        let _apartment = Apartment;
        let windows: IShellWindows =
            CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).map_err(io::Error::other)?;
        let mut hwnd = 0;
        let empty = VARIANT::default();
        let desktop = windows
            .FindWindowSW(&empty, &empty, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)
            .map_err(io::Error::other)?;
        let mut pid = 0;
        if GetWindowThreadProcessId(hwnd as isize as _, &mut pid) == 0
            || session(pid)? != session_id
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let shell = process_handle(pid, false)?.ok_or(io::ErrorKind::NotFound)?;
        if process_sid(shell.as_raw_handle())? != sid || process_is_elevated(shell.as_raw_handle())?
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let provider: IServiceProvider = desktop.cast().map_err(io::Error::other)?;
        let browser: IShellBrowser = provider
            .QueryService(&SID_STopLevelBrowser)
            .map_err(io::Error::other)?;
        let view = browser.QueryActiveShellView().map_err(io::Error::other)?;
        let background: IDispatch = view
            .GetItemObject(SVGIO_BACKGROUND)
            .map_err(io::Error::other)?;
        let folder: IShellFolderViewDual = background.cast().map_err(io::Error::other)?;
        let app: IShellDispatch2 = folder
            .Application()
            .and_then(|app| app.cast())
            .map_err(io::Error::other)?;
        action(&app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_actions_keep_tray_parent_and_do_not_show_hidden_clients() {
        use DesktopAction::*;
        assert_eq!(Window.invocation(), (Role::Tray, &["--show"][..]));
        assert_eq!(
            SystemWindow.invocation(),
            (Role::Tray, &["--show", "--system"][..])
        );
        assert_eq!(TrayOnly.invocation(), (Role::Tray, &[][..]));
        assert_eq!(PersonalEngine.invocation(), (Role::Engine, &["--user"][..]));
        assert_eq!(LegacyWindow.invocation(), (Role::Gui, &["--show"][..]));
    }

    #[tokio::test]
    async fn absent_gui_times_out_without_opening_another_client() {
        let exe = std::env::current_exe().unwrap();
        let root = ApprovedRoot::current_user_client(exe.parent().unwrap()).unwrap();
        let pipe = format!(
            r"\\.\pipe\BitNet-missing-window-test-{}",
            std::process::id()
        );
        let error = wait_visible(
            &root,
            &pipe,
            session(std::process::id()).unwrap(),
            Duration::from_millis(50),
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[tokio::test]
    async fn a_matching_pipe_name_from_another_executable_is_rejected() {
        use tokio::net::windows::named_pipe::ServerOptions;
        let exe = std::env::current_exe().unwrap();
        let root = ApprovedRoot::current_user_client(exe.parent().unwrap()).unwrap();
        let pipe = format!(r"\\.\pipe\BitNet-unrelated-test-{}", std::process::id());
        let _other = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&pipe)
            .unwrap();
        let error = wait_visible(
            &root,
            &pipe,
            session(std::process::id()).unwrap(),
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop with unelevated Explorer"]
    fn desktop_shell_checks_caller_and_session_before_dispatch() {
        let owner = process_sid(unsafe { GetCurrentProcess() }).unwrap();
        let current = session(std::process::id()).unwrap();
        with_desktop_shell(&owner, current, |_| Ok(())).unwrap();
        for (sid, session_id) in [("S-1-0-0", current), (owner.as_str(), u32::MAX)] {
            let err = with_desktop_shell(sid, session_id, |_| panic!("wrong desktop")).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        }
    }
}
