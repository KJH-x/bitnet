//! Queries and runs service hosts. This module never installs, starts, or removes a service.
use bitnet_core::{AppError, ServiceStatus};
use std::sync::LazyLock;
use tokio::sync::watch;

// The SCM can request a stop before the engine has started polling. Keep the
// value even when no one is listening, including between two select! calls.
static STOPPING: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::channel(false).0);

pub fn is_stopping() -> bool {
    *STOPPING.borrow()
}

pub async fn stopped() {
    wait_for_stop(STOPPING.subscribe()).await;
}

async fn wait_for_stop(mut signal: watch::Receiver<bool>) {
    let _ = signal.wait_for(|stopping| *stopping).await;
}

#[cfg(windows)]
#[path = "service_windows.rs"]
mod native;

#[cfg(windows)]
pub use native::service_timing;

pub fn status() -> ServiceStatus {
    #[cfg(windows)]
    {
        native::status()
    }
    #[cfg(unix)]
    {
        unix_status()
    }
}
pub fn is_admin() -> bool {
    #[cfg(windows)]
    {
        native::is_admin()
    }
    #[cfg(unix)]
    {
        unsafe { libc::geteuid() == 0 }
    }
}
pub fn run(
    callback: impl FnOnce() -> Result<(), AppError> + Send + 'static,
) -> Result<(), AppError> {
    STOPPING.send_replace(false);
    #[cfg(windows)]
    {
        native::run(callback)
    }
    #[cfg(unix)]
    {
        callback()
    }
}

/// Notify systemd only when called by a live, functioning engine iteration.
pub fn notify_ready() -> Result<(), AppError> {
    notify("READY=1")
}
#[cfg(target_os = "linux")]
pub fn notify_credentials_unavailable() -> Result<(), AppError> {
    notify("STATUS=credentials unavailable")
}

pub fn notify_watchdog() -> Result<(), AppError> {
    notify("WATCHDOG=1")
}

#[cfg(target_os = "linux")]
pub fn linux_systemctl() -> &'static str {
    if std::path::Path::new("/usr/bin/systemctl").is_file() {
        "/usr/bin/systemctl"
    } else {
        "/bin/systemctl"
    }
}

#[cfg(target_os = "linux")]
pub fn linux_unit_fragment() -> Result<Option<std::path::PathBuf>, AppError> {
    let (code, output) = bounded_output(
        linux_systemctl(),
        &[
            "show",
            "--property=FragmentPath",
            "--value",
            "bitnet.service",
        ],
    )?;
    if code != Some(0) {
        return Err(crate::error(
            bitnet_core::ErrorCode::Unavailable,
            "Could not query the active BitNet system unit",
        ));
    }
    let path = output.trim();
    Ok((!path.is_empty()).then(|| std::path::PathBuf::from(path)))
}

#[cfg(target_os = "linux")]
pub fn linux_credential_delivery() -> Result<&'static str, AppError> {
    let (code, version) = bounded_output(
        linux_systemctl(),
        &["show", "--property=Version", "--value"],
    )?;
    let major = version
        .trim()
        .split(['.', '-', '~'])
        .next()
        .and_then(|part| part.parse::<u32>().ok());
    match (code, major) {
        (Some(0), Some(247..)) => Ok("systemd-native"),
        (Some(0), Some(237..247)) => Ok("runtime-directory"),
        (Some(0), Some(_)) => Err(crate::error(
            bitnet_core::ErrorCode::Incompatible,
            "The BitNet system service requires systemd 237 or newer",
        )),
        _ => Err(crate::error(
            bitnet_core::ErrorCode::Unavailable,
            "Could not determine the running systemd version",
        )),
    }
}

fn notify(message: &str) -> Result<(), AppError> {
    #[cfg(target_os = "linux")]
    {
        use std::os::{
            linux::net::SocketAddrExt,
            unix::net::{SocketAddr, UnixDatagram},
        };
        let Some(path) = std::env::var_os("NOTIFY_SOCKET") else {
            return Ok(());
        };
        use std::os::unix::ffi::OsStrExt;
        let path = path.as_os_str().as_bytes();
        let addr = if path.first() == Some(&b'@') {
            SocketAddr::from_abstract_name(&path[1..])
        } else {
            SocketAddr::from_pathname(std::path::Path::new(std::ffi::OsStr::from_bytes(path)))
        }
        .map_err(crate::io_error)?;
        UnixDatagram::unbound()
            .and_then(|s| s.send_to_addr(message.as_bytes(), &addr))
            .map_err(crate::io_error)?;
    }
    let _ = message;
    Ok(())
}

#[cfg(unix)]
fn unix_status() -> ServiceStatus {
    #[cfg(target_os = "linux")]
    {
        let result = bounded_output(
            linux_systemctl(),
            &[
                "show",
                crate::UNIX_SERVICE_NAME,
                "--property=LoadState",
                "--property=ActiveState",
                "--property=UnitFileState",
                "--no-pager",
            ],
        );
        let unit = result
            .ok()
            .and_then(|(code, output)| linux_service_status(code, &output));
        unit.unwrap_or_else(|| ServiceStatus {
            installed: std::path::Path::new("/etc/systemd/system/bitnet.service").exists()
                || std::path::Path::new("/usr/lib/systemd/system/bitnet.service").exists()
                || std::path::Path::new("/lib/systemd/system/bitnet.service").exists(),
            running: false,
            enabled: false,
            detail: Some("System service state could not be queried".into()),
        })
    }
    #[cfg(target_os = "macos")]
    {
        let plist = std::path::Path::new("/Library/LaunchDaemons/top.nsapi.bitnet.plist");
        let job = bounded_output(
            "/bin/launchctl",
            &["print", &format!("system/{}", crate::MACOS_SERVICE_LABEL)],
        );
        let job = job.as_ref().ok().map(|(code, text)| (*code, text.as_str()));
        let installed = plist.exists();
        let startup = if installed || job.is_some_and(|(code, _)| code == Some(0)) {
            bounded_output("/bin/launchctl", &["print-disabled", "system"])
                .ok()
                .and_then(|(code, output)| {
                    if code == Some(0) {
                        macos_startup_enabled(&output)
                    } else {
                        None
                    }
                })
        } else {
            None
        };
        macos_service_status(installed, job, startup)
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_service_status(code: Option<i32>, output: &str) -> Option<ServiceStatus> {
    let property = |name| output.lines().find_map(|line| line.strip_prefix(name));
    let load = property("LoadState=")?;
    if load == "not-found" {
        let running = matches!(
            property("ActiveState="),
            Some("active" | "reloading" | "refreshing")
        );
        return Some(ServiceStatus {
            installed: running,
            running,
            ..ServiceStatus::default()
        });
    }
    if code != Some(0) || load.is_empty() {
        return None;
    }
    let active = property("ActiveState=")?;
    let unit_file = property("UnitFileState=")?;
    Some(ServiceStatus {
        installed: true,
        running: matches!(active, "active" | "reloading" | "refreshing"),
        // enabled-runtime is stored under /run and disappears at reboot.
        enabled: unit_file == "enabled",
        detail: matches!(active, "activating" | "deactivating")
            .then(|| "System service is changing state".into()),
    })
}

#[cfg(any(target_os = "macos", test))]
fn macos_startup_enabled(output: &str) -> Option<bool> {
    // A missing override leaves BitNet's installed LaunchDaemon enabled.
    let (overrides, _) = output
        .trim_start()
        .strip_prefix("disabled services =")?
        .trim_start()
        .strip_prefix('{')?
        .split_once('}')?;
    for line in overrides.lines() {
        if let Some((label, value)) = line.split_once("=>") {
            if label.trim().trim_matches('"') == crate::MACOS_SERVICE_LABEL {
                return match value.trim().trim_end_matches(';') {
                    "false" | "enabled" => Some(true),
                    "true" | "disabled" => Some(false),
                    _ => None,
                };
            }
        }
    }
    Some(true)
}

#[cfg(any(target_os = "macos", test))]
fn macos_service_status(
    installed: bool,
    job: Option<(Option<i32>, &str)>,
    startup: Option<bool>,
) -> ServiceStatus {
    let (installed, running, detail) = match job {
        Some((Some(0), output)) => {
            let running = output.lines().any(|line| line.trim() == "state = running");
            (
                true,
                running,
                (!running).then(|| "The launchd job is loaded but not running".into()),
            )
        }
        // launchctl reports an absent/unloaded service as ESRCH or 113.
        Some((Some(3 | 113), _)) => (installed, false, None),
        _ => (
            installed,
            false,
            Some("Could not query the launchd job state".into()),
        ),
    };
    ServiceStatus {
        installed,
        running,
        enabled: installed && startup == Some(true),
        detail: detail.or_else(|| {
            (installed && startup.is_none())
                .then(|| "Could not query the launchd startup setting".into())
        }),
    }
}

#[cfg(unix)]
fn bounded_output(program: &str, args: &[&str]) -> Result<(Option<i32>, String), AppError> {
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(crate::io_error)?;
    use std::io::Read;
    let output = child.stdout.take().ok_or_else(|| {
        crate::error(
            bitnet_core::ErrorCode::Unavailable,
            "Service status output is unavailable",
        )
    })?;
    let reader = match std::thread::Builder::new()
        .name("bitnet-service-query".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            output.take(32 * 1024 + 1).read_to_end(&mut bytes)?;
            if bytes.len() > 32 * 1024 {
                return Err(std::io::Error::other("Service status output exceeds limit"));
            }
            Ok(bytes)
        }) {
        Ok(reader) => reader,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(crate::io_error(error));
        }
    };
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(crate::io_error)? {
            let bytes = reader
                .join()
                .map_err(|_| {
                    crate::error(
                        bitnet_core::ErrorCode::Unavailable,
                        "Service status reader failed",
                    )
                })?
                .map_err(crate::io_error)?;
            return Ok((status.code(), String::from_utf8_lossy(&bytes).into_owned()));
        }
        if start.elapsed() > Duration::from_secs(3) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err(crate::error(
                bitnet_core::ErrorCode::Unavailable,
                "Service status query timed out",
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stop_wakes_all_waiters_and_remains_latched_between_checks() {
        use std::time::Duration;
        let (stop, initial) = watch::channel(false);
        let first = tokio::spawn(wait_for_stop(initial));
        let second = tokio::spawn(wait_for_stop(stop.subscribe()));
        tokio::task::yield_now().await;
        assert!(!first.is_finished() && !second.is_finished());
        stop.send_replace(true);
        tokio::time::timeout(Duration::from_secs(1), async {
            first.await.unwrap();
            second.await.unwrap();
            wait_for_stop(stop.subscribe()).await;
        })
        .await
        .unwrap();
    }

    #[test]
    fn systemd_status_uses_separate_load_active_and_persistent_enable_states() {
        let state = |active, unit_file| {
            linux_service_status(
                Some(0),
                &format!("LoadState=loaded\nActiveState={active}\nUnitFileState={unit_file}\n"),
            )
            .unwrap()
        };
        let running = state("active", "disabled");
        assert!(running.installed && running.running && !running.enabled);
        let stopped = state("inactive", "enabled");
        assert!(stopped.installed && !stopped.running && stopped.enabled);
        assert!(!state("active", "enabled-runtime").enabled);
        assert!(
            !linux_service_status(Some(1), "LoadState=not-found")
                .unwrap()
                .installed
        );
        assert!(linux_service_status(Some(0), "LoadState=loaded").is_none());
    }

    #[test]
    fn launchd_bootout_preserves_installation_and_boot_preference() {
        let stopped = macos_service_status(true, Some((Some(113), "")), Some(true));
        assert!(stopped.installed && stopped.enabled && !stopped.running);
        assert!(stopped.detail.is_none());

        let running = macos_service_status(
            true,
            Some((Some(0), "system/top.nsapi.bitnet = {\n\tstate = running\n}")),
            Some(false),
        );
        assert!(running.installed && running.running && !running.enabled);
        assert!(running.detail.is_none());

        let unknown = macos_service_status(true, Some((Some(1), "")), Some(true));
        assert!(unknown.detail.is_some());
    }

    #[test]
    fn launchd_startup_parser_accepts_both_override_formats() {
        let setting =
            |entry| macos_startup_enabled(&format!("disabled services = {{\n{entry}\n}}"));
        assert_eq!(setting("\"top.nsapi.bitnet\" => true"), Some(false));
        assert_eq!(setting("\"top.nsapi.bitnet\" => disabled"), Some(false));
        assert_eq!(setting("\"top.nsapi.bitnet\" => enabled"), Some(true));
        assert_eq!(setting("\"top.nsapi.bitnet\" => false"), Some(true));
        assert_eq!(
            setting("\"top.nsapi.bitnet.keychain\" => disabled"),
            Some(true)
        );
        assert_eq!(setting("\"top.nsapi.bitnet\" => unknown"), None);
        assert_eq!(
            macos_startup_enabled("disabled services = {}\nlogin item associations = {}"),
            Some(true)
        );
        assert_eq!(macos_startup_enabled("system = {}"), None);
    }
}
