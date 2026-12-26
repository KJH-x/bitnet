//! Read-only browser networking evidence for the interactive desktop user.
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

use serde_json::Value;

mod chromium;
mod firefox;
#[cfg(target_os = "linux")]
#[path = "browser_detection/linux.rs"]
mod native;
#[cfg(target_os = "macos")]
#[path = "browser_detection/macos.rs"]
mod native;
#[cfg(windows)]
#[path = "browser_detection/windows.rs"]
mod native;
#[cfg(windows)]
use native::{read_registry, read_registry_view};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Browser {
    Chrome,
    Edge,
    Chromium,
    Firefox,
    Safari,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProbeStatus {
    Observed,
    Absent,
    NotRunning,
    PermissionDenied,
    Unsupported,
    Unknown,
    Stale,
    Conflict,
    NotTested,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    Application,
    ProfileIndex,
    InstallIndex,
    LocalState,
    Preferences,
    UserPreferences,
    LaunchFlags,
    MachinePolicy,
    UserPolicy,
    ManagedPolicy,
    RecommendedPolicy,
    InstallationPolicy,
    SystemProxy,
    SystemProxyRegistry,
    DesktopProxy,
    ProcessEnvironment,
    SystemDns,
    Runtime,
    TargetRequest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProxyMode {
    Direct,
    System,
    Manual,
    Pac,
    AutoDetect,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecureDnsMode {
    Off,
    Default,
    Automatic,
    Secure,
    First,
    Only,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProfileSelection {
    LaunchCandidate,
    DefaultCandidate,
    LastUsed,
    Candidate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Profile {
    pub index: u16,
    pub selection: ProfileSelection,
}

/// Redacted input evidence. Endpoint flags represent presence only.
#[derive(Clone, Debug)]
pub struct Observation {
    pub source: Source,
    pub status: ProbeStatus,
    pub version: Option<String>,
    pub profile: Option<Profile>,
    pub modified: Option<SystemTime>,
    pub proxy: Option<ProxyMode>,
    pub secure_dns: Option<SecureDnsMode>,
    pub pac_configured: bool,
    pub bypass_configured: bool,
    pub proxy_endpoint_configured: bool,
    pub dns_endpoint_configured: bool,
    pub remote_dns: Option<bool>,
}

impl Observation {
    pub fn new(source: Source, status: ProbeStatus) -> Self {
        Self {
            source,
            status,
            version: None,
            profile: None,
            modified: None,
            proxy: None,
            secure_dns: None,
            pac_configured: false,
            bypass_configured: false,
            proxy_endpoint_configured: false,
            dns_endpoint_configured: false,
            remote_dns: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct BrowserReport {
    pub browser: Browser,
    /// State of same-user process discovery.
    pub status: ProbeStatus,
    pub observations: Vec<Observation>,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub system: Vec<Observation>,
    pub browsers: Vec<BrowserReport>,
}

struct BrowserProcess {
    browser: Browser,
    executable: Option<PathBuf>,
    args: Vec<String>,
    #[cfg(target_os = "linux")]
    environment_proxy: Observation,
}

#[derive(Default)]
struct ProcessInventory {
    processes: Vec<BrowserProcess>,
    launch_unavailable: Vec<(Browser, ProbeStatus)>,
    unavailable: Vec<(Browser, ProbeStatus)>,
    incomplete: bool,
}

struct Context {
    home: Option<PathBuf>,
    // Windows profile roots and their Unix counterparts share the collectors.
    #[cfg_attr(not(windows), allow(dead_code))]
    local_app_data: Option<PathBuf>,
    #[cfg_attr(not(windows), allow(dead_code))]
    roaming_app_data: Option<PathBuf>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    config_home: Option<PathBuf>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    chrome_config_home: Option<PathBuf>,
    processes: Vec<BrowserProcess>,
}

impl Context {
    fn user_path(&self, path: &Path) -> Result<PathBuf, ProbeStatus> {
        let mut roots = self
            .home
            .iter()
            .chain(&self.local_app_data)
            .chain(&self.roaming_app_data);
        let root = roots
            .find(|root| path.starts_with(root) && local_absolute_path(path))
            .ok_or(ProbeStatus::PermissionDenied)?;
        let mut checked = (*root).clone();
        // Validate ancestors before opening a profile file. In particular, a
        // Windows junction may lead to another account or a remote share.
        check_user_entry(&fs::symlink_metadata(root).map_err(status_from_io)?)?;
        for component in path.strip_prefix(root).map_err(|_| ProbeStatus::Unknown)? {
            checked.push(component);
            check_user_entry(&fs::symlink_metadata(&checked).map_err(status_from_io)?)?;
        }
        Ok(checked)
    }
}

fn check_user_entry(entry: &fs::Metadata) -> Result<(), ProbeStatus> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if entry.file_attributes() & 0x400 != 0 {
            return Err(ProbeStatus::PermissionDenied);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if entry.uid() != unsafe { libc::geteuid() } {
            return Err(ProbeStatus::PermissionDenied);
        }
    }
    if entry.is_symlink() {
        return Err(ProbeStatus::PermissionDenied);
    }
    Ok(())
}

fn local_absolute_path(path: &Path) -> bool {
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        if !matches!(
            path.components().next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
        ) {
            return false;
        }
        if path.components().any(|part| match part {
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                name.contains(':') || name.ends_with(['.', ' '])
            }
            _ => false,
        }) {
            return false;
        }
        // Refuse mapped drives and removable media in this automatic scan.
        let drive: Vec<u16> = path
            .ancestors()
            .last()
            .unwrap_or(path)
            .to_string_lossy()
            .encode_utf16()
            .chain(Some(0))
            .collect();
        use windows_sys::Win32::{
            Storage::FileSystem::GetDriveTypeW, System::WindowsProgramming::DRIVE_FIXED,
        };
        if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
            return false;
        }
    }
    true
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| local_absolute_path(p))
}

/// Collect once on a worker thread, under the same identity as the GUI.
/// Reading local configuration leaves browser settings and external traffic untouched.
pub fn scan() -> Report {
    let ProcessInventory {
        processes,
        launch_unavailable,
        unavailable,
        incomplete,
    } = native::processes();
    let home = env_path(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let config_home =
        env_path("XDG_CONFIG_HOME").or_else(|| home.as_ref().map(|p| p.join(".config")));
    let context = Context {
        home,
        local_app_data: env_path("LOCALAPPDATA"),
        roaming_app_data: env_path("APPDATA"),
        config_home,
        chrome_config_home: env_path("CHROME_CONFIG_HOME"),
        processes,
    };
    let system = native::system(&context);
    let browsers = [
        Browser::Chrome,
        Browser::Edge,
        Browser::Chromium,
        Browser::Firefox,
        Browser::Safari,
    ]
    .into_iter()
    .map(|browser| {
        let mut observations = Vec::new();
        let status = if browser == Browser::Safari && !cfg!(target_os = "macos") {
            ProbeStatus::Unsupported
        } else if context
            .processes
            .iter()
            .any(|process| process.browser == browser)
        {
            ProbeStatus::Observed
        } else if let Some((_, status)) = unavailable.iter().find(|(value, _)| *value == browser) {
            *status
        } else if incomplete {
            ProbeStatus::Unknown
        } else {
            ProbeStatus::NotRunning
        };
        if status != ProbeStatus::Unsupported {
            match browser {
                Browser::Chrome | Browser::Edge | Browser::Chromium => {
                    chromium::collect(browser, &context, &mut observations);
                }
                Browser::Firefox => firefox::collect(&context, &mut observations),
                Browser::Safari => {
                    #[cfg(target_os = "macos")]
                    observations.push(native::safari_application(&context));
                }
            }
            #[cfg(target_os = "linux")]
            observations.extend(
                context
                    .processes
                    .iter()
                    .filter(|process| process.browser == browser)
                    .map(|process| process.environment_proxy.clone()),
            );
            observations.extend(
                launch_unavailable
                    .iter()
                    .filter(|(value, _)| *value == browser)
                    .map(|(_, status)| Observation::new(Source::LaunchFlags, *status)),
            );
            observations.push(Observation::new(Source::Runtime, ProbeStatus::NotTested));
            observations.push(Observation::new(
                Source::TargetRequest,
                ProbeStatus::NotTested,
            ));
        }
        BrowserReport {
            browser,
            status,
            observations,
        }
    })
    .collect();
    Report { system, browsers }
}

#[cfg(unix)]
fn command_text(program: &Path, arguments: &[&str]) -> Result<String, ProbeStatus> {
    use std::{
        os::fd::AsRawFd,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    let mut child = Command::new(program)
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(status_from_io)?;
    let result = (|| {
        let mut pipe = child.stdout.take().ok_or(ProbeStatus::Unknown)?;
        let fd = pipe.as_raw_fd();
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
            return Err(ProbeStatus::Unknown);
        }
        let start = Instant::now();
        let mut bytes = Vec::new();
        let mut buffer = [0; 4096];
        let mut eof = false;
        while start.elapsed() < Duration::from_secs(1) {
            match pipe.read(&mut buffer) {
                Ok(0) => eof = true,
                Ok(n) if bytes.len() + n <= 256 * 1024 => bytes.extend_from_slice(&buffer[..n]),
                Ok(_) => break,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(status_from_io(error)),
            }
            if let Some(status) = child.try_wait().map_err(status_from_io)? {
                if !status.success() {
                    return Err(ProbeStatus::Unknown);
                }
                if eof {
                    return String::from_utf8(bytes).map_err(|_| ProbeStatus::Unknown);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Err(ProbeStatus::Unknown)
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

fn status_from_io(error: io::Error) -> ProbeStatus {
    match error.kind() {
        io::ErrorKind::NotFound => ProbeStatus::Absent,
        io::ErrorKind::PermissionDenied => ProbeStatus::PermissionDenied,
        _ => ProbeStatus::Unknown,
    }
}

fn read_text(path: &Path) -> Result<String, ProbeStatus> {
    let metadata = fs::symlink_metadata(path).map_err(status_from_io)?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(ProbeStatus::Unknown);
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(ProbeStatus::PermissionDenied);
        }
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(status_from_io)?;
    if !file.metadata().map_err(status_from_io)?.is_file() {
        return Err(ProbeStatus::Unknown);
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(status_from_io)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(ProbeStatus::Unknown);
    }
    if bytes.starts_with(b"\xef\xbb\xbf") {
        bytes.drain(..3);
    }
    String::from_utf8(bytes).map_err(|_| ProbeStatus::Unknown)
}

fn read_json(path: &Path) -> Result<Value, ProbeStatus> {
    serde_json::from_str(&read_text(path)?).map_err(|_| ProbeStatus::Unknown)
}

fn file_modified(path: &Path) -> Option<SystemTime> {
    fs::symlink_metadata(path).ok()?.modified().ok()
}

fn proxy_inputs(
    source: Source,
    manual: bool,
    pac: bool,
    auto_detect: bool,
    bypass: bool,
) -> Observation {
    let mut result = Observation::new(source, ProbeStatus::Observed);
    result.proxy = Some(match (manual, pac, auto_detect) {
        (false, false, false) => ProxyMode::Direct,
        (true, false, false) => ProxyMode::Manual,
        (false, true, false) => ProxyMode::Pac,
        (false, false, true) => ProxyMode::AutoDetect,
        // Presence of multiple sources is evidence, not a resolved route.
        _ => ProxyMode::Unknown,
    });
    result.proxy_endpoint_configured = manual;
    result.pac_configured = pac;
    result.bypass_configured = bypass;
    result
}

fn main_process(browser: Browser, arguments: &[&str]) -> bool {
    !arguments
        .iter()
        .take_while(|arg| **arg != "--")
        .any(|arg| match browser {
            Browser::Firefox => matches!(*arg, "-contentproc" | "--contentproc"),
            Browser::Chrome | Browser::Edge | Browser::Chromium => {
                *arg == "--type" || arg.starts_with("--type=")
            }
            Browser::Safari => false,
        })
}

fn approved_arguments(browser: Browser, arguments: &[&str]) -> Vec<String> {
    let mut result = Vec::new();
    let mut args = arguments.iter().copied().peekable();
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        let (name, inline) = arg
            .split_once('=')
            .map_or((arg, None), |(k, v)| (k, Some(v)));
        match browser {
            Browser::Firefox if matches!(name, "-profile" | "--profile" | "-P" | "--P") => {
                result.push(name.to_owned());
                if let Some(value) = inline.or_else(|| args.next_if(|next| !next.starts_with('-')))
                {
                    result.push(value.to_owned());
                }
            }
            Browser::Chrome | Browser::Edge | Browser::Chromium => match name {
                "--user-data-dir" | "--profile-directory" => {
                    if let Some(value) =
                        inline.or_else(|| args.next_if(|next| !next.starts_with('-')))
                    {
                        result.push(format!("{name}={value}"));
                    }
                }
                "--proxy-server" | "--proxy-pac-url" | "--proxy-bypass-list" => {
                    if inline
                        .or_else(|| args.next_if(|next| !next.starts_with('-')))
                        .is_some_and(|value| !value.is_empty())
                    {
                        result.push(format!("{name}=configured"));
                    }
                }
                "--no-proxy-server" | "--proxy-auto-detect" => result.push(name.to_owned()),
                _ => {}
            },
            _ => {}
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_arguments_redact_endpoints_and_omit_unrelated_data() {
        let args = approved_arguments(
            Browser::Chrome,
            &[
                "--proxy-server=https://user:secret@example.invalid",
                "--user-data-dir",
                "profile",
                "https://private.invalid/?secret=1",
            ],
        );
        assert_eq!(
            args,
            ["--proxy-server=configured", "--user-data-dir=profile"]
        );
        assert!(!main_process(Browser::Chromium, &["--type=renderer"]));
        assert!(main_process(Browser::Chromium, &["--", "--type=renderer"]));
        assert!(approved_arguments(Browser::Chrome, &["--", "--proxy-auto-detect"]).is_empty());
    }

    #[test]
    fn profile_reads_are_limited_to_the_current_users_roots() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path().join("test-home");
        fs::create_dir(&home).unwrap();
        let context = Context {
            home: Some(home.clone()),
            local_app_data: None,
            roaming_app_data: None,
            config_home: None,
            chrome_config_home: None,
            processes: Vec::new(),
        };
        let local = home.join("Preferences");
        let sibling = temporary.path().join("Preferences");
        fs::write(&local, b"\xef\xbb\xbf{}").unwrap();
        fs::write(&sibling, b"{}").unwrap();
        assert_eq!(
            read_json(&context.user_path(&local).unwrap()).unwrap(),
            serde_json::json!({})
        );
        assert_eq!(
            context.user_path(&sibling),
            Err(ProbeStatus::PermissionDenied)
        );
        assert_eq!(
            context.user_path(&home.join("../Preferences")),
            Err(ProbeStatus::PermissionDenied)
        );
        #[cfg(windows)]
        assert_eq!(
            context.user_path(&home.join(".. /Preferences")),
            Err(ProbeStatus::PermissionDenied)
        );
        #[cfg(unix)]
        {
            let link = home.join("Link");
            std::os::unix::fs::symlink(sibling, &link).unwrap();
            assert_eq!(context.user_path(&link), Err(ProbeStatus::PermissionDenied));
        }
    }

    #[test]
    fn competing_proxy_inputs_keep_presence_without_resolving_a_route() {
        let value = proxy_inputs(Source::SystemProxy, true, true, false, true);
        assert_eq!(value.proxy, Some(ProxyMode::Unknown));
        assert!(value.proxy_endpoint_configured && value.pac_configured && value.bypass_configured);
    }
}
