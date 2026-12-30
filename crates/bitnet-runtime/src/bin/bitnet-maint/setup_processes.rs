//! Windows Setup process inventory and exact-process shutdown.
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs::File,
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{ClientOptions, NamedPipeClient},
};
use windows_sys::Win32::{
    Foundation::{
        LocalFree, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, FILETIME, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Globalization::{CompareStringOrdinal, CSTR_EQUAL},
    Security::{
        Authorization::ConvertSidToStringSidW, GetTokenInformation, TokenElevation, TokenUser,
        TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
    },
    Storage::FileSystem::{
        FileIdInfo, GetFileInformationByHandleEx, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ID_INFO,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        Pipes::{GetNamedPipeServerProcessId, GetNamedPipeServerSessionId},
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken,
            QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
        },
    },
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Role {
    Gui,
    Tray,
    Tui,
    Web,
    Engine,
    Cli,
    Maintenance,
}

impl Role {
    const IMAGES: [(Self, &'static str); 7] = [
        (Self::Gui, "bitnet-gui.exe"),
        (Self::Tray, "bitnet-tray.exe"),
        (Self::Tui, "bitnet-tui.exe"),
        (Self::Web, "bitnet-web.exe"),
        (Self::Engine, "bitnet-engine.exe"),
        (Self::Cli, "bitnet-cli.exe"),
        (Self::Maintenance, "bitnet-maint.exe"),
    ];

    fn from_image(image: &str) -> Option<Self> {
        Self::IMAGES
            .iter()
            .find_map(|&(role, name)| name.eq_ignore_ascii_case(image).then_some(role))
    }

    pub(super) fn image(self) -> &'static str {
        Self::IMAGES
            .iter()
            .find(|(role, _)| *role == self)
            .unwrap()
            .1
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum RootKind {
    Client,
    Service,
}

pub(super) struct ApprovedRoot {
    path: PathBuf,
    kind: RootKind,
    user_sid: Option<String>,
}

impl ApprovedRoot {
    /// The caller obtains this directory from a verified MSI registration.
    pub(super) fn new(path: &Path, kind: RootKind) -> io::Result<Self> {
        let root = Self {
            path: path.canonicalize()?,
            kind,
            user_sid: None,
        };
        if !root.path.is_dir() || !same_path(path, &root.path) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(root)
    }

    pub(super) fn current_user_client(path: &Path) -> io::Result<Self> {
        let mut root = Self::new(path, RootKind::Client)?;
        root.user_sid = Some(process_sid(unsafe { GetCurrentProcess() })?);
        Ok(root)
    }

    fn matches(&self, path: &Path, role: Role) -> bool {
        (self.kind == RootKind::Client || matches!(role, Role::Engine | Role::Maintenance))
            && self.image(role).is_ok_and(|expected| {
                same_path(path, &expected)
                    && file_id(path)
                        .is_ok_and(|actual| file_id(&expected).is_ok_and(|id| id == actual))
            })
    }

    fn image(&self, role: Role) -> io::Result<PathBuf> {
        let path = self.path.join(role.image());
        let metadata = path.symlink_metadata()?;
        if !metadata.is_file()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || !same_path(&path, &path.canonicalize()?)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(path)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProcessIdentity {
    pub pid: u32,
    pub creation_time: u64,
    pub session: u32,
    pub user_sid: String,
    pub role: Role,
    pub root: RootKind,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Unverified {
    pub pid: u32,
    pub role: Role,
    pub session: Option<u32>,
    pub access_unavailable: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Snapshot {
    pub current_session: u32,
    pub current_user_sid: String,
    pub verified: Vec<ProcessIdentity>,
    pub unverified: Vec<Unverified>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FrontendState {
    pub gui: bool,
    pub tray: bool,
    pub personal_engine: bool,
    session: u32,
    user_sid: String,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum ExitState {
    Exited,
    StillRunning,
}

fn comparison_path(path: &Path) -> Vec<u16> {
    let mut value: Vec<_> = path.as_os_str().encode_wide().collect();
    const EXTENDED: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    if value.starts_with(&EXTENDED) {
        value.drain(..4);
    }
    if value.len() > 3 && value.last() == Some(&(b'\\' as u16)) {
        value.pop();
    }
    value
}

fn same_path(left: &Path, right: &Path) -> bool {
    let left = comparison_path(left);
    let right = comparison_path(right);
    let local = |path: &[u16]| matches!(path, [letter, 58, 92, ..] if u8::try_from(*letter).is_ok_and(|value| value.is_ascii_alphabetic()));
    local(&left)
        && local(&right)
        && unsafe {
            CompareStringOrdinal(
                left.as_ptr(),
                left.len() as i32,
                right.as_ptr(),
                right.len() as i32,
                1,
            ) == CSTR_EQUAL
        }
}

fn file_id(path: &Path) -> io::Result<(u64, [u8; 16])> {
    let file = File::open(path)?;
    let mut info = FILE_ID_INFO::default();
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut info as *mut FILE_ID_INFO).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}

fn session(pid: u32) -> io::Result<u32> {
    let mut value = 0;
    if unsafe { ProcessIdToSessionId(pid, &mut value) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(value)
}

fn process_token(process: HANDLE) -> io::Result<OwnedHandle> {
    let mut token = ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

fn process_sid(process: HANDLE) -> io::Result<String> {
    let token = process_token(process)?;
    let mut needed = 0;
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    if needed == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut words = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            words.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let user = unsafe { &*words.as_ptr().cast::<TOKEN_USER>() };
    let mut sid = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut length = 0;
    while unsafe { *sid.add(length) } != 0 {
        length += 1;
    }
    let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(sid, length) });
    unsafe { LocalFree(sid.cast()) };
    Ok(text)
}

fn process_is_elevated(process: HANDLE) -> io::Result<bool> {
    let token = process_token(process)?;
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of_val(&elevation) as u32,
            &mut size,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(elevation.TokenIsElevated != 0)
}

fn process_image(process: HANDLE) -> io::Result<PathBuf> {
    let mut buffer = vec![0; 32_768];
    let mut length = buffer.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(
        &buffer[..length as usize],
    )))
}

fn creation_time(process: HANDLE) -> io::Result<u64> {
    let (mut created, mut exited, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    if unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

fn process_exists(pid: u32) -> io::Result<bool> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let _snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snapshot, &mut entry) } == 0 {
        return Err(io::Error::last_os_error());
    }
    loop {
        if entry.th32ProcessID == pid {
            return Ok(true);
        }
        if unsafe { Process32NextW(snapshot, &mut entry) } == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                Ok(false)
            } else {
                Err(error)
            };
        }
    }
}

fn process_handle(pid: u32, terminate: bool) -> io::Result<Option<OwnedHandle>> {
    let mut rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    if terminate {
        rights |= PROCESS_TERMINATE;
    }
    let handle = unsafe { OpenProcess(rights, 0, pid) };
    if !handle.is_null() {
        return Ok(Some(unsafe { OwnedHandle::from_raw_handle(handle) }));
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32)
        || process_exists(pid).is_ok_and(|exists| !exists)
    {
        return Ok(None);
    }
    Err(error)
}

pub(super) fn pid_is_running(pid: u32) -> io::Result<bool> {
    match process_handle(pid, false) {
        Ok(Some(process)) => Ok(wait(&process, Duration::ZERO)? == ExitState::StillRunning),
        Ok(None) => Ok(false),
        Err(error) => {
            if process_exists(pid)? {
                Err(error)
            } else {
                Ok(false)
            }
        }
    }
}

fn wait(process: &OwnedHandle, timeout: Duration) -> io::Result<ExitState> {
    let timeout_ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    match unsafe { WaitForSingleObject(process.as_raw_handle(), timeout_ms) } {
        WAIT_OBJECT_0 => Ok(ExitState::Exited),
        WAIT_TIMEOUT => Ok(ExitState::StillRunning),
        _ => Err(io::Error::last_os_error()),
    }
}

fn identify(
    process: &OwnedHandle,
    pid: u32,
    role: Role,
    roots: &[ApprovedRoot],
) -> io::Result<Option<ProcessIdentity>> {
    let process = process.as_raw_handle();
    let image = process_image(process)?;
    let Some(root) = roots.iter().find(|root| root.matches(&image, role)) else {
        return Ok(None);
    };
    let user_sid = process_sid(process)?;
    if root
        .user_sid
        .as_ref()
        .is_some_and(|owner| *owner != user_sid)
    {
        return Ok(None);
    }
    Ok(Some(ProcessIdentity {
        pid,
        creation_time: creation_time(process)?,
        session: session(pid)?,
        user_sid,
        role,
        root: root.kind,
    }))
}

pub(super) fn snapshot(roots: &[ApprovedRoot]) -> io::Result<Snapshot> {
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let _guard = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut result = Snapshot {
        current_session: session(std::process::id())?,
        current_user_sid: process_sid(unsafe { GetCurrentProcess() })?,
        verified: Vec::new(),
        unverified: Vec::new(),
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(raw, &mut entry) } == 0 {
        return Err(io::Error::last_os_error());
    }
    loop {
        let pid = entry.th32ProcessID;
        let image: Vec<_> = entry
            .szExeFile
            .iter()
            .copied()
            .take_while(|unit| *unit != 0)
            .collect();
        if let Some(role) = Role::from_image(&String::from_utf16_lossy(&image))
            .filter(|_| pid != std::process::id())
        {
            let identity = match process_handle(pid, false) {
                Ok(Some(process)) => {
                    let identity = identify(&process, pid, role, roots);
                    if wait(&process, Duration::ZERO).is_ok_and(|state| state == ExitState::Exited)
                    {
                        None
                    } else {
                        Some(identity)
                    }
                }
                Ok(None) => None,
                Err(error) => Some(Err(error)),
            };
            match identity {
                Some(Ok(Some(identity))) => result.verified.push(identity),
                Some(other) => result.unverified.push(Unverified {
                    pid,
                    role,
                    session: session(pid).ok(),
                    access_unavailable: other.is_err(),
                }),
                None => {}
            }
        }
        if unsafe { Process32NextW(raw, &mut entry) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
                return Err(error);
            }
            break;
        }
    }
    result.verified.sort_unstable_by_key(|process| process.pid);
    result
        .unverified
        .sort_unstable_by_key(|process| process.pid);
    Ok(result)
}

fn stopped_service() -> bool {
    let state = bitnet_platform::service::status();
    state.installed && !state.running && state.detail.is_none()
}

fn revalidate(
    identity: &ProcessIdentity,
    roots: &[ApprovedRoot],
    terminate: bool,
) -> io::Result<Option<OwnedHandle>> {
    if identity.pid <= 4
        || identity.pid == std::process::id()
        || (identity.root == RootKind::Service
            && terminate
            && (identity.role != Role::Engine || !stopped_service()))
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let handle = process_handle(identity.pid, terminate);
    let Some(process) = (match handle {
        Err(error) if terminate => {
            // Termination access can fail after the target has already exited.
            if let Ok(Some(query)) = process_handle(identity.pid, false) {
                if wait(&query, Duration::ZERO)? == ExitState::Exited
                    || creation_time(query.as_raw_handle())? != identity.creation_time
                {
                    return Ok(None);
                }
            }
            return Err(error);
        }
        other => other?,
    }) else {
        return Ok(None);
    };
    if wait(&process, Duration::ZERO)? == ExitState::Exited {
        return Ok(None);
    }
    let created = creation_time(process.as_raw_handle());
    if wait(&process, Duration::ZERO)? == ExitState::Exited {
        return Ok(None);
    }
    if created? != identity.creation_time {
        return Ok(None);
    }
    let actual = identify(&process, identity.pid, identity.role, roots);
    if wait(&process, Duration::ZERO)? == ExitState::Exited {
        return Ok(None);
    }
    if actual?.as_ref() != Some(identity) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(Some(process))
}

enum DesktopRequest {
    Ping,
    Quit,
}

async fn desktop_request(
    identity: &ProcessIdentity,
    request: DesktopRequest,
    timeout: Duration,
) -> io::Result<bool> {
    let role = match identity.role {
        Role::Gui => "Gui",
        Role::Tray => "Tray",
        _ => return Ok(false),
    };
    if session(std::process::id())? != identity.session {
        return Ok(false);
    }
    let pipe_name = format!(
        r"\\.\pipe\BitNet{role}-v1-{}-{}",
        identity.session, identity.user_sid
    );
    tokio::time::timeout(timeout, async {
        let pipe = ClientOptions::new().open(&pipe_name)?;
        exchange(pipe, identity, request).await
    })
    .await?
}

async fn exchange(
    mut pipe: NamedPipeClient,
    identity: &ProcessIdentity,
    request: DesktopRequest,
) -> io::Result<bool> {
    let (mut pid, mut session) = (0, 0);
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0
        || pid != identity.pid
        || unsafe { GetNamedPipeServerSessionId(pipe.as_raw_handle(), &mut session) } == 0
        || session != identity.session
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let (command, expected): (&[u8], Vec<u8>) = match request {
        DesktopRequest::Ping => (b"PING\n", b"PONG\n".to_vec()),
        DesktopRequest::Quit => (b"QUIT\n", format!("ACK {pid}\n").into_bytes()),
    };
    pipe.write_all(command).await?;
    for byte in expected {
        if pipe.read_u8().await? != byte {
            return Ok(false);
        }
    }
    Ok(true)
}

impl Snapshot {
    pub(super) async fn current_frontends(&self, roots: &[ApprovedRoot]) -> FrontendState {
        let mut state = FrontendState {
            gui: false,
            tray: false,
            personal_engine: false,
            session: self.current_session,
            user_sid: self.current_user_sid.clone(),
        };
        for identity in self.verified.iter().filter(|identity| {
            identity.root == RootKind::Client
                && identity.session == state.session
                && identity.user_sid == state.user_sid
        }) {
            if matches!(identity.role, Role::Gui | Role::Tray | Role::Engine) {
                if let Ok(Some(_handle)) = revalidate(identity, roots, false) {
                    match identity.role {
                        Role::Gui => {
                            state.gui |= desktop_request(
                                identity,
                                DesktopRequest::Ping,
                                Duration::from_millis(500),
                            )
                            .await
                            .unwrap_or(false)
                        }
                        Role::Tray => state.tray = true,
                        Role::Engine => state.personal_engine = true,
                        _ => {}
                    }
                }
            }
        }
        state
    }
}

/// Request graceful desktop shutdown and wait on the verified process itself.
pub(super) async fn request_exit(
    identity: &ProcessIdentity,
    roots: &[ApprovedRoot],
    timeout: Duration,
) -> io::Result<ExitState> {
    let Some(process) = revalidate(identity, roots, false)? else {
        return Ok(ExitState::Exited);
    };
    if !matches!(identity.role, Role::Gui | Role::Tray)
        || identity.session != session(std::process::id())?
        || identity.user_sid != process_sid(unsafe { GetCurrentProcess() })?
    {
        // Never send another desktop a request on our own session's pipe.
        return wait(&process, timeout);
    }
    let deadline = Instant::now() + timeout;
    let _ = desktop_request(
        identity,
        DesktopRequest::Quit,
        timeout.min(Duration::from_secs(2)),
    )
    .await;
    wait(&process, deadline.saturating_duration_since(Instant::now()))
}

/// Use only after the user accepts force exit for the displayed exact identity.
pub(super) fn await_exit(
    identity: &ProcessIdentity,
    roots: &[ApprovedRoot],
    timeout: Duration,
) -> io::Result<ExitState> {
    let Some(process) = revalidate(identity, roots, false)? else {
        return Ok(ExitState::Exited);
    };
    wait(&process, timeout)
}

pub(super) fn force_exit(
    identity: &ProcessIdentity,
    roots: &[ApprovedRoot],
    timeout: Duration,
) -> io::Result<ExitState> {
    let Some(process) = revalidate(identity, roots, true)? else {
        return Ok(ExitState::Exited);
    };
    if identity.root == RootKind::Service && !stopped_service() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if unsafe { TerminateProcess(process.as_raw_handle(), 1) } == 0 {
        let error = io::Error::last_os_error();
        if wait(&process, Duration::ZERO)? != ExitState::Exited {
            return Err(error);
        }
    }
    wait(&process, timeout)
}

#[path = "setup_launch.rs"]
mod launch;

pub(super) async fn open_client(root: &ApprovedRoot) -> io::Result<()> {
    launch::start(root, launch::DesktopAction::Window).await
}

/// Only the initiating user session may restore its own desktop.
pub(super) async fn restore_current_frontends(
    state: &FrontendState,
    root: &ApprovedRoot,
    tray_can_show: bool,
    system: bool,
) -> io::Result<()> {
    use launch::DesktopAction;
    if root.kind != RootKind::Client
        || state.session != session(std::process::id())?
        || state.user_sid != process_sid(unsafe { GetCurrentProcess() })?
        || root.user_sid.as_ref() != Some(&state.user_sid)
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if state.personal_engine {
        launch::start(root, DesktopAction::PersonalEngine).await?;
    }
    if state.gui {
        let action = if system && tray_can_show {
            DesktopAction::SystemWindow
        } else if tray_can_show {
            DesktopAction::Window
        } else {
            DesktopAction::LegacyWindow
        };
        launch::start(root, action).await?;
    } else if state.tray {
        launch::start(root, DesktopAction::TrayOnly).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    #[test]
    fn installed_paths_require_an_exact_local_image() {
        let image = Path::new(r"C:\Program Files\BitNet\bitnet-gui.exe");
        assert!(same_path(
            image,
            Path::new(r"\\?\c:\PROGRAM FILES\bitnet\bitnet-gui.exe")
        ));
        assert!(!same_path(
            image,
            Path::new(r"C:\Program Files\BitNet\nested\bitnet-gui.exe")
        ));
        assert!(!same_path(
            image,
            Path::new(r"C:\Program Files\bitnet-gui.exe")
        ));
        assert!(!same_path(
            Path::new(r"\\server\share\bitnet-gui.exe"),
            Path::new(r"\\server\share\bitnet-gui.exe")
        ));
        assert!(Role::from_image("bitnet-gui.exe.backup").is_none());
    }

    #[tokio::test]
    async fn frontend_recovery_rejects_a_different_session() {
        let path = std::env::current_exe().unwrap();
        let root = ApprovedRoot::current_user_client(path.parent().unwrap()).unwrap();
        let inventory = snapshot(&[]).unwrap();
        let mut state = inventory.current_frontends(&[]).await;
        assert!(!state.gui && !state.tray);
        state.gui = true;
        state.session ^= 1;
        assert_eq!(
            restore_current_frontends(&state, &root, true, false)
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    struct ProcessFixture {
        child: Child,
        image: PathBuf,
        directory: PathBuf,
    }

    impl Drop for ProcessFixture {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_file(&self.image);
            let _ = std::fs::remove_dir(&self.directory);
        }
    }

    #[test]
    fn fixture_waits_until_terminated() {
        if std::env::var_os("BITNET_TEST_PROCESS_FIXTURE").is_some() {
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn shutdown_cannot_act_on_unapproved_image_or_stale_process_identity() {
        for role in [Role::Tui, Role::Gui, Role::Tray] {
            exercise_shutdown(role).await;
        }
    }

    async fn exercise_shutdown(role: Role) {
        let test_image = std::env::current_exe().unwrap();
        let directory = test_image
            .parent()
            .unwrap()
            .join(format!("setup-process-test-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let image = directory.join(role.image());
        std::fs::copy(test_image, &image).unwrap();
        let child = Command::new(&image)
            .args([
                "--exact",
                "setup_processes::tests::fixture_waits_until_terminated",
            ])
            .env("BITNET_TEST_PROCESS_FIXTURE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut fixture = ProcessFixture {
            child,
            image,
            directory,
        };
        let root = ApprovedRoot::current_user_client(&fixture.directory).unwrap();
        let roots = [root];
        let state = snapshot(&roots).unwrap();
        let exact = state
            .verified
            .iter()
            .find(|process| process.pid == fixture.child.id())
            .unwrap();
        let no_roots = snapshot(&[]).unwrap();
        assert!(no_roots
            .unverified
            .iter()
            .any(|process| process.pid == exact.pid));
        assert!(no_roots
            .verified
            .iter()
            .all(|process| process.pid != exact.pid));
        let stale = ProcessIdentity {
            creation_time: exact.creation_time - 1,
            ..exact.clone()
        };
        assert_eq!(
            force_exit(&stale, &roots, Duration::from_millis(250)).unwrap(),
            ExitState::Exited
        );
        assert_eq!(
            force_exit(exact, &[], Duration::ZERO).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            request_exit(exact, &roots, Duration::ZERO).await.unwrap(),
            ExitState::StillRunning
        );
        assert!(fixture.child.try_wait().unwrap().is_none());
        assert_eq!(
            force_exit(exact, &roots, Duration::from_secs(2)).unwrap(),
            ExitState::Exited
        );
        assert_eq!(
            force_exit(exact, &roots, Duration::ZERO).unwrap(),
            ExitState::Exited
        );
        assert_eq!(
            await_exit(exact, &roots, Duration::ZERO).unwrap(),
            ExitState::Exited
        );
        assert_eq!(
            request_exit(exact, &roots, Duration::ZERO).await.unwrap(),
            ExitState::Exited
        );
    }
}
