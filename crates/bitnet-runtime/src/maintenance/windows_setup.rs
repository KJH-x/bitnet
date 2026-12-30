use super::{
    change_windows_service_state, configure_windows_recovery, copy_bounded, err, program_data,
    reject_links, run_exit_code, secure_directory, sibling, system_plan, updates, wide,
    windows_autostart, Plan, Staging,
};
use bitnet_core::{AppError, ErrorCode, Scope};
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS},
    Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH},
    System::{
        ApplicationInstallationAndServicing::{
            MsiCloseHandle, MsiDatabaseOpenViewW, MsiGetFileHashW, MsiOpenDatabaseW,
            MsiRecordGetInteger, MsiRecordGetStringW, MsiRecordIsNull, MsiViewExecute,
            MsiViewFetch, MSIFILEHASHINFO,
        },
        Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ},
        Services::*,
    },
};

struct MsiHandle(u32);

impl Drop for MsiHandle {
    fn drop(&mut self) {
        unsafe { MsiCloseHandle(self.0) };
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageIdentity {
    pub family: String,
    pub product: String,
    pub version: String,
}

#[derive(Clone, Copy, Debug)]
pub enum Payload {
    Personal,
    Machine,
    Service,
}

impl Payload {
    fn filename(self) -> &'static str {
        match self {
            Self::Personal => "Client.msi",
            Self::Machine => "ClientMachine.msi",
            Self::Service => "Service.msi",
        }
    }
}

fn failed(message: &'static str) -> AppError {
    err(ErrorCode::Unavailable, message)
}

fn msi_value(database: &MsiHandle, statement: &str) -> Result<String, AppError> {
    msi_optional_value(database, statement)?.ok_or_else(|| failed("Missing BitNet MSI property"))
}

fn msi_optional_value(database: &MsiHandle, statement: &str) -> Result<Option<String>, AppError> {
    let statement = wide(statement);
    let mut view = MsiHandle(0);
    let mut record = MsiHandle(0);
    unsafe {
        if MsiDatabaseOpenViewW(database.0, statement.as_ptr(), &mut view.0) != ERROR_SUCCESS
            || MsiViewExecute(view.0, 0) != ERROR_SUCCESS
        {
            return Err(failed("Could not read a BitNet MSI property"));
        }
        match MsiViewFetch(view.0, &mut record.0) {
            ERROR_NO_MORE_ITEMS => return Ok(None),
            ERROR_SUCCESS => {}
            _ => return Err(failed("Could not read a BitNet MSI property")),
        }
        // Seven filename:SHA256 pairs plus separators fit in this bounded buffer.
        let mut value = [0; 1024];
        let mut length = value.len() as u32;
        if MsiRecordGetStringW(record.0, 1, value.as_mut_ptr(), &mut length) != ERROR_SUCCESS {
            return Err(failed("A BitNet MSI property is invalid"));
        }
        Ok(Some(String::from_utf16_lossy(&value[..length as usize])))
    }
}

fn package_identity(path: &Path) -> Result<PackageIdentity, AppError> {
    let path = wide(path);
    let mut database = MsiHandle(0);
    if unsafe { MsiOpenDatabaseW(path.as_ptr(), ptr::null(), &mut database.0) } != ERROR_SUCCESS {
        return Err(failed("Could not open a BitNet MSI database"));
    }
    Ok(PackageIdentity {
        family: msi_value(
            &database,
            "SELECT `Value` FROM `Property` WHERE `Property`='UpgradeCode'",
        )?,
        product: msi_value(
            &database,
            "SELECT `Value` FROM `Property` WHERE `Property`='ProductCode'",
        )?,
        version: msi_value(
            &database,
            "SELECT `Value` FROM `Property` WHERE `Property`='ProductVersion'",
        )?,
    })
}

pub struct SetupStage(Staging, Scope);
#[derive(Clone)]
pub struct VerifiedPackage {
    path: PathBuf,
    payload: Payload,
    pub identity: PackageIdentity,
}

fn verify_executable_hashes(
    directory: &Path,
    required: &[&str],
    entries: &str,
) -> Result<(), AppError> {
    let mut pending = required.to_vec();
    let invalid = || failed("Invalid executable hash list in verified MSI");
    for entry in entries.split(',') {
        let (name, expected) = entry.split_once(':').ok_or_else(invalid)?;
        let index = pending
            .iter()
            .position(|&file| file == name)
            .ok_or_else(invalid)?;
        let file = pending.swap_remove(index);
        if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let (_, actual) = updates::hash_file(&directory.join(file))?;
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(AppError::new(
                ErrorCode::Unavailable,
                format!("Installed executable differs from verified MSI: {file}"),
            ));
        }
    }
    if !pending.is_empty() {
        return Err(invalid());
    }
    Ok(())
}

// Only a rollback to a verified pre-rename package or retargeting a
// standard login item uses the previous engine filename.
pub(super) const PREVIOUS_ENGINE: &str = "bitengine.exe";

fn required_executables(payload: Payload, previous: bool) -> &'static [&'static str] {
    const CURRENT: &[&str] = &[
        "bitnet-engine.exe",
        "bitnet-maint.exe",
        "bitnet-gui.exe",
        "bitnet-tray.exe",
        "bitnet-cli.exe",
        "bitnet-tui.exe",
        "bitnet-web.exe",
    ];
    const PREVIOUS: &[&str] = &[
        PREVIOUS_ENGINE,
        "bitmaint.exe",
        "bitnet-gui.exe",
        "bitnet-tray.exe",
        "bitctl.exe",
        "bitnet-tui.exe",
        "bitnet-web.exe",
    ];
    let all = if previous { PREVIOUS } else { CURRENT };
    match payload {
        Payload::Service => &all[..2],
        Payload::Personal | Payload::Machine => all,
    }
}

impl VerifiedPackage {
    /// The signed MSI defines the expected hash of each executable.
    /// Check its payload after MSI completes, even on a same-version repair.
    pub fn verify_installed_executables(&self, directory: &Path) -> Result<(), AppError> {
        self.verify_payload(directory, false)
    }

    pub fn verify_restored_executables(&self, directory: &Path) -> Result<(), AppError> {
        self.verify_payload(directory, true)
    }

    fn verify_payload(&self, directory: &Path, rollback: bool) -> Result<(), AppError> {
        let mut database = MsiHandle(0);
        let path = wide(&self.path);
        if unsafe { MsiOpenDatabaseW(path.as_ptr(), ptr::null(), &mut database.0) } != ERROR_SUCCESS
        {
            return Err(failed("Could not open the verified MSI file table"));
        }
        let entries = msi_optional_value(
            &database,
            "SELECT `Value` FROM `Property` WHERE `Property`='BitNetExecutableHashes'",
        )?;
        // A signed rollback source selects one complete allowlist. Never
        // accept mixed generations, or accept old names on a new install.
        let previous = rollback
            && entries.as_ref().is_none_or(|hashes| {
                hashes.split(',').any(|entry| {
                    entry
                        .split_once(':')
                        .is_some_and(|(file, _)| file == PREVIOUS_ENGINE)
                })
            });
        let required = required_executables(self.payload, previous);
        if let Some(entries) = entries {
            return verify_executable_hashes(directory, required, &entries);
        }

        // Pre-version-resource MSIs use the standard unversioned-file table.
        let mut verified = vec![false; required.len()];
        let mut view = MsiHandle(0);
        let query = wide("SELECT `File`.`FileName`, `MsiFileHash`.`HashPart1`, `MsiFileHash`.`HashPart2`, `MsiFileHash`.`HashPart3`, `MsiFileHash`.`HashPart4` FROM `File`, `MsiFileHash` WHERE `File`.`File` = `MsiFileHash`.`File_`");
        if unsafe { MsiDatabaseOpenViewW(database.0, query.as_ptr(), &mut view.0) } != ERROR_SUCCESS
            || unsafe { MsiViewExecute(view.0, 0) } != ERROR_SUCCESS
        {
            return Err(failed("Could not read the verified MSI executable hashes"));
        }
        loop {
            let mut record = MsiHandle(0);
            match unsafe { MsiViewFetch(view.0, &mut record.0) } {
                ERROR_NO_MORE_ITEMS => break,
                ERROR_SUCCESS => {}
                _ => return Err(failed("Could not enumerate verified MSI files")),
            }
            let mut name = [0u16; 260];
            let mut length = name.len() as u32;
            if unsafe { MsiRecordGetStringW(record.0, 1, name.as_mut_ptr(), &mut length) }
                != ERROR_SUCCESS
            {
                return Err(failed("Invalid MSI file name"));
            }
            let name = String::from_utf16_lossy(&name[..length as usize]);
            let name = name.rsplit('|').next().unwrap_or(&name);
            let Some(index) = required
                .iter()
                .position(|expected| name.eq_ignore_ascii_case(expected))
            else {
                continue;
            };
            if verified[index]
                || (2..=5).any(|field| unsafe { MsiRecordIsNull(record.0, field) } != 0)
            {
                return Err(failed("Invalid or duplicate MSI executable hash"));
            }
            let expected =
                [2, 3, 4, 5].map(|field| unsafe { MsiRecordGetInteger(record.0, field) } as u32);
            let installed = directory.join(required[index]);
            reject_links(&installed)?;
            let mut hash = MSIFILEHASHINFO {
                dwFileHashInfoSize: std::mem::size_of::<MSIFILEHASHINFO>() as u32,
                dwData: [0; 4],
            };
            if unsafe { MsiGetFileHashW(wide(&installed).as_ptr(), 0, &mut hash) } != ERROR_SUCCESS
                || hash.dwData != expected
            {
                return Err(AppError::new(
                    ErrorCode::Unavailable,
                    format!(
                        "Installed executable differs from verified MSI: {}",
                        required[index]
                    ),
                ));
            }
            verified[index] = true;
        }
        if !verified.iter().all(|value| *value) {
            return Err(failed(
                "The verified MSI does not describe every required executable",
            ));
        }
        Ok(())
    }
}

/// An installed component may have only stale rollback sources. Keep this
/// distinct from a fresh install, whose rollback may uninstall the new MSI.
pub struct PreviousPackage {
    pub usable: Option<VerifiedPackage>,
    pub skipped_mismatch: bool,
}

impl PackageIdentity {
    fn matches(&self, expected: &Self) -> bool {
        self.family.eq_ignore_ascii_case(&expected.family)
            && self.product.eq_ignore_ascii_case(&expected.product)
            && self.version == expected.version
    }
}

fn choose_previous(
    sources: impl IntoIterator<Item = PathBuf>,
    expected: &PackageIdentity,
    replacement: Option<&VerifiedPackage>,
    mut stage: impl FnMut(usize, &Path) -> Result<Option<VerifiedPackage>, AppError>,
) -> Result<PreviousPackage, AppError> {
    let mut skipped_mismatch = false;
    for (index, path) in sources.into_iter().enumerate() {
        if let Some(package) = stage(index, &path)? {
            if package.identity.matches(expected) {
                return Ok(PreviousPackage {
                    usable: Some(package),
                    skipped_mismatch,
                });
            }
        }
        skipped_mismatch = true;
    }
    // A retry after the service MSI committed can reuse the verified incoming
    // MSI for that exact installed product even if setup-current is stale.
    let usable = replacement
        .filter(|msi| msi.identity.matches(expected))
        .cloned();
    if usable.is_none() && !skipped_mismatch {
        return Err(failed(
            "A signed previous BitNet MSI is missing from the rollback directory",
        ));
    }
    Ok(PreviousPackage {
        usable,
        skipped_mismatch,
    })
}

/// Older elevated personal installs only populated the administrator cache.
/// This is an elevation hint. SetupStage still verifies every selected source.
pub fn personal_rollback_available() -> Result<bool, AppError> {
    let name = Payload::Personal.filename();
    Ok([
        sibling(&format!("rollback/{name}"))?,
        bitnet_platform::paths(Scope::User)?
            .data_dir
            .join("maintenance/setup-current")
            .join(name),
    ]
    .iter()
    .any(|p| p.is_file() && p.with_extension("msi.minisig").is_file()))
}

impl SetupStage {
    pub fn new(scope: Scope) -> Result<Self, AppError> {
        Staging::new(scope).map(|stage| Self(stage, scope))
    }

    pub fn recovery_directory(&self) -> &Path {
        &self.0.directory
    }

    pub fn retain_for_recovery(mut self) {
        self.0.retain = true;
    }

    /// Only fixed names from the isolated setup bundle are accepted. Rollback
    /// material is verified by the build's existing offline trust root.
    pub fn next(&self, payload: Payload) -> Result<VerifiedPackage, AppError> {
        let source = sibling(payload.filename())?;
        self.stage(payload, &source, &format!("new-{}", payload.filename()))?
            .ok_or_else(|| {
                err(
                    ErrorCode::PermissionDenied,
                    "The incoming BitNet MSI failed signature verification. Download Setup again.",
                )
            })
    }

    pub fn previous(
        &self,
        payload: Payload,
        fallback: Option<&Path>,
        expected: &PackageIdentity,
        replacement: Option<&VerifiedPackage>,
    ) -> Result<PreviousPackage, AppError> {
        let bundled = sibling(&format!("rollback/{}", payload.filename()))?;
        let cache = self.0.root.join("setup-current").join(payload.filename());
        let personal_cache = bitnet_platform::paths(Scope::User)?
            .data_dir
            .join("maintenance/setup-current")
            .join(payload.filename());
        let mut sources = Vec::new();
        for path in [
            Some(bundled),
            Some(cache),
            matches!(payload, Payload::Personal).then_some(personal_cache),
            fallback.map(Path::to_path_buf),
        ]
        .into_iter()
        .flatten()
        {
            if sources.contains(&path) {
                continue;
            }
            reject_links(&path)?;
            if path
                .try_exists()
                .map_err(|_| failed("Could not inspect the previous MSI"))?
            {
                sources.push(path);
            }
        }
        choose_previous(sources, expected, replacement, |index, path| {
            self.stage(
                payload,
                path,
                &format!("old-{index}-{}", payload.filename()),
            )
        })
    }

    pub fn cache_current(
        &self,
        payload: Payload,
        package: &VerifiedPackage,
    ) -> Result<(), AppError> {
        let directory = self.0.root.join("setup-current");
        secure_directory(&directory, self.1 == Scope::System)?;
        let target = directory.join(payload.filename());
        for (source, destination) in [
            (package.path.clone(), target.clone()),
            (
                package.path.with_extension("msi.minisig"),
                target.with_extension("msi.minisig"),
            ),
        ] {
            reject_links(&destination)?;
            if unsafe {
                MoveFileExW(
                    wide(&source).as_ptr(),
                    wide(&destination).as_ptr(),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            } == 0
            {
                return Err(failed(
                    "Could not save the verified package for a future upgrade",
                ));
            }
        }
        updates::verify_offline_package(&target)
    }

    fn stage(
        &self,
        payload: Payload,
        source: &Path,
        name: &str,
    ) -> Result<Option<VerifiedPackage>, AppError> {
        reject_links(source)?;
        let target = self.0.directory.join(name);
        copy_bounded(source, &target)?;
        let source_signature = source.with_extension("msi.minisig");
        reject_links(&source_signature)?;
        let signature = updates::read_small_file(&source_signature, updates::MAX_SIGNATURE_BYTES)?;
        let target_signature = target.with_extension("msi.minisig");
        std::io::Write::write_all(&mut updates::create_file(&target_signature)?, &signature)
            .map_err(|_| failed("Could not stage the MSI signature"))?;
        if let Err(error) = updates::verify_offline_package(&target) {
            if error.code == ErrorCode::PermissionDenied {
                // No invalid MSI may reach the Windows Installer database API.
                return Ok(None);
            }
            return Err(error);
        }
        let identity = package_identity(&target)?;
        Ok(Some(VerifiedPackage {
            path: target,
            payload,
            identity,
        }))
    }
}

#[derive(Clone, Copy)]
pub enum InstallOperation {
    Install,
    Repair,
    Rollback,
}

fn install_args(payload: Payload, operation: InstallOperation, path: &Path) -> Vec<OsString> {
    let mut args = vec![OsString::from("/i"), path.as_os_str().into()];
    match operation {
        InstallOperation::Install => {}
        InstallOperation::Repair => {
            args.extend(["REINSTALL=ALL", "REINSTALLMODE=vamus"].map(OsString::from));
        }
        InstallOperation::Rollback => args.push("BITNET_ALLOW_DOWNGRADE=1".into()),
    }
    // Only the transaction owner knows whether the service was running.
    // Apply its original policy before any start, including rollback.
    if matches!(payload, Payload::Service) {
        args.push("BITNET_SETUP_DEFER_START=1".into());
    }
    args
}

pub async fn install(
    package: &VerifiedPackage,
    operation: InstallOperation,
) -> Result<(), AppError> {
    let args = install_args(package.payload, operation, &package.path);
    let action = match operation {
        InstallOperation::Install => "install",
        InstallOperation::Repair => "repair",
        InstallOperation::Rollback => "rollback",
    };
    msi(package.payload, action, args).await
}

pub async fn uninstall(product_code: &str, payload: Payload) -> Result<(), AppError> {
    msi(
        payload,
        "uninstall",
        vec!["/x".into(), checked_product(product_code)?],
    )
    .await
}

pub async fn add_desktop_shortcut(product_code: &str, payload: Payload) -> Result<(), AppError> {
    msi(
        payload,
        "shortcut",
        vec![
            "/i".into(),
            checked_product(product_code)?,
            "ADDLOCAL=DesktopShortcut".into(),
        ],
    )
    .await
}

fn checked_product(product_code: &str) -> Result<OsString, AppError> {
    if !is_msi_guid(product_code) {
        return Err(err(
            ErrorCode::InvalidInput,
            "MSI not started (invalid product identifier)",
        ));
    }
    Ok(product_code.into())
}

fn is_msi_guid(code: &str) -> bool {
    let value = code.as_bytes();
    value.len() == 38
        && value.iter().enumerate().all(|(index, byte)| match index {
            0 => *byte == b'{',
            37 => *byte == b'}',
            9 | 14 | 19 | 24 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

// Keep MSI details across the shared Plan runner without interpreting output
// from a subprocess. Raw property lists and command lines stay out of AppError.
#[derive(Clone, Copy)]
pub(super) struct MsiInvocation {
    payload: Payload,
    pub(super) action: &'static str,
    setup: bool,
}

const NOT_STARTED: &str = "MSI not started ";
const BUSY: i32 = 1618;

pub fn msi_not_started(error: &AppError) -> bool {
    error.message.starts_with(NOT_STARTED)
}

pub fn is_msi_busy(error: &AppError) -> bool {
    error.code == ErrorCode::Busy && error.message.starts_with("MSI 1618 ")
}

/// The directory must survive deletion of the MSI stage. In particular, an
/// elevated migration of a user package must never log to a user-selected path.
pub fn msi_log_directory() -> Result<PathBuf, AppError> {
    let elevated = bitnet_platform::service::is_admin();
    let root = if elevated {
        program_data()?.join("BitNetMaintenance")
    } else {
        bitnet_platform::paths(Scope::User)?
            .data_dir
            .join("maintenance")
    };
    secure_directory(&root, elevated)?;
    let logs = root.join("logs");
    secure_directory(&logs, elevated)?;
    Ok(logs)
}

impl MsiInvocation {
    pub(super) fn not_started(self, reason: &str) -> AppError {
        AppError::new(
            ErrorCode::Unavailable,
            format!(
                "{NOT_STARTED}({}, {}). {reason}",
                self.payload.filename(),
                self.action
            ),
        )
    }

    fn plan(self, mut args: Vec<OsString>) -> Result<Plan, AppError> {
        let mut command = system_plan("msiexec.exe", &[], 900)
            .map_err(|error| self.not_started(&error.message))?;
        if self.setup {
            args.extend(
                [
                    "/qn",
                    "/norestart",
                    "REBOOT=ReallySuppress",
                    "MSIRESTARTMANAGERCONTROL=DisableShutdown",
                    "MSIDISABLERMRESTART=1",
                ]
                .map(OsString::from),
            );
        } else {
            args.extend(["/passive", "/norestart"].map(OsString::from));
        }
        // /f ignores command-line properties. The MSI Property table covers
        // native repair and direct removal through Windows Settings.
        if args[0] != "/fomus" {
            args.push("MSIFASTINSTALL=1".into());
        }
        command.msi = Some(self);
        command.args = args;
        Ok(command)
    }

    fn add_log(self, plan: &mut Plan, directory: &Path) -> Result<PathBuf, AppError> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let path = directory.join(format!(
            "{}-{}-{}-{}-{}.log",
            bitnet_core::now_ms(),
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed),
            self.payload.filename(),
            self.action
        ));
        // Reserve with CREATE_NEW under the private ACL before handing the
        // path to Windows Installer. Keep it as a separate argv element.
        drop(updates::create_file(&path)?);
        plan.args.push("/L*v".into());
        plan.args.push(path.as_os_str().into());
        Ok(path)
    }

    pub(super) async fn run(self, mut command: Plan) -> Result<bool, AppError> {
        let log = msi_log_directory()
            .and_then(|dir| self.add_log(&mut command, &dir))
            .map_err(|e| self.not_started(&e.message))?;
        let code = run_exit_code(command).await.map_err(|mut e| {
            if !msi_not_started(&e) {
                e.message = format!(
                    "MSI ({}, {}). {}. Log: {}",
                    self.payload.filename(),
                    self.action,
                    e.message,
                    log.display()
                );
            }
            e
        })?;
        self.outcome(code, &log)
    }

    fn outcome(self, code: i32, log: &Path) -> Result<bool, AppError> {
        if code == 0 {
            return Ok(false);
        }
        if matches!(code, 3010 | 1641) && !self.setup {
            return Ok(true);
        }
        let (kind, reason) = msi_failure(code);
        Err(AppError::new(
            kind,
            format!(
                "MSI {code} ({}, {}). {reason} Log: {}",
                self.payload.filename(),
                self.action,
                log.display()
            ),
        ))
    }
}

fn msi_failure(code: i32) -> (ErrorCode, &'static str) {
    match code {
        3010 | 1641 => (
            ErrorCode::Unavailable,
            "Restart Windows before verifying this operation.",
        ),
        BUSY => (
            ErrorCode::Busy,
            "Another installation is in progress. Wait for it to finish, then retry.",
        ),
        1602 => (ErrorCode::Cancelled, "Installation cancelled."),
        _ => (
            ErrorCode::Unavailable,
            "Windows Installer did not complete this operation.",
        ),
    }
}

// The UAC helper has no inherited handles to the caller. Use an "MS" tag
// distinct from normal CLI exit codes and preserve the 16-bit MSI error.
const ELEVATED_MSI: u32 = 0x4d53_0000;

pub fn elevated_msi_exit(error: &AppError) -> Option<i32> {
    let (code, _) = error
        .message
        .strip_prefix("MSI ")?
        .split_once(" (Service.msi, ")?;
    let code = code.parse::<u16>().ok()?;
    if matches!(code, 0 | 3010 | 1641) || !error.message.contains(" Log: ") {
        return None;
    }
    Some((ELEVATED_MSI | u32::from(code)) as i32)
}

pub(super) fn elevated_msi_error(
    action: &super::MaintenanceAction,
    status: u32,
) -> Option<AppError> {
    use super::MaintenanceAction::*;
    if status & 0xffff_0000 != ELEVATED_MSI {
        return None;
    }
    let code = (status & 0xffff) as i32;
    if matches!(code, 0 | 3010 | 1641) {
        return None;
    }
    let operation = match action {
        ServiceInstall | InstallUpdate | InstallCheckedUpdate { .. } => "install",
        ServiceRemove { .. } => "uninstall",
        Repair => "repair",
        RollbackUpdate => "rollback",
        _ => return None,
    };
    // This process is not elevated. Never create directories or modify
    // permissions while reporting an error from the privileged helper.
    let logs = program_data()
        .unwrap_or_else(|_| PathBuf::from("%ProgramData%"))
        .join("BitNetMaintenance")
        .join("logs");
    let (kind, reason) = msi_failure(code);
    Some(AppError::new(
        kind,
        format!(
            "MSI {code} (Service.msi, {operation}). {reason} Log directory: {}",
            logs.display()
        ),
    ))
}

pub(super) fn maintenance_plan(
    payload: Payload,
    action: &'static str,
    switch: &str,
    target: &OsStr,
) -> Result<Plan, AppError> {
    MsiInvocation {
        payload,
        action,
        setup: false,
    }
    .plan(vec![switch.into(), target.into()])
}

async fn msi(payload: Payload, action: &'static str, args: Vec<OsString>) -> Result<(), AppError> {
    let command = MsiInvocation {
        payload,
        action,
        setup: true,
    }
    .plan(args)?;
    super::run(command).await.map(|_| ())
}

pub fn service_data_directory() -> Result<PathBuf, AppError> {
    Ok(program_data()?.join("BitNet"))
}

pub fn validate_settings_directory(settings: &Path) -> Result<(), AppError> {
    let parent = settings
        .parent()
        .ok_or_else(|| failed("Invalid BitNet settings path"))?;
    reject_links(settings)?;
    reject_links(&parent.join("engine.lock"))
}

pub fn personal_installation_selected() -> bool {
    let mut value = [0u16; 16];
    let mut bytes = std::mem::size_of_val(&value) as u32;
    let key = wide("Software\\BitNet");
    let property = wide("ClientDeployment");
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            property.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    result == ERROR_SUCCESS && value.starts_with(&wide("personal"))
}

pub fn select_desktop_scope(scope: Scope) -> Result<(), AppError> {
    let directory = bitnet_platform::paths(Scope::User)?
        .data_dir
        .join("desktop");
    bitnet_platform::prepare_private_directory(&directory)?;
    let value = match scope {
        Scope::User => b"user".as_slice(),
        Scope::System => b"system".as_slice(),
    };
    bitnet_platform::write_private_file(&directory.join("scope"), value)
}

pub fn update_personal_desktop_preferences(root: &Path, autostart: bool) -> Result<(), AppError> {
    select_desktop_scope(Scope::User)?;
    let tray = root.join("bitnet-tray.exe");
    reject_links(&tray)?;
    if !tray.is_file() {
        return Err(failed("Could not locate the installed BitNet tray"));
    }
    windows_autostart("BitNetGUI", &tray, true, autostart)?;
    crate::client::setup_gui_autostart(autostart)
}

fn run_value(name: &str) -> Result<Option<String>, AppError> {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_UNSUPPORTED_TYPE};
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let name = wide(name);
    let mut data = vec![0u16; 32768];
    let mut bytes = (data.len() * 2) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            data.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    match result {
        ERROR_FILE_NOT_FOUND | ERROR_UNSUPPORTED_TYPE => Ok(None),
        ERROR_SUCCESS if bytes <= 2 => Ok(None),
        ERROR_SUCCESS if bytes.is_multiple_of(2) => {
            String::from_utf16(&data[..bytes as usize / 2 - 1])
                .map(Some)
                .map_err(|_| failed("Invalid BitNet startup setting"))
        }
        _ => Err(failed("Could not read the user's BitNet startup settings")),
    }
}

// Accept only the exact command produced by windows_autostart in an MSI
// installation root. A matching Run value name alone conveys no ownership.
fn standard_command(command: &str, root: &Path, file: &str, suffix: &str) -> bool {
    root.join(file).to_str().is_some_and(|path| {
        command
            .strip_suffix(suffix)
            .is_some_and(|exe| exe.eq_ignore_ascii_case(&format!("\"{path}\"")))
    })
}

fn write_login_item(root: &Path, name: &str, file: &str, gui: bool) -> Result<(), AppError> {
    let path = root.join(file);
    reject_links(&path)?;
    if !path.is_file() {
        return Err(failed(
            "Could not restore an installed BitNet startup executable",
        ));
    }
    windows_autostart(name, &path, gui, true)
}

/// Only retarget an already enabled, standard command at the same installation.
pub fn retarget_engine_startup(root: &Path) -> Result<(), AppError> {
    if run_value("BitNetEngine")?
        .is_some_and(|command| standard_command(&command, root, PREVIOUS_ENGINE, ""))
    {
        write_login_item(root, "BitNetEngine", "bitnet-engine.exe", false)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub struct UserStartup {
    pub(super) gui: bool,
    pub(super) engine: Option<&'static str>,
}

impl UserStartup {
    pub fn read(root: &Path) -> Result<Self, AppError> {
        let gui = run_value("BitNetGUI")?
            .is_some_and(|value| standard_command(&value, root, "bitnet-tray.exe", " --autostart"));
        let engine = run_value("BitNetEngine")?.and_then(|value| {
            ["bitnet-engine.exe", PREVIOUS_ENGINE]
                .into_iter()
                .find(|file| standard_command(&value, root, file, ""))
        });
        Ok(Self { gui, engine })
    }

    pub fn move_to(self, root: &Path, rollback: bool) -> Result<(), AppError> {
        if self.gui {
            write_login_item(root, "BitNetGUI", "bitnet-tray.exe", true)?;
        }
        if let Some(file) = self.engine {
            let file = if rollback { file } else { "bitnet-engine.exe" };
            write_login_item(root, "BitNetEngine", file, false)?;
        }
        Ok(())
    }
}

pub async fn set_service_running(active: bool) -> Result<(), AppError> {
    change_windows_service_state(active).await
}

struct ServiceHandle(SC_HANDLE);

impl Drop for ServiceHandle {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn service_handle(access: u32) -> Result<ServiceHandle, AppError> {
    let manager = unsafe { OpenSCManagerW(ptr::null(), ptr::null(), SC_MANAGER_CONNECT) };
    if manager.is_null() {
        return Err(failed("Could not open the Windows Service Control Manager"));
    }
    let manager = ServiceHandle(manager);
    let name = wide(bitnet_platform::WINDOWS_SERVICE_NAME);
    let handle = unsafe { OpenServiceW(manager.0, name.as_ptr(), access) };
    if handle.is_null() {
        return Err(failed("Could not open the registered BitNet service"));
    }
    Ok(ServiceHandle(handle))
}

/// Read the registered SCM process, including a stop-pending service.
pub fn service_process_id() -> Result<Option<u32>, AppError> {
    let service = service_handle(SERVICE_QUERY_STATUS)?;
    let mut status = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0;
    if unsafe {
        QueryServiceStatusEx(
            service.0,
            SC_STATUS_PROCESS_INFO,
            (&mut status as *mut SERVICE_STATUS_PROCESS).cast(),
            std::mem::size_of_val(&status) as u32,
            &mut needed,
        )
    } == 0
    {
        return Err(failed("Could not query the BitNet service process"));
    }
    Ok((status.dwProcessId != 0).then_some(status.dwProcessId))
}

#[derive(Clone, Copy)]
pub struct ServiceStartup {
    kind: u32,
    delayed: bool,
}

impl ServiceStartup {
    pub fn chosen(enabled: bool) -> Self {
        Self {
            kind: if enabled {
                SERVICE_AUTO_START
            } else {
                SERVICE_DEMAND_START
            },
            delayed: false,
        }
    }

    pub fn read() -> Result<Self, AppError> {
        let service = service_handle(SERVICE_QUERY_CONFIG)?;
        let mut needed = 0;
        unsafe { QueryServiceConfigW(service.0, ptr::null_mut(), 0, &mut needed) };
        if needed == 0 || needed > 64 * 1024 {
            return Err(failed("Could not size the BitNet service configuration"));
        }
        let mut config = vec![0u64; (needed as usize).div_ceil(8)];
        let config = config.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        if unsafe { QueryServiceConfigW(service.0, config, needed, &mut needed) } == 0 {
            return Err(failed("Could not read the BitNet service startup type"));
        }
        let kind = unsafe { (*config).dwStartType };
        let mut delay = SERVICE_DELAYED_AUTO_START_INFO {
            fDelayedAutostart: 0,
        };
        if kind == SERVICE_AUTO_START
            && unsafe {
                QueryServiceConfig2W(
                    service.0,
                    SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                    (&mut delay as *mut SERVICE_DELAYED_AUTO_START_INFO).cast(),
                    std::mem::size_of_val(&delay) as u32,
                    &mut needed,
                )
            } == 0
        {
            return Err(failed(
                "Could not read the BitNet service delayed startup setting",
            ));
        }
        Ok(Self {
            kind,
            delayed: delay.fDelayedAutostart != 0,
        })
    }

    fn before_transition(&self, running: bool) -> Self {
        if running && self.kind == SERVICE_DISABLED {
            // SCM accepts a running service whose *next* start is disabled.
            Self::chosen(false)
        } else {
            *self
        }
    }

    pub async fn restore(self, running: bool) -> Result<(), AppError> {
        let initial = self.before_transition(running);
        initial.apply()?;
        let outcome = set_service_running(running).await;
        if initial.kind != self.kind {
            // Restore disabled even when the start request failed.
            self.apply()?;
        }
        outcome
    }

    pub fn apply(self) -> Result<(), AppError> {
        let service = service_handle(SERVICE_CHANGE_CONFIG)?;
        if unsafe {
            ChangeServiceConfigW(
                service.0,
                SERVICE_NO_CHANGE,
                self.kind,
                SERVICE_NO_CHANGE,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
            )
        } == 0
        {
            return Err(failed("Could not restore the BitNet service startup type"));
        }
        if self.kind == SERVICE_AUTO_START {
            let delay = SERVICE_DELAYED_AUTO_START_INFO {
                fDelayedAutostart: i32::from(self.delayed),
            };
            if unsafe {
                ChangeServiceConfig2W(
                    service.0,
                    SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                    (&delay as *const SERVICE_DELAYED_AUTO_START_INFO).cast(),
                )
            } == 0
            {
                return Err(failed(
                    "Could not restore the BitNet service delayed startup setting",
                ));
            }
        }
        Ok(())
    }
}

pub fn set_service_recovery() -> Result<(), AppError> {
    configure_windows_recovery()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_migration_requires_an_exact_managed_command() {
        let root = Path::new(r"C:\Program Files\BitNet");
        let command = format!(r#""{}""#, root.join(PREVIOUS_ENGINE).display());
        assert!(standard_command(&command, root, PREVIOUS_ENGINE, ""));
        assert!(standard_command(
            &command.to_ascii_lowercase(),
            root,
            PREVIOUS_ENGINE,
            ""
        ));
        for unrelated in [
            command.replace("Program Files", "Portable"),
            command.replace("BitNet", "BitNet-old"),
            command.replace('"', ""),
            format!("{command} --service"),
            format!("{command} --user"),
            String::new(),
        ] {
            assert!(!standard_command(&unrelated, root, PREVIOUS_ENGINE, ""));
        }
        assert!(standard_command(
            r#""C:\Program Files\BitNet\bitnet-tray.exe" --autostart"#,
            root,
            "bitnet-tray.exe",
            " --autostart"
        ));
    }

    #[test]
    fn executable_allowlists_keep_rollback_names_out_of_current_packages() {
        for payload in [Payload::Service, Payload::Machine, Payload::Personal] {
            let current = required_executables(payload, false);
            let previous = required_executables(payload, true);
            let length = if matches!(payload, Payload::Service) {
                2
            } else {
                7
            };
            assert_eq!(current.len(), length);
            assert_eq!(previous.len(), length);
            assert!(current.iter().all(|file| file.starts_with("bitnet-")));
            assert!(previous.contains(&PREVIOUS_ENGINE));
            assert!(!previous.contains(&"bitnet-engine.exe"));
            assert_eq!(
                current
                    .iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len(),
                length
            );
        }
    }

    #[test]
    fn signed_executable_hashes_require_an_exact_set_and_match_file_contents() {
        let directory = std::env::current_dir().unwrap();
        let (_, hash) = updates::hash_file(&directory.join("Cargo.toml")).unwrap();
        let entry = format!("Cargo.toml:{}", hash.to_ascii_uppercase());
        let verify = |s: &str| verify_executable_hashes(&directory, &["Cargo.toml"], s);
        verify(&entry).unwrap();
        assert!(
            verify_executable_hashes(&directory, &["Cargo.toml", "missing.exe"], &entry).is_err()
        );
        for bad in [
            String::new(),
            format!("{entry},{entry}"),
            format!("../Cargo.toml:{hash}"),
            "Cargo.toml:bad".into(),
            format!("Cargo.toml:{}", "0".repeat(64)),
        ] {
            assert!(verify(&bad).is_err());
        }
    }

    #[test]
    #[ignore = "requires a built MSI and extracted executable fixture; never installs it"]
    fn actual_msi_hashes_match_binaries_and_reject_a_stale_payload() {
        let directory = PathBuf::from(std::env::var_os("BITNET_TEST_MSI_PAYLOAD").unwrap());
        let msi_directory = PathBuf::from(std::env::var_os("BITNET_TEST_MSI_DIRECTORY").unwrap());
        for (payload, suffix) in [
            (Payload::Personal, "-Client.msi"),
            (Payload::Machine, "-ClientMachine.msi"),
            (Payload::Service, "-Service.msi"),
        ] {
            let path = std::fs::read_dir(&msi_directory)
                .unwrap()
                .map(Result::unwrap)
                .find(|entry| entry.file_name().to_string_lossy().ends_with(suffix))
                .unwrap()
                .path();
            let package = VerifiedPackage {
                identity: package_identity(&path).unwrap(),
                path,
                payload,
            };
            package.verify_installed_executables(&directory).unwrap();
            assert!(package
                .verify_installed_executables(&msi_directory)
                .is_err());
            if matches!(payload, Payload::Service) {
                let stale = directory.join(format!("hash-fixture-{}", std::process::id()));
                std::fs::create_dir(&stale).unwrap();
                std::fs::copy(
                    directory.join("bitnet-maint.exe"),
                    stale.join("bitnet-engine.exe"),
                )
                .unwrap();
                std::fs::copy(
                    directory.join("bitnet-maint.exe"),
                    stale.join("bitnet-maint.exe"),
                )
                .unwrap();
                let result = package.verify_installed_executables(&stale);
                std::fs::remove_file(stale.join("bitnet-engine.exe")).unwrap();
                std::fs::remove_file(stale.join("bitnet-maint.exe")).unwrap();
                std::fs::remove_dir(stale).unwrap();
                assert!(result.unwrap_err().message.contains("bitnet-engine.exe"));
            }
        }
    }

    #[test]
    fn restore_can_start_a_previously_running_disabled_service() {
        for kind in [SERVICE_AUTO_START, SERVICE_DEMAND_START, SERVICE_DISABLED] {
            let saved = ServiceStartup {
                kind,
                delayed: kind == SERVICE_AUTO_START,
            };
            assert_eq!(saved.before_transition(false).kind, kind);
            let initial = saved.before_transition(true);
            assert_eq!(initial.delayed, saved.delayed);
            assert_eq!(
                initial.kind,
                if kind == SERVICE_DISABLED {
                    SERVICE_DEMAND_START
                } else {
                    kind
                }
            );
        }
    }

    #[test]
    fn only_the_setup_owner_may_restart_a_service_even_after_rollback() {
        for payload in [Payload::Personal, Payload::Machine, Payload::Service] {
            for action in [
                InstallOperation::Install,
                InstallOperation::Repair,
                InstallOperation::Rollback,
            ] {
                let args = install_args(payload, action, Path::new(payload.filename()));
                let has = |s: &str| args.iter().any(|arg| arg == s);
                assert_eq!(
                    has("BITNET_SETUP_DEFER_START=1"),
                    matches!(payload, Payload::Service)
                );
                assert_eq!(
                    has("REINSTALL=ALL"),
                    matches!(action, InstallOperation::Repair)
                );
                assert_eq!(
                    has("BITNET_ALLOW_DOWNGRADE=1"),
                    matches!(action, InstallOperation::Rollback)
                );
            }
        }
    }

    #[test]
    fn both_msi_sources_set_the_fast_install_property() {
        for source in [
            include_str!("../../../../installers/windows/Service.wxs"),
            include_str!("../../../../installers/windows/Client.wxs"),
        ] {
            assert_eq!(
                source
                    .matches(r#"<Property Id="MSIFASTINSTALL" Value="1""#)
                    .count(),
                1
            );
            assert!(!source.contains("DISABLEROLLBACK"));
        }
    }

    #[test]
    fn setup_reserves_distinct_verbose_logs_and_keeps_paths_intact() {
        let dir = super::super::tests::directory();
        let logs = dir.0.join("logs with spaces");
        secure_directory(&logs, false).unwrap();
        secure_directory(&logs, false).unwrap();
        let invocation = MsiInvocation {
            payload: Payload::Machine,
            action: "install",
            setup: true,
        };
        let mut paths = Vec::new();
        for _ in 0..2 {
            let mut cmd = invocation
                .plan(vec!["/i".into(), "machine package.msi".into()])
                .unwrap();
            let path = invocation.add_log(&mut cmd, &logs).unwrap();
            assert_eq!(path.parent(), Some(logs.as_path()));
            assert!(path.is_file());
            assert!(path
                .to_string_lossy()
                .ends_with("-ClientMachine.msi-install.log"));
            assert_eq!(cmd.args[1], "machine package.msi");
            for flag in [
                "/qn",
                "/norestart",
                "MSIFASTINSTALL=1",
                "REBOOT=ReallySuppress",
                "/L*v",
            ] {
                assert_eq!(cmd.args.iter().filter(|a| *a == flag).count(), 1);
            }
            assert_eq!(cmd.args.last().unwrap(), path.as_os_str());
            paths.push(path);
        }
        assert_ne!(paths[0], paths[1]);
    }

    #[test]
    fn native_repair_uses_the_property_table_and_no_command_line_properties() {
        let product = OsStr::new("{A15D7695-F2DE-4C62-B2C7-C7791F7A94EB}");
        for (action, switch) in [("uninstall", "/x"), ("repair", "/fomus")] {
            let cmd = maintenance_plan(Payload::Service, action, switch, product).unwrap();
            assert_eq!(cmd.args[0], switch);
            assert_eq!(cmd.args[1], product);
            assert!(cmd.args.iter().any(|arg| arg == "/passive"));
            assert!(cmd.args.iter().any(|arg| arg == "/norestart"));
            assert_eq!(
                cmd.args.iter().any(|arg| arg == "MSIFASTINSTALL=1"),
                switch == "/x"
            );
            assert_eq!(cmd.msi.unwrap().action, action);
        }
    }

    #[test]
    fn msi_outcomes_keep_exit_code_context_and_separate_retry_conditions() {
        let invocation = MsiInvocation {
            payload: Payload::Service,
            action: "rollback",
            setup: true,
        };
        let log = Path::new(r"C:\protected logs\service.log");
        assert!(!invocation.outcome(0, log).unwrap());
        for (code, kind) in [
            (1618, ErrorCode::Busy),
            (1602, ErrorCode::Cancelled),
            (1603, ErrorCode::Unavailable),
            (1641, ErrorCode::Unavailable),
            (3010, ErrorCode::Unavailable),
        ] {
            let error = invocation.outcome(code, log).unwrap_err();
            assert_eq!(error.code, kind);
            assert!(error
                .message
                .starts_with(&format!("MSI {code} (Service.msi, rollback).")));
            assert!(error.message.ends_with(&format!("Log: {}", log.display())));
            assert_eq!(is_msi_busy(&error), code == 1618);
            assert!(!msi_not_started(&error));
        }
        let maintenance = MsiInvocation {
            setup: false,
            ..invocation
        };
        for code in [1641, 3010] {
            assert!(maintenance.outcome(code, log).unwrap());
        }
        assert!(!is_msi_busy(&err(ErrorCode::Busy, "maintenance lock")));
        assert!(!msi_not_started(&err(
            ErrorCode::InvalidInput,
            "unrelated input"
        )));
        assert!(msi_not_started(&checked_product("invalid").unwrap_err()));
    }

    #[test]
    fn only_tagged_msi_failures_cross_the_uac_process_boundary() {
        use super::super::MaintenanceAction::*;
        let log = Path::new(r"C:\fixture\service.log");
        for (action, operation, code) in [
            (ServiceInstall, "install", 1618),
            (ServiceRemove { purge: false }, "uninstall", 1602),
            (InstallUpdate, "install", 1603),
            (Repair, "repair", 1612),
            (RollbackUpdate, "rollback", 1625),
        ] {
            let invocation = MsiInvocation {
                payload: Payload::Service,
                action: operation,
                setup: false,
            };
            let failure = invocation.outcome(code, log).unwrap_err();
            let status = elevated_msi_exit(&failure).unwrap() as u32;
            assert_ne!(status, code as u32);
            let reported = elevated_msi_error(&action, status).unwrap();
            assert_eq!(reported.code, failure.code);
            assert_eq!(is_msi_busy(&reported), code == 1618);
            assert!(reported
                .message
                .starts_with(&format!("MSI {code} (Service.msi, {operation}).")));
            assert!(reported.message.ends_with(r"BitNetMaintenance\logs"));
            assert!(elevated_msi_error(&FlushDnsCache, status).is_none());
            assert!(elevated_msi_error(&ServiceStart, status).is_none());
            assert!(elevated_msi_exit(&invocation.not_started("test")).is_none());
        }
        for other in [
            0,
            1,
            5,
            1618,
            3010,
            ELEVATED_MSI,
            ELEVATED_MSI | 3010,
            u32::MAX,
        ] {
            assert!(elevated_msi_error(&Repair, other).is_none());
        }
        assert!(elevated_msi_exit(&err(ErrorCode::Busy, "maintenance lock")).is_none());
    }

    #[tokio::test]
    async fn an_msi_spawn_failure_is_distinct_from_a_failed_install() {
        let dir = super::super::tests::directory();
        let mut cmd =
            maintenance_plan(Payload::Personal, "uninstall", "/x", OsStr::new("fixture")).unwrap();
        cmd.program = dir.0.join("absent.exe");
        let error = run_exit_code(cmd).await.unwrap_err();
        assert!(msi_not_started(&error));
        assert!(!is_msi_busy(&error));
        assert!(error.message.contains("Client.msi, uninstall"));
    }

    fn fixture(version: &str) -> VerifiedPackage {
        VerifiedPackage {
            path: PathBuf::from(format!("service-{version}.msi")),
            payload: Payload::Service,
            identity: PackageIdentity {
                family: "{7FBA8135-7341-4F91-A39E-615190032EA2}".into(),
                product: format!("product-{version}"),
                version: version.into(),
            },
        }
    }

    #[test]
    fn stale_service_cache_after_partial_install_uses_verified_same_product() {
        let installed = fixture("0.3.3");
        let stale = fixture("0.3.2");
        let result = choose_previous(
            [stale.path.clone()],
            &installed.identity,
            Some(&installed),
            |_, _| Ok(Some(stale.clone())),
        )
        .unwrap();
        assert!(result.skipped_mismatch);
        assert_eq!(result.usable.unwrap().path, installed.path);
    }

    #[test]
    fn invalid_previous_packages_are_never_selected_or_confused_with_fresh_installs() {
        let old = fixture("0.3.2");
        let new = fixture("0.3.3");
        let mut wrong_scope = old.clone();
        wrong_scope.identity.family = "other".into();
        let mut wrong_product = old.clone();
        wrong_product.identity.product = "other".into();
        let mut wrong_version = old.clone();
        wrong_version.identity.version = "0.3.1".into();
        for candidate in [
            None,
            Some(wrong_scope),
            Some(wrong_product),
            Some(wrong_version),
        ] {
            let result = choose_previous([old.path.clone()], &old.identity, Some(&new), |_, _| {
                Ok(candidate.clone())
            })
            .unwrap();
            assert!(result.skipped_mismatch && result.usable.is_none());
        }
        let recovered = choose_previous(
            [new.path.clone(), old.path.clone()],
            &old.identity,
            None,
            |index, _| Ok((index == 1).then(|| old.clone())),
        )
        .unwrap();
        assert!(recovered.skipped_mismatch);
        assert_eq!(recovered.usable.unwrap().path, old.path);
        assert!(choose_previous([], &old.identity, Some(&new), |_, _| unreachable!()).is_err());
        assert!(
            choose_previous([old.path.clone()], &old.identity, None, |_, _| Err(failed(
                "I/O failure"
            )))
            .is_err()
        );
    }

    #[test]
    #[ignore = "requires two locally signed service MSI fixtures and an isolated BITNET_DATA_DIR"]
    fn signed_setup_retry_stages_only_the_installed_service_version() {
        let data = std::env::var_os("BITNET_DATA_DIR").expect("isolated test directory");
        assert!(Path::new(&data).is_absolute());
        let paths = std::env::var_os("BITNET_TEST_SETUP_MSIS").unwrap();
        let inputs: Vec<_> = std::env::split_paths(&paths).collect();
        let [old, new] = inputs.as_slice() else {
            panic!("expected old and new service MSI paths")
        };
        let stage = SetupStage::new(Scope::User).unwrap();
        let installed = stage
            .stage(Payload::Service, new, "incoming.msi")
            .unwrap()
            .unwrap();
        let cached = stage
            .stage(Payload::Service, old, "cache.msi")
            .unwrap()
            .unwrap();
        assert_ne!(cached.identity.product, installed.identity.product);
        assert_eq!(cached.identity.family, installed.identity.family);
        assert_ne!(cached.identity.version, installed.identity.version);
        let dir = &stage.0.directory;
        let mismatch = dir.join("mismatch.msi");
        std::fs::copy(old, &mismatch).unwrap();
        std::fs::copy(
            new.with_extension("msi.minisig"),
            mismatch.with_extension("msi.minisig"),
        )
        .unwrap();
        assert!(stage
            .stage(Payload::Service, &mismatch, "bad.msi")
            .unwrap()
            .is_none());
        let mut count = 0;
        let result = choose_previous(
            [mismatch, old.clone(), new.clone()],
            &installed.identity,
            None,
            |index, path| {
                count += 1;
                stage.stage(Payload::Service, path, &format!("candidate-{index}.msi"))
            },
        )
        .unwrap();
        assert_eq!(count, 3);
        assert!(result.skipped_mismatch);
        assert_eq!(result.usable.unwrap().identity, installed.identity);
    }

    #[test]
    fn windows_installer_arguments_accept_only_exact_product_ids() {
        assert!(is_msi_guid("{A15D7695-F2DE-4C62-B2C7-C7791F7A94EB}"));
        assert!(!is_msi_guid("{A15D7695-F2DE-4C62-B2C7-C7791F7A94EB} /q"));
    }
}
