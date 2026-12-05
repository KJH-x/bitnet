use super::{
    setup_probe::{self, approved_roots, unavailable, Inventory, Package, Product},
    setup_processes::{self, ApprovedRoot, ExitState, Role, RootKind},
};
use bitnet_core::{AppError, Command, ErrorCode, Scope, APP_VERSION};
use bitnet_runtime::{
    client::Client,
    maintenance::windows_setup::{
        self, InstallOperation, Payload, ServiceStartup, SetupStage, UserStartup, VerifiedPackage,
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
    Finish(Finish),
}

pub(super) fn parse_and_run(args: &[String]) -> Option<Result<(), AppError>> {
    let [scope, user, action, verb, options @ ..] = args else {
        return None;
    };
    if scope != "--scope"
        || user != "user"
        || action != "--action"
        || !matches!(verb.as_str(), "setup-install" | "setup-finish")
    {
        return None;
    }
    Some(dispatch(verb, options))
}

fn invalid() -> AppError {
    AppError::new(ErrorCode::InvalidInput, "Invalid setup options")
}

fn dispatch(verb: &str, args: &[String]) -> Result<(), AppError> {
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
    let current = setup_probe::inventory()?;
    if caller_revision.is_some_and(|expected| session_revision(&current) != expected) {
        return Err(AppError::new(
            ErrorCode::PermissionDenied,
            "Setup elevation must preserve the original Windows user and session",
        ));
    }
    let needs_admin = match &operation {
        Operation::Install { consent } => mode == Mode::Machine || consent.is_some(),
        Operation::Finish(options) => {
            mode == Mode::Machine && (options.desktop || options.autostart || options.start_service)
        }
    };
    if needs_admin && !bitnet_platform::service::is_admin() {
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
        let frontends = if matches!(operation, Operation::Install { .. }) {
            Some(current.processes.current_frontends(&roots(&current)?))
        } else {
            None
        };
        let installed = run_elevated(&command);
        if let Some(frontends) = frontends {
            let package = if installed.is_ok() {
                Some(mode.client())
            } else {
                registered_client().or_else(|| current.client().map(|entry| entry.package))
            };
            if let Some(package) = package {
                if let Err(error) = restore_frontends(frontends, package, installed.is_ok()) {
                    installed?;
                    return Err(error);
                }
            }
        }
        if installed.is_ok() {
            if let Operation::Finish(options) = operation {
                if options.launch {
                    start_gui(mode)?;
                }
            }
        }
        return installed;
    }

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| unavailable("Could not create the Windows setup runtime"))?;
    match operation {
        Operation::Install { consent } => {
            let do_restore = !elevated_worker && !bitnet_platform::service::is_admin();
            let state = do_restore
                .then(|| roots(&current).map(|roots| current.processes.current_frontends(&roots)))
                .transpose()?;
            let package = current.client().map(|entry| entry.package);
            let result = runtime.block_on(apply(mode, current, consent.as_deref()));
            if let Some(state) = state {
                if let Some(package) = if result.is_ok() {
                    Some(mode.client())
                } else {
                    registered_client().or(package)
                } {
                    if let Err(error) = restore_frontends(state, package, result.is_ok()) {
                        result?;
                        return Err(error);
                    }
                }
            }
            result
        }
        Operation::Finish(options) => {
            runtime.block_on(finish(mode, options, &current))?;
            if options.launch && !elevated_worker && !bitnet_platform::service::is_admin() {
                start_gui(mode)?;
            }
            Ok(())
        }
    }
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

fn run_elevated(parts: &[&str]) -> Result<(), AppError> {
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
    if result != 0 {
        let message = std::fs::read_to_string(result_path)
            .ok()
            .filter(|error| error.len() <= 512 && !error.is_empty())
            .unwrap_or_else(|| "The authorized setup operation failed".to_owned());
        return Err(AppError::new(ErrorCode::Unavailable, message));
    }
    Ok(())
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

fn registered_client() -> Option<Package> {
    [Package::Machine, Package::User]
        .into_iter()
        .find(|package| setup_probe::product(*package).is_ok_and(|product| product.is_some()))
}

fn restore_frontends(
    state: setup_processes::FrontendState,
    package: Package,
    tray_can_show: bool,
) -> Result<(), AppError> {
    if !state.gui && !state.tray {
        return Ok(());
    }
    let root = ApprovedRoot::new(&package.directory()?, RootKind::Client)
        .map_err(|_| unavailable("Could not verify the desktop installation for restoration"))?;
    setup_processes::restore_current_frontends(&state, &root, tray_can_show)
        .map_err(|_| unavailable("Setup could not restore the previous desktop state"))
}

fn start_gui(mode: Mode) -> Result<(), AppError> {
    let executable = mode.client().directory()?.join("bitnet-tray.exe");
    std::process::Command::new(executable)
        .arg("--show")
        .spawn()
        .map(|_| ())
        .map_err(|_| unavailable("Setup could not open BitNet"))
}

fn payload(package: Package) -> Payload {
    match package {
        Package::User => Payload::Personal,
        Package::Machine => Payload::Machine,
        Package::Service => Payload::Service,
    }
}

fn check_package(
    package: &VerifiedPackage,
    expected: Package,
    previous: Option<&Product>,
) -> Result<(), AppError> {
    let id = &package.identity;
    let matches = id.family.eq_ignore_ascii_case(expected.family())
        && match previous {
            Some(old) => {
                id.product.eq_ignore_ascii_case(&old.code)
                    && setup_probe::version(&id.version)? == setup_probe::version(&old.version)?
            }
            None => setup_probe::version(&id.version)? == setup_probe::version(APP_VERSION)?,
        };
    if !matches {
        return Err(AppError::new(
            ErrorCode::PermissionDenied,
            "The signed MSI does not match the expected BitNet product or version",
        ));
    }
    Ok(())
}

fn previous(
    stage: &SetupStage,
    installed: Option<&Product>,
    fallback: Option<&Path>,
) -> Result<Option<VerifiedPackage>, AppError> {
    installed
        .map(|entry| {
            let saved = stage.previous(payload(entry.package), fallback)?;
            check_package(&saved, entry.package, Some(entry))?;
            Ok(saved)
        })
        .transpose()
}

fn operation(
    package: &VerifiedPackage,
    installed: Option<&Product>,
    service: bool,
) -> InstallOperation {
    if installed.is_some_and(|old| package.identity.product.eq_ignore_ascii_case(&old.code)) {
        InstallOperation::Repair {
            defer_service_start: service,
        }
    } else {
        InstallOperation::Install {
            defer_service_start: service,
        }
    }
}

fn validate_consent(
    mode: Mode,
    inventory: &Inventory,
    consent: Option<&str>,
) -> Result<(), AppError> {
    if inventory.processes.verified.iter().any(|entry| {
        entry.root == RootKind::Client
            && matches!(entry.role, Role::Gui | Role::Tray)
            && (entry.session != inventory.processes.current_session
                || entry.user_sid != inventory.processes.current_user_sid)
    }) {
        return Err(unavailable(
            "BitNet is open in another Windows session. Setup cannot restore that desktop session after closing it",
        ));
    }
    if ((mode == Mode::Machine && inventory.service.running)
        || inventory
            .processes
            .verified
            .iter()
            .any(|entry| entry.root == RootKind::Client))
        && !consent.is_some_and(|revision| {
            inventory
                .process_revision()
                .is_ok_and(|actual| revision == actual)
        })
    {
        return Err(AppError::new(
            ErrorCode::Busy,
            "BitNet processes changed. Reopen Setup and approve the current process list",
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
    for entry in clients
        .iter()
        .filter(|entry| matches!(entry.role, Role::Gui | Role::Tray))
    {
        let exited = setup_processes::request_exit(entry, roots, Duration::from_secs(5))
            .map_err(|_| unavailable("Could not request a verified BitNet process to exit"))?;
        if exited == ExitState::Exited {
            continue;
        }
        force_exit(entry, roots)?;
    }
    for entry in clients
        .into_iter()
        .filter(|entry| !matches!(entry.role, Role::Gui | Role::Tray))
    {
        if entry.role == Role::Engine
            && entry.session == inventory.processes.current_session
            && entry.user_sid == inventory.processes.current_user_sid
        {
            let _ = Client::exact(Scope::User).command(Command::Shutdown).await;
        }
        let departed = setup_processes::await_exit(entry, roots, Duration::from_secs(3))
            .map_err(|_| unavailable("Could not wait for a verified BitNet process"))?;
        if departed == ExitState::Exited {
            continue;
        }
        force_exit(entry, roots)?;
    }
    let current = setup_processes::snapshot(roots)
        .map_err(|_| unavailable("Could not confirm release of the BitNet client files"))?;
    if current
        .verified
        .iter()
        .any(|item| item.root == RootKind::Client)
    {
        return Err(unavailable(
            "A new BitNet client process appeared during maintenance. Reopen Setup",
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
    old: Option<&VerifiedPackage>,
    attempted: &VerifiedPackage,
) -> Result<(), AppError> {
    match (setup_probe::product(expected)?, old) {
        (Some(current), Some(previous))
            if current
                .code
                .eq_ignore_ascii_case(&previous.identity.product) =>
        {
            // Reapply the verified old source, including after an interrupted same-version repair.
            windows_setup::install(
                previous,
                InstallOperation::Repair {
                    defer_service_start: false,
                },
            )
            .await
        }
        (_, Some(previous)) => windows_setup::install(previous, InstallOperation::Rollback).await,
        (Some(current), None)
            if current
                .code
                .eq_ignore_ascii_case(&attempted.identity.product) =>
        {
            windows_setup::uninstall(&current.code).await
        }
        (None, None) => Ok(()),
        _ => Err(unavailable("The installed package changed during rollback")),
    }?;
    if let Some(previous) = old {
        verify_installed(expected, previous)
    } else if setup_probe::product(expected)?.is_none() {
        Ok(())
    } else {
        Err(unavailable(
            "Windows Installer did not remove the attempted BitNet product",
        ))
    }
}

async fn apply(mode: Mode, inventory: Inventory, consent: Option<&str>) -> Result<(), AppError> {
    inventory.validate_upgrade(mode.value())?;
    validate_consent(mode, &inventory, consent)?;
    let roots = roots(&inventory)?;
    let client = mode.client();
    let system = mode == Mode::Machine;
    let scope = if bitnet_platform::service::is_admin() {
        Scope::System
    } else {
        Scope::User
    };
    let stage = SetupStage::new(scope)?;
    let new_client = stage.next(payload(client))?;
    check_package(&new_client, client, None)?;
    let old_client_entry = if system {
        inventory.machine.as_ref()
    } else {
        inventory.user.as_ref()
    };
    let old_client = previous(&stage, old_client_entry, None)?;
    let legacy_entry = if system {
        inventory.user.as_ref()
    } else {
        None
    };
    let previous_legacy = previous(&stage, legacy_entry, None)?;
    let legacy_startup = legacy_entry.map(|_| UserStartup::read()).transpose()?;
    let new_service = if system {
        let msi = stage.next(Payload::Service)?;
        check_package(&msi, Package::Service, None)?;
        Some(msi)
    } else {
        None
    };
    let service_source = inventory
        .client()
        .map(|entry| entry.package.directory())
        .transpose()?
        .map(|dir| dir.join(r"packages\Service.msi"));
    let old_service = if system {
        previous(&stage, inventory.system.as_ref(), service_source.as_deref())?
    } else {
        None
    };

    let start_policy = if system && inventory.system.is_some() {
        ServiceStartup::read()?
    } else {
        ServiceStartup::chosen(false)
    };

    let mut service_touched = false;
    let mut client_touched = false;
    let mut removed_legacy = false;
    let mut service_config = None;
    let mut user_config = None;
    let apply_result = async {
        if let Some(package) = &new_service {
            if inventory.service.running {
                windows_setup::set_service_running(false).await?;
            }
            let path = windows_setup::service_data_directory()?.join("settings.json");
            let previous_version = inventory.system.as_ref().map_or("", |entry| &entry.version);
            service_config = Some(SettingsChange::prepare(path, previous_version)?);
            service_touched = true;
            windows_setup::install(package, operation(package, inventory.system.as_ref(), true))
                .await?;
            verify_installed(Package::Service, package)?;
            windows_setup::set_service_recovery()?;
            start_policy.apply()?;
            if inventory.service.running {
                if let Some(settings) = &mut service_config {
                    settings.lock = None;
                }
                windows_setup::set_service_running(true).await?;
                verify_service().await?;
            }
        }
        close_clients(&inventory, &roots).await?;
        let client_dir = Package::User.directory()?;
        let path = client_dir
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| unavailable("Could not find the user's BitNet data directory"))?
            .join(r"BitNet\settings.json");
        let previous_version = inventory.client().map_or("", |entry| &entry.version);
        user_config = Some(SettingsChange::prepare(path, previous_version)?);

        client_touched = true;
        windows_setup::install(&new_client, operation(&new_client, old_client_entry, false))
            .await?;
        verify_installed(client, &new_client)?;
        if let Some(legacy) = legacy_entry {
            removed_legacy = true;
            windows_setup::uninstall(&legacy.code).await?;
            if setup_probe::product(Package::User)?.is_some() {
                return Err(unavailable(
                    "The previous per-user BitNet registration remains",
                ));
            }
            if let Some(startup) = legacy_startup {
                startup.move_to(&client.directory()?)?;
            }
        }
        Ok(())
    }
    .await;

    if let Err(error) = apply_result {
        let mut recovered = true;
        if system && bitnet_platform::service::status().running {
            recovered &= windows_setup::set_service_running(false).await.is_ok();
        }
        for settings in [service_config, user_config].into_iter().flatten() {
            recovered &= settings.restore().is_ok();
        }
        if removed_legacy {
            if let Some(old) = &previous_legacy {
                recovered &= windows_setup::install(old, InstallOperation::Rollback)
                    .await
                    .is_ok();
            }
            if let (Some(startup), Ok(root)) = (legacy_startup, Package::User.directory()) {
                recovered &= startup.move_to(&root).is_ok();
            }
        }
        if client_touched {
            recovered &= rollback_package(client, old_client.as_ref(), &new_client)
                .await
                .is_ok();
        }
        if let Some(package) = &new_service {
            if service_touched {
                recovered &= rollback_package(Package::Service, old_service.as_ref(), package)
                    .await
                    .is_ok();
            }
            if inventory.system.is_some() {
                recovered &= start_policy.apply().is_ok();
                if inventory.service.running {
                    recovered &= windows_setup::set_service_running(true).await.is_ok();
                } else if bitnet_platform::service::status().running {
                    recovered &= windows_setup::set_service_running(false).await.is_ok();
                }
            }
        }
        if recovered {
            return Err(error);
        }
        stage.retain_for_recovery();
        return Err(unavailable(
            "Setup could not verify complete rollback. Recovery packages remain in the protected BitNet maintenance directory",
        ));
    }
    for settings in [&service_config, &user_config].into_iter().flatten() {
        settings.finish().map_err(|_| unavailable(
            "BitNet was installed but its previous settings backup could not be marked for automatic cleanup",
        ))?;
    }
    stage.cache_current(payload(client), &new_client)?;
    if let Some(package) = &new_service {
        stage.cache_current(Payload::Service, package)?;
    }
    Ok(())
}

fn verify_installed(package: Package, expected: &VerifiedPackage) -> Result<(), AppError> {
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
    let ready = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            if client.status().await.is_ok_and(|snapshot| {
                snapshot.app_version == APP_VERSION && snapshot.scope == Scope::System
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(180)).await;
        }
    })
    .await;
    ready.map_err(|_| unavailable("The updated background service did not take over"))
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
        windows_setup::add_desktop_shortcut(&client.code).await?;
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
