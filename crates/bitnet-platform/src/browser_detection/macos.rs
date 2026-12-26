use super::*;
use std::{net::IpAddr, os::unix::ffi::OsStrExt, ptr::null_mut};

pub(super) fn safari_application(context: &Context) -> Observation {
    let mut bundles = vec![
        PathBuf::from("/Applications/Safari.app"),
        PathBuf::from("/System/Applications/Safari.app"),
    ];
    bundles.extend(
        context
            .processes
            .iter()
            .filter(|process| process.browser == Browser::Safari)
            .filter_map(|process| process.executable.as_ref())
            .filter_map(|path| {
                path.ancestors()
                    .find(|part| part.extension().is_some_and(|value| value == "app"))
            })
            .filter(|path| context.user_path(path).is_ok())
            .map(Path::to_path_buf),
    );
    let mut row = Observation::new(Source::Application, ProbeStatus::Absent);
    for bundle in bundles {
        let file = bundle.join("Contents/Info.plist");
        match fs::metadata(&file) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => continue,
            Err(error) => {
                let status = status_from_io(error);
                if status != ProbeStatus::Absent {
                    row.status = status;
                }
                continue;
            }
        }
        let get = |key| {
            command_text(
                Path::new("/usr/bin/plutil"),
                &["-extract", key, "raw", "-o", "-", &file.to_string_lossy()],
            )
        };
        match get("CFBundleIdentifier").as_deref().map(str::trim) {
            Ok("com.apple.Safari" | "com.apple.SafariTechnologyPreview") => {
                row.status = ProbeStatus::Observed;
                row.version = get("CFBundleShortVersionString")
                    .ok()
                    .map(|version| version.trim().to_owned())
                    .filter(|version| {
                        version.len() <= 32
                            && version.bytes().any(|byte| byte.is_ascii_digit())
                            && version
                                .bytes()
                                .all(|byte| byte.is_ascii_digit() || byte == b'.')
                    });
                return row;
            }
            Ok(_) => {}
            Err(status) => row.status = *status,
        }
    }
    row
}

pub(super) fn processes() -> ProcessInventory {
    let uid = unsafe { libc::geteuid() }.to_string();
    let Ok(pids) = command_text(Path::new("/bin/ps"), &["-x", "-U", &uid, "-o", "pid="]) else {
        return ProcessInventory {
            incomplete: true,
            ..ProcessInventory::default()
        };
    };
    let mut result = ProcessInventory::default();
    for pid in pids
        .split_whitespace()
        .filter_map(|id| id.parse::<i32>().ok())
    {
        let mut path = [0u8; 4096];
        let length =
            unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
        if length <= 0 {
            continue;
        }
        let end = path
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(path.len());
        let executable = PathBuf::from(std::ffi::OsStr::from_bytes(&path[..end]));
        let browser = match executable.file_name().and_then(|name| name.to_str()) {
            Some(
                "Google Chrome"
                | "Google Chrome Beta"
                | "Google Chrome Dev"
                | "Google Chrome Canary",
            ) => Browser::Chrome,
            Some(
                "Microsoft Edge"
                | "Microsoft Edge Beta"
                | "Microsoft Edge Dev"
                | "Microsoft Edge Canary",
            ) => Browser::Edge,
            Some("Chromium") => Browser::Chromium,
            Some("firefox" | "firefox-bin") => Browser::Firefox,
            Some("Safari" | "Safari Technology Preview") => Browser::Safari,
            _ => continue,
        };
        let args = match process_arguments(pid, browser) {
            Ok(Some(args)) => args,
            Ok(None) => continue,
            Err(status) => {
                result.launch_unavailable.push((browser, status));
                result.unavailable.push((browser, status));
                continue;
            }
        };
        result.processes.push(BrowserProcess {
            browser,
            executable: Some(executable),
            args,
        });
    }
    result
}

fn process_arguments(pid: i32, browser: Browser) -> Result<Option<Vec<String>>, ProbeStatus> {
    if browser == Browser::Safari {
        return Ok(Some(Vec::new()));
    }
    // KERN_PROCARGS2 returns argc, executable path, padding, argv, then environment.
    const KERN_PROCARGS2: i32 = 49;
    let mut name = [libc::CTL_KERN, KERN_PROCARGS2, pid];
    let mut bytes = vec![0u8; 256 * 1024];
    let mut size = bytes.len();
    if unsafe {
        libc::sysctl(
            name.as_mut_ptr(),
            name.len() as u32,
            bytes.as_mut_ptr().cast(),
            &mut size,
            null_mut(),
            0,
        )
    } != 0
    {
        return Err(status_from_io(io::Error::last_os_error()));
    }
    bytes.truncate(size);
    let header: [u8; 4] = bytes
        .get(..4)
        .and_then(|value| value.try_into().ok())
        .ok_or(ProbeStatus::Unknown)?;
    let count = i32::from_ne_bytes(header);
    if !(1..=8192).contains(&count) {
        return Err(ProbeStatus::Unknown);
    }
    let path_end = bytes[4..]
        .iter()
        .position(|byte| *byte == 0)
        .ok_or(ProbeStatus::Unknown)?
        + 4;
    let argv_start = bytes[path_end..]
        .iter()
        .position(|byte| *byte != 0)
        .ok_or(ProbeStatus::Unknown)?
        + path_end;
    let args: Vec<_> = bytes[argv_start..]
        .split(|byte| *byte == 0)
        .take(count as usize)
        .skip(1)
        .filter_map(|arg| std::str::from_utf8(arg).ok())
        .collect();
    Ok(main_process(browser, &args).then(|| approved_arguments(browser, &args)))
}

pub(super) fn system(_: &Context) -> Vec<Observation> {
    let scutil = Path::new("/usr/sbin/scutil");
    let proxy = match command_text(scutil, &["--proxy"]) {
        Ok(text) if text.contains("<dictionary>") => {
            // Only top-level keys describe the default proxy configuration.
            // Scoped settings may differ and remain separate from the default.
            let entries: Vec<_> = text
                .lines()
                .filter_map(|line| {
                    let value = line.strip_prefix("  ")?;
                    if value.starts_with(' ') {
                        return None;
                    }
                    value.split_once(" : ")
                })
                .collect();
            let value = |key| {
                entries
                    .iter()
                    .find_map(|(name, value)| (*name == key).then_some(value.trim()))
            };
            let enabled = |key| value(key) == Some("1");
            let manual = ["HTTPEnable", "HTTPSEnable", "SOCKSEnable"]
                .iter()
                .any(|key| enabled(key));
            let pac = enabled("ProxyAutoConfigEnable");
            let bypass = enabled("ExcludeSimpleHostnames")
                || text.lines().any(|line| {
                    line.starts_with("  ExceptionsList : <array>") && !line.ends_with("{}")
                });
            let mut row = proxy_inputs(
                Source::SystemProxy,
                manual,
                pac,
                enabled("ProxyAutoDiscoveryEnable"),
                bypass,
            );
            if value("__SCOPED__").is_some() && row.proxy == Some(ProxyMode::Direct) {
                row.proxy = Some(ProxyMode::Unknown);
            }
            row
        }
        Ok(_) => Observation::new(Source::SystemProxy, ProbeStatus::Unknown),
        Err(status) => Observation::new(Source::SystemProxy, status),
    };
    let dns = match command_text(scutil, &["--dns"]) {
        Ok(text) => {
            let mut row = Observation::new(Source::SystemDns, ProbeStatus::Observed);
            row.dns_endpoint_configured = text.lines().any(|line| {
                line.trim_start()
                    .split_once(':')
                    .is_some_and(|(key, value)| {
                        key.starts_with("nameserver[")
                            && value
                                .trim()
                                .split('%')
                                .next()
                                .is_some_and(|address| address.parse::<IpAddr>().is_ok())
                    })
            });
            if !row.dns_endpoint_configured {
                row.status = ProbeStatus::Absent;
            }
            row
        }
        Err(status) => Observation::new(Source::SystemDns, status),
    };
    vec![proxy, dns]
}
