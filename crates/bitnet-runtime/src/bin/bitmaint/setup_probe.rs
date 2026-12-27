use super::setup_processes::{self, ApprovedRoot, RootKind, Snapshot};
use bitnet_core::{AppError, ErrorCode, ServiceStatus, APP_VERSION};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{ffi::OsString, io::Read, os::windows::ffi::OsStringExt, path::PathBuf, ptr};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_ITEMS, ERROR_UNKNOWN_PROPERTY},
    System::{
        ApplicationInstallationAndServicing::{MsiEnumRelatedProductsW, MsiGetProductInfoW},
        Com::CoTaskMemFree,
    },
    UI::Shell::{FOLDERID_LocalAppData, FOLDERID_ProgramFiles, SHGetKnownFolderPath},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Package {
    User,
    Machine,
    Service,
}

impl Package {
    pub(super) fn family(self) -> &'static str {
        match self {
            Self::User => "{81E2553E-095D-49AF-A95A-B0FD47A3E61E}",
            Self::Machine => "{A15D7695-F2DE-4C62-B2C7-C7791F7A94EB}",
            Self::Service => "{7FBA8135-7341-4F91-A39E-615190032EA2}",
        }
    }

    pub(super) fn directory(self) -> Result<PathBuf, AppError> {
        let (folder, suffix) = match self {
            Self::User => (&FOLDERID_LocalAppData, r"Programs\BitNet"),
            Self::Machine => (&FOLDERID_ProgramFiles, "BitNet"),
            Self::Service => (&FOLDERID_ProgramFiles, "BitNet Service"),
        };
        let mut path = ptr::null_mut();
        // The process architecture selects the same Program Files directory as its MSI.
        let status = unsafe { SHGetKnownFolderPath(folder, 0, ptr::null_mut(), &mut path) };
        if status < 0 || path.is_null() {
            return Err(unavailable(
                "Could not resolve a Windows installation directory",
            ));
        }
        let root = unsafe {
            let mut length = 0;
            while *path.add(length) != 0 {
                length += 1;
            }
            let root = OsString::from_wide(std::slice::from_raw_parts(path, length));
            CoTaskMemFree(path.cast());
            root
        };
        Ok(PathBuf::from(root).join(suffix))
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Product {
    pub code: String,
    pub version: String,
    pub package: Package,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Inventory {
    schema_version: u32,
    payload_version: String,
    pub user: Option<Product>,
    pub machine: Option<Product>,
    pub system: Option<Product>,
    pub service: ServiceStatus,
    pub processes: Snapshot,
}

pub(super) fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

pub(super) fn unavailable(message: &'static str) -> AppError {
    AppError::new(ErrorCode::Unavailable, message)
}

pub(super) fn version(value: &str) -> Result<Version, AppError> {
    let mut version = Version::parse(value)
        .map_err(|_| unavailable("A BitNet package has an unrecognized version"))?;
    // Windows Installer compares the numeric core of pre-release versions.
    version.pre = semver::Prerelease::EMPTY;
    version.build = semver::BuildMetadata::EMPTY;
    Ok(version)
}

pub(super) fn product(package: Package) -> Result<Option<Product>, AppError> {
    let upgrade_code = wide(package.family());
    let property = wide("VersionString");
    let mut found = None;
    for index in 0..256 {
        let mut product = [0; 39];
        let result = unsafe {
            MsiEnumRelatedProductsW(upgrade_code.as_ptr(), 0, index, product.as_mut_ptr())
        };
        match result {
            ERROR_NO_MORE_ITEMS => return Ok(found),
            0 => {}
            _ => return Err(unavailable("Could not enumerate BitNet MSI registrations")),
        }
        let mut registered_version = [0; 64];
        let mut length = registered_version.len() as u32;
        let result = unsafe {
            MsiGetProductInfoW(
                product.as_ptr(),
                property.as_ptr(),
                registered_version.as_mut_ptr(),
                &mut length,
            )
        };
        match result {
            // Advertised products do not have the installed VersionString.
            ERROR_UNKNOWN_PROPERTY => continue,
            0 => {}
            _ => return Err(unavailable("Could not read a registered BitNet version")),
        }
        if found.is_some() {
            return Err(unavailable(
                "Multiple BitNet products occupy the same installation scope",
            ));
        }
        let installed = String::from_utf16_lossy(&registered_version[..length as usize]);
        found = Some(Product {
            code: String::from_utf16_lossy(&product[..38]),
            version: version(&installed)?.to_string(),
            package,
        });
    }
    Err(unavailable("Too many BitNet MSI registrations"))
}

pub(super) fn approved_roots(
    user: bool,
    machine: bool,
    system: bool,
) -> Result<Vec<ApprovedRoot>, AppError> {
    let mut roots = Vec::new();
    for (present, package) in [
        (user, Package::User),
        (machine, Package::Machine),
        (system, Package::Service),
    ] {
        if !present {
            continue;
        }
        let path = package.directory()?;
        let root = match package {
            Package::User => ApprovedRoot::current_user_client(&path),
            Package::Machine => ApprovedRoot::new(&path, RootKind::Client),
            Package::Service => ApprovedRoot::new(&path, RootKind::Service),
        }
        .map_err(|_| unavailable("A BitNet MSI installation directory could not be verified"))?;
        roots.push(root);
    }
    Ok(roots)
}

pub(super) fn inventory() -> Result<Inventory, AppError> {
    let user = product(Package::User)?;
    let machine = product(Package::Machine)?;
    let system = product(Package::Service)?;
    let roots = approved_roots(user.is_some(), machine.is_some(), system.is_some())?;
    Ok(Inventory {
        schema_version: 2,
        payload_version: APP_VERSION.into(),
        user,
        machine,
        system,
        service: bitnet_platform::service::status(),
        processes: setup_processes::snapshot(&roots)
            .map_err(|_| unavailable("Could not enumerate running BitNet processes"))?,
    })
}

impl Inventory {
    pub(super) fn process_revision(&self) -> Result<String, AppError> {
        let clients = self
            .processes
            .verified
            .iter()
            .filter(|identity| identity.root == RootKind::Client)
            .collect::<Vec<_>>();
        // A service process can be unreadable until elevation. Bind the PID in
        // either representation, and require full identities for client shutdown.
        let mut engines: Vec<_> = self
            .processes
            .verified
            .iter()
            .filter(|p| p.role == setup_processes::Role::Engine)
            .map(|p| p.pid)
            .chain(
                self.processes
                    .unverified
                    .iter()
                    .filter(|p| p.role == setup_processes::Role::Engine)
                    .map(|p| p.pid),
            )
            .collect();
        engines.sort_unstable();
        let data = serde_json::to_vec(&(
            &self.user,
            &self.machine,
            &self.system,
            self.service.installed,
            self.service.running,
            clients,
            engines,
            &self.processes.current_user_sid,
            self.processes.current_session,
        ))
        .map_err(|_| unavailable("Could not encode the approved process inventory"))?;
        Ok(format!("{:x}", Sha256::digest(data)))
    }

    pub(super) fn client(&self) -> Option<&Product> {
        self.machine.as_ref().or(self.user.as_ref())
    }

    pub(super) fn installed_mode(&self) -> &'static str {
        match self.client().map(|product| product.package) {
            Some(Package::Machine) => "service",
            // A legacy client and service upgrade together into the machine deployment.
            Some(Package::User)
                if self.system.is_some()
                    && !bitnet_runtime::maintenance::windows_setup::personal_installation_selected() => "service",
            Some(Package::User) => "user",
            _ => "",
        }
    }

    pub(super) fn validate_upgrade(&self, mode: &str) -> Result<(), AppError> {
        if !self.installed_mode().is_empty() && self.installed_mode() != mode {
            return Err(unavailable(
                "Use the installed BitNet deployment mode for upgrade or repair",
            ));
        }
        let incoming = version(APP_VERSION)?;
        let includes_system = mode == "service";
        for installed in [&self.user, &self.machine, &self.system]
            .into_iter()
            .flatten()
        {
            if (installed.package != Package::Service || includes_system)
                && version(&installed.version)? > incoming
            {
                return Err(unavailable("A newer BitNet package is already installed"));
            }
        }
        if includes_system
            && (self.service.detail.is_some() || self.service.installed != self.system.is_some())
        {
            return Err(unavailable(
                "The BitNet service registration does not match a verified MSI",
            ));
        }
        Ok(())
    }

    fn running_images(&self) -> String {
        self.processes
            .verified
            .iter()
            .map(|identity| format!("{}  PID {}", identity.role.image(), identity.pid))
            .chain(self.processes.unverified.iter().map(|identity| {
                format!(
                    "{}  PID {} (unverified)",
                    identity.role.image(),
                    identity.pid
                )
            }))
            .collect::<Vec<_>>()
            .join("|")
    }
}

#[derive(Deserialize)]
struct Approval {
    inventory: Inventory,
    prepared_at: u64,
}

fn approval_path() -> Result<PathBuf, AppError> {
    let image =
        std::env::current_exe().map_err(|_| unavailable("Could not locate setup helper"))?;
    Ok(image.with_file_name("setup-approval.json"))
}

fn filetime_now() -> u64 {
    let ticks = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        / 100;
    (ticks as u64).saturating_add(116_444_736_000_000_000)
}

fn save_approval(inventory: &Inventory) -> Result<String, AppError> {
    let data = serde_json::to_vec(&serde_json::json!({
        "inventory": inventory, "prepared_at": filetime_now()
    }))
    .map_err(|_| unavailable("Could not encode setup process approval"))?;
    let revision = format!("{:x}", Sha256::digest(&data));
    bitnet_runtime::persistence::atomic_write(&approval_path()?, &data)?;
    Ok(revision)
}

fn same_deployment(previous: &Inventory, current: &Inventory) -> bool {
    previous.payload_version == current.payload_version
        && previous.user == current.user
        && previous.machine == current.machine
        && previous.system == current.system
        && previous.service.installed == current.service.installed
        && previous.processes.current_session == current.processes.current_session
        && previous.processes.current_user_sid == current.processes.current_user_sid
}

fn approval_allows(approval: &Approval, current: &Inventory) -> bool {
    let previous = &approval.inventory;
    same_deployment(previous, current)
        && current
            .processes
            .verified
            .iter()
            .filter(|p| p.root == RootKind::Client)
            .all(|p| {
                previous.processes.verified.contains(p)
                    || previous.processes.unverified.iter().any(|listed| {
                        // A process inaccessible before UAC can become identifiable after
                        // elevation. Its PID and role were displayed, and its creation
                        // time must precede the approval to reject PID reuse.
                        listed.access_unavailable
                            && listed.pid == p.pid
                            && listed.role == p.role
                            && listed.session.is_none_or(|session| session == p.session)
                            && p.creation_time <= approval.prepared_at
                    })
            })
}

/// A stored consent snapshot allows natural exits between the wizard page and
/// installation, while requiring a fresh approval for new, unlisted processes.
pub(super) fn consent_matches(current: &Inventory, revision: &str) -> Result<bool, AppError> {
    if current.process_revision()? == revision {
        return Ok(true);
    }
    let path = approval_path()?;
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(unavailable("Could not read setup process approval")),
    };
    use std::os::windows::fs::MetadataExt;
    if !metadata.is_file() || metadata.file_attributes() & 0x400 != 0 || metadata.len() > 128 * 1024
    {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(128 * 1024 + 1).read_to_end(&mut bytes))
        .map_err(|_| unavailable("Could not read setup process approval"))?;
    if bytes.len() > 128 * 1024 || format!("{:x}", Sha256::digest(&bytes)) != revision {
        return Ok(false);
    }
    let approval: Approval = serde_json::from_slice(&bytes)
        .map_err(|_| unavailable("Could not decode setup process approval"))?;
    Ok(approval_allows(&approval, current))
}

pub(super) fn run(lines: bool, prepare_approval: bool) -> Result<(), AppError> {
    let inventory = inventory()?;
    if lines {
        let version = |product: &Option<Product>| {
            product
                .as_ref()
                .map(|value| value.version.clone())
                .unwrap_or_default()
        };
        println!("schema_version={}", inventory.schema_version);
        println!("payload_version={}", inventory.payload_version);
        println!(
            "installed_version={}",
            inventory.client().map_or("", |entry| &entry.version)
        );
        println!("installed_mode={}", inventory.installed_mode());
        println!("client_msi_versions={}", version(&inventory.user));
        println!("machine_msi_versions={}", version(&inventory.machine));
        println!("service_msi_versions={}", version(&inventory.system));
        println!("service_installed={}", inventory.service.installed);
        println!("service_running={}", inventory.service.running);
        println!("service_autostart={}", inventory.service.enabled);
        println!(
            "service_status_known={}",
            inventory.service.detail.is_none()
        );
        println!("running_images={}", inventory.running_images());
        let revision = if prepare_approval {
            save_approval(&inventory)?
        } else {
            inventory.process_revision()?
        };
        println!("process_revision={revision}");
    } else {
        println!("{}", serde_json::json!({"ok":true, "details":inventory}));
    }
    Ok(())
}

#[cfg(test)]
impl Inventory {
    pub(super) fn fixture() -> Self {
        Inventory {
            schema_version: 2,
            payload_version: APP_VERSION.into(),
            user: None,
            machine: None,
            system: None,
            service: ServiceStatus::default(),
            processes: Snapshot {
                current_session: 2,
                current_user_sid: "test".into(),
                verified: vec![],
                unverified: vec![],
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_is_bound_to_the_products_service_and_desktop() {
        let mut inventory = Inventory::fixture();
        let revision = inventory.process_revision().unwrap();
        inventory.service.running = true;
        assert_ne!(revision, inventory.process_revision().unwrap());
        inventory.service.running = false;
        inventory.processes.current_session = 3;
        assert_ne!(revision, inventory.process_revision().unwrap());
        inventory.processes.current_session = 2;
        inventory.machine = Some(Product {
            code: "fixture".into(),
            version: "0.3.3".into(),
            package: Package::Machine,
        });
        assert_ne!(revision, inventory.process_revision().unwrap());
        let revision = inventory.process_revision().unwrap();
        inventory
            .processes
            .unverified
            .push(setup_processes::Unverified {
                role: setup_processes::Role::Engine,
                pid: 42,
                session: Some(0),
                access_unavailable: true,
            });
        assert_ne!(revision, inventory.process_revision().unwrap());
        let revision = inventory.process_revision().unwrap();
        inventory.processes.unverified.clear();
        inventory
            .processes
            .verified
            .push(setup_processes::ProcessIdentity {
                role: setup_processes::Role::Engine,
                pid: 42,
                session: 0,
                user_sid: "service".into(),
                creation_time: 1,
                root: RootKind::Service,
            });
        assert_eq!(revision, inventory.process_revision().unwrap());
    }

    #[test]
    fn approved_processes_can_exit_but_new_or_reused_pids_need_consent() {
        use setup_processes::{ProcessIdentity, Role, Unverified};
        let mut before = Inventory::fixture();
        let exact = ProcessIdentity {
            pid: 41,
            creation_time: 50,
            session: 2,
            user_sid: "test".into(),
            role: Role::Tray,
            root: RootKind::Client,
        };
        before.processes.verified.push(exact.clone());
        before.processes.unverified.push(Unverified {
            pid: 42,
            role: Role::Gui,
            session: Some(3),
            access_unavailable: true,
        });
        let approval = Approval {
            inventory: before,
            prepared_at: 100,
        };
        let mut current = Inventory::fixture();
        assert!(approval_allows(&approval, &current)); // both exited
        current.processes.verified.push(exact.clone());
        assert!(approval_allows(&approval, &current));
        current.processes.verified[0].creation_time += 1;
        assert!(!approval_allows(&approval, &current)); // PID reused
        current.processes.verified.clear();
        current.processes.verified.push(ProcessIdentity {
            pid: 42,
            creation_time: 80,
            session: 3,
            user_sid: "other".into(),
            role: Role::Gui,
            root: RootKind::Client,
        });
        assert!(approval_allows(&approval, &current)); // verified after UAC
        current.processes.verified[0].creation_time = 101;
        assert!(!approval_allows(&approval, &current));
        current.processes.verified[0].pid = 43;
        assert!(!approval_allows(&approval, &current));
        current.processes.verified.clear();
        current.processes.current_session += 1;
        assert!(!approval_allows(&approval, &current));
    }

    #[test]
    fn msi_family_identifiers_match_the_installer_sources() {
        let client = include_str!("../../../../../installers/windows/Client.wxs");
        assert!(client.contains(Package::User.family()));
        assert!(client.contains(Package::Machine.family()));
        assert!(
            include_str!("../../../../../installers/windows/Service.wxs")
                .contains(Package::Service.family())
        );
    }

    #[test]
    fn msi_comparison_uses_the_same_version_core_as_packaging() {
        assert_eq!(version("0.2.5-rc.1").unwrap(), version("0.2.5").unwrap());
        assert!(version("0.2.10").unwrap() > version("0.2.9").unwrap());
        assert!(version(r"..\old.msi").is_err());
    }
}
