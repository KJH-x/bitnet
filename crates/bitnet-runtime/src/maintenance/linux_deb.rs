use super::{err, plan, run_os_tool, updates::Asset};
use bitnet_core::{AppError, ErrorCode, Scope};
use std::path::PathBuf;

const CORE: &str = "bitnet-core";
const GUI: &str = "bitnet-gui";

pub(super) async fn installed_scope() -> Result<Scope, AppError> {
    let Some(version) = package_version(CORE).await? else {
        return Err(err(
            ErrorCode::Unavailable,
            "The signed updater requires an installed BitNet Full Debian package",
        ));
    };
    if version != bitnet_core::APP_VERSION {
        return Err(err(
            ErrorCode::Incompatible,
            "The installed Debian package does not match this updater. Use its current maintenance tool or the verified manual installer.",
        ));
    }
    // In v1 update metadata, user scope selects core plus GUI and system
    // scope selects core alone. On Debian the installed packages decide.
    Ok(if package_version(GUI).await?.is_some() {
        Scope::User
    } else {
        Scope::System
    })
}

pub(super) async fn recheck_scope(expected: Scope) -> Result<(), AppError> {
    if installed_scope().await? != expected {
        return Err(err(
            ErrorCode::Busy,
            "Installed BitNet components changed; check for updates again",
        ));
    }
    Ok(())
}

async fn package_version(package: &str) -> Result<Option<String>, AppError> {
    let (code, bytes) = run_os_tool(
        plan(
            "/usr/bin/dpkg-query",
            &[
                "--show",
                "--showformat=${db:Status-Status}\t${Version}\n",
                package,
            ],
            10,
        ),
        true,
    )
    .await?;
    if code == 1 && bytes.is_empty() {
        return Ok(None);
    }
    match (code, fields::<2>(&bytes)) {
        (0, Some(["not-installed" | "config-files", _])) => Ok(None),
        (
            0,
            Some(
                ["installed" | "unpacked" | "half-installed" | "half-configured"
                | "triggers-awaited" | "triggers-pending", version],
            ),
        ) if !version.is_empty() => Ok(Some(version.into())),
        _ => Err(err(
            ErrorCode::Unavailable,
            "Could not determine installed BitNet packages",
        )),
    }
}

pub(super) async fn verify_transaction(
    packages: &[PathBuf],
    assets: &[&Asset],
    version: &str,
) -> Result<(), AppError> {
    let architecture = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "i386",
        _ => {
            return Err(err(
                ErrorCode::Unavailable,
                "Unsupported Debian installer architecture",
            ))
        }
    };
    let roles: &[(&str, &str)] = match packages.len() {
        1 => &[("core-deb", CORE)],
        2 => &[("core-deb", CORE), ("gui-deb", GUI)],
        _ => return Err(invalid_transaction()),
    };
    if packages.len() != assets.len() {
        return Err(invalid_transaction());
    }
    for ((package, asset), (kind, name)) in packages.iter().zip(assets).zip(roles) {
        let path = package.to_str().ok_or_else(invalid_transaction)?;
        if asset.platform != "linux"
            || asset.arch != std::env::consts::ARCH
            || asset.kind.as_str() != *kind
            || package.file_name().and_then(|filename| filename.to_str())
                != Some(asset.filename.as_str())
        {
            return Err(invalid_transaction());
        }
        let (code, bytes) = run_os_tool(
            plan(
                "/usr/bin/dpkg-deb",
                &[
                    "--show",
                    "--showformat=${Package}\t${Version}\t${Architecture}\n",
                    path,
                ],
                10,
            ),
            true,
        )
        .await?;
        if code != 0 || fields::<3>(&bytes) != Some([*name, version, architecture]) {
            return Err(invalid_transaction());
        }
    }
    Ok(())
}

fn fields<const N: usize>(bytes: &[u8]) -> Option<[&str; N]> {
    let line = std::str::from_utf8(bytes).ok()?.strip_suffix('\n')?;
    if line.contains(['\r', '\n']) {
        return None;
    }
    let mut items = line.split('\t');
    let mut result = [""; N];
    for field in &mut result {
        *field = items.next()?;
    }
    items.next().is_none().then_some(result)
}

fn invalid_transaction() -> AppError {
    err(
        ErrorCode::Incompatible,
        "The verified Debian packages do not match the Full installer roles, version and architecture",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maintenance::{tests::directory, verified_update_plan};
    use std::{fs, path::Path, process::Command};

    fn fixture(dir: &Path, name: &str, kind: &str, architecture: &str) -> (PathBuf, Asset) {
        let source = dir.join(name);
        fs::create_dir_all(source.join("DEBIAN")).unwrap();
        fs::write(
            source.join("DEBIAN/control"),
            format!(
                "Package: {name}\nVersion: 1.2.3\nArchitecture: {architecture}\nMaintainer: BitNet Fixture <fixture@example.test>\nDescription: Local installer fixture\n"
            ),
        )
        .unwrap();
        let filename = format!("{name}.deb");
        let package = dir.join(&filename);
        let result = Command::new("/usr/bin/dpkg-deb")
            .arg("--build")
            .arg(source)
            .arg(&package)
            .output()
            .unwrap();
        assert!(result.status.success());
        let asset = Asset {
            platform: "linux".into(),
            arch: std::env::consts::ARCH.into(),
            kind: kind.into(),
            filename,
            bytes: 1,
            sha256: String::new(),
            urls: Vec::new(),
        };
        (package, asset)
    }

    #[tokio::test]
    async fn only_matching_ordered_core_and_gui_debs_can_auto_deconfigure() {
        if !Path::new("/usr/bin/dpkg-deb").is_file() {
            return;
        }
        let directory = directory();
        let arch = match std::env::consts::ARCH {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            "x86" => "i386",
            other => panic!("unexpected fixture architecture {other}"),
        };
        let (core, core_asset) = fixture(&directory.0, CORE, "core-deb", arch);
        let (gui, gui_asset) = fixture(&directory.0, GUI, "gui-deb", arch);
        let single = verified_update_plan(
            std::slice::from_ref(&core),
            &[&core_asset],
            "1.2.3",
            Scope::System,
            false,
        )
        .await
        .unwrap();
        assert_eq!(single.args[0], "--install");
        for rollback in [false, true] {
            let pair = verified_update_plan(
                &[core.clone(), gui.clone()],
                &[&core_asset, &gui_asset],
                "1.2.3",
                Scope::System,
                rollback,
            )
            .await
            .unwrap();
            assert_eq!(pair.args[0], "--auto-deconfigure");
            assert_eq!(pair.args[1], "--install");
            assert_eq!(pair.args[2], core.as_os_str());
            assert_eq!(pair.args[3], gui.as_os_str());
        }
        assert!(verify_transaction(
            &[gui.clone(), core.clone()],
            &[&gui_asset, &core_asset],
            "1.2.3",
        )
        .await
        .is_err());
        assert!(
            verify_transaction(&[core, gui], &[&core_asset, &gui_asset], "1.2.3~legacy1",)
                .await
                .is_err()
        );
    }
}
