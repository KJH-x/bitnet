use super::{
    change_windows_service_state, configure_windows_recovery, copy_bounded, err, program_data,
    reject_links, run_exit_code, secure_directory, sibling, system_plan, updates, wide,
    windows_autostart, Staging,
};
use bitnet_core::{AppError, ErrorCode, Scope};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Foundation::ERROR_SUCCESS,
    Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH},
    System::{
        ApplicationInstallationAndServicing::{
            MsiCloseHandle, MsiDatabaseOpenViewW, MsiOpenDatabaseW, MsiRecordGetStringW,
            MsiViewExecute, MsiViewFetch,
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

#[derive(Debug, PartialEq, Eq)]
pub struct PackageIdentity {
    pub family: String,
    pub product: String,
    pub version: String,
}

#[derive(Clone, Copy)]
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
    let statement = wide(statement);
    let mut view = MsiHandle(0);
    let mut record = MsiHandle(0);
    unsafe {
        if MsiDatabaseOpenViewW(database.0, statement.as_ptr(), &mut view.0) != ERROR_SUCCESS
            || MsiViewExecute(view.0, 0) != ERROR_SUCCESS
            || MsiViewFetch(view.0, &mut record.0) != ERROR_SUCCESS
        {
            return Err(failed("Could not read a BitNet MSI property"));
        }
        let mut value = [0; 64];
        let mut length = value.len() as u32;
        if MsiRecordGetStringW(record.0, 1, value.as_mut_ptr(), &mut length) != ERROR_SUCCESS {
            return Err(failed("A BitNet MSI property is invalid"));
        }
        Ok(String::from_utf16_lossy(&value[..length as usize]))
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
pub struct VerifiedPackage {
    path: PathBuf,
    pub identity: PackageIdentity,
}

impl SetupStage {
    pub fn new(scope: Scope) -> Result<Self, AppError> {
        Staging::new(scope).map(|stage| Self(stage, scope))
    }

    pub fn retain_for_recovery(mut self) {
        self.0.retain = true;
    }

    /// Only fixed names from the isolated setup bundle are accepted. Rollback
    /// material is verified by the build's existing offline trust root.
    pub fn next(&self, payload: Payload) -> Result<VerifiedPackage, AppError> {
        let source = sibling(payload.filename())?;
        self.stage(&source, &format!("new-{}", payload.filename()))
    }

    pub fn previous(
        &self,
        payload: Payload,
        fallback: Option<&Path>,
    ) -> Result<VerifiedPackage, AppError> {
        let bundled = sibling(&format!("rollback/{}", payload.filename()))?;
        let cache = self.0.root.join("setup-current").join(payload.filename());
        let personal_cache = bitnet_platform::paths(Scope::User)?
            .data_dir
            .join("maintenance/setup-current")
            .join(payload.filename());
        let source = if bundled.is_file() {
            bundled
        } else if cache.is_file() {
            cache
        } else if matches!(payload, Payload::Personal) && personal_cache.is_file() {
            personal_cache
        } else if let Some(fallback) = fallback.filter(|path| path.is_file()) {
            fallback.to_path_buf()
        } else {
            return Err(failed(
                "A signed previous BitNet MSI is missing from the rollback directory",
            ));
        };
        self.stage(&source, &format!("old-{}", payload.filename()))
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

    fn stage(&self, source: &Path, name: &str) -> Result<VerifiedPackage, AppError> {
        reject_links(source)?;
        let target = self.0.directory.join(name);
        copy_bounded(source, &target)?;
        let signature = updates::read_small_file(&source.with_extension("msi.minisig"), 8192)?;
        let target_signature = target.with_extension("msi.minisig");
        std::io::Write::write_all(&mut updates::create_file(&target_signature)?, &signature)
            .map_err(|_| failed("Could not stage the MSI signature"))?;
        updates::verify_offline_package(&target)?;
        let identity = package_identity(&target)?;
        Ok(VerifiedPackage {
            path: target,
            identity,
        })
    }
}

#[derive(Clone, Copy)]
pub enum InstallOperation {
    Install { defer_service_start: bool },
    Repair { defer_service_start: bool },
    Rollback,
}

pub async fn install(
    package: &VerifiedPackage,
    operation: InstallOperation,
) -> Result<(), AppError> {
    let mut args = vec![OsString::from("/i"), package.path.as_os_str().into()];
    let properties: &[&str] = match operation {
        InstallOperation::Install {
            defer_service_start,
        } => {
            if defer_service_start {
                &["BITNET_SETUP_DEFER_START=1"][..]
            } else {
                &[]
            }
        }
        InstallOperation::Repair {
            defer_service_start,
        } => {
            if defer_service_start {
                &[
                    "REINSTALL=ALL",
                    "REINSTALLMODE=vomus",
                    "BITNET_SETUP_DEFER_START=1",
                ]
            } else {
                &["REINSTALL=ALL", "REINSTALLMODE=vomus"]
            }
        }
        InstallOperation::Rollback => &["BITNET_ALLOW_DOWNGRADE=1"],
    };
    args.extend(properties.iter().map(OsString::from));
    msi(args).await
}

pub async fn uninstall(product_code: &str) -> Result<(), AppError> {
    if !is_msi_guid(product_code) {
        return Err(err(
            ErrorCode::InvalidInput,
            "Invalid MSI product identifier",
        ));
    }
    msi(vec!["/x".into(), product_code.into()]).await
}

pub async fn add_desktop_shortcut(product_code: &str) -> Result<(), AppError> {
    if !is_msi_guid(product_code) {
        return Err(err(
            ErrorCode::InvalidInput,
            "Invalid MSI product identifier",
        ));
    }
    msi(vec![
        "/i".into(),
        product_code.into(),
        "ADDLOCAL=DesktopShortcut".into(),
    ])
    .await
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

async fn msi(mut args: Vec<OsString>) -> Result<(), AppError> {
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
    let mut command = system_plan("msiexec.exe", &[], 900)?;
    command.args = args;
    match run_exit_code(command).await? {
        0 => Ok(()),
        3010 | 1641 => Err(failed("Windows Installer reported pending filesystem changes. Setup cannot verify this operation without a restart")),
        _ => Err(failed("Windows Installer did not complete the BitNet operation")),
    }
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

pub fn update_personal_desktop_preferences(root: &Path, autostart: bool) -> Result<(), AppError> {
    let directory = bitnet_platform::paths(Scope::User)?
        .data_dir
        .join("desktop");
    bitnet_platform::prepare_private_directory(&directory)?;
    bitnet_platform::write_private_file(&directory.join("scope"), b"user")?;
    let tray = root.join("bitnet-tray.exe");
    reject_links(&tray)?;
    if !tray.is_file() {
        return Err(failed("Could not locate the installed BitNet tray"));
    }
    windows_autostart("BitNetGUI", &tray, true, autostart)?;
    crate::client::setup_gui_autostart(autostart)
}

#[derive(Clone, Copy)]
pub struct UserStartup {
    gui: bool,
    engine: bool,
}

impl UserStartup {
    pub fn read() -> Result<Self, AppError> {
        let entry = |name| {
            let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
            let name = wide(name);
            let mut bytes = 0;
            let result = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    RRF_RT_REG_SZ,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut bytes,
                )
            };
            match result {
                ERROR_SUCCESS => Ok(bytes > 2),
                windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND => Ok(false),
                _ => Err(failed("Could not read the user's BitNet startup settings")),
            }
        };
        Ok(Self {
            gui: entry("BitNetGUI")?,
            engine: entry("BitNetEngine")?,
        })
    }

    pub fn move_to(self, root: &Path) -> Result<(), AppError> {
        for (name, file, gui, enabled) in [
            ("BitNetGUI", "bitnet-tray.exe", true, self.gui),
            ("BitNetEngine", "bitengine.exe", false, self.engine),
        ] {
            if enabled {
                let path = root.join(file);
                reject_links(&path)?;
                if !path.is_file() {
                    return Err(failed(
                        "Could not restore an installed BitNet startup executable",
                    ));
                }
                windows_autostart(name, &path, gui, true)?;
            }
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
    fn windows_installer_arguments_accept_only_exact_product_ids() {
        assert!(is_msi_guid("{A15D7695-F2DE-4C62-B2C7-C7791F7A94EB}"));
        assert!(!is_msi_guid("{A15D7695-F2DE-4C62-B2C7-C7791F7A94EB} /q"));
    }
}
