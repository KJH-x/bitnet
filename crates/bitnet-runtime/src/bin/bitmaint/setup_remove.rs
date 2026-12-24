//! Interactive removal uses registered BitNet products only. No caller-supplied
//! product codes, executable paths, purge flags or credentials cross UAC.
use super::*;

pub(super) fn validate(mode: Mode, inventory: &Inventory, consent: &str) -> Result<(), AppError> {
    inventory.validate_upgrade(mode.value())?;
    validate_consent(mode, inventory, Some(consent))?;
    if inventory.user.is_some() && inventory.machine.is_some() {
        return Err(unavailable(
            "Both BitNet clients are installed. Use the individual Windows uninstall entries.",
        ));
    }
    if inventory.client().is_none() && (mode != Mode::Machine || inventory.system.is_none()) {
        return Err(unavailable("No matching BitNet installation was found"));
    }
    Ok(())
}

fn still_installed(entry: &Product) -> Result<bool, AppError> {
    match setup_probe::product(entry.package)? {
        None => Ok(false),
        Some(p) if p.code.eq_ignore_ascii_case(&entry.code) && p.version == entry.version => {
            Ok(true)
        }
        Some(_) => Err(unavailable(
            "The installed BitNet product changed during removal",
        )),
    }
}

async fn remove_one(entry: &Product) -> Result<(), AppError> {
    if !still_installed(entry)? {
        return Err(unavailable(
            "The selected BitNet product is no longer installed",
        ));
    }
    windows_setup::uninstall(&entry.code, payload(entry.package)).await?;
    if still_installed(entry)? {
        return Err(unavailable(
            "Windows Installer left the selected BitNet product registered",
        ));
    }
    Ok(())
}

async fn restore_service(
    service: &Product,
    package: Option<&VerifiedPackage>,
    policy: ServiceStartup,
    running: bool,
) -> Result<(), AppError> {
    if !still_installed(service)? {
        let package =
            package.ok_or_else(|| unavailable("The BitNet service MSI is no longer registered"))?;
        windows_setup::install(package, InstallOperation::Rollback).await?;
        verify_installed(Package::Service, package)?;
        windows_setup::set_service_recovery()?;
    }
    policy.restore(running).await
}

pub(super) async fn run(
    mode: Mode,
    inventory: &Inventory,
    consent: &str,
) -> Result<Warnings, AppError> {
    let stage = setup_stage()?;
    let _handoff = bitnet_runtime::maintenance::HandoffLock::acquire()?;
    let client = inventory.client();
    let service = inventory.system.as_ref().filter(|_| mode == Mode::Machine);
    // The client contains the service MSI. Stage it before touching either
    // product so a failed second uninstall can restore the original service.
    let rollback = if let (Some(_), Some(system)) = (client, service) {
        Some(previous(&stage, Some(system), service_source(inventory)?.as_deref(),
            None, &mut Warnings::default())?
            .and_then(|p| p.usable)
            .ok_or_else(|| unavailable("Provide the installed service MSI and its signature in rollback before removing both products"))?)
    } else {
        None
    };
    let policy = service.map(|_| ServiceStartup::read()).transpose()?;
    let current = setup_probe::inventory()?;
    validate(mode, &current, consent)?;
    setup_msi::check()?;
    let approved = roots(&current)?;
    close_clients(&current, &approved).await?;
    let running = current.service.running;
    let result = async {
        if let Some(system) = service {
            stop_system_service(&approved).await?;
            remove_one(system).await?;
        }
        if let Some(client) = client {
            remove_one(client).await?;
        }
        Ok(())
    }
    .await;
    if let Err(error) = result {
        let mut recovery = Recovery::default();
        if let Some(client) = client {
            recovery.record(
                "client registration",
                still_installed(client).and_then(|present| {
                    present
                        .then_some(())
                        .ok_or_else(|| unavailable("The BitNet client is no longer registered"))
                }),
            );
        }
        if let (Some(service), Some(policy)) = (service, policy) {
            recovery.record(
                "service registration and state",
                restore_service(service, rollback.as_ref(), policy, running).await,
            );
        }
        let complete = recovery.complete();
        let error = recovery.finish(error, stage.recovery_directory());
        if !complete {
            stage.retain_for_recovery();
        }
        return Err(error);
    }
    Ok(Warnings::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn component(package: Package) -> Option<Product> {
        Some(Product {
            code: String::from("fixture"),
            package,
            version: APP_VERSION.into(),
        })
    }

    #[test]
    fn removal_only_accepts_the_paired_or_individually_installed_components() {
        let mut inventory = Inventory::fixture();
        let validate_modes = |i: &Inventory, personal: bool, machine: bool| {
            let consent = i.process_revision().unwrap();
            assert_eq!(validate(Mode::Personal, i, &consent).is_ok(), personal);
            assert_eq!(validate(Mode::Machine, i, &consent).is_ok(), machine);
        };
        validate_modes(&inventory, false, false);
        inventory.user = component(Package::User);
        validate_modes(&inventory, true, false);
        inventory.machine = component(Package::Machine);
        validate_modes(&inventory, false, false);
        inventory.user = None;
        validate_modes(&inventory, false, true);
        inventory.system = component(Package::Service);
        validate_modes(&inventory, false, false);
        inventory.service.installed = true;
        validate_modes(&inventory, false, true);
        inventory.machine = None;
        validate_modes(&inventory, false, true);
    }

    #[test]
    fn removal_rejects_a_stale_confirmation_even_after_clients_exit() {
        let mut inventory = Inventory::fixture();
        inventory.machine = component(Package::Machine);
        let empty = inventory.process_revision().unwrap();
        inventory
            .processes
            .verified
            .push(setup_processes::ProcessIdentity {
                pid: 51,
                creation_time: 100,
                session: 3,
                role: Role::Tray,
                user_sid: "other".into(),
                root: RootKind::Client,
            });
        let original = inventory.process_revision().unwrap();
        assert!(validate(Mode::Machine, &inventory, &original).is_ok());
        assert!(validate(Mode::Machine, &inventory, &empty).is_err());
        inventory.processes.verified[0].creation_time += 1;
        assert!(validate(Mode::Machine, &inventory, &original).is_err());
        inventory.processes.verified.clear();
        assert!(validate(Mode::Machine, &inventory, &original).is_err());
    }
}
