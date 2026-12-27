use super::*;
use std::{net::IpAddr, os::unix::fs::MetadataExt};

const MAX_PROCESS_BYTES: u64 = 256 * 1024;

fn process_data(path: &Path) -> Result<Vec<u8>, ProbeStatus> {
    let file = File::open(path).map_err(status_from_io)?;
    let mut bytes = Vec::new();
    file.take(MAX_PROCESS_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(status_from_io)?;
    if bytes.len() as u64 > MAX_PROCESS_BYTES {
        return Err(ProbeStatus::Unknown);
    }
    Ok(bytes)
}

pub(super) fn processes() -> ProcessInventory {
    let Ok(directories) = fs::read_dir("/proc") else {
        return ProcessInventory {
            incomplete: true,
            ..ProcessInventory::default()
        };
    };
    let uid = unsafe { libc::geteuid() };
    let mut result = ProcessInventory::default();
    for (index, directory) in directories.enumerate() {
        if index >= 8192 {
            result.incomplete = true;
            break;
        }
        let Ok(directory) = directory else {
            result.incomplete = true;
            continue;
        };
        if directory
            .file_name()
            .to_string_lossy()
            .parse::<u32>()
            .is_err()
        {
            continue;
        }
        let path = directory.path();
        if !fs::metadata(&path).is_ok_and(|item| item.uid() == uid) {
            continue;
        }
        let executable = fs::read_link(path.join("exe")).ok();
        let name = executable
            .as_ref()
            .and_then(|file| file.file_name())
            .and_then(|name| name.to_str());
        let Some(browser) = name.and_then(|name| identify(name, executable.as_deref())) else {
            continue;
        };
        let raw = match process_data(&path.join("cmdline")) {
            Ok(raw) => raw,
            Err(ProbeStatus::Absent) => continue,
            Err(status) => {
                result.unavailable.push((browser, status));
                continue;
            }
        };
        let args: Vec<_> = raw
            .split(|byte| *byte == 0)
            .skip(1)
            .filter_map(|arg| std::str::from_utf8(arg).ok())
            .collect();
        if !main_process(browser, &args) {
            continue;
        }
        let mut args = approved_arguments(browser, &args);
        let source = Source::ProcessEnvironment;
        let environment_proxy = match process_data(&path.join("environ")) {
            Ok(raw) => {
                let value = |key: &str| {
                    raw.split(|byte| *byte == 0)
                        .filter_map(|entry| std::str::from_utf8(entry).ok())
                        .filter_map(|entry| entry.split_once('='))
                        .find_map(|(name, value)| {
                            (name == key && !value.is_empty()).then_some(value)
                        })
                };
                if browser == Browser::Chrome
                    && !args.iter().any(|arg| arg.starts_with("--user-data-dir="))
                {
                    if let Some(root) = value("CHROME_USER_DATA_DIR") {
                        args.push(format!("--user-data-dir={root}"));
                    }
                }
                let manual = [
                    "http_proxy",
                    "https_proxy",
                    "all_proxy",
                    "HTTP_PROXY",
                    "HTTPS_PROXY",
                    "ALL_PROXY",
                    "SOCKS_SERVER",
                ]
                .iter()
                .any(|key| value(key).is_some());
                let pac = value("auto_proxy").is_some();
                let bypass = value("no_proxy").or_else(|| value("NO_PROXY")).is_some();
                if manual || pac || bypass {
                    let mut row = proxy_inputs(source, manual, pac, false, bypass);
                    if !manual && !pac {
                        row.proxy = None;
                    }
                    row
                } else {
                    Observation::new(source, ProbeStatus::Absent)
                }
            }
            Err(status) => Observation::new(source, status),
        };
        result.processes.push(BrowserProcess {
            browser,
            executable,
            args,
            environment_proxy,
        });
    }
    result
}

fn identify(name: &str, executable: Option<&Path>) -> Option<Browser> {
    match name {
        "google-chrome" | "google-chrome-stable" => Some(Browser::Chrome),
        "microsoft-edge" | "microsoft-edge-stable" | "msedge" => Some(Browser::Edge),
        "chromium" | "chromium-browser" => Some(Browser::Chromium),
        "firefox" | "firefox-bin" | "firefox-esr" => Some(Browser::Firefox),
        "chrome"
            if executable.is_some_and(|path| {
                path.components().any(|part| part.as_os_str() == "chromium")
            }) =>
        {
            Some(Browser::Chromium)
        }
        "chrome"
            if executable.is_some_and(|path| {
                path.starts_with("/opt/google")
                    || path
                        .components()
                        .any(|part| part.as_os_str() == "google-chrome")
            }) =>
        {
            Some(Browser::Chrome)
        }
        _ => None,
    }
}

pub(super) fn system(context: &Context) -> Vec<Observation> {
    let resolv = Path::new("/etc/resolv.conf");
    let dns = match fs::canonicalize(resolv)
        .map_err(status_from_io)
        .and_then(|path| read_text(&path))
    {
        Ok(text) => {
            let mut row = Observation::new(Source::SystemDns, ProbeStatus::Observed);
            row.dns_endpoint_configured = text.lines().any(|line| {
                let mut tokens = line.split_whitespace();
                tokens.next() == Some("nameserver")
                    && tokens.next().is_some_and(|address| {
                        address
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
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let proxy = if desktop
        .split(':')
        .any(|part| matches!(part, "kde" | "plasma"))
    {
        kde_proxy(context)
    } else if desktop
        .split(':')
        .any(|part| matches!(part, "gnome" | "unity" | "cinnamon"))
    {
        gnome_proxy()
    } else {
        Observation::new(Source::DesktopProxy, ProbeStatus::Unknown)
    };
    vec![proxy, dns]
}

fn gnome_proxy() -> Observation {
    let source = Source::DesktopProxy;
    let get = |schema, key| command_text(Path::new("/usr/bin/gsettings"), &["get", schema, key]);
    let mode = match get("org.gnome.system.proxy", "mode") {
        Ok(text) => match text.trim() {
            "'none'" => ProxyMode::Direct,
            "'manual'" => ProxyMode::Manual,
            "'auto'" => ProxyMode::Pac,
            _ => ProxyMode::Unknown,
        },
        Err(status) => return Observation::new(source, status),
    };
    let mut row = Observation::new(source, ProbeStatus::Observed);
    row.proxy = Some(mode);
    row.bypass_configured = get("org.gnome.system.proxy", "ignore-hosts")
        .is_ok_and(|value| !matches!(value.trim(), "[]" | "@as []"));
    if mode == ProxyMode::Pac {
        row.pac_configured =
            get("org.gnome.system.proxy", "autoconfig-url").is_ok_and(|value| value.trim() != "''");
    }
    if mode == ProxyMode::Manual {
        row.proxy_endpoint_configured = [
            "org.gnome.system.proxy.http",
            "org.gnome.system.proxy.https",
            "org.gnome.system.proxy.socks",
        ]
        .iter()
        .any(|schema| get(schema, "host").is_ok_and(|value| value.trim() != "''"));
    }
    row
}

fn kde_proxy(context: &Context) -> Observation {
    let source = Source::DesktopProxy;
    let Some(config) = &context.config_home else {
        return Observation::new(source, ProbeStatus::Unknown);
    };
    let text = match context
        .user_path(&config.join("kioslaverc"))
        .and_then(|path| read_text(&path))
    {
        Ok(text) => text,
        Err(status) => return Observation::new(source, status),
    };
    let values: Vec<_> = text
        .lines()
        .map(str::trim)
        .skip_while(|line| *line != "[Proxy Settings]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter_map(|line| line.split_once('='))
        .collect();
    let value = |key: &str| {
        values
            .iter()
            .rev()
            .find_map(|(name, value)| (*name == key).then_some(value.trim()))
    };
    let Some(mode) = value("ProxyType") else {
        return Observation::new(source, ProbeStatus::Absent);
    };
    let mut row = Observation::new(source, ProbeStatus::Observed);
    row.proxy = Some(match mode {
        "0" => ProxyMode::Direct,
        "1" => ProxyMode::Manual,
        "2" => ProxyMode::Pac,
        "3" => ProxyMode::AutoDetect,
        "4" => ProxyMode::System,
        _ => ProxyMode::Unknown,
    });
    row.proxy_endpoint_configured = ["httpProxy", "httpsProxy", "socksProxy"]
        .iter()
        .any(|key| value(key).is_some_and(|value| !value.is_empty()));
    row.bypass_configured = value("NoProxyFor").is_some_and(|value| !value.is_empty());
    row.pac_configured = value("Proxy Config Script").is_some_and(|value| !value.is_empty());
    row
}
