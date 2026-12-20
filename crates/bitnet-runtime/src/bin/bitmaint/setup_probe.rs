use super::setup_processes::{self, ApprovedRoot, RootKind, Snapshot};
use bitnet_core::{AppError, ErrorCode, ServiceStatus, APP_VERSION};
use semver::Version;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_ITEMS, ERROR_UNKNOWN_PROPERTY},
    System::{
        ApplicationInstallationAndServicing::{MsiEnumRelatedProductsW, MsiGetProductInfoW},
        Com::CoTaskMemFree,
    },
    UI::Shell::{FOLDERID_LocalAppData, FOLDERID_ProgramFiles, SHGetKnownFolderPath},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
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

#[derive(Debug, Serialize)]
pub(super) struct Product {
    pub code: String,
    pub version: String,
    pub package: Package,
}

#[derive(Debug, Serialize)]
pub(super) struct Inventory {
    schema_version: u32,
    payload_version: &'static str,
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
        payload_version: APP_VERSION,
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

pub(super) fn run(lines: bool) -> Result<(), AppError> {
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
        println!("process_revision={}", inventory.process_revision()?);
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
            payload_version: APP_VERSION,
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
