use super::{
    setup_msi,
    setup_probe::{self, approved_roots, unavailable, Inventory, Package, Product},
    setup_processes::{self, ApprovedRoot, ExitState, Role, RootKind},
    setup_recovery::{Changes, Recovery},
};
use bitnet_core::{AppError, Command, ErrorCode, ReplyData, Scope, APP_VERSION};
use bitnet_runtime::{
    client::Client,
    maintenance::windows_setup::{
        self, InstallOperation, PackageIdentity, Payload, PreviousPackage, ServiceStartup,
        SetupStage, UserStartup, VerifiedPackage,
    },
    persistence::{mark_setup_settings_complete, prepare_setup_settings, SetupSettingsBackup},
};
use fs2::FileExt;
use std::{
    ffi::OsStr,
    fs::File,
    io,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED, WAIT_OBJECT_0},
    Security::{GetTokenInformation, TokenElevationType, TokenElevationTypeLimited, TOKEN_QUERY},
    Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ},
    System::Threading::{
        GetCurrentProcess, GetExitCodeProcess, OpenProcessToken, WaitForSingleObject,
    },
    UI::{
        Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
        WindowsAndMessaging::SW_HIDE,
    },
};

#[path = "setup_remove.rs"]
mod remove;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Personal,
    Machine,
}

impl Mode {
    fn value(self) -> &'static str {
        match self {
            Self::Personal => "user",
            Self::Machine => "service",
        }
    }

    fn client(self) -> Package {
        match self {
            Self::Personal => Package::User,
            Self::Machine => Package::Machine,
        }
    }
}

#[derive(Clone, Copy)]
struct Finish {
    desktop: bool,
    launch: bool,
    autostart: bool,
    start_service: bool,
    upgrade: bool,
}

enum Operation {
    Install { consent: Option<String> },
    Remove { consent: String },
    Finish(Finish),
}

// Process exit codes are the authenticated result channel from the UAC worker.
// Reserve a narrow success-with-warnings range, separate from MSI and Win32 errors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Warnings(u32);

impl Warnings {
    const CLIENT: u32 = 1;
    const SERVICE: u32 = 2;
    const LIMITED: u32 = 4;
    const SETTINGS: u32 = 8;
    // Launch is owned by the initiating desktop, never by the UAC worker.
    const OPEN_FAILED: u32 = 16;
    const WINDOW_TIMEOUT: u32 = 32;
    const USER_CACHE: u32 = 64;
    const WORKER_BASE: u32 = 0x4254_0000;

    fn from_worker(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::default()),
            code if code & !15 == Self::WORKER_BASE && code & 15 != 0 => Some(Self(code & 15)),
            _ => None,
        }
    }

    pub(super) fn emit(self, args: &[String]) {
        if self.0 == 0 {
            return;
        }
        if args.iter().any(|arg| arg == "--worker") {
            std::process::exit((Self::WORKER_BASE | self.0) as i32);
        }
        if args.last().is_some_and(|s| s == "--nsis") {
            print!("WARN:{}", self.0);
            return;
        }
        for (flag, message) in [
            (
                Self::OPEN_FAILED,
                "BitNet is installed. Open BitNet from the Start menu.",
            ),
            (
                Self::WINDOW_TIMEOUT,
                "BitNet is installed. Its window did not respond in time.",
            ),
            (Self::USER_CACHE, "BitNet is installed. Run the next upgrade as administrator to access its rollback package."),
            (Self::CLIENT, "Skipped a mismatched client rollback MSI."),
            (Self::SERVICE, "Skipped a mismatched service rollback MSI."),
            (
                Self::LIMITED,
                "The affected component had no automatic rollback.",
            ),
            (
                Self::SETTINGS,
                "Kept current settings and archived a previous setup backup.",
            ),
        ] {
            if self.0 & flag != 0 {
                println!("Warning: {message}");
            }
        }
    }
}

// nsExec /MBCS decodes the pipe using the local code page. Keep the wire
// format ASCII even for localized configuration errors.
pub(super) fn error_text(args: &[String], message: &str) -> String {
    if message.is_ascii() || args.last().is_none_or(|s| s != "--nsis") {
        return message.to_owned();
    }
    use std::fmt::Write;
    let mut out = String::from("U16:");
    for unit in message.encode_utf16().take(240) {
        let _ = write!(out, "{unit:04X}");
    }
    out
}

pub(super) fn parse_and_run(args: &[String]) -> Option<Result<Warnings, AppError>> {
    let [scope, user, action, verb, options @ ..] = args else {
        return None;
    };
    if scope != "--scope"
        || user != "user"
        || action != "--action"
        || !matches!(
            verb.as_str(),
            "setup-install" | "setup-finish" | "setup-remove"
        )
    {
        return None;
    }
    let options = match options {
        [rest @ .., flag] if flag == "--nsis" => rest,
        _ => options,
    };
    Some(dispatch(verb, options))
}

fn invalid() -> AppError {
    AppError::new(ErrorCode::InvalidInput, "Invalid setup options")
}

fn dispatch(verb: &str, args: &[String]) -> Result<Warnings, AppError> {
    let [mode_flag, mode_name, options @ ..] = args else {
        return Err(invalid());
    };
    let mode = match (mode_flag.as_str(), mode_name.as_str()) {
        ("--mode", "user") => Mode::Personal,
        ("--mode", "service") => Mode::Machine,
        _ => return Err(invalid()),
    };
    let mut options: Vec<_> = options.iter().map(String::as_str).collect();
    let interactive = options.last() == Some(&"--interactive");
    if interactive {
        options.pop();
    }
    let mut elevated_worker = false;
    let mut caller_revision = None;
    if let [rest @ .., "--worker", revision] = options.as_slice() {
        if !hex_digest(revision) || interactive || !bitnet_platform::service::is_admin() {
            return Err(invalid());
        }
        elevated_worker = true;
        caller_revision = Some(*revision);
        options.truncate(rest.len());
    }
    let operation = match (verb, options.as_slice()) {
        ("setup-remove", ["--consent", revision])
            if hex_digest(revision) && (interactive || elevated_worker) =>
        {
            Operation::Remove {
                consent: (*revision).to_owned(),
            }
        }
        ("setup-install", []) => Operation::Install { consent: None },
        ("setup-install", ["--consent", revision]) if hex_digest(revision) => Operation::Install {
            consent: Some((*revision).to_owned()),
        },
        (
            "setup-finish",
            ["--desktop", desktop, "--launch", launch, "--autostart", autostart, "--start-service", start_service, extra @ ..],
        ) => {
            let flag = |value| match value {
                "0" => Ok(false),
                "1" => Ok(true),
                _ => Err(invalid()),
            };
            let upgrade = match extra {
                [] => false,
                ["--upgrade"] => true,
                _ => return Err(invalid()),
            };
            let finish = Finish {
                desktop: flag(*desktop)?,
                launch: flag(*launch)?,
                autostart: flag(*autostart)?,
                start_service: flag(*start_service)?,
                upgrade,
            };
            if (upgrade && (finish.launch || finish.autostart || finish.start_service))
                || (mode == Mode::Personal && finish.start_service)
            {
                return Err(invalid());
            }
            Operation::Finish(finish)
        }
        _ => return Err(invalid()),
    };
    // Setup must never apply a real installation from an isolated application fixture.
    if std::env::var_os("BITNET_DATA_DIR").is_some()
        || std::env::var_os("BITNET_SIMULATE_ONLY").is_some()
    {
        return Err(unavailable(
            "Setup cannot modify Windows from a simulation environment",
        ));
    }
    if matches!(
        operation,
        Operation::Install { .. }
            | Operation::Remove { .. }
            | Operation::Finish(Finish { desktop: true, .. })
    ) {
        setup_msi::check()?;
    }
    let current = setup_probe::inventory()?;
    if caller_revision.is_some_and(|expected| session_revision(&current) != expected) {
        return Err(AppError::new(
            ErrorCode::PermissionDenied,
            "Setup elevation must preserve the original Windows user and session",
        ));
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| unavailable("Could not create the Windows setup runtime"))?;
    let removing = matches!(operation, Operation::Remove { .. });
    let needs_admin = match &operation {
        Operation::Remove { consent } => {
            remove::validate(mode, &current, consent)?;
            mode == Mode::Machine
                || current.processes.verified.iter().any(|p| {
                    p.root == RootKind::Client
                        && (p.user_sid != current.processes.current_user_sid
                            || p.session != current.processes.current_session)
                })
        }
        Operation::Install { consent } => {
            validate_consent(mode, &current, consent.as_deref())?;
            mode == Mode::Machine
                || consent.is_some()
                || (interactive
                    && !bitnet_platform::service::is_admin()
                    && current.user.is_some()
                    && has_linked_administrator_token()
                    && !windows_setup::personal_rollback_available()?)
        }
        Operation::Finish(options) => {
            mode == Mode::Machine && (options.desktop || options.autostart || options.start_service)
        }
    };
    let launch = matches!(&operation, Operation::Finish(options) if options.launch);
    // Only the initiator owns desktop restoration. This also covers a
    // wizard that was already elevated when the user opened it.
    let original =
        if !elevated_worker && (removing || matches!(operation, Operation::Install { .. })) {
            Some(runtime.block_on(current.processes.current_frontends(&roots(&current)?)))
        } else {
            None
        };
    let outcome = if needs_admin && !bitnet_platform::service::is_admin() {
        if !interactive {
            return Err(AppError::new(
                ErrorCode::PermissionDenied,
                "Start silent setup with administrator privileges",
            ));
        }
        let mut command = vec!["--scope", "user", "--action", verb, "--mode", mode.value()];
        command.extend(options);
        let revision = session_revision(&current);
        command.extend(["--worker", &revision]);
        let mirror = mode == Mode::Personal && matches!(operation, Operation::Install { .. });
        run_elevated(&command).map(|mut warnings| {
            // Keep the privileged stage out of the user's writable cache.
            if mirror && cache_personal_package().is_err() {
                warnings.0 |= Warnings::USER_CACHE;
            }
            warnings
        })
    } else {
        match operation {
            Operation::Remove { consent } => {
                runtime.block_on(remove::run(mode, &current, &consent))
            }
            Operation::Install { consent } => {
                runtime.block_on(apply(mode, &current, consent.as_deref()))
            }
            Operation::Finish(options) => {
                runtime.block_on(finish(mode, options, &current))?;
                Ok(Warnings::default())
            }
        }
    };
    if removing && outcome.is_ok() {
        return outcome;
    }
    if let Some(mut state) = original {
        if outcome
            .as_ref()
            .is_err_and(|e| setup_msi::refused(e) || e.code == ErrorCode::Cancelled)
        {
            return outcome;
        }
        let upgraded = !removing && outcome.is_ok() && current.client().is_some();
        let system = upgraded && mode == Mode::Machine;
        if upgraded && interactive {
            state.gui = true;
            state.tray = true;
        }
        if system {
            // The service has been verified by the privileged transaction. Do not
            // resurrect the personal engine or keep its fallback preference.
            state.personal_engine = false;
        }
        let restored = if system {
            windows_setup::select_desktop_scope(Scope::System)
                .map_err(io::Error::other)
                .and_then(|_| runtime.block_on(restore_frontends(state, true)))
        } else {
            runtime.block_on(restore_frontends(state, false))
        };
        return match outcome {
            Ok(warnings) => complete(Ok(warnings), true, false, || restored),
            Err(mut error) => {
                if restored.is_err() {
                    error
                        .message
                        .push_str(" Open BitNet manually after recovery.");
                }
                Err(error)
            }
        };
    }
    complete(outcome, launch, elevated_worker, || {
        let dir = mode
            .client()
            .directory()
            .map_err(|_| io::ErrorKind::NotFound)?;
        let root = ApprovedRoot::current_user_client(&dir)?;
        runtime.block_on(setup_processes::open_client(&root))
    })
}

fn cache_personal_package() -> Result<(), AppError> {
    let stage = SetupStage::new(Scope::User)?;
    let package = stage.next(Payload::Personal)?;
    check_package(&package, Package::User)?;
    verify_installed(Package::User, &package)?;
    stage.cache_current(Payload::Personal, &package)
}

fn complete(
    outcome: Result<Warnings, AppError>,
    launch: bool,
    worker: bool,
    open: impl FnOnce() -> io::Result<()>,
) -> Result<Warnings, AppError> {
    let mut warnings = outcome?;
    if launch && !worker {
        // The MSI and completion preferences are already committed. A desktop
        // failure must not replay them or request a second authorization.
        if let Err(error) = open() {
            warnings.0 |= if error.kind() == io::ErrorKind::TimedOut {
                Warnings::WINDOW_TIMEOUT
            } else {
                Warnings::OPEN_FAILED
            };
        }
    }
    Ok(warnings)
}

fn hex_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn session_revision(inventory: &Inventory) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(inventory.processes.current_user_sid.as_bytes());
    digest.update(inventory.processes.current_session.to_le_bytes());
    format!("{:x}", digest.finalize())
}

fn run_elevated(parts: &[&str]) -> Result<Warnings, AppError> {
    let executable =
        std::env::current_exe().map_err(|_| unavailable("Could not find setup helper"))?;
    // The bundled helper is initially extracted under the current account.
    // Pin its image for a same-account UAC transition.
    if !has_linked_administrator_token() {
        return Err(AppError::new(
            ErrorCode::PermissionDenied,
            "Open the original BitNet Setup in an administrator's Windows session",
        ));
    }
    let _image = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&executable)
        .map_err(|_| unavailable("Could not lock the bundled setup helper for authorization"))?;
    let result_path = executable.with_file_name("setup-result.txt");
    if let Err(error) = std::fs::remove_file(&result_path) {
        if error.kind() != io::ErrorKind::NotFound {
            return Err(unavailable("Could not reset setup result"));
        }
    }
    let wide = |value: &OsStr| value.encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let program = wide(executable.as_os_str());
    let parameters = wide(OsStr::new(&parts.join(" ")));
    let verb = wide(OsStr::new("runas"));
    let mut launch: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    launch.cbSize = std::mem::size_of_val(&launch) as u32;
    launch.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    launch.lpVerb = verb.as_ptr();
    launch.lpFile = program.as_ptr();
    launch.lpParameters = parameters.as_ptr();
    launch.nShow = SW_HIDE;
    if unsafe { ShellExecuteExW(&mut launch) } == 0 || launch.hProcess.is_null() {
        let code = if unsafe { GetLastError() } == ERROR_CANCELLED {
            ErrorCode::Cancelled
        } else {
            ErrorCode::PermissionDenied
        };
        return Err(AppError::new(
            code,
            "Setup administrator approval was cancelled or unavailable",
        ));
    }
    let wait = unsafe { WaitForSingleObject(launch.hProcess, 1_950_000) };
    let mut result = 1;
    let queried = unsafe { GetExitCodeProcess(launch.hProcess, &mut result) };
    unsafe { CloseHandle(launch.hProcess) };
    if wait != WAIT_OBJECT_0 || queried == 0 {
        return Err(unavailable(
            "The authorized setup operation could not be verified",
        ));
    }
    if let Some(warnings) = Warnings::from_worker(result) {
        return Ok(warnings);
    }
    if let Some(refusal) = setup_msi::worker_refusal(result) {
        return Err(refusal);
    }
    // The worker exit code decides the outcome. Its diagnostic file is
    // in a user-writable directory, so keep the read bounded and display-only.
    let message = worker_message(&result_path)
        .unwrap_or_else(|| "The authorized setup operation failed".to_owned());
    if result == 1618 {
        return Err(AppError::new(
            ErrorCode::Busy,
            if message.starts_with("MSI 1618 ") {
                message
            } else {
                format!("MSI 1618 {message}")
            },
        ));
    }
    Err(AppError::new(
        ErrorCode::Unavailable,
        format!("Setup failed. {message}"),
    ))
}

fn worker_message(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut message = String::new();
    let file = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    file.take(4097).read_to_string(&mut message).ok()?;
    (!message.is_empty() && message.len() <= 4096).then_some(message)
}

pub(super) fn record_worker_error(args: &[String], error: &AppError) {
    if !args.iter().any(|arg| arg == "--worker") {
        return;
    }
    if let Ok(executable) = std::env::current_exe() {
        let path = executable.with_file_name("setup-result.txt");
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            let _ = file.write_all(error.message.as_bytes());
        }
    }
}

fn has_linked_administrator_token() -> bool {
    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let mut policy = 0i32;
    let mut length = 0;
    let known = unsafe {
        GetTokenInformation(
            token,
            TokenElevationType,
            (&mut policy as *mut i32).cast(),
            std::mem::size_of_val(&policy) as u32,
            &mut length,
        )
    } != 0;
    unsafe { CloseHandle(token) };
    known && policy == TokenElevationTypeLimited
}

fn roots(inventory: &Inventory) -> Result<Vec<ApprovedRoot>, AppError> {
    approved_roots(
        inventory.user.is_some(),
        inventory.machine.is_some(),
        inventory.system.is_some(),
    )
}

async fn restore_frontends(
    mut state: setup_processes::FrontendState,
    system: bool,
) -> io::Result<()> {
    if !state.gui && !state.tray && !state.personal_engine {
        return Ok(());
    }
    // Resolve the registered product after rollback, not the incoming
    // version. A failed preflight can also leave the originals untouched.
    let current = setup_probe::inventory().map_err(|_| io::ErrorKind::NotFound)?;
    let installed = current.client().ok_or(io::ErrorKind::NotFound)?;
    let dir = installed
        .package
        .directory()
        .map_err(|_| io::ErrorKind::NotFound)?;
    let root = ApprovedRoot::current_user_client(&dir)?;
    let running = current
        .processes
        .current_frontends(std::slice::from_ref(&root))
        .await;
    state.gui &= !running.gui;
    state.tray &= !running.tray;
    state.personal_engine &= !running.personal_engine;
    let tray_can_show =
        setup_probe::version(&installed.version).is_ok_and(|v| v >= semver::Version::new(0, 2, 6));
    setup_processes::restore_current_frontends(&state, &root, tray_can_show, system).await
}

fn payload(package: Package) -> Payload {
    match package {
        Package::User => Payload::Personal,
        Package::Machine => Payload::Machine,
        Package::Service => Payload::Service,
    }
}

fn check_package(package: &VerifiedPackage, expected: Package) -> Result<(), AppError> {
    let id = &package.identity;
    if !id.family.eq_ignore_ascii_case(expected.family())
        || setup_probe::version(&id.version)? != setup_probe::version(APP_VERSION)?
    {
        return Err(AppError::new(
            ErrorCode::PermissionDenied,
            "The incoming MSI has the wrong BitNet product or version. Download Setup again.",
        ));
    }
    Ok(())
}

fn previous(
    stage: &SetupStage,
    installed: Option<&Product>,
    fallback: Option<&Path>,
    replacement: Option<&VerifiedPackage>,
    warnings: &mut Warnings,
) -> Result<Option<PreviousPackage>, AppError> {
    let Some(entry) = installed else {
        return Ok(None);
    };
    let expected = PackageIdentity {
        family: entry.package.family().to_owned(),
        product: entry.code.clone(),
        version: entry.version.clone(),
    };
    let old = stage.previous(payload(entry.package), fallback, &expected, replacement)?;
    if old.skipped_mismatch {
        warnings.0 |= if entry.package == Package::Service {
            Warnings::SERVICE
        } else {
            Warnings::CLIENT
        };
    }
    if old.usable.is_none() {
        warnings.0 |= Warnings::LIMITED;
    }
    Ok(Some(old))
}

fn operation(package: &VerifiedPackage, installed: Option<&Product>) -> InstallOperation {
    if installed.is_some_and(|old| package.identity.product.eq_ignore_ascii_case(&old.code)) {
        InstallOperation::Repair
    } else {
        InstallOperation::Install
    }
}

fn validate_consent(
    mode: Mode,
    inventory: &Inventory,
    consent: Option<&str>,
) -> Result<(), AppError> {
    let required = (mode == Mode::Machine && inventory.service.running)
        || inventory
            .processes
            .verified
            .iter()
            .any(|p| p.root == RootKind::Client);
    if (required || consent.is_some())
        && !match consent {
            Some(revision) => setup_probe::consent_matches(inventory, revision)?,
            None => false,
        }
    {
        return Err(AppError::new(
            ErrorCode::Busy,
            "BitNet components or processes changed. Reopen Setup and check the current list",
        ));
    }
    Ok(())
}

async fn close_clients(inventory: &Inventory, roots: &[ApprovedRoot]) -> Result<(), AppError> {
    let clients = inventory
        .processes
        .verified
        .iter()
        .filter(|entry| entry.root == RootKind::Client)
        .collect::<Vec<_>>();
    // Stop the tray first, as it owns GUI launches. Every target is identified
    // by its creation time and installation root, not by the executable name.
    for role in [Role::Tray, Role::Gui] {
        for entry in clients.iter().filter(|entry| entry.role == role) {
            let exited = setup_processes::request_exit(entry, roots, Duration::from_secs(5))
                .await
                .map_err(|_| unavailable("Could not request a verified BitNet process to exit"))?;
            if exited != ExitState::Exited {
                force_exit(entry, roots)?;
            }
        }
    }
    let personal_present = clients.iter().any(|entry| {
        entry.role == Role::Engine
            && entry.session == inventory.processes.current_session
            && entry.user_sid == inventory.processes.current_user_sid
    });
    if personal_present {
        // The old process may have already exited with the tray.
        let _ = Client::exact(Scope::User).command(Command::Shutdown).await;
    }
    for entry in clients
        .into_iter()
        .filter(|entry| !matches!(entry.role, Role::Gui | Role::Tray))
    {
        let departed = setup_processes::await_exit(entry, roots, Duration::from_secs(3))
            .map_err(|_| unavailable("Could not wait for a verified BitNet process"))?;
        if departed != ExitState::Exited {
            force_exit(entry, roots)?;
        }
    }
    verify_clients_closed(roots)
}

fn verify_clients_closed(roots: &[ApprovedRoot]) -> Result<(), AppError> {
    let current = setup_processes::snapshot(roots)
        .map_err(|_| unavailable("Could not confirm release of the BitNet client files"))?;
    // An inaccessible desktop process must not disappear from the shutdown
    // accounting simply because its identity could not be read.
    for process in current
        .unverified
        .iter()
        .filter(|p| p.access_unavailable && p.session != Some(0))
    {
        if !setup_processes::pid_is_running(process.pid).is_ok_and(|running| !running) {
            return Err(AppError::new(
                ErrorCode::PermissionDenied,
                format!(
                "Could not verify {} PID {} after elevation. Close this process before continuing.",
                process.role.image(), process.pid
            ),
            ));
        }
    }
    let remaining = current
        .verified
        .iter()
        .filter(|item| item.root == RootKind::Client)
        .map(|item| format!("{} PID {}", item.role.image(), item.pid))
        .collect::<Vec<_>>();
    if !remaining.is_empty() {
        return Err(AppError::new(
            ErrorCode::Busy,
            format!(
                "BitNet client processes are still running: {}. Close them before installation.",
                remaining.join(", ")
            ),
        ));
    }
    Ok(())
}

/// SCM reporting STOPPED and the process actually releasing the image are
/// separate events. Wait on the installed service process before touching MSI.
async fn stop_system_service(roots: &[ApprovedRoot]) -> Result<(), AppError> {
    let pid = windows_setup::service_process_id()?;
    let before = setup_processes::snapshot(roots)
        .map_err(|_| unavailable("Could not identify the running service process"))?;
    let original = pid.and_then(|pid| {
        before
            .verified
            .iter()
            .find(|entry| {
                entry.pid == pid && entry.root == RootKind::Service && entry.role == Role::Engine
            })
            .cloned()
    });
    windows_setup::set_service_running(false).await?;
    if let Some(entry) = &original {
        if setup_processes::await_exit(entry, roots, Duration::from_secs(3))
            .map_err(|_| unavailable("Could not wait for the SCM service process"))?
            != ExitState::Exited
        {
            force_exit(entry, roots)?;
        }
    } else if let Some(pid) = pid {
        if setup_processes::pid_is_running(pid)
            .map_err(|_| unavailable("Could not verify the SCM process exit"))?
        {
            return Err(AppError::new(
                ErrorCode::Busy,
                format!("The SCM service PID {pid} remains running and could not be identified"),
            ));
        }
    }
    let current = setup_processes::snapshot(roots)
        .map_err(|_| unavailable("Could not verify the stopped service process"))?;
    for entry in current
        .verified
        .iter()
        .filter(|entry| entry.root == RootKind::Service && entry.role == Role::Engine)
    {
        if setup_processes::await_exit(entry, roots, Duration::from_secs(3))
            .map_err(|_| unavailable("Could not wait for the stopped system engine"))?
            != ExitState::Exited
        {
            force_exit(entry, roots)?;
        }
    }
    let final_state = bitnet_platform::service::status();
    let current = setup_processes::snapshot(roots)
        .map_err(|_| unavailable("Could not verify release of service files"))?;
    if final_state.running
        || final_state.detail.is_some()
        || current
            .verified
            .iter()
            .any(|entry| entry.root == RootKind::Service && entry.role == Role::Engine)
    {
        return Err(unavailable(
            "The BitNet system background did not stop completely",
        ));
    }
    Ok(())
}

fn force_exit(
    entry: &setup_processes::ProcessIdentity,
    roots: &[ApprovedRoot],
) -> Result<(), AppError> {
    match setup_processes::force_exit(entry, roots, Duration::from_secs(5)) {
        Ok(ExitState::Exited) => Ok(()),
        _ => Err(unavailable("A verified BitNet process did not exit")),
    }
}

struct SettingsChange {
    path: PathBuf,
    previous_version: String,
    backup: SetupSettingsBackup,
    lock: Option<File>,
}

fn lock_settings(path: &Path) -> Result<Option<File>, AppError> {
    windows_setup::validate_settings_directory(path)?;
    let parent = path.parent().ok_or_else(invalid)?;
    if !parent.exists() {
        return Ok(None);
    }
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(FILE_SHARE_READ | windows_sys::Win32::Storage::FileSystem::FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(parent.join("engine.lock"))
        .map_err(|_| unavailable("Could not open the engine settings lock"))?;
    lock.try_lock_exclusive()
        .map_err(|_| unavailable("The engine is still using its settings"))?;
    Ok(Some(lock))
}

impl SettingsChange {
    fn prepare(path: PathBuf, previous_version: &str) -> Result<Self, AppError> {
        let lock = lock_settings(&path)?;
        let backup = prepare_setup_settings(&path, previous_version, APP_VERSION)?;
        Ok(Self {
            path,
            previous_version: previous_version.to_owned(),
            backup,
            lock,
        })
    }

    fn restore(self) -> Result<(), AppError> {
        let _lock = match self.lock {
            Some(lock) => Some(lock),
            None => lock_settings(&self.path)?,
        };
        self.backup.restore()
    }

    fn finish(&self) -> Result<(), AppError> {
        mark_setup_settings_complete(&self.path, &self.previous_version, APP_VERSION)
    }
}

async fn rollback_package(
    expected: Package,
    old: Option<&PreviousPackage>,
    attempted: &VerifiedPackage,
) -> Result<(), AppError> {
    // Never treat a pre-existing component with no trusted source as a fresh install.
    let old = old
        .map(|source| {
            source
                .usable
                .as_ref()
                .ok_or_else(|| unavailable("No matching rollback MSI for this component"))
        })
        .transpose()?;
    match (setup_probe::product(expected)?, old) {
        (Some(current), Some(previous))
            if current
                .code
                .eq_ignore_ascii_case(&previous.identity.product) =>
        {
            // Reapply the verified old source, including after an interrupted same-version repair.
            windows_setup::install(previous, InstallOperation::Repair).await
        }
        (_, Some(previous)) => windows_setup::install(previous, InstallOperation::Rollback).await,
        (Some(current), None)
            if current
                .code
                .eq_ignore_ascii_case(&attempted.identity.product) =>
        {
            windows_setup::uninstall(&current.code, payload(expected)).await
        }
        (None, None) => Ok(()),
        _ => Err(unavailable("The installed package changed during rollback")),
    }?;
    if let Some(previous) = old {
        verify_product(expected, previous)?;
        previous.verify_restored_executables(&expected.directory()?)
    } else if setup_probe::product(expected)?.is_none() {
        Ok(())
    } else {
        Err(unavailable(
            "Windows Installer did not remove the attempted BitNet product",
        ))
    }
}

fn service_source(inventory: &Inventory) -> Result<Option<PathBuf>, AppError> {
    Ok(inventory
        .client()
        .map(|entry| entry.package.directory())
        .transpose()?
        .map(|dir| dir.join(r"packages\Service.msi")))
}

fn setup_stage() -> Result<SetupStage, AppError> {
    SetupStage::new(if bitnet_platform::service::is_admin() {
        Scope::System
    } else {
        Scope::User
    })
}

struct SetupTrace(Option<File>);

impl SetupTrace {
    fn open() -> Self {
        let file = windows_setup::msi_log_directory().ok().and_then(|dir| {
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(dir.join(format!(
                    "setup-{}-{}.jsonl",
                    bitnet_core::now_ms(),
                    std::process::id()
                )))
                .ok()
        });
        Self(file)
    }

    fn event(&mut self, phase: &str, details: serde_json::Value) {
        use std::io::Write;
        if let Some(file) = &mut self.0 {
            let value = serde_json::json!({
                "at": bitnet_core::now_secs(), "phase": phase, "setup_version": APP_VERSION,
                "pid": std::process::id(), "service": bitnet_platform::service::status(), "details": details
            });
            let _ = serde_json::to_writer(&mut *file, &value);
            let _ = file.write_all(b"\n");
            let _ = file.flush();
        }
    }
}

async fn apply(
    mode: Mode,
    inventory: &Inventory,
    consent: Option<&str>,
) -> Result<Warnings, AppError> {
    let mut trace = SetupTrace::open();
    let outcome = apply_transaction(mode, inventory, consent, &mut trace).await;
    match &outcome {
        Ok(warnings) => trace.event("complete", serde_json::json!({"warnings": warnings.0})),
        Err(error) => trace.event(
            "failed",
            serde_json::json!({"error_code": error.code, "message": error.message}),
        ),
    }
    outcome
}

async fn apply_transaction(
    mode: Mode,
    inventory: &Inventory,
    consent: Option<&str>,
    trace: &mut SetupTrace,
) -> Result<Warnings, AppError> {
    inventory.validate_upgrade(mode.value())?;
    validate_consent(mode, inventory, consent)?;
    let roots = roots(inventory)?;
    let client = mode.client();
    let system = mode == Mode::Machine;
    if system && !bitnet_platform::service::is_admin() {
        return Err(AppError::new(
            ErrorCode::PermissionDenied,
            "System setup requires an elevated administrator token",
        ));
    }
    let stage = setup_stage()?;
    let _handoff = bitnet_runtime::maintenance::HandoffLock::acquire()?;
    let start_system = system && (inventory.client().is_some() || inventory.system.is_some());
    trace.event("preflight", serde_json::json!({
        "mode": mode.value(), "elevated": bitnet_platform::service::is_admin(),
        "original_service_running": inventory.service.running, "start_service_after_install": start_system,
        "client_pids": inventory.processes.verified.iter().filter(|p| p.root == RootKind::Client)
            .map(|p| p.pid).collect::<Vec<_>>(),
    }));
    let mut warnings = Warnings::default();
    let new_client = stage.next(payload(client))?;
    check_package(&new_client, client)?;
    let old_client_entry = if system {
        inventory.machine.as_ref()
    } else {
        inventory.user.as_ref()
    };
    let old_client = previous(
        &stage,
        old_client_entry,
        None,
        Some(&new_client),
        &mut warnings,
    )?;
    let legacy_entry = if system {
        inventory.user.as_ref()
    } else {
        None
    };
    let previous_legacy = previous(&stage, legacy_entry, None, None, &mut warnings)?;
    let legacy_startup = legacy_entry
        .map(|_| UserStartup::read(&Package::User.directory()?))
        .transpose()?;
    let new_service = if system {
        let msi = stage.next(Payload::Service)?;
        check_package(&msi, Package::Service)?;
        Some(msi)
    } else {
        None
    };
    let service_source = service_source(inventory)?;
    let old_service = if system {
        previous(
            &stage,
            inventory.system.as_ref(),
            service_source.as_deref(),
            new_service.as_ref(),
            &mut warnings,
        )?
    } else {
        None
    };

    let start_policy = if system && inventory.system.is_some() {
        ServiceStartup::read()?
    } else {
        ServiceStartup::chosen(false)
    };

    let mut changes = Changes::default();
    let mut service_config = None;
    // Staging and signature checks can take long enough for another
    // deployment or a service restart. Recheck before closing any client.
    let fresh = setup_probe::inventory()?;
    fresh.validate_upgrade(mode.value())?;
    validate_consent(mode, &fresh, consent)?;
    setup_msi::check()?;
    if let Err(error) = close_clients(&fresh, &roots).await {
        trace.event(
            "client_shutdown_failed",
            serde_json::json!({"error_code": error.code, "message": error.message}),
        );
        return Err(error);
    }
    trace.event("clients_stopped", serde_json::json!({}));
    let client_dir = Package::User.directory()?;
    let path = client_dir
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| unavailable("Could not find the user's BitNet data directory"))?
        .join(r"BitNet\settings.json");
    let previous_version = inventory.client().map_or("", |entry| &entry.version);
    let user_config = SettingsChange::prepare(path, previous_version)?;

    let apply_result = async {
        if let Some(package) = &new_service {
            if inventory.system.is_some() {
                stop_system_service(&roots).await?;
                trace.event("service_stopped", serde_json::json!({}));
            }
            let path = windows_setup::service_data_directory()?.join("settings.json");
            let previous_version = inventory.system.as_ref().map_or("", |entry| &entry.version);
            service_config = Some(SettingsChange::prepare(path, previous_version)?);
            Changes::record(
                &mut changes.service,
                windows_setup::install(package, operation(package, inventory.system.as_ref()))
                    .await,
            )?;
            verify_installed(Package::Service, package)?;
            windows_setup::set_service_recovery()?;
            trace.event("service_payload_verified", serde_json::json!({}));
        }
        Changes::record(
            &mut changes.client,
            windows_setup::install(&new_client, operation(&new_client, old_client_entry)).await,
        )?;
        verify_installed(client, &new_client)?;
        trace.event("client_payload_verified", serde_json::json!({}));
        if let Some(legacy) = legacy_entry {
            Changes::record(
                &mut changes.legacy,
                windows_setup::uninstall(&legacy.code, Payload::Personal).await,
            )?;
            if setup_probe::product(Package::User)?.is_some() {
                return Err(unavailable(
                    "The previous per-user BitNet registration remains",
                ));
            }
            if let Some(startup) = legacy_startup {
                startup.move_to(&client.directory()?, false)?;
            }
        }
        // Neither the service nor the personal engine may load a mixed
        // generation while Windows Installer replaces client files.
        let installed_roots = self::roots(&setup_probe::inventory()?)?;
        verify_clients_closed(&installed_roots)?;
        if system {
            if let Some(settings) = &mut service_config {
                settings.lock = None;
            }
            start_policy.restore(start_system).await?;
            if start_system {
                verify_service().await?;
                trace.event("service_ready", serde_json::json!({}));
            }
        }
        // Last transaction step. If it fails the previous login item still
        // targets the original installation after rollback.
        if old_client_entry.is_some() {
            windows_setup::retarget_engine_startup(&client.directory()?)?;
        }
        Ok(())
    }
    .await;

    if let Err(error) = apply_result {
        trace.event(
            "rollback_started",
            serde_json::json!({"error_code": error.code, "message": error.message}),
        );
        let mut recovery = Recovery::default();
        if changes.service && bitnet_platform::service::status().running {
            recovery.record(
                "stop replacement service",
                windows_setup::set_service_running(false).await,
            );
        }
        if let Some(settings) = service_config {
            recovery.record("system settings", settings.restore());
        }
        recovery.record("user settings", user_config.restore());
        if changes.legacy {
            let result = match previous_legacy.as_ref().and_then(|p| p.usable.as_ref()) {
                Some(old) => windows_setup::install(old, InstallOperation::Rollback).await,
                None => Err(unavailable("No matching per-user rollback MSI")),
            };
            recovery.record("per-user MSI", result);
            if let Some(startup) = legacy_startup {
                recovery.record(
                    "per-user startup",
                    Package::User
                        .directory()
                        .and_then(|root| startup.move_to(&root, true)),
                );
            }
        }
        if changes.client {
            recovery.record(
                "client MSI",
                rollback_package(client, old_client.as_ref(), &new_client).await,
            );
        }
        if let Some(package) = &new_service {
            if changes.service {
                recovery.record(
                    "service MSI",
                    rollback_package(Package::Service, old_service.as_ref(), package).await,
                );
            }
            if inventory.system.is_some() {
                if changes.service {
                    recovery.record(
                        "service recovery policy",
                        windows_setup::set_service_recovery(),
                    );
                }
                // The service may have been stopped before MSI rejected this
                // transaction. Restore its original state even in that case.
                recovery.record(
                    "service state",
                    start_policy.restore(inventory.service.running).await,
                );
            }
        }
        let complete = recovery.complete();
        let failure = recovery.finish(error, stage.recovery_directory());
        if !complete {
            stage.retain_for_recovery();
        }
        return Err(failure);
    }
    for settings in service_config.iter().chain([&user_config]) {
        if settings.backup.archived_interrupted_install() {
            warnings.0 |= Warnings::SETTINGS;
        }
        settings.finish().map_err(|_| unavailable(
            "BitNet was installed but its previous settings backup could not be marked for automatic cleanup",
        ))?;
    }
    stage.cache_current(payload(client), &new_client)?;
    if let Some(package) = &new_service {
        stage.cache_current(Payload::Service, package)?;
    }
    if start_system {
        if !bitnet_platform::service::status().running {
            trace.event("service_restart_required", serde_json::json!({}));
            start_policy.restore(true).await?;
        }
        verify_service().await?;
    }
    Ok(warnings)
}

fn verify_installed(package: Package, expected: &VerifiedPackage) -> Result<(), AppError> {
    verify_product(package, expected)?;
    expected.verify_installed_executables(&package.directory()?)
}

fn verify_product(package: Package, expected: &VerifiedPackage) -> Result<(), AppError> {
    if setup_probe::product(package)?.is_some_and(|installed| {
        installed
            .code
            .eq_ignore_ascii_case(&expected.identity.product)
            && installed.version == expected.identity.version
    }) {
        Ok(())
    } else {
        Err(unavailable(
            "Windows Installer did not register the expected BitNet product",
        ))
    }
}

async fn verify_service() -> Result<(), AppError> {
    let client = Client::exact(Scope::System);
    let mut reason = "The system service is not running";
    let ready = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let status = bitnet_platform::service::status();
            reason = if !status.running || status.detail.is_some() {
                "The system service is not running"
            } else {
                match client.status().await {
                    Err(_) => "The system service IPC is unavailable",
                    Ok(snapshot)
                        if snapshot.app_version != APP_VERSION
                            || snapshot.scope != Scope::System =>
                    {
                        "The system service is running an unexpected version or scope"
                    }
                    Ok(_) => match client.command(Command::Diagnose).await {
                        Ok(ReplyData::Diagnostics(report)) => {
                            if report
                                .get("credential_store_available")
                                .and_then(serde_json::Value::as_bool)
                                != Some(true)
                            {
                                "The system service cannot read its credential store"
                            } else if report
                                .get("history_available")
                                .and_then(serde_json::Value::as_bool)
                                != Some(true)
                            {
                                "The system service cannot read its history database"
                            } else {
                                break;
                            }
                        }
                        _ => "The system service data availability could not be checked",
                    },
                }
            };
            tokio::time::sleep(Duration::from_millis(180)).await;
        }
    })
    .await;
    ready.map_err(|_| unavailable(reason))
}

async fn finish(mode: Mode, options: Finish, inventory: &Inventory) -> Result<(), AppError> {
    let client = match mode {
        Mode::Personal => inventory.user.as_ref(),
        Mode::Machine => inventory.machine.as_ref(),
    }
    .ok_or_else(|| unavailable("Setup could not verify the installed BitNet client"))?;
    if setup_probe::version(&client.version)? != setup_probe::version(APP_VERSION)? {
        return Err(unavailable(
            "Setup could not verify the installed BitNet version",
        ));
    }
    if options.desktop {
        windows_setup::add_desktop_shortcut(&client.code, payload(client.package)).await?;
    }
    if !options.upgrade {
        match mode {
            Mode::Machine if options.autostart || options.start_service => {
                if !bitnet_platform::service::is_admin() {
                    return Err(invalid());
                }
                ServiceStartup::chosen(options.autostart).apply()?;
                if options.start_service {
                    windows_setup::set_service_running(true).await?;
                    verify_service().await?;
                }
            }
            Mode::Machine => {}
            Mode::Personal => {
                windows_setup::update_personal_desktop_preferences(
                    &Package::User.directory()?,
                    options.autostart,
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_initiator_opens_once_only_after_successful_finish() {
        for launch in [false, true] {
            for worker in [false, true] {
                let mut opened = 0;
                let result = complete(Ok(Warnings::default()), launch, worker, || {
                    opened += 1;
                    Ok(())
                })
                .unwrap();
                assert_eq!(opened, i32::from(launch && !worker));
                assert_eq!(result.0, 0);
            }
        }
        assert!(complete(Err(invalid()), true, false, || panic!("failed finish")).is_err());
    }

    #[test]
    fn failed_open_is_distinct_from_msi_failure_and_window_timeout() {
        for (error, flag) in [
            (io::ErrorKind::NotFound, Warnings::OPEN_FAILED),
            (io::ErrorKind::TimedOut, Warnings::WINDOW_TIMEOUT),
        ] {
            let result =
                complete(Ok(Warnings::default()), true, false, || Err(error.into())).unwrap();
            assert_eq!(result.0, flag);
            assert!(Warnings::from_worker(Warnings::WORKER_BASE | flag).is_none());
        }
    }

    #[test]
    fn setup_worker_status_keeps_failures_separate_from_completion_warnings() {
        for flags in 1..=15 {
            assert_eq!(
                Warnings::from_worker(Warnings::WORKER_BASE | flags),
                Some(Warnings(flags))
            );
        }
        assert_eq!(Warnings::from_worker(0), Some(Warnings::default()));
        for code in [
            1,
            3,
            9,
            10,
            101,
            1603,
            1618,
            3010,
            0xc0000409,
            Warnings::WORKER_BASE,
            Warnings::WORKER_BASE | 16,
        ] {
            assert_eq!(Warnings::from_worker(code), None);
        }
    }

    #[test]
    fn elevated_diagnostics_are_bounded_and_support_localized_paths() {
        let directory =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/maintenance-tests");
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("worker-message-{}.txt", std::process::id()));
        for message in [
            "",
            "MSI 1618 (Service.msi, install). Log: 日志",
            &"a".repeat(4097),
        ] {
            std::fs::write(&path, message).unwrap();
            assert_eq!(
                worker_message(&path).as_deref(),
                (1..=4096).contains(&message.len()).then_some(message)
            );
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn setup_localized_errors_cross_the_nsis_pipe_as_ascii() {
        let message = "上一轮安装的设置备份仍在保留，请先完成或恢复上一轮安装";
        assert_eq!(error_text(&[], message), message);
        let text = error_text(&["--nsis".into()], message);
        assert!(text.is_ascii());
        let payload = text.strip_prefix("U16:").unwrap();
        let words = (0..payload.len())
            .step_by(4)
            .map(|i| u16::from_str_radix(&payload[i..i + 4], 16).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(String::from_utf16(&words).unwrap(), message);
    }

    #[test]
    fn removal_requires_explicit_interactive_consent() {
        let revision = "1".repeat(64);
        for flags in [
            vec!["--interactive"],
            vec!["--consent", &revision],
            vec!["--consent", "not-a-revision", "--interactive"],
            vec![
                "--consent",
                &revision,
                "--product",
                "other",
                "--interactive",
            ],
        ] {
            let args = ["--mode", "user"]
                .into_iter()
                .chain(flags)
                .map(String::from)
                .collect::<Vec<_>>();
            assert_eq!(
                dispatch("setup-remove", &args).unwrap_err().code,
                ErrorCode::InvalidInput
            );
        }
    }

    #[test]
    fn setup_inputs_remain_closed_before_installation() {
        for flags in [
            vec!["--mode", "machine"],
            vec!["--mode", "user", "--consent", "123"],
            vec!["--mode", "service", "--path", r"C:\other.msi"],
        ] {
            let args = flags.into_iter().map(String::from).collect::<Vec<_>>();
            assert_eq!(
                dispatch("setup-install", &args).unwrap_err().code,
                ErrorCode::InvalidInput
            );
        }
    }

    #[test]
    fn only_desktop_choice_is_accepted_on_upgrade_finish() {
        let args = [
            "--mode",
            "service",
            "--desktop",
            "1",
            "--launch",
            "0",
            "--autostart",
            "1",
            "--start-service",
            "0",
            "--upgrade",
        ]
        .map(String::from);
        assert_eq!(
            dispatch("setup-finish", &args).unwrap_err().code,
            ErrorCode::InvalidInput
        );
    }
}
