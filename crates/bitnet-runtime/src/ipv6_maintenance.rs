use bitnet_core::AppError;
use std::path::{Path, PathBuf};

/// Machine reset status that the current Windows user has yet to acknowledge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ipv6StackResetStatus {
    pub id: String,
    pub backup_dir: PathBuf,
    pub reboot_required: bool,
    /// The reset started without a recorded successful exit.
    pub interrupted: bool,
}

/// Reset identifiers name protected directories and a single acknowledgment
/// slot, so a frontend can never store free text or invent a transaction.
pub fn is_reset_id(id: &str) -> bool {
    id.strip_prefix("reset-").is_some_and(|suffix| {
        let mut fields = suffix.split('-');
        fields.next().is_some_and(|pid| pid.parse::<u32>().is_ok())
            && fields
                .next()
                .is_some_and(|time| time.parse::<u64>().is_ok())
            && fields
                .next()
                .is_some_and(|sequence| sequence.parse::<u8>().is_ok())
            && fields.next().is_none()
    }) && id.len() < 64
}

/// The transaction identifier recorded in a backup directory name.
pub fn reset_id_from_backup(directory: &Path) -> Option<&str> {
    let id = directory.file_name()?.to_str()?;
    is_reset_id(id).then_some(id)
}

#[cfg(windows)]
pub use windows::{acknowledge_ipv6_stack_reset, ipv6_stack_reset_status};
#[cfg(windows)]
pub(super) use windows::{elevated_result, execute};

#[cfg(not(windows))]
pub async fn ipv6_stack_reset_status() -> Result<Option<Ipv6StackResetStatus>, AppError> {
    Ok(None)
}

#[cfg(not(windows))]
pub fn acknowledge_ipv6_stack_reset(_id: &str) -> Result<(), AppError> {
    Ok(())
}

#[cfg(windows)]
mod windows {
    use super::{is_reset_id, AppError, Ipv6StackResetStatus, PathBuf};
    use crate::maintenance::{
        action_name, err, program_data, reject_links, run_exit_code, run_os_tool,
        secure_windows_directory, system_plan, InterfaceTarget, MaintenanceAction,
        MaintenanceResult, Plan, Staging,
    };
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use bitnet_core::{ErrorCode, NetworkInterface, Scope};
    use serde::{Deserialize, Serialize};
    use serde_json::json;
    use std::{
        fs::{self, File, OpenOptions},
        io::{Read, Write},
        os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
        path::Path,
    };

    #[derive(Debug, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ResetRecord {
        id: String,
        boot: u64,
        successful_exit: bool,
    }

    fn record_dir() -> Result<PathBuf, AppError> {
        Ok(program_data()?.join("BitNetIpv6Repair"))
    }

    fn backup_root() -> Result<PathBuf, AppError> {
        Ok(program_data()?
            .join("BitNetMaintenance")
            .join("ipv6-backups"))
    }

    fn acknowledgment_path() -> Result<PathBuf, AppError> {
        Ok(bitnet_platform::paths(Scope::User)?
            .data_dir
            .join("desktop")
            .join("ipv6-reset-ack"))
    }

    fn read_record() -> Result<Option<ResetRecord>, AppError> {
        read_record_at(&record_dir()?)
    }

    fn read_record_at(directory: &Path) -> Result<Option<ResetRecord>, AppError> {
        let path = directory.join("status.json");
        reject_links(&path)?;
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => {
                return Err(err(
                    ErrorCode::Unavailable,
                    "Could not read IPv6 reset status",
                ))
            }
        };
        let mut bytes = Vec::new();
        Read::by_ref(&mut file)
            .take(513)
            .read_to_end(&mut bytes)
            .map_err(|_| err(ErrorCode::Unavailable, "Could not read IPv6 reset status"))?;
        let invalid = || err(ErrorCode::Unavailable, "IPv6 reset status is invalid");
        if bytes.len() > 512 {
            return Err(invalid());
        }
        let record: ResetRecord = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if !is_reset_id(&record.id) || record.boot == 0 {
            return Err(invalid());
        }
        Ok(Some(record))
    }

    fn publish_record(directory: &Path, record: &ResetRecord) -> Result<(), AppError> {
        let failure = || {
            err(
                ErrorCode::Unavailable,
                "Could not persist IPv6 reset status",
            )
        };
        let data = serde_json::to_vec(record).map_err(|_| failure())?;
        let temporary = directory.join(format!(
            ".{}-{}.tmp",
            record.id,
            if record.successful_exit {
                "complete"
            } else {
                "start"
            }
        ));
        let destination = directory.join("status.json");
        reject_links(&destination)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(0x0020_0000)
            .open(&temporary)
            .map_err(|_| failure())?;
        let written = file.write_all(&data).and_then(|_| file.sync_all());
        drop(file);
        let replaced = written.and_then(|_| fs::rename(&temporary, destination));
        if replaced.is_err() {
            let _ = fs::remove_file(temporary);
        }
        replaced.map_err(|_| failure())
    }

    pub async fn ipv6_stack_reset_status() -> Result<Option<Ipv6StackResetStatus>, AppError> {
        let Some(record) = read_record()? else {
            return Ok(None);
        };
        if acknowledgment_path()
            .ok()
            .and_then(|path| bitnet_platform::read_private_file(&path).ok().flatten())
            .is_some_and(|id| id == record.id.as_bytes())
        {
            return Ok(None);
        }
        Ok(Some(Ipv6StackResetStatus {
            backup_dir: backup_root()?.join(&record.id),
            id: record.id,
            reboot_required: record.boot == boot_id().await?,
            interrupted: !record.successful_exit,
        }))
    }

    pub fn acknowledge_ipv6_stack_reset(id: &str) -> Result<(), AppError> {
        acknowledge_at(&record_dir()?, &acknowledgment_path()?, id)
    }

    /// Acknowledging is idempotent and writes the marker only for the record
    /// that is still persisted, so a retry after a failure stays possible.
    fn acknowledge_at(
        record_directory: &Path,
        acknowledgment: &Path,
        id: &str,
    ) -> Result<(), AppError> {
        if !is_reset_id(id)
            || read_record_at(record_directory)?.is_none_or(|record| record.id != id)
        {
            return Err(err(ErrorCode::InvalidInput, "IPv6 reset status changed"));
        }
        let directory = acknowledgment
            .parent()
            .expect("desktop state has a parent directory");
        bitnet_platform::prepare_private_directory(directory)?;
        bitnet_platform::write_private_file(acknowledgment, id.as_bytes())
    }

    fn powershell(script: &str, seconds: u64) -> Result<Plan, AppError> {
        let encoded = STANDARD.encode(
            script
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        system_plan(
            r"WindowsPowerShell\v1.0\powershell.exe",
            &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
            seconds,
        )
    }

    async fn boot_id() -> Result<u64, AppError> {
        let failure = || err(ErrorCode::Unavailable, "Windows boot time is unavailable");
        let plan = powershell(
            r#"
            $ErrorActionPreference = 'Stop'
            $env:PSModulePath = [IO.Path]::Combine($PSHOME, 'Modules')
            [Console]::Write((Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToUniversalTime().Ticks)
        "#,
            15,
        )?;
        let (code, output) = run_os_tool(plan, true).await?;
        if code != 0 {
            return Err(failure());
        }
        std::str::from_utf8(&output)
            .ok()
            .and_then(|value| value.trim().parse().ok())
            .filter(|boot| *boot > 0)
            .ok_or_else(failure)
    }

    fn reserve_backup(root: &Path) -> Result<(String, PathBuf), AppError> {
        secure_windows_directory(root, true, false)?;
        let now = bitnet_core::now_ms();
        for sequence in 0..128 {
            let id = format!("reset-{}-{now}-{sequence}", std::process::id());
            let directory = root.join(&id);
            match fs::create_dir(&directory) {
                Ok(()) => return Ok((id, directory)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(_) => break,
            }
        }
        Err(err(
            ErrorCode::Unavailable,
            "Could not reserve a protected IPv6 backup directory",
        ))
    }

    async fn reset_stack() -> Result<MaintenanceResult, AppError> {
        let status_directory = record_dir()?;
        secure_windows_directory(&status_directory, true, true)?;
        let boot = boot_id().await?;
        if read_record()?.is_some_and(|record| record.boot == boot) {
            return Err(err(
                ErrorCode::Busy,
                "Restart Windows before another IPv6 stack reset",
            ));
        }
        let (id, backup_directory) = reserve_backup(&backup_root()?)?;
        let encoded = STANDARD.encode(
            backup_directory
                .as_os_str()
                .encode_wide()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        let script = format!(
            "$backupDirectory = [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String('{encoded}'))\n{}",
            include_str!("ipv6_backup.ps1"),
        );
        if run_exit_code(powershell(&script, 45)?).await? != 0 {
            return Err(err(
                ErrorCode::Unavailable,
                "The IPv6 settings backup could not be verified",
            ));
        }

        let mut record = ResetRecord {
            id,
            boot,
            successful_exit: false,
        };
        // Persist the attempt before reset. A timeout or interrupted helper must
        // leave the backup discoverable and prevent a second reset on this boot.
        publish_record(&status_directory, &record)?;
        if !matches!(
            run_exit_code(system_plan(
                "netsh.exe",
                &["interface", "ipv6", "reset"],
                40
            )?)
            .await?,
            0 | 3010
        ) {
            return Err(err(
                ErrorCode::Unavailable,
                "Windows did not report a completed IPv6 stack reset",
            ));
        }
        record.successful_exit = true;
        publish_record(&status_directory, &record)?;
        reset_result(&record.id)
    }

    pub(in crate::maintenance) async fn execute(
        action: &MaintenanceAction,
    ) -> Result<MaintenanceResult, AppError> {
        let _operation = Staging::new(Scope::System)?;
        if let Some(interface) = action.ipv6_target() {
            return adapter_action(action, interface).await;
        }
        match action {
            MaintenanceAction::FlushDnsCache => {
                if run_exit_code(system_plan("ipconfig.exe", &["/flushdns"], 20)?).await? != 0 {
                    return Err(err(
                        ErrorCode::Unavailable,
                        "Windows could not clear the DNS cache",
                    ));
                }
                operation_result(action)
            }
            MaintenanceAction::ResetIpv6Stack => reset_stack().await,
            _ => Err(err(
                ErrorCode::InvalidInput,
                "Unknown IPv6 maintenance action",
            )),
        }
    }

    fn adapter_allows(action: &MaintenanceAction, adapters: &[NetworkInterface]) -> bool {
        let Some(target) = action.ipv6_target() else {
            return false;
        };
        let mut candidates = adapters.iter().filter(|row| row.index == target.index);
        let Some(adapter) = candidates.next() else {
            return false;
        };
        if candidates.next().is_some()
            || InterfaceTarget::from_interface(adapter).as_ref().ok() != Some(target)
            || !adapter.ipv6_operable()
        {
            return false;
        }
        if matches!(action, MaintenanceAction::EnableIpv6 { .. }) {
            return adapter.ipv6_enabled == Some(false);
        }
        if adapter.ipv6_enabled != Some(true) {
            return false;
        }
        match action {
            MaintenanceAction::RenewDhcpv6 { .. } => adapter.ipv6_update().dhcp,
            MaintenanceAction::RefreshSlaac { .. } => adapter.ipv6_update().slaac,
            MaintenanceAction::DisableIpv6 { .. }
            | MaintenanceAction::ResetIpv6 { .. }
            | MaintenanceAction::RestartIpv6Adapter { .. } => true,
            _ => false,
        }
    }

    fn adapter_changed() -> AppError {
        err(
            ErrorCode::InvalidInput,
            "The selected Windows adapter changed or no longer meets the repair conditions",
        )
    }

    fn adapter_plan(
        action: &MaintenanceAction,
        interface: &InterfaceTarget,
    ) -> Result<Plan, AppError> {
        let script = format!(
            "$interfaceGuid = '{}'\n$interfaceIndex = {}\n$action = '{}'\n{}\n{}",
            interface.guid,
            interface.index,
            action_name(action),
            include_str!("ipv6_eligibility.ps1"),
            include_str!("ipv6_binding.ps1"),
        );
        powershell(&script, 120)
    }

    async fn adapter_action(
        action: &MaintenanceAction,
        interface: &InterfaceTarget,
    ) -> Result<MaintenanceResult, AppError> {
        // Authorization can outlive the original snapshot. Refresh the policy
        // cache, read the native inventory again as admin, then recheck under
        // the per-adapter lock.
        let adapters = bitnet_platform::network::interfaces_with_policy(true).await?;
        if !adapter_allows(action, &adapters) {
            return Err(adapter_changed());
        }
        match run_exit_code(adapter_plan(action, interface)?).await? {
            0 => operation_result(action),
            2 => Err(adapter_changed()),
            3 => Err(err(ErrorCode::Busy, "Another IPv6 operation is running")),
            _ => Err(err(
                ErrorCode::Unavailable,
                "Windows could not complete the selected IPv6 repair",
            )),
        }
    }

    fn reset_result(reset_id: &str) -> Result<MaintenanceResult, AppError> {
        Ok(MaintenanceResult {
            message: "Windows IPv6 stack reset completed; restart required".into(),
            details: json!({
                "reboot_required": true,
                "ipv6_backup_dir": backup_root()?.join(reset_id),
                "ipv6_reset_id": reset_id,
            }),
        })
    }

    fn operation_result(action: &MaintenanceAction) -> Result<MaintenanceResult, AppError> {
        let (message, mut details) = match action {
            MaintenanceAction::RenewDhcpv6 { .. } => (
                "Windows requested a DHCPv6 lease on the selected adapter",
                json!({"dhcpv6_renew_requested": true}),
            ),
            MaintenanceAction::RefreshSlaac { .. } => (
                "Windows reset the IPv6 binding to refresh SLAAC on the selected adapter",
                json!({"slaac_refresh_requested": true, "ipv6_binding_reset": true}),
            ),
            MaintenanceAction::ResetIpv6 { .. } => (
                "Windows reset the IPv6 binding on the selected adapter",
                json!({"ipv6_binding_reset": true}),
            ),
            MaintenanceAction::RestartIpv6Adapter { .. } => (
                "Windows restarted the selected adapter",
                json!({"adapter_restarted": true}),
            ),
            MaintenanceAction::FlushDnsCache => (
                "Windows cleared the DNS client cache",
                json!({"dns_cache_flushed": true}),
            ),
            MaintenanceAction::EnableIpv6 { .. } => (
                "Verified IPv6 enabled on the selected network adapter",
                json!({"ipv6_enabled": true}),
            ),
            MaintenanceAction::DisableIpv6 { .. } => (
                "Verified IPv6 disabled on the selected network adapter",
                json!({"ipv6_enabled": false}),
            ),
            _ => {
                return Err(err(
                    ErrorCode::InvalidInput,
                    "Unknown IPv6 maintenance result",
                ))
            }
        };
        details["reboot_required"] = json!(false);
        Ok(MaintenanceResult {
            message: message.into(),
            details,
        })
    }

    pub(in crate::maintenance) fn elevated_result(
        action: &MaintenanceAction,
        code: u32,
    ) -> Result<MaintenanceResult, AppError> {
        if matches!(action, MaintenanceAction::ResetIpv6Stack) && code == 3010 {
            let record = read_record()?
                .filter(|record| record.successful_exit)
                .ok_or_else(|| {
                    err(
                        ErrorCode::Unavailable,
                        "Could not verify IPv6 reset backup status",
                    )
                })?;
            return reset_result(&record.id);
        }
        if code == 0 {
            return operation_result(action);
        }
        let (error, message) = match code as i32 {
            2 => (
                ErrorCode::InvalidInput,
                "The selected Windows adapter changed or no longer meets the repair conditions",
            ),
            3 => (
                ErrorCode::PermissionDenied,
                "Windows refused administrator authorization",
            ),
            4 => (
                ErrorCode::Busy,
                "Another maintenance operation is running or Windows must restart",
            ),
            _ => (
                ErrorCode::Unavailable,
                "Windows could not complete the selected IPv6 repair",
            ),
        };
        Err(err(error, message))
    }

    #[cfg(test)]
    mod tests {
        use super::super::reset_id_from_backup;
        use super::*;
        use std::{
            fs,
            sync::atomic::{AtomicU64, Ordering},
        };

        struct Directory(PathBuf);

        fn directory() -> Directory {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root =
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ipv6-reset-tests");
            fs::create_dir_all(&root).unwrap();
            let root = root.canonicalize().unwrap();
            let path = root.join(format!(
                "fixture-{}-{}-{}",
                std::process::id(),
                bitnet_core::now_ms(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Directory(path)
        }

        impl Drop for Directory {
            fn drop(&mut self) {
                let allowed = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../target/ipv6-reset-tests")
                    .canonicalize()
                    .unwrap();
                if let Ok(resolved) = self.0.canonicalize() {
                    if resolved.parent() == Some(allowed.as_path())
                        && resolved.starts_with(&allowed)
                    {
                        let _ = fs::remove_dir_all(resolved);
                    }
                }
            }
        }

        fn record(directory: &Path, id: &str) -> PathBuf {
            let data = serde_json::to_vec(&ResetRecord {
                id: id.into(),
                boot: 7,
                successful_exit: true,
            })
            .unwrap();
            fs::write(directory.join("status.json"), data).unwrap();
            directory.join("status.json")
        }

        fn read_acknowledgment(path: &Path) -> Option<Vec<u8>> {
            fs::read(path).ok()
        }

        #[test]
        fn reset_ids_cannot_select_arbitrary_paths() {
            assert!(is_reset_id("reset-2468-1234567890-0"));
            for id in [
                "reset-2468-1234567890-0/..",
                "reset-1-2-3-4",
                "reset--1-0",
                "reset-100-9-256",
                "",
                "reset-2468-1234567890-0-1",
            ] {
                assert!(!is_reset_id(id));
            }
            assert_eq!(
                reset_id_from_backup(Path::new("/tmp/ipv6-backups/reset-2468-1234567890-0")),
                Some("reset-2468-1234567890-0")
            );
            assert_eq!(
                reset_id_from_backup(Path::new("/tmp/ipv6-backups/manual")),
                None
            );
        }

        #[test]
        fn acknowledgments_require_the_persisted_reset_and_stay_retryable() {
            let fixture = directory();
            let record_path = record(&fixture.0, "reset-2468-1234567890-0");
            let acknowledgment = fixture.0.join("desktop").join("ipv6-reset-ack");

            let mismatch = acknowledge_at(&fixture.0, &acknowledgment, "reset-2468-9999999999-1");
            assert_eq!(mismatch.unwrap_err().code, ErrorCode::InvalidInput);
            assert_eq!(read_acknowledgment(&acknowledgment), None);
            assert!(record_path.exists());

            acknowledge_at(&fixture.0, &acknowledgment, "reset-2468-1234567890-0").unwrap();
            assert_eq!(
                read_acknowledgment(&acknowledgment).unwrap(),
                b"reset-2468-1234567890-0"
            );
            acknowledge_at(&fixture.0, &acknowledgment, "reset-2468-1234567890-0").unwrap();
        }

        #[test]
        fn a_damaged_record_cannot_be_acknowledged() {
            let fixture = directory();
            fs::write(fixture.0.join("status.json"), b"{\"id\":\"reset-24").unwrap();
            let acknowledgment = fixture.0.join("desktop").join("ipv6-reset-ack");
            assert!(
                acknowledge_at(&fixture.0, &acknowledgment, "reset-2468-1234567890-0").is_err()
            );
            assert_eq!(read_acknowledgment(&acknowledgment), None);
        }

        #[test]
        fn encoded_adapter_plan_fits_the_windows_command_line() {
            let interface =
                InterfaceTarget::parse("e47d5e9c-1234-4321-abcd-1234567890ab@4294967295").unwrap();
            let action = MaintenanceAction::RestartIpv6Adapter {
                interface: interface.clone(),
            };
            let plan = adapter_plan(&action, &interface).unwrap();
            // Count UTF-16 units including space, quotes and the final NUL.
            let length = plan.program.as_os_str().encode_wide().count()
                + 3
                + plan
                    .args
                    .iter()
                    .map(|arg| arg.encode_wide().count() + 3)
                    .sum::<usize>();
            assert!(length <= 32767, "PowerShell command length {length}");
        }

        #[test]
        fn adapter_updates_recheck_identity_binding_role_and_address_origin() {
            use bitnet_core::{
                Ipv6AddressInfo, Ipv6AddressState, Ipv6Lifetime, Ipv6MaintenanceRole, Ipv6Origin,
            };
            let mut row: NetworkInterface = serde_json::from_value(json!({
                "id": "{E47D5E9C-1234-4321-ABCD-1234567890AB}", "index": 18, "name": "test",
                "ipv4": [], "up": true, "wireless": false, "virtual_adapter": false,
                "ipv6_enabled": true
            }))
            .unwrap();
            row.ipv6_maintenance = Ipv6MaintenanceRole::Connected;
            row.ipv6_config.dhcp = Some(true);
            row.ipv6_config.managed = Some(true);
            row.ipv6_config.router_discovery = Some(true);
            row.ipv6_config.trusted = true;
            let mut address = Ipv6AddressInfo::unknown("2001:da8::1".parse().unwrap());
            address.state = Ipv6AddressState::Deprecated;
            address.valid_lifetime = Ipv6Lifetime::Seconds(3600);
            address.prefix_origin = Ipv6Origin::RouterAdvertisement;
            row.ipv6_details.push(address);
            let interface = InterfaceTarget::from_interface(&row).unwrap();
            let dhcp = MaintenanceAction::RenewDhcpv6 {
                interface: interface.clone(),
            };
            let slaac = MaintenanceAction::RefreshSlaac {
                interface: interface.clone(),
            };
            let enable = MaintenanceAction::EnableIpv6 { interface };
            let allowed =
                |action, row: &NetworkInterface| adapter_allows(action, std::slice::from_ref(row));
            assert!(allowed(&slaac, &row));
            assert!(row.ipv6_update().slaac_recommended);
            assert!(!allowed(&dhcp, &row));
            row.ipv6_config.dhcp = None;
            assert!(!allowed(&dhcp, &row));
            let mut empty = row.clone();
            empty.ipv6_details.clear();
            assert!(!allowed(&dhcp, &empty));
            assert!(allowed(&slaac, &empty));
            empty.ipv6_config.managed = Some(false);
            assert!(!allowed(&dhcp, &empty));
            row.ipv6_config.dhcp = Some(true);
            row.ipv6_details[0].prefix_origin = Ipv6Origin::Dhcp;
            assert!(allowed(&dhcp, &row));
            assert!(!allowed(&slaac, &row));
            row.ipv6_config.dhcp = Some(false);
            assert!(!allowed(&dhcp, &row));
            row.ipv6_config.dhcp = Some(true);
            assert!(!adapter_allows(&dhcp, &[row.clone(), row.clone()]));
            row.ipv6_maintenance = Ipv6MaintenanceRole::HostOnly;
            assert!(!allowed(&dhcp, &row));
            row.ipv6_maintenance = Ipv6MaintenanceRole::Connected;
            row.ipv6_enabled = Some(false);
            assert!(!allowed(&dhcp, &row));
            assert!(allowed(&enable, &row));
            row.index += 1;
            assert!(!allowed(&enable, &row));
            row.index -= 1;
            row.id = "e47d5e9c-1234-4321-abcd-1234567890ac".into();
            assert!(!allowed(&enable, &row));
            row.ipv6_config.trusted = false;
            assert!(!allowed(&dhcp, &row));
        }

        #[tokio::test]
        async fn windows_adapter_policy_uses_only_matching_host_paths_and_sources() {
            // Evaluate only the pure policy functions with local fixture objects.
            // Never load the module that dispatches network changes.
            let script = concat!(
                include_str!("ipv6_eligibility.ps1"),
                r#"
$ErrorActionPreference = 'Stop'
$nic = @{ ifIndex = 18; HardwareInterface = $true; InterfaceType = 6; Status = 'Up'; MediaConnectionState = 'Connected' }
$ra = @{ InterfaceIndex = 18; IPAddress = '2001:da8::1'; AddressFamily = 'IPv6'; AddressState = 'Deprecated'
         ValidLifetime = [TimeSpan]::FromHours(1); PrefixOrigin = 'RouterAdvertisement' }
$v4 = @{ InterfaceIndex = 18; IPAddress = '169.254.0.1'; AddressFamily = 'IPv4'; AddressState = 'Preferred'
         ValidLifetime = [TimeSpan]::FromHours(1) }
$route = @{ InterfaceIndex = 18; DestinationPrefix = '::/0'; ValidLifetime = [TimeSpan]::FromHours(1) }
if (!(Test-Ipv6Adapter $nic $false $true @($ra) @())) { exit 11 }
if (Test-Ipv6Adapter $nic $true $true @($v4) @()) { exit 12 }
if (Test-Ipv6Adapter $nic $false $false @($ra) @($route)) { exit 13 }
if (Test-Ipv6Adapter $nic $null $null @($ra) @($route)) { exit 18 }
if (!(Test-Ipv6Adapter $nic $null $true @($ra) @())) { exit 19 }
$nic.MediaConnectionState = 'Disconnected'
if (Test-Ipv6Adapter $nic $true $true @($ra) @($route)) { exit 14 }
$nic.MediaConnectionState = 'Connected'
$nic.HardwareInterface = $false
$nic.InterfaceDescription = 'Hyper-V Virtual Ethernet Adapter #9'
if (Test-Ipv6Adapter $nic $true $true @($ra) @()) { exit 15 }
if (!(Test-Ipv6Adapter $nic $true $true @($ra) @($route))) { exit 16 }
$route.InterfaceIndex = 19
if (Test-Ipv6Adapter $nic $true $true @($ra) @($route)) { exit 17 }
$config = @{ InterfaceIndex = 18; Dhcp = 'Enabled'; ManagedAddressConfiguration = 'Enabled'; RouterDiscovery = 'Enabled' }
$dhcp = $ra.Clone()
$dhcp.PrefixOrigin = 'Dhcp'
$static = $ra.Clone()
$static.PrefixOrigin = 'Manual'
function Check-Methods($rows, $renew, $refresh, $code) {
    if ((Test-Ipv6Update 'ipv6-renew-dhcp' $config $rows) -ne $renew -or
        (Test-Ipv6Update 'ipv6-refresh-slaac' $config $rows) -ne $refresh) { exit $code }
}
Check-Methods @($ra) $false $true 20
Check-Methods @($dhcp) $true $false 21
Check-Methods @($ra,$dhcp) $true $true 22
Check-Methods @($static) $false $false 23
Check-Methods @() $true $false 24
$config.Dhcp = 'Disabled'
Check-Methods @($dhcp) $false $false 28
$config.Dhcp = 'Enabled'
$config.ManagedAddressConfiguration = 'Disabled'
Check-Methods @() $false $true 25
$dhcp.InterfaceIndex = 99
Check-Methods @($dhcp,$ra) $false $true 26
$config.RouterDiscovery = 'Disabled'
Check-Methods @($ra) $false $false 27
$config.RouterDiscovery = 'Enabled'
$config.ManagedAddressConfiguration = 'Enabled'
$invalid = $ra.Clone()
$invalid.AddressState = 'Invalid'
Check-Methods @($invalid) $true $false 29
$expired = $ra.Clone()
$expired.ValidLifetime = [TimeSpan]::Zero
Check-Methods @($expired) $true $false 30
$config.ManagedAddressConfiguration = 'Disabled'
Check-Methods @($invalid) $false $true 31
"#
            );
            assert_eq!(
                run_exit_code(powershell(script, 15).unwrap())
                    .await
                    .unwrap(),
                0
            );
        }

        #[test]
        fn helper_results_describe_only_completed_operations() {
            let target =
                InterfaceTarget::parse("{E47D5E9C-1234-4321-ABCD-1234567890AB}@18").unwrap();
            let renewal = MaintenanceAction::RenewDhcpv6 {
                interface: target.clone(),
            };
            let refresh = MaintenanceAction::RefreshSlaac {
                interface: target.clone(),
            };
            let result = elevated_result(&renewal, 0).unwrap();
            assert_eq!(result.details["dhcpv6_renew_requested"], true);
            assert!(result.details.get("slaac_refresh_requested").is_none());
            let result = elevated_result(&refresh, 0).unwrap();
            assert_eq!(result.details["slaac_refresh_requested"], true);
            assert_eq!(result.details["ipv6_binding_reset"], true);
            assert!(result.details.get("dhcpv6_renew_requested").is_none());
            let reset = MaintenanceAction::ResetIpv6 {
                interface: target.clone(),
            };
            let result = elevated_result(&reset, 0).unwrap();
            assert_eq!(result.details["ipv6_binding_reset"], true);
            assert!(result.details.get("ipv6_enabled").is_none());
            assert!(result.message.contains("reset the IPv6 binding"));
            let enable = MaintenanceAction::EnableIpv6 {
                interface: target.clone(),
            };
            let result = elevated_result(&enable, 0).unwrap();
            assert_eq!(result.details["ipv6_enabled"], true);
            let action = MaintenanceAction::RestartIpv6Adapter { interface: target };
            let result = elevated_result(&action, 0).unwrap();
            assert_eq!(result.details["adapter_restarted"], true);
            assert!(result.details.get("ipv6_enabled").is_none());
            assert_eq!(
                elevated_result(&action, 4).unwrap_err().code,
                ErrorCode::Busy
            );
            assert_eq!(
                elevated_result(&action, 2).unwrap_err().code,
                ErrorCode::InvalidInput
            );
        }
    }
}
