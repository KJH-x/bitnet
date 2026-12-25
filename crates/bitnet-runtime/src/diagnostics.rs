//! On-demand diagnostics in the interactive user's context.
use bitnet_core::{
    AppError, AuthState, ErrorCode, Health, HealthStatus, Scope, Settings, Snapshot, APP_VERSION,
};
use futures_util::{stream, StreamExt};
use serde::Deserialize;
use std::{
    fmt::Write as _,
    io::Read as _,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

type Rows = Vec<Vec<String>>;

#[path = "diagnostics_ipv6.rs"]
mod ipv6;
pub use ipv6::{Ipv6Assessment, Ipv6Outcome, Ipv6RepairAdapter, Ipv6RepairKind};

const DNS_NAME: &str = "www.bit.edu.cn";
const CAMPUS_DNS: [Ipv4Addr; 2] = [Ipv4Addr::new(10, 0, 32, 32), Ipv4Addr::new(10, 0, 32, 33)];
#[cfg(not(windows))]
const ROUTE_TARGETS: [&str; 6] = [
    "223.5.5.5",
    "2400:3200::1",
    "10.0.0.55",
    "10.0.0.54",
    "10.0.32.32",
    "10.0.32.33",
];
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const OUTPUT_LIMIT: usize = 512 * 1024;

#[derive(Debug, Clone)]
pub struct Report {
    pub title: &'static str,
    pub versions: String,
    pub sections: Vec<Section>,
    pub checked_at: u64,
    pub findings: Vec<String>,
    pub summary: Vec<(String, String)>,
    pub text: String,
    pub ipv6: Ipv6Assessment,
    html: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct NativeEvidence {
    adapters: Rows,
    routes: Rows,
    egress: Rows,
    proxies: Rows,
    processes: Rows,
    sockets: Rows,
    relations: Rows,
    interception: Rows,
    reachability: Rows,
    controllers: Rows,
    unavailable: Vec<String>,
    #[cfg(windows)]
    partial: bool,
    ipv6: ipv6::NativeIpv6,
}

fn t(english: bool, zh: &'static str, en: &'static str) -> &'static str {
    if english {
        en
    } else {
        zh
    }
}

fn unavailable(english: bool, zh: &'static str, en: &'static str) -> AppError {
    AppError::new(ErrorCode::Unavailable, t(english, zh, en))
}

pub async fn collect(snapshot: Snapshot, english: bool) -> Report {
    let simulation = snapshot
        .capabilities
        .iter()
        .any(|item| item == "simulation");
    collect_with_ipv6(Some(snapshot), english, simulation, None, None).await
}

pub async fn probe_ipv6_locally(settings: &Settings, simulation: bool) -> HealthStatus {
    let mut health = HealthStatus::default();
    if simulation {
        return health;
    }
    let interfaces = bitnet_platform::network::interfaces().unwrap_or_default();
    crate::health_probe::run_ipv6(settings, None, &interfaces, &mut health).await;
    health
}

pub async fn collect_with_ipv6(
    snapshot: Option<Snapshot>,
    english: bool,
    simulation: bool,
    fresh_health: Option<HealthStatus>,
    selected: Option<crate::maintenance::InterfaceTarget>,
) -> Report {
    collect_with_probe_settings(snapshot, english, simulation, fresh_health, selected, None).await
}

/// Rechecks can reuse saved probe settings even without a connected engine.
pub async fn collect_with_probe_settings(
    snapshot: Option<Snapshot>,
    english: bool,
    simulation: bool,
    fresh_health: Option<HealthStatus>,
    selected: Option<crate::maintenance::InterfaceTarget>,
    probe_settings: Option<(Vec<String>, u64)>,
) -> Report {
    // The local fallback snapshot carries the client's version and user scope.
    // Only an actual IPC snapshot identifies the connected engine.
    let engine_scope = snapshot.as_ref().map(|s| s.scope);
    let mut snapshot = snapshot.unwrap_or_else(|| Snapshot::new(Scope::User));
    if let Some((targets, timeout)) = probe_settings {
        snapshot.settings.ipv6_targets = targets;
        snapshot.settings.request_timeout_secs = timeout;
    }
    let checked_at = bitnet_core::now_secs();
    let simulation = simulation
        || snapshot
            .capabilities
            .iter()
            .any(|item| item == "simulation");
    let fresh = match fresh_health {
        _ if simulation => snapshot.health.clone(),
        Some(health) => health,
        None => probe_ipv6_locally(&snapshot.settings, false).await,
    };
    let (native, dns, probes, reference, repeated_dns_failure, campus_icmp) = if simulation {
        (
            NativeEvidence::default(),
            vec![],
            vec![],
            ipv6::ReferenceProbe::default(),
            false,
            campus_icmp_unavailable(english, true),
        )
    } else {
        let destinations = ipv6::route_targets(&fresh);
        let native = tokio::task::spawn_blocking(move || native_evidence(&destinations, None));
        let interface = snapshot.active_binding.as_ref().and_then(|bound| {
            snapshot
                .interfaces
                .iter()
                .find(|i| i.index == bound.interface_index)
        });
        let (native, dns, probes, reference, repeated_dns_failure, campus_icmp, web) = tokio::join!(
            native,
            check_dns(&snapshot),
            check_targets(),
            ipv6::reference_probe(&fresh, &snapshot.settings),
            ipv6::confirm_dns_failure(&fresh, &snapshot.settings),
            campus_icmp(english),
            crate::health_probe::run_web(&snapshot.settings, interface),
        );
        snapshot.health = web;
        (
            native.unwrap_or_else(|_| NativeEvidence {
                unavailable: vec!["operating-system evidence".into()],
                ..NativeEvidence::default()
            }),
            dns,
            probes,
            reference,
            repeated_dns_failure,
            campus_icmp,
        )
    };
    let controller = if simulation {
        vec![]
    } else {
        read_controller_chains(&native.controllers).await
    };
    let resampled =
        if let Some(index) = ipv6::pending_address_check(&native.ipv6, &fresh, selected.as_ref()) {
            tokio::time::sleep(Duration::from_secs(5)).await;
            tokio::task::spawn_blocking(move || native_evidence(&[], Some(index)))
                .await
                .ok()
        } else {
            None
        };
    let mut ipv6 = ipv6::assess(
        &native.ipv6,
        fresh,
        selected.as_ref(),
        resampled.as_ref().map(|evidence| &evidence.ipv6),
        &reference,
        repeated_dns_failure,
        english,
    );
    ipv6.add_probe_results(&snapshot.settings, english);
    let mut ipv6_rows = ipv6::evidence_rows(&native.ipv6, &ipv6.health, &reference);
    if let Some(resampled) = &resampled {
        ipv6_rows.extend(ipv6::resample_rows(&resampled.ipv6));
    }
    snapshot.health.ipv6 = ipv6.health.ipv6.clone();
    snapshot.health.ipv6_status = ipv6.health.ipv6_status;
    snapshot.health.ipv6_checked_at = ipv6.health.ipv6_checked_at;
    snapshot.health.local_ipv6 = ipv6.health.local_ipv6;
    snapshot.health.public_ipv6 = ipv6.health.public_ipv6;
    snapshot.health.ipv6_detail = ipv6.health.ipv6_detail.clone();
    snapshot.health.ipv6_probes = ipv6.health.ipv6_probes.clone();
    render(
        snapshot,
        engine_scope,
        native,
        ReportRows {
            dns,
            tcp: probes,
            controller,
            ipv6: ipv6_rows,
            campus_icmp,
            checked_at,
        },
        ipv6,
        english,
        simulation,
    )
}

struct ReportRows {
    dns: Rows,
    tcp: Rows,
    controller: Rows,
    ipv6: Rows,
    campus_icmp: Rows,
    checked_at: u64,
}

pub async fn open_in_browser(
    report: std::sync::Arc<Report>,
    english: bool,
) -> Result<(), AppError> {
    let failure = || unavailable(english, "未能打开浏览器报告", "Could not open the report");
    tokio::task::spawn_blocking(move || {
        let directory = bitnet_platform::paths(Scope::User)?
            .data_dir
            .join("diagnostics");
        bitnet_platform::prepare_private_directory(&directory)?;
        let file = directory.join("latest.html");
        bitnet_platform::write_private_file(&file, report.html.as_bytes())?;
        let uri = url::Url::from_file_path(&file)
            .map_err(|_| unavailable(english, "报告路径有误", "The report path is invalid"))?;
        if launch_browser(uri.as_str()) {
            Ok(())
        } else {
            Err(unavailable(
                english,
                "未能打开浏览器报告",
                "Could not open the report",
            ))
        }
    })
    .await
    .map_err(|_| failure())?
}

/// Open the engine's log directory in the user's desktop file manager.
pub async fn open_log_folder(scope: bitnet_core::Scope) -> bool {
    tokio::task::spawn_blocking(move || {
        let Ok(paths) = bitnet_platform::paths(scope) else {
            return false;
        };
        paths.log_dir.is_dir() && paths.log_dir.to_str().is_some_and(launch_browser)
    })
    .await
    .unwrap_or(false)
}

#[cfg(windows)]
pub(super) fn launch_browser(uri: &str) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let target: Vec<u16> = uri.encode_utf16().chain([0]).collect();
    let operation: Vec<u16> = "open".encode_utf16().chain([0]).collect();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    result as isize > 32
}

#[cfg(not(windows))]
pub(super) fn launch_browser(uri: &str) -> bool {
    #[cfg(target_os = "macos")]
    let program = "/usr/bin/open";
    #[cfg(not(target_os = "macos"))]
    let program = "/usr/bin/xdg-open";
    Command::new(program)
        .arg(uri)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(unix)]
fn capture(program: &Path, args: &[&str], timeout: Duration) -> Option<String> {
    capture_result(program, args, timeout)
        .and_then(|(ok, output)| (ok == Some(true)).then_some(output))
}

fn capture_result(
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> Option<(Option<bool>, String)> {
    let mut process = Command::new(program);
    process
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        process.creation_flags(0x0800_0000);
    }
    let mut child = process.spawn().ok()?;
    let pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.take(OUTPUT_LIMIT as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() <= OUTPUT_LIMIT).then(|| decode_output(&bytes))
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status.success()),
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(30))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    reader.join().ok().flatten().map(|output| (status, output))
}

fn decode_output(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.into();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_OEMCP};
        let mut utf16 = vec![0; bytes.len()];
        // Windows networking utilities write the system OEM code page when piped.
        let length = unsafe {
            MultiByteToWideChar(
                CP_OEMCP,
                0,
                bytes.as_ptr(),
                bytes.len() as i32,
                utf16.as_mut_ptr(),
                utf16.len() as i32,
            )
        };
        if length > 0 {
            return String::from_utf16_lossy(&utf16[..length as usize]);
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

const CAMPUS_ICMP: [(&str, &str, &[&str]); 3] = [
    ("10.0.0.55", "ping", &["-n", "4", "-w", "1000", "10.0.0.55"]),
    (
        "10.0.0.55",
        "tracert -d",
        &["-d", "-h", "16", "-w", "800", "10.0.0.55"],
    ),
    (
        "10.0.0.54",
        "tracert -d",
        &["-d", "-h", "16", "-w", "800", "10.0.0.54"],
    ),
];

fn campus_icmp_unavailable(english: bool, simulation: bool) -> Rows {
    let reason = if simulation {
        t(english, "模拟模式未执行", "Skipped in simulation")
    } else {
        t(english, "仅支持 Windows", "Windows only")
    };
    CAMPUS_ICMP
        .iter()
        .map(|(target, probe, _)| {
            vec![
                (*target).into(),
                (*probe).into(),
                reason.into(),
                "—".into(),
                "—".into(),
            ]
        })
        .collect()
}

#[cfg(not(windows))]
async fn campus_icmp(english: bool) -> Rows {
    campus_icmp_unavailable(english, false)
}

#[cfg(windows)]
async fn campus_icmp(english: bool) -> Rows {
    let rows = CAMPUS_ICMP.map(|(target, label, args)| async move {
        let start = Instant::now();
        let result = tokio::task::spawn_blocking(move || {
            let root = std::path::PathBuf::from(std::env::var_os("SystemRoot")?);
            if !root.is_absolute() {
                return None;
            }
            let program = if label == "ping" {
                "ping.exe"
            } else {
                "tracert.exe"
            };
            capture_result(
                &root.join("System32").join(program),
                args,
                Duration::from_secs(16),
            )
        })
        .await
        .ok()
        .flatten();
        let (status, details) = match result {
            Some((Some(true), output)) => (t(english, "命令完成", "Command completed"), output),
            Some((Some(false), output)) => (t(english, "未成功", "Command failed"), output),
            Some((None, output)) => (t(english, "已达检测时限", "Time limit reached"), output),
            None => (
                t(english, "超时或不可用", "Timed out or unavailable"),
                "—".into(),
            ),
        };
        vec![
            target.into(),
            label.into(),
            status.into(),
            format!("{} ms", start.elapsed().as_millis()),
            details,
        ]
    });
    futures_util::future::join_all(rows).await
}

#[cfg(windows)]
fn native_evidence(destinations: &[IpAddr], adapter_index: Option<u32>) -> NativeEvidence {
    use base64::Engine as _;
    let collector = include_str!("diagnostics_windows.ps1");
    let destinations = destinations
        .iter()
        .map(|ip| format!("'{ip}'"))
        .collect::<Vec<_>>()
        .join(",");
    let code = format!(
        "$ipv6DiagnosticTargets = @({destinations})\n$ipv6DiagnosticResampleIndex = {}\n{collector}",
        adapter_index.unwrap_or_default()
    );
    // Encode the script as UTF-8 inside a fixed loader to stay within the
    // Windows command-line length limit.
    let encoded = base64::engine::general_purpose::STANDARD.encode(code.as_bytes());
    let command = format!(
        "& ([ScriptBlock]::Create([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{encoded}'))))"
    );
    let result = std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .map(|root| root.join("System32/WindowsPowerShell/v1.0/powershell.exe"))
        .filter(|path| path.is_absolute())
        .and_then(|path| {
            capture_result(
                &path,
                &[
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    &command,
                ],
                Duration::from_secs(18),
            )
        });
    windows_output(result)
}

#[cfg(windows)]
fn windows_output(result: Option<(Option<bool>, String)>) -> NativeEvidence {
    let Some((exit, output)) = result else {
        return NativeEvidence {
            unavailable: vec!["Windows PowerShell: launch, capture or output size error".into()],
            ..Default::default()
        };
    };
    let mut reason = match exit {
        None => "Windows PowerShell: 18 s timeout",
        Some(false) => "Windows PowerShell: execution failed",
        Some(true) => "Windows PowerShell: invalid or incomplete JSON",
    }
    .to_owned();
    for line in output.lines().rev().filter(|line| !line.trim().is_empty()) {
        match serde_json::from_str::<NativeEvidence>(line.trim().trim_start_matches('\u{feff}')) {
            Ok(mut data) => {
                if data.partial {
                    data.unavailable
                        .push(format!("TCP / UDP / ICMP · {reason}"));
                }
                return data;
            }
            Err(err) if exit == Some(true) => {
                reason = format!(
                    "Windows PowerShell: invalid JSON at column {}",
                    err.column()
                );
            }
            Err(_) => {}
        }
    }
    NativeEvidence {
        unavailable: vec![reason],
        ..Default::default()
    }
}

#[cfg(unix)]
fn native_evidence(destinations: &[IpAddr], adapter_index: Option<u32>) -> NativeEvidence {
    let seconds = Duration::from_secs(2);
    let mut evidence = NativeEvidence::default();
    if let Ok(mut interfaces) = bitnet_platform::network::interfaces() {
        if let Some(index) = adapter_index {
            interfaces.retain(|adapter| adapter.index == index);
        }
        evidence.adapters = interfaces
            .iter()
            .map(|adapter| {
                let join = |values: &[IpAddr]| {
                    values
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let kind = if adapter.virtual_adapter {
                    "Virtual"
                } else if adapter.wireless {
                    "Wi-Fi"
                } else {
                    "—"
                };
                vec![
                    adapter.index.to_string(),
                    adapter.name.clone(),
                    if adapter.up { "Up" } else { "Down" }.into(),
                    kind.into(),
                    "—".into(),
                    adapter.ssid.clone().unwrap_or_else(|| "—".into()),
                    join(
                        &adapter
                            .ipv4
                            .iter()
                            .copied()
                            .map(IpAddr::V4)
                            .collect::<Vec<_>>(),
                    ),
                    join(
                        &adapter
                            .ipv6
                            .iter()
                            .copied()
                            .map(IpAddr::V6)
                            .collect::<Vec<_>>(),
                    ),
                    adapter
                        .gateway
                        .map_or_else(|| "—".into(), |gateway| gateway.to_string()),
                    adapter.dns_config.as_ref().map_or_else(
                        || {
                            join(
                                &adapter
                                    .dns
                                    .iter()
                                    .copied()
                                    .map(IpAddr::V4)
                                    .collect::<Vec<_>>(),
                            )
                        },
                        |config| join(&config.servers),
                    ),
                ]
            })
            .collect();
        evidence.ipv6 = ipv6::NativeIpv6::from_interfaces(&interfaces);
    } else {
        evidence
            .unavailable
            .push("interface and address inventory".into());
    }
    if adapter_index.is_some() {
        return evidence;
    }
    let mut targets = ROUTE_TARGETS
        .iter()
        .filter_map(|value| value.parse::<IpAddr>().ok())
        .collect::<Vec<_>>();
    for address in destinations.iter().take(8) {
        if !targets.contains(address) {
            targets.push(*address);
        }
    }
    #[cfg(target_os = "linux")]
    {
        for family in ["-4", "-6"] {
            if let Some(output) = capture(
                Path::new("/usr/sbin/ip"),
                &[family, "route", "show", "default"],
                seconds,
            ) {
                evidence.routes.extend(
                    output
                        .lines()
                        .take(96)
                        .map(|line| vec![family.into(), line.to_owned()]),
                );
            } else {
                evidence.unavailable.push(format!("{family} routes"));
            }
        }
        if let Some(output) = capture(Path::new("/usr/bin/ss"), &["-H", "-tuna", "-p"], seconds) {
            evidence
                .sockets
                .extend(output.lines().take(200).map(|line| vec![line.to_owned()]));
        } else {
            evidence.unavailable.push("sockets".into());
        }
        for address in &targets {
            let target = address.to_string();
            if let Some(output) = capture(
                Path::new("/usr/sbin/ip"),
                &["route", "get", &target],
                seconds,
            ) {
                let mut row = vec![
                    target,
                    "—".into(),
                    "—".into(),
                    "—".into(),
                    "—".into(),
                    "—".into(),
                ];
                for pair in output.split_whitespace().collect::<Vec<_>>().windows(2) {
                    let column = match pair[0] {
                        "dev" => 3,
                        "src" => 4,
                        "via" => 5,
                        _ => continue,
                    };
                    row[column] = pair[1].into();
                }
                evidence.egress.push(row);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for family in ["inet", "inet6"] {
            if let Some(output) = capture(
                Path::new("/usr/sbin/netstat"),
                &["-rn", "-f", family],
                seconds,
            ) {
                evidence.routes.extend(
                    output
                        .lines()
                        .filter(|line| line.starts_with("default"))
                        .take(96)
                        .map(|line| vec![family.into(), line.to_owned()]),
                );
            } else {
                evidence.unavailable.push(format!("{family} routes"));
            }
        }
        if let Some(output) = capture(
            Path::new("/usr/sbin/netstat"),
            &["-an", "-p", "tcp"],
            seconds,
        ) {
            evidence.sockets.extend(
                output
                    .lines()
                    .filter(|line| line.contains("LISTEN") || line.contains("ESTABLISHED"))
                    .take(200)
                    .map(|line| vec![line.to_owned()]),
            );
        } else {
            evidence.unavailable.push("sockets".into());
        }
        for address in &targets {
            let target = address.to_string();
            let family = if target.contains(':') {
                "-inet6"
            } else {
                "-inet"
            };
            if let Some(output) = capture(
                Path::new("/sbin/route"),
                &["-n", "get", family, &target],
                seconds,
            ) {
                let mut row = vec![
                    target,
                    "—".into(),
                    "—".into(),
                    "—".into(),
                    "—".into(),
                    "—".into(),
                ];
                for (field, value) in output
                    .lines()
                    .filter_map(|line| line.trim().split_once(':'))
                {
                    let column = match field {
                        "destination" => 1,
                        "interface" => 3,
                        "gateway" => 5,
                        _ => continue,
                    };
                    row[column] = value.trim().into();
                }
                evidence.egress.push(row);
            }
        }
    }
    for row in &mut evidence.egress {
        if let Some(adapter) = evidence
            .adapters
            .iter()
            .find(|adapter| adapter[1] == row[3])
        {
            row[2] = adapter[0].clone();
        }
        evidence.ipv6.record_route(row);
    }
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        if let Ok(value) = std::env::var(key) {
            let endpoint = url::Url::parse(&value)
                .ok()
                .and_then(|parsed| {
                    Some(format!(
                        "{}:{}",
                        parsed.host_str()?,
                        parsed.port_or_known_default()?
                    ))
                })
                .unwrap_or_else(|| "configured".into());
            evidence
                .proxies
                .push(vec!["environment".into(), key.into(), endpoint]);
        }
    }
    evidence
}

async fn check_targets() -> Rows {
    const TARGETS: [(&str, &str, bool); 4] = [
        ("公网 IPv4 / Public IPv4", "223.5.5.5:53", false),
        ("公网 IPv6 / Public IPv6", "[2400:3200::1]:53", false),
        ("校园门户 / Campus portal", "10.0.0.55:80", true),
        ("校园接口 / Campus API", "10.0.0.54:8800", true),
    ];
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(PROBE_TIMEOUT)
        .build()
        .ok();
    let requests: Vec<_> = TARGETS
        .into_iter()
        .map(|(purpose, endpoint, http)| check_target(purpose, endpoint, http, client.as_ref()))
        .collect();
    stream::iter(requests)
        .buffered(TARGETS.len())
        .collect()
        .await
}

async fn check_target(
    purpose: &str,
    endpoint: &str,
    http: bool,
    client: Option<&reqwest::Client>,
) -> Vec<String> {
    let started = Instant::now();
    let result =
        tokio::time::timeout(PROBE_TIMEOUT, tokio::net::TcpStream::connect(endpoint)).await;
    let (status, source) = match result {
        Ok(Ok(socket)) => (
            "connected",
            socket
                .local_addr()
                .ok()
                .map(|address| address.ip().to_string()),
        ),
        Ok(Err(_)) => ("unreachable", None),
        Err(_) => ("timeout", None),
    };
    let elapsed = format!("{} ms", started.elapsed().as_millis());
    let http_result = match (http, status, client) {
        (true, "connected", Some(client)) => {
            match client.get(format!("http://{endpoint}/")).send().await {
                Ok(reply) => format!(
                    "HTTP {} · {} ms",
                    reply.status().as_u16(),
                    started.elapsed().as_millis()
                ),
                Err(_) => "unavailable".into(),
            }
        }
        _ => "—".into(),
    };
    vec![
        purpose.into(),
        endpoint.into(),
        status.into(),
        source.unwrap_or_else(|| "—".into()),
        elapsed,
        http_result,
    ]
}

async fn check_dns(snapshot: &Snapshot) -> Rows {
    let mut addresses: Vec<IpAddr> = CAMPUS_DNS.into_iter().map(IpAddr::from).collect();
    for adapter in &snapshot.interfaces {
        let servers = adapter.dns_config.as_ref().map_or_else(
            || adapter.dns.iter().copied().map(IpAddr::from).collect(),
            |config| config.servers.clone(),
        );
        for server in servers {
            if !addresses.contains(&server) && addresses.len() < 12 {
                addresses.push(server);
            }
        }
    }
    stream::iter(addresses)
        .map(|ip| async move { check_resolver(ip).await })
        .buffered(8)
        .collect()
        .await
}

async fn check_resolver(ip: IpAddr) -> Vec<String> {
    let started = Instant::now();
    let query = async {
        let bind_address = match ip {
            IpAddr::V4(_) => SocketAddr::from(([0, 0, 0, 0], 0)),
            IpAddr::V6(_) => SocketAddr::from(([0; 8], 0)),
        };
        let socket = tokio::net::UdpSocket::bind(bind_address).await?;
        socket.connect(SocketAddr::new(ip, 53)).await?;
        // Each probe owns an ephemeral connected socket; it never accepts datagrams from other resolvers.
        let mut packet = vec![0x42, 0x4e, 0x01, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in DNS_NAME.split('.') {
            packet.push(label.len() as u8);
            packet.extend_from_slice(label.as_bytes());
        }
        packet.extend_from_slice(&[0, 0, 1, 0, 1]);
        socket.send(&packet).await?;
        let mut reply = [0u8; 4096];
        let count = socket.recv(&mut reply).await?;
        Ok::<_, std::io::Error>(dns_response(&reply[..count]))
    };
    let result = match tokio::time::timeout(PROBE_TIMEOUT, query).await {
        Ok(Ok(Some((rcode, answers)))) => format!("RCODE {rcode} · {answers} answers"),
        Ok(Ok(None)) => "invalid response".into(),
        Ok(Err(_)) => "unavailable".into(),
        Err(_) => "timeout".into(),
    };
    vec![
        ip.to_string(),
        DNS_NAME.into(),
        result,
        format!("{} ms", started.elapsed().as_millis()),
    ]
}

fn dns_response(reply: &[u8]) -> Option<(u8, u16)> {
    (reply.len() >= 12 && reply[..2] == [0x42, 0x4e] && reply[2] & 0x80 != 0)
        .then(|| (reply[3] & 0x0f, u16::from_be_bytes([reply[6], reply[7]])))
}

async fn read_controller_chains(controllers: &Rows) -> Rows {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_millis(800))
        .build()
    else {
        return vec![];
    };
    let client = &client;
    let requests: Vec<_> = controllers
        .iter()
        .take(4)
        .filter_map(|row| {
            let [host, port, owner] = row.as_slice() else {
                return None;
            };
            let endpoint = match (host.parse::<IpAddr>(), port.parse::<u16>()) {
                (Ok(host), Ok(port @ (9090 | 9097))) if host.is_loopback() => {
                    SocketAddr::new(host, port)
                }
                _ => return None,
            };
            Some((endpoint, owner.clone()))
        })
        .map(|(endpoint, owner)| async move {
            let url = format!("http://{endpoint}/connections");
            let reply = client.get(url).send().await;
            let Ok(mut reply) = reply else {
                return vec![vec![
                    owner.clone(),
                    endpoint.to_string(),
                    "unavailable".into(),
                    "—".into(),
                ]];
            };
            if !reply.status().is_success() {
                return vec![vec![
                    owner.clone(),
                    endpoint.to_string(),
                    format!("HTTP {}", reply.status().as_u16()),
                    "—".into(),
                ]];
            }
            let mut bytes = Vec::new();
            while let Ok(Some(chunk)) = reply.chunk().await {
                if bytes.len() + chunk.len() > OUTPUT_LIMIT {
                    return vec![];
                }
                bytes.extend_from_slice(&chunk);
            }
            let Ok(payload) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                return vec![];
            };
            let Some(connections) = payload.get("connections").and_then(|data| data.as_array())
            else {
                return vec![];
            };
            connections
                .iter()
                .take(128)
                .map(|connection| {
                    let rule = connection["rule"]
                        .as_str()
                        .unwrap_or("—")
                        .chars()
                        .take(128)
                        .collect();
                    let chain = connection["chains"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .take(8)
                        .filter_map(|name| name.as_str())
                        .map(|name| name.chars().take(64).collect::<String>())
                        .collect::<Vec<_>>()
                        .join(" → ");
                    vec![owner.clone(), endpoint.to_string(), rule, chain]
                })
                .collect()
        })
        .collect();
    stream::iter(requests)
        .buffered(4)
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .flatten()
        .collect()
}

#[derive(Debug, Clone)]
pub struct Section {
    id: &'static str,
    pub title: &'static str,
    pub columns: &'static [&'static str],
    pub rows: Rows,
}

fn snapshot_adapters(snapshot: &Snapshot) -> Rows {
    let joined = |values: Vec<String>| {
        if values.is_empty() {
            "—".into()
        } else {
            values.join(", ")
        }
    };
    snapshot
        .interfaces
        .iter()
        .map(|adapter| {
            vec![
                adapter.index.to_string(),
                adapter.name.clone(),
                if adapter.up {
                    "up".into()
                } else {
                    "down".into()
                },
                if adapter.virtual_adapter {
                    "virtual".into()
                } else {
                    "physical".into()
                },
                "—".into(),
                "—".into(),
                joined(adapter.ipv4.iter().map(ToString::to_string).collect()),
                joined(adapter.ipv6.iter().map(ToString::to_string).collect()),
                adapter
                    .gateway
                    .map(|ip| ip.to_string())
                    .unwrap_or_else(|| "—".into()),
                joined(adapter.dns_config.as_ref().map_or_else(
                    || adapter.dns.iter().map(ToString::to_string).collect(),
                    |config| config.servers.iter().map(ToString::to_string).collect(),
                )),
            ]
        })
        .collect()
}

fn render(
    snapshot: Snapshot,
    engine_scope: Option<Scope>,
    mut native: NativeEvidence,
    ReportRows {
        dns,
        tcp: probes,
        controller,
        ipv6: ipv6_rows,
        campus_icmp,
        checked_at,
    }: ReportRows,
    ipv6: Ipv6Assessment,
    english: bool,
    simulation: bool,
) -> Report {
    let translate = |zh, en| t(english, zh, en);
    let mut findings = Vec::new();
    if simulation {
        findings.push(
            translate(
                "模拟模式，使用模拟网络数据。",
                "Simulation mode. The report uses simulated network data.",
            )
            .into(),
        );
    }
    let health = &snapshot.health;
    let interface = snapshot.active_binding.as_ref().and_then(|bound| {
        snapshot
            .interfaces
            .iter()
            .find(|i| i.index == bound.interface_index)
    });
    let auth = match snapshot.session.auth {
        AuthState::Authenticated => translate("已登录", "Signed in"),
        AuthState::Unauthenticated => translate("未登录", "Signed out"),
        _ => translate("未确认", "Unconfirmed"),
    };
    let mut summary = vec![(
        translate("校园网认证", "Campus sign-in").to_owned(),
        interface.map_or_else(
            || auth.into(),
            |i| format!("{auth} · {} (#{})", i.name, i.index),
        ),
    )];
    let web = crate::health_probe::web_results(&snapshot.settings, health, english);
    let passed = health
        .health_probes
        .iter()
        .filter(|p| p.outcome == bitnet_core::ProbeOutcome::Match)
        .count();
    let total = health.health_probes.len();
    let site_label = translate("互联网", "Internet");
    summary.push((
        if total == 0 {
            site_label.into()
        } else {
            format!("{site_label} · {passed}/{total}")
        },
        if total == 0 {
            translate("未执行站点检测", "No site checks ran").into()
        } else {
            web.join("\n")
        },
    ));
    summary.push((
        translate("系统 DNS", "System DNS").into(),
        match &health.dns_probe {
            Some(dns) => format!(
                "{} · {} · {} {}",
                dns.host,
                crate::health_probe::dns_result(dns, english),
                dns.addresses,
                translate(
                    "个地址",
                    if dns.addresses == 1 {
                        "address"
                    } else {
                        "addresses"
                    }
                )
            ),
            None => translate("未执行", "Not run").into(),
        },
    ));
    summary.push((
        format!("IPv6 · {}", ipv6.outcome.label(english)),
        ipv6.summary.clone(),
    ));
    if health.internet == Health::Degraded {
        use bitnet_core::ProbeOutcome;
        let web = &health.health_probes;
        let advice = if web
            .iter()
            .any(|p| p.status.is_some_and(|code| (300..400).contains(&code)))
        {
            translate(
                "检测请求被重定向。请检查浏览器是否跳转到登录页，以及代理是否改写了请求。",
                "A site redirected the request. Check for a sign-in page or a proxy redirect.",
            )
        } else if web.iter().any(|p| {
            matches!(
                p.outcome,
                ProbeOutcome::UnexpectedBody | ProbeOutcome::BodyLimit
            )
        }) {
            translate(
                "已收到网页，内容与检测规则不符。请核对检测地址和正文匹配条件。",
                "The page content did not match. Review the URL and body matching rule.",
            )
        } else if health.dns == Health::Degraded {
            translate(
                "系统域名解析异常。请对照报告中各 DNS 服务器的查询结果。",
                "System DNS failed. Compare the individual resolver results in the report.",
            )
        } else if !web.is_empty() && web.iter().all(|p| p.outcome == ProbeOutcome::Timeout) {
            translate(
                "所有站点均超时。请核对出口网卡、代理分流和站点响应时间。",
                "All sites timed out. Check the outbound adapter, proxy rules and site latency.",
            )
        } else {
            translate(
                "外网检测未通过。请核对站点响应与检测规则。",
                "Site checks failed. Compare the responses with the configured rules.",
            )
        };
        findings.push(advice.into());
    }
    if snapshot.active_binding.is_none() {
        findings.push(
            translate(
                "未找到校园网出口。",
                "No campus network adapter is selected.",
            )
            .into(),
        );
    }
    if snapshot.session.auth != AuthState::Authenticated {
        findings.push(
            translate(
                "当前校园账号尚未通过认证。",
                "Campus authentication has not been confirmed.",
            )
            .into(),
        );
    }
    if probes
        .iter()
        .skip(2)
        .all(|row| row.get(2).is_some_and(|status| status != "connected"))
        && !probes.is_empty()
    {
        findings.push(
            translate(
                "校园门户和校园接口均无法连接。",
                "Neither campus service responded to the TCP check.",
            )
            .into(),
        );
    }
    let source_mismatches = probes
        .iter()
        .filter_map(|row| {
            let address = row.get(1)?.parse::<SocketAddr>().ok()?.ip().to_string();
            let observed = row.get(3)?.parse::<IpAddr>().ok()?;
            let route = native
                .egress
                .iter()
                .find(|entry| entry.first() == Some(&address))?;
            let expected = route.get(4)?.parse::<IpAddr>().ok()?;
            (observed != expected)
                .then(|| vec![address, expected.to_string(), observed.to_string()])
        })
        .collect::<Rows>();
    if !source_mismatches.is_empty() {
        findings.push(
            translate(
                "有探测连接使用了与路由预测不同的源地址。",
                "An observed source address differs from the routing prediction.",
            )
            .into(),
        );
    }
    native
        .interception
        .extend(source_mismatches.into_iter().map(|row| {
            vec![
                "Route source mismatch".into(),
                row[0].clone(),
                format!("{} → {}", row[1], row[2]),
            ]
        }));
    let ipv6_status = snapshot.health.observed_ipv6_status();
    if let Some(detail) = &snapshot.health.dns_detail {
        findings.push(detail.clone());
    }
    if !native.unavailable.is_empty() {
        for source in &native.unavailable {
            let label = match (english, source.as_str()) {
                (false, "TCP / UDP / ICMP · Windows PowerShell: 18 s timeout") => {
                    "连接列表和 ICMP 采集超过 18 秒。网卡和路由已保留。"
                }
                (false, "Windows PowerShell: 18 s timeout") => {
                    "Windows 网络信息采集超过 18 秒。网卡信息取自后台快照。"
                }
                (false, "TCP sockets") => "系统未返回完整的 TCP 连接列表。",
                (false, "adapters") => "系统未返回网卡列表。",
                _ => source,
            };
            findings.push(format!(
                "{} · {label}",
                translate("采集未完成", "Incomplete collection")
            ));
        }
    }

    let mut checks = vec![
        vec![
            "Internet".into(),
            health_label(&snapshot.health.internet).into(),
        ],
        vec!["DNS".into(), health_label(&snapshot.health.dns).into()],
        vec![
            "IPv6".into(),
            format!(
                "{:?} · local {} · public {}",
                ipv6_status,
                snapshot
                    .health
                    .local_ipv6
                    .map_or_else(|| "—".into(), |ip| ip.to_string()),
                snapshot
                    .health
                    .confirmed_ipv6()
                    .map_or_else(|| "—".into(), |ip| ip.to_string()),
            ),
        ],
    ];
    checks.extend(snapshot.health.health_probes.iter().map(|probe| {
        vec![
            format!("HTTP #{}", probe.target),
            format!(
                "{:?} · status {} · {} ms",
                probe.outcome,
                probe
                    .status
                    .map_or_else(|| "—".into(), |value| value.to_string()),
                probe.elapsed_ms
            ),
        ]
    }));
    checks.extend(snapshot.health.ipv6_probes.iter().map(|probe| {
        let result = if probe.literal_https_reachable {
            translate(
                "公网 IPv6 直连成功",
                "Direct public IPv6 connection succeeded",
            )
            .to_owned()
        } else if probe.non_public_target {
            translate("检测地址不可用", "Probe address unavailable").to_owned()
        } else if probe.reported_ipv4 || probe.dual_stack_reported_ipv4() {
            translate("站点回显 IPv4", "Site reported IPv4").to_owned()
        } else {
            probe
                .outcome
                .map_or_else(|| "—".into(), |value| format!("{value:?}"))
        };
        vec![
            format!("IPv6 {:?} #{}", probe.kind, probe.target),
            format!(
                "{result} · status {} · address {} · {}/{} connections · {} ms",
                probe
                    .status
                    .map_or_else(|| "—".into(), |value| value.to_string()),
                probe
                    .reported_address
                    .map_or_else(|| "—".into(), |ip| ip.to_string()),
                probe.succeeded,
                probe.attempted,
                probe.elapsed_ms,
            ),
        ]
    }));
    if let Some(probe) = &snapshot.health.dns_probe {
        checks.push(vec![
            format!("DNS {}", probe.host),
            format!(
                "{:?} · {} answers · {} ms",
                probe.result, probe.addresses, probe.elapsed_ms
            ),
        ]);
    }
    let active = snapshot
        .active_binding
        .as_ref()
        .map(|binding| {
            vec![
                translate("校园认证", "Campus authentication").into(),
                format!("ifIndex {}", binding.interface_index),
                binding.source_ip.to_string(),
            ]
        })
        .into_iter()
        .collect();
    if native.adapters.is_empty() {
        native.adapters = snapshot_adapters(&snapshot);
    }
    let routes = native.egress.clone();
    let adapters = native
        .adapters
        .iter()
        .map(|row| row.get(1).cloned())
        .collect::<Vec<_>>();
    let relationship_count = native.relations.len();
    let socket_count = native.sockets.len();
    let sections = [
        Section {
            id: "summary",
            title: translate("本次检测", "Current checks"),
            columns: if english {
                &["Check", "Observation"]
            } else {
                &["检测项", "实测结果"]
            },
            rows: summary
                .iter()
                .map(|(name, value)| vec![name.clone(), value.replace('\n', " · ")])
                .collect(),
        },
        Section {
            id: "campus",
            title: translate("校园认证路径", "Campus authentication path"),
            columns: &["Path", "Adapter", "Local address"],
            rows: active,
        },
        Section {
            id: "adapters",
            title: translate(
                "网卡、地址与 DNS 配置",
                "Network adapters, addresses and DNS",
            ),
            columns: &[
                "Index",
                "Name",
                "State",
                "Type",
                "Speed",
                "Description",
                "IPv4",
                "IPv6",
                "Gateway",
                "DNS",
            ],
            rows: native.adapters,
        },
        Section {
            id: "routes",
            title: translate(
                "默认路由及其分流与跃点数",
                "Default routes and effective metrics",
            ),
            columns: if cfg!(windows) {
                &[
                    "Prefix",
                    "Index",
                    "Interface",
                    "Next hop",
                    "Route metric",
                    "Interface metric",
                    "Effective metric",
                ]
            } else {
                &["Family", "Route"]
            },
            rows: native.routes,
        },
        Section {
            id: "egress",
            title: translate(
                "目标出口与源地址",
                "Destination routes and source addresses",
            ),
            columns: &[
                "Destination",
                "Matched prefix",
                "Index",
                "Interface",
                "Source",
                "Next hop",
            ],
            rows: native.egress,
        },
        Section {
            id: "proxy",
            title: translate("系统代理配置", "System proxy settings"),
            columns: &["Source", "Setting", "Value"],
            rows: native.proxies,
        },
        Section {
            id: "processes",
            title: translate("代理、隧道与 VPN 进程", "Proxy, tunnel and VPN processes"),
            columns: &["PID", "Name", "Evidence"],
            rows: native.processes,
        },
        Section {
            id: "sockets",
            title: translate("监听端口与活动套接字", "Listeners and related connections"),
            columns: if cfg!(windows) {
                &[
                    "Protocol",
                    "State",
                    "Local endpoint",
                    "Remote endpoint",
                    "PID",
                    "Process",
                ]
            } else {
                &["Socket"]
            },
            rows: native.sockets,
        },
        Section {
            id: "relationships",
            title: translate(
                "本地进程连接与代理出口",
                "Local process peers and proxy egress",
            ),
            columns: &[
                "Evidence",
                "Process",
                "Source",
                "Peer or adapter",
                "Destination",
            ],
            rows: native.relations,
        },
        Section {
            id: "interception",
            title: translate("接管网络的线索", "Interception evidence"),
            columns: &["Type", "Name / target", "Observation"],
            rows: native.interception,
        },
        Section {
            id: "controller",
            title: translate(
                "Mihomo 本地控制器观测",
                "Local Mihomo controller observations",
            ),
            columns: &["Process", "Endpoint", "Rule / result", "Chain"],
            rows: controller,
        },
        Section {
            id: "icmp",
            title: translate(
                "网关、外网及校园基础设施 ICMP",
                "Gateway, internet and campus ICMP",
            ),
            columns: &["Target", "Probe", "Result", "Elapsed"],
            rows: native.reachability,
        },
        Section {
            id: "campus-icmp",
            title: translate("校园网关 Ping 与路由跟踪", "Campus gateway ping and trace"),
            columns: &["Target", "Probe", "Run status", "Elapsed", "Output"],
            rows: campus_icmp,
        },
        Section {
            id: "tcp",
            title: translate(
                "外网与校园服务连通性",
                "Internet and campus service reachability",
            ),
            columns: &[
                "Purpose",
                "Target",
                "TCP",
                "Source address",
                "TCP elapsed",
                "HTTP",
            ],
            rows: probes,
        },
        Section {
            id: "dns",
            title: translate("逐服务器 DNS 检测", "Per-server DNS checks"),
            columns: &["Server", "Name", "Result", "Elapsed"],
            rows: dns,
        },
        Section {
            id: "health",
            title: translate("BitNet 健康检测记录", "BitNet health checks"),
            columns: &["Probe", "Result"],
            rows: checks,
        },
        Section {
            id: "ipv6-evidence",
            title: translate("IPv6 分层诊断证据", "IPv6 diagnostic evidence"),
            columns: &["Layer", "Adapter / target", "Observation"],
            rows: ipv6_rows,
        },
        Section {
            id: "missing",
            title: translate("无法读取的证据", "Unavailable evidence"),
            columns: &["Source"],
            rows: native
                .unavailable
                .into_iter()
                .map(|source| vec![source])
                .collect(),
        },
    ];
    let title = translate("BitNet 网络诊断", "BitNet network diagnostics");
    let mut versions = format!("{} {APP_VERSION} · ", translate("客户端", "Client"));
    match engine_scope {
        None => versions.push_str(translate("后台未连接", "Engine disconnected")),
        Some(scope) => {
            let label = match scope {
                Scope::User => translate("个人后台", "Personal engine"),
                Scope::System => translate("系统后台", "System engine"),
            };
            let version = snapshot.app_version.trim();
            if version.is_empty() {
                let _ = write!(
                    versions,
                    "{label} {}",
                    translate("版本未知", "version unknown")
                );
            } else {
                let _ = write!(versions, "{label} {version}");
                if version != APP_VERSION {
                    findings.push(
                        translate(
                            "客户端与后台版本不一致，建议将两者更新到同一版本。",
                            "Client and engine versions differ. Update both to the same version.",
                        )
                        .into(),
                    );
                }
            }
        }
    }
    let timestamp = bitnet_core::now_secs();
    let time_label = translate("检测时间", "Checked");
    let generated_label = translate("报告生成时间", "Generated");
    let mut plain = format!(
        "{title}\n{versions}\n{time_label} {checked_at} · {generated_label} {timestamp} (Unix UTC)\n"
    );
    let mut html = format!(
        "<!doctype html><html lang=\"{}\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\"><title>{title}</title><style>{STYLE}</style><main><h1>{title}</h1><p>{}</p><p>{time_label} {checked_at} · {generated_label} {timestamp} (Unix UTC)</p><ul>",
        if english { "en" } else { "zh-CN" },
        escaped(&versions),
    );
    for finding in &findings {
        let _ = writeln!(plain, "- {finding}");
        let _ = write!(html, "<li>{}</li>", escaped(finding));
    }
    html.push_str("</ul><nav>");
    for section in &sections {
        let _ = write!(html, "<a href=\"#{}\">{}</a>", section.id, section.title);
    }
    html.push_str("</nav>");
    let topology_title = translate("出口拓扑", "Egress topology");
    let _ = write!(html, "<h2>{topology_title}</h2>");
    for (index, route) in routes.iter().enumerate() {
        let [destination, prefix, _, adapter, source, next_hop] = route.as_slice() else {
            continue;
        };
        if adapter == "—" {
            continue;
        }
        let adapter_anchor = adapters
            .iter()
            .position(|name| name.as_ref() == Some(adapter))
            .map_or_else(
                || "adapters".into(),
                |position| format!("adapters-{position}"),
            );
        let _ = write!(
            html,
            "<div class=\"flow\"><a href=\"#{adapter_anchor}\">{} · {}</a><span>→</span><a href=\"#routes\">{} · {}</a><span>→</span><a href=\"#egress-{index}\">{}</a></div>",
            escaped(adapter), escaped(source), escaped(next_hop), escaped(prefix), escaped(destination),
        );
    }
    if routes
        .iter()
        .all(|route| route.get(3).is_none_or(|adapter| adapter == "—"))
    {
        let _ = write!(
            html,
            "<p>{}</p>",
            translate(
                "系统未报告目标出口。",
                "The system reported no destination routes."
            )
        );
    }
    if socket_count > 0 {
        let _ = write!(
            html,
            "<div class=\"flow\"><a href=\"#sockets\">{} ({socket_count})</a><a href=\"#relationships\">{} ({relationship_count})</a><a href=\"#controller\">{}</a></div>",
            translate("套接字", "Sockets"), translate("进程及网卡关联", "Process and adapter relationships"), translate("代理转发规则", "Proxy rules"),
        );
    }
    for section in &sections {
        let _ = writeln!(
            plain,
            "\n{}\n{}",
            section.title,
            section.columns.join(" | ")
        );
        let _ = write!(
            html,
            "<section><details {}><summary>{} <small>({})</small></summary><div class=\"evidence\" id=\"{}\">",
            if matches!(section.id, "summary" | "egress" | "health") {
                "open"
            } else {
                ""
            },
            section.title,
            section.rows.len(),
            section.id,
        );
        if section.rows.is_empty() {
            let empty = translate("未取得记录。", "No records collected.");
            let _ = writeln!(plain, "{empty}");
            let _ = write!(html, "<p>{empty}</p>");
        } else {
            html.push_str("<div class=\"table\"><table><thead><tr>");
            for column in section.columns {
                let _ = write!(html, "<th>{column}</th>");
            }
            html.push_str("</tr></thead><tbody>");
            for (index, row) in section.rows.iter().enumerate() {
                let _ = writeln!(plain, "{}", row.join(" | "));
                let _ = write!(html, "<tr id=\"{}-{index}\">", section.id);
                for cell in row {
                    let _ = write!(html, "<td>{}</td>", escaped(cell));
                }
                html.push_str("</tr>");
            }
            html.push_str("</tbody></table></div>");
        }
        html.push_str("</div></details></section>");
    }
    html.push_str("</main></html>");
    Report {
        title,
        versions,
        checked_at,
        ipv6,
        summary,
        findings,
        text: plain,
        sections: sections.into(),
        html,
    }
}

fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        escaped.push_str(match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#39;",
            _ => {
                escaped.push(ch);
                continue;
            }
        });
    }
    escaped
}

fn health_label(health: &Health) -> &'static str {
    match health {
        Health::Healthy => "ok",
        Health::Degraded => "degraded",
        Health::Unavailable => "unavailable",
        Health::Unknown => "unknown",
    }
}

const STYLE: &str = "
    :root{color-scheme:light dark;font:15px/1.45 system-ui,sans-serif}
    body{margin:0;background:Canvas;color:CanvasText}main{max-width:90rem;margin:auto;padding:1.5rem}
    nav,.flow{display:flex;flex-wrap:wrap;align-items:center;gap:.65rem;margin:1rem 0}
    nav a,.flow a{padding:.45rem .65rem;border:1px solid GrayText;text-decoration:none}
    section{margin:.6rem 0;border:1px solid GrayText;padding:.6rem .8rem;scroll-margin-top:.5rem}
    .evidence:target,tr:target{outline:2px solid Highlight;outline-offset:-2px;scroll-margin-top:.5rem}
    summary{font-size:1.1rem;cursor:pointer}small{color:GrayText}.table{overflow:auto}
    table{border-collapse:collapse;width:100%;margin-top:.7rem}th,td{text-align:left;padding:.35rem .6rem;border-bottom:1px solid GrayText;overflow-wrap:anywhere}
    th{background:Canvas}ul{padding-left:1.5rem}";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_can_run_on_the_frontend_task_executor() {
        fn require_send(_: impl Send) {}
        require_send(collect_with_ipv6(None, true, true, None, None));
    }

    #[tokio::test]
    async fn report_versions_follow_the_client_and_connected_engine_independently() {
        for (scope, engine_version, english, expected, mismatch) in [
            (
                Scope::System,
                "0.2.3",
                false,
                "系统后台 0.2.3".to_owned(),
                true,
            ),
            (
                Scope::User,
                APP_VERSION,
                false,
                format!("个人后台 {APP_VERSION}"),
                false,
            ),
            (
                Scope::User,
                "0.2.3",
                true,
                "Personal engine 0.2.3".to_owned(),
                true,
            ),
            (
                Scope::System,
                APP_VERSION,
                true,
                format!("System engine {APP_VERSION}"),
                false,
            ),
            (
                Scope::System,
                "",
                false,
                "系统后台 版本未知".to_owned(),
                false,
            ),
        ] {
            let mut snapshot = Snapshot::new(scope);
            snapshot.capabilities.push("simulation".into());
            snapshot.app_version = engine_version.into();
            let report = collect(snapshot, english).await;
            let client = if english { "Client" } else { "客户端" };
            let versions = format!("{client} {APP_VERSION} · {expected}");
            assert_eq!(report.versions, versions);
            assert_eq!(report.text.lines().nth(1), Some(versions.as_str()));
            assert!(report.html.contains(&format!("<p>{versions}</p>")));
            let warning = if english {
                "versions differ"
            } else {
                "版本不一致"
            };
            assert_eq!(report.text.contains(warning), mismatch);
            assert_eq!(report.html.contains(warning), mismatch);
            assert_eq!(
                report.findings.iter().any(|s| s.contains(warning)),
                mismatch
            );
        }
    }

    #[tokio::test]
    async fn offline_reports_have_no_synthetic_engine_version() {
        for (english, suffix) in [(false, "后台未连接"), (true, "Engine disconnected")] {
            let report = collect_with_ipv6(None, english, true, None, None).await;
            assert!(report.versions.ends_with(suffix));
            assert_eq!(report.versions.matches(APP_VERSION).count(), 1);
            assert!(report.html.contains(suffix));
            assert!(report.text.contains(suffix));
        }
    }

    #[tokio::test]
    async fn simulation_report_is_openable_document_and_escapes_inventory() {
        let mut snapshot = Snapshot::new(Scope::User);
        snapshot.capabilities.push("simulation".into());
        snapshot.app_version = "<script>fixture</script>".into();
        let report = collect(snapshot, true).await;
        assert!(report.html.contains("&lt;script&gt;fixture&lt;/script&gt;"));
        assert!(!report.html.contains("<script>"));
        assert!(report.html.contains("href=\"#egress\""));
        assert!(report.html.contains("<details open>"));
        assert!(report.text.contains("Simulation mode"));
        assert!(report.text.contains("Default routes and effective metrics"));
    }

    #[cfg(windows)]
    #[test]
    fn timeout_and_malformed_output_preserve_the_last_complete_network_sample() {
        let early =
            r#"{"partial":true,"adapters":[["Ethernet"]],"ipv6":{"routes":[{"index":18}]}}"#;
        for status in [None, Some(false), Some(true)] {
            let json = format!("{early}\r\n{{\"adapters\":");
            let collected = windows_output(Some((status, json)));
            assert_eq!(collected.adapters[0][0], "Ethernet");
            assert_eq!(collected.ipv6.routes.len(), 1);
            assert!(collected.unavailable[0].contains("TCP / UDP / ICMP"));
            if status.is_none() {
                assert!(collected.unavailable[0].contains("18 s timeout"));
            }
        }
        let json = format!("{early}\n{{\"sockets\":[[\"TCP\"]]}}\r\n");
        let complete = windows_output(Some((Some(true), json)));
        assert_eq!(complete.sockets[0][0], "TCP");
        assert!(complete.unavailable.is_empty());
        assert!(windows_output(Some((None, String::new()))).unavailable[0].contains("timeout"));
    }

    #[tokio::test]
    async fn summary_identifies_each_failed_check_without_conflating_ipv6() {
        use bitnet_core::{HealthProbeExpectation, HealthProbeObservation, ProbeOutcome};
        let mut snapshot = Snapshot::new(Scope::User);
        snapshot.session.auth = AuthState::Authenticated;
        snapshot.health.internet = Health::Degraded;
        let timeout = HealthProbeObservation {
            target: 1,
            expect: HealthProbeExpectation::BodyEquals,
            outcome: ProbeOutcome::Timeout,
            status: None,
            elapsed_ms: 5000,
            body_match: None,
            used_ipv6: None,
            on_selected_interface: None,
        };
        let redirect = HealthProbeObservation {
            target: 2,
            expect: HealthProbeExpectation::Status(204),
            outcome: ProbeOutcome::UnexpectedStatus,
            status: Some(302),
            elapsed_ms: 23,
            ..timeout.clone()
        };
        snapshot.health.health_probes = vec![timeout, redirect];
        snapshot.health.ipv6_checked_at = Some(10);
        snapshot.health.ipv6_probes = vec![serde_json::from_value(serde_json::json!({
            "target":1,"reported_address":"2001:4860::82","attempted":1,"succeeded":1,
            "timed_out":false,"status":200,"elapsed_ms":50
        }))
        .unwrap()];
        let report = collect_with_ipv6(Some(snapshot), false, true, None, None).await;
        assert!(report.ipv6.recovered);
        assert!(report.findings.iter().any(|v| v.contains("重定向")));
        assert!(report
            .ipv6
            .evidence
            .iter()
            .all(|(_, value)| !value.contains("0/0")));
        assert!(report
            .ipv6
            .evidence
            .iter()
            .any(|(_, value)| value.contains("未执行")));
        for fact in [
            "已登录",
            "Microsoft 超时 (5000 ms)",
            "Google 返回 HTTP 302",
            "预期 204",
            "公网 IPv6",
        ] {
            assert!(report.text.contains(fact), "{fact}");
            assert!(report.html.contains(fact), "{fact}");
            assert!(
                report.summary.iter().any(|(_, v)| v.contains(fact)),
                "{fact}"
            );
        }
    }

    #[test]
    fn rejects_malformed_dns_response() {
        assert_eq!(dns_response(&[0, 1]), None);
        assert_eq!(
            dns_response(&[0x42, 0x4e, 0x80, 3, 0, 1, 0, 0, 0, 0, 0, 0]),
            Some((3, 0))
        );
        assert_eq!(
            dns_response(&[0x42, 0x4e, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]),
            None
        );
    }
}
