use super::{t, Rows, PROBE_TIMEOUT};
use crate::{health_probe, maintenance::InterfaceTarget};
use bitnet_core::{
    DnsProbeResult, HealthStatus, Ipv6AddressInfo, Ipv6AddressState, Ipv6Config, Ipv6Lifetime,
    Ipv6Origin, Ipv6Update, Ipv6UpdatePolicy, Ipv6UpdateTarget, Settings, DNS_FREE_IPV6_TARGET,
};
use serde::Deserialize;
use std::{
    net::{IpAddr, Ipv6Addr, SocketAddr},
    time::Duration,
};

pub(super) const REFERENCE: Ipv6Addr = Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ipv6Outcome {
    Normal,
    Failed,
    Inconclusive,
    NotRun,
}

impl Ipv6Outcome {
    pub fn label(self, english: bool) -> &'static str {
        match self {
            Self::Normal => t(english, "正常", "Healthy"),
            Self::Failed => t(english, "失败", "Failed"),
            Self::Inconclusive => t(english, "未能判断", "Inconclusive"),
            Self::NotRun => t(english, "未执行", "Not run"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ipv6RepairKind {
    Enable,
    RenewDhcp,
    RefreshSlaac,
    ResetBinding,
    RestartAdapter,
    FlushDns,
}

#[derive(Clone, Debug)]
pub struct Ipv6RepairAdapter {
    pub name: String,
    pub target: InterfaceTarget,
}

#[derive(Clone, Debug)]
pub struct Ipv6Assessment {
    pub checked_at: Option<u64>,
    pub recovered: bool,
    pub outcome: Ipv6Outcome,
    pub summary: String,
    pub adapters: Vec<Ipv6RepairAdapter>,
    pub target: Option<InterfaceTarget>,
    pub recommendation: Option<Ipv6RepairKind>,
    pub local_stack_suspected: bool,
    pub health: HealthStatus,
    /// Compact display evidence without IP addresses, for the desktop summary.
    pub evidence: Vec<(String, String)>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct NativeIpv6 {
    pub adapters: Vec<NativeAdapter>,
    pub addresses: Vec<NativeAddress>,
    pub routes: Vec<NativeRoute>,
    pub disabled_components: Option<u32>,
}

impl NativeIpv6 {
    pub(super) fn active_target(
        &self,
        snapshot: &bitnet_core::Snapshot,
    ) -> Option<InterfaceTarget> {
        if self.routes.iter().any(|route| {
            route.index.is_some() && route.destination.is_some_and(|address| address.is_ipv6())
        }) {
            return None;
        }
        let bound = snapshot.active_binding.as_ref()?;
        let target =
            InterfaceTarget::parse(&format!("{}@{}", bound.interface_id, bound.interface_index))
                .ok()?;
        self.adapters
            .iter()
            .filter_map(NativeAdapter::target)
            .find(|t| *t == target)
    }
}

#[cfg(unix)]
impl NativeIpv6 {
    pub(super) fn from_interfaces(interfaces: &[bitnet_core::NetworkInterface]) -> Self {
        fn lifetime(value: bitnet_core::Ipv6Lifetime) -> String {
            use bitnet_core::Ipv6Lifetime;
            match value {
                Ipv6Lifetime::Unknown => "—".into(),
                Ipv6Lifetime::Infinite => "infinite".into(),
                Ipv6Lifetime::Seconds(seconds) => format!("{seconds} s"),
            }
        }

        Self {
            adapters: interfaces
                .iter()
                .map(|adapter| NativeAdapter {
                    index: adapter.index,
                    name: adapter.name.clone(),
                    link_up: adapter.up,
                    repair_eligible: !adapter.virtual_adapter,
                    binding: adapter.ipv6_enabled,
                    dhcp: "—".into(),
                    managed_address: "—".into(),
                    router_discovery: "—".into(),
                    read_only: true,
                    ..NativeAdapter::default()
                })
                .collect(),
            addresses: interfaces
                .iter()
                .flat_map(|adapter| {
                    adapter.ipv6_details.iter().map(|info| NativeAddress {
                        index: adapter.index,
                        address: Some(info.address),
                        state: format!("{:?}", info.state),
                        prefix_origin: format!("{:?}", info.prefix_origin),
                        suffix_origin: format!("{:?}", info.suffix_origin),
                        skip_as_source: None,
                        preferred_lifetime: lifetime(info.preferred_lifetime),
                        valid_lifetime: lifetime(info.valid_lifetime),
                    })
                })
                .collect(),
            ..Self::default()
        }
    }

    pub(super) fn record_route(&mut self, row: &[String]) {
        let [destination, prefix, _, name, source, next_hop] = row else {
            return;
        };
        let Ok(IpAddr::V6(destination)) = destination.parse::<IpAddr>() else {
            return;
        };
        let index = self
            .adapters
            .iter()
            .find(|adapter| &adapter.name == name)
            .map(|adapter| adapter.index);
        self.routes.push(NativeRoute {
            destination: Some(IpAddr::V6(destination)),
            index,
            prefix: prefix.clone(),
            source: source.parse().ok(),
            next_hop: next_hop
                .split('%')
                .next()
                .and_then(|value| value.parse().ok()),
            neighbor: "—".into(),
        });
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct NativeAdapter {
    index: u32,
    guid: String,
    name: String,
    link_up: bool,
    repair_eligible: bool,
    binding: Option<bool>,
    dhcp: String,
    managed_address: String,
    router_discovery: String,
    #[serde(skip)]
    read_only: bool,
}

impl NativeAdapter {
    fn config(&self) -> Ipv6Config {
        fn enabled(value: &str) -> Option<bool> {
            match value.to_ascii_lowercase().as_str() {
                "enabled" => Some(true),
                "disabled" => Some(false),
                _ => None,
            }
        }
        let dhcp = enabled(&self.dhcp);
        let managed = enabled(&self.managed_address);
        let router_discovery = enabled(&self.router_discovery);
        Ipv6Config {
            dhcp,
            managed,
            router_discovery,
            trusted: dhcp.is_some() && managed.is_some() && router_discovery.is_some(),
        }
    }

    fn target(&self) -> Option<InterfaceTarget> {
        if !self.link_up || !self.repair_eligible || self.binding.is_none() {
            return None;
        }
        InterfaceTarget::parse(&format!("{}@{}", self.guid, self.index)).ok()
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct NativeAddress {
    index: u32,
    address: Option<Ipv6Addr>,
    state: String,
    prefix_origin: String,
    suffix_origin: String,
    skip_as_source: Option<bool>,
    preferred_lifetime: String,
    valid_lifetime: String,
}

impl NativeAddress {
    fn info(&self) -> Option<Ipv6AddressInfo> {
        fn origin(value: &str) -> Ipv6Origin {
            match value.to_ascii_lowercase().as_str() {
                "dhcp" => Ipv6Origin::Dhcp,
                "routeradvertisement" => Ipv6Origin::RouterAdvertisement,
                "manual" => Ipv6Origin::Manual,
                _ => Ipv6Origin::Unknown,
            }
        }
        fn lifetime(value: &str) -> Ipv6Lifetime {
            match value {
                "00:00:00" | "0 s" => Ipv6Lifetime::Seconds(0),
                _ => Ipv6Lifetime::Unknown,
            }
        }
        let mut info = Ipv6AddressInfo::unknown(self.address?);
        info.state = match self.state.to_ascii_lowercase().as_str() {
            "preferred" => Ipv6AddressState::Preferred,
            "deprecated" => Ipv6AddressState::Deprecated,
            _ => Ipv6AddressState::Unknown,
        };
        info.prefix_origin = origin(&self.prefix_origin);
        info.suffix_origin = origin(&self.suffix_origin);
        info.preferred_lifetime = lifetime(&self.preferred_lifetime);
        info.valid_lifetime = lifetime(&self.valid_lifetime);
        Some(info)
    }

    fn can_be_source(&self) -> bool {
        self.skip_as_source != Some(true)
            && self
                .info()
                .is_some_and(|a| a.is_global() && a.is_preferred())
    }
}

/// Evaluate the requested source through the shared policy. Only a failing
/// origin is recommended; healthy origins remain available as forced actions.
fn address_updates(adapter: &NativeAdapter, addresses: &[&NativeAddress]) -> Ipv6Update {
    let facts: Vec<_> = addresses.iter().filter_map(|a| a.info()).collect();
    Ipv6UpdatePolicy::evaluate(adapter.config(), &facts)
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct NativeRoute {
    destination: Option<IpAddr>,
    index: Option<u32>,
    prefix: String,
    source: Option<IpAddr>,
    next_hop: Option<IpAddr>,
    neighbor: String,
}

#[derive(Debug, Default)]
pub(super) struct ReferenceProbe {
    pub connected: bool,
    pub error: Option<i32>,
    pub source: Option<IpAddr>,
    pub https: bool,
    pub tcp_ms: Option<u128>,
    pub timeout: bool,
    pub https_result: Option<bitnet_core::Ipv6ProbeObservation>,
}

pub(super) async fn reference_probe(health: &HealthStatus, settings: &Settings) -> ReferenceProbe {
    let started = std::time::Instant::now();
    let https = async {
        if let Some(i) = settings
            .ipv6_targets
            .iter()
            .position(|target| target == DNS_FREE_IPV6_TARGET)
        {
            if let Some(probe) = health
                .ipv6_probes
                .iter()
                .find(|p| p.target == i + 1 && !p.is_education())
            {
                return Some(probe.clone());
            }
        }
        // This internal check uses the fixed literal only; the education group
        // is measured by the regular IPv6 observations.
        let mut settings = Settings {
            ipv6_targets: vec![DNS_FREE_IPV6_TARGET.to_owned()],
            request_timeout_secs: 3,
            ..Settings::default()
        };
        settings.education_probes.clear();
        let mut result = HealthStatus::default();
        health_probe::run_ipv6(&settings, None, &[], &mut result).await;
        result.ipv6_probes.into_iter().next()
    };
    let tcp = async {
        let result = tokio::time::timeout(
            PROBE_TIMEOUT,
            tokio::net::TcpStream::connect(SocketAddr::new(REFERENCE.into(), 443)),
        )
        .await;
        (result, started.elapsed().as_millis())
    };
    let ((tcp, tcp_ms), https_result) = tokio::join!(tcp, https);
    let timeout = tcp.is_err();
    let (connected, source, error) = match tcp {
        Ok(Ok(socket)) => (
            true,
            socket.local_addr().ok().map(|address| address.ip()),
            None,
        ),
        Ok(Err(error)) => (false, None, error.raw_os_error()),
        Err(_) => (false, None, None),
    };
    ReferenceProbe {
        connected,
        error,
        source,
        https: https_result
            .as_ref()
            .is_some_and(|p| p.literal_https_reachable),
        https_result,
        timeout,
        tcp_ms: Some(tcp_ms),
    }
}

impl ReferenceProbe {
    fn description(&self, english: bool) -> String {
        let label = |zh, en| t(english, zh, en);
        let tcp = if self.connected {
            label("已连接", "connected").into()
        } else if self.timeout {
            label("超时", "timeout").into()
        } else if let Some(code) = self.error {
            format!("{} {code}", label("系统错误", "OS error"))
        } else if self.tcp_ms.is_none() {
            label("未执行", "not run").into()
        } else {
            label("连接失败", "failed").into()
        };
        let ms = self
            .tcp_ms
            .map_or_else(String::new, |v| format!(" ({v} ms)"));
        let web = self.https_result.as_ref().map_or_else(
            || label("未执行", "not run").into(),
            |probe| probe_result(probe, english),
        );
        format!("TCP {tcp}{ms} · HTTPS {web}")
    }
}

/// Shared by the GUI, exported diagnosis and event summaries. Older snapshots
/// lack the structured failure and can still distinguish a failed body read.
pub fn ipv6_probe_label(probe: &bitnet_core::Ipv6ProbeObservation, english: bool) -> &'static str {
    use bitnet_core::{Ipv6EchoKind, ProbeFailureKind as Failure, ProbeOutcome, ProbeStage};
    let label = |zh, en| t(english, zh, en);
    if let Some(failure) = probe.failure {
        return match failure.category {
            Failure::LookupFailed => label("系统未返回地址", "No address returned"),
            Failure::NoDestination => label("检测地址不可用", "No usable address"),
            Failure::ClientSetup => label("请求初始化失败", "Client setup failed"),
            Failure::Timeout => match failure.stage {
                ProbeStage::Dns => label("域名解析超时", "DNS timeout"),
                ProbeStage::ReadBody => label("响应读取超时", "Body read timeout"),
                _ => label("请求超时", "Request timeout"),
            },
            Failure::ConnectionRefused => label("连接被拒绝", "Connection refused"),
            Failure::ConnectionReset if failure.stage == ProbeStage::ReadBody => {
                label("读取时连接中断", "Connection lost during read")
            }
            Failure::ConnectionReset => label("连接中断", "Connection lost"),
            Failure::Connect => label("连接失败", "Connection failed"),
            Failure::Request => label("请求失败", "Request failed"),
            Failure::UnexpectedStatus => label("响应状态与预期不同", "Unexpected status"),
            Failure::IncompleteBody => label("响应正文未收全", "Incomplete response"),
            Failure::ReadFailed => label("响应读取失败", "Response read failed"),
            Failure::BodyLimit => label("响应内容过大", "Response too large"),
            Failure::Challenge => label("返回验证页面", "Challenge page"),
            Failure::PacketTooSmall => label("大包响应过短", "Short packet reply"),
            Failure::UnexpectedBody if probe.echo == Some(Ipv6EchoKind::Truncated) => {
                label("回显被截断", "Echo truncated")
            }
            Failure::UnexpectedBody if probe.reported_ipv4 => {
                label("站点回显 IPv4", "Site reported IPv4")
            }
            Failure::UnexpectedBody => label("响应内容与预期不同", "Unexpected response body"),
        };
    }
    if probe.literal_https_reachable {
        label("直连成功", "Direct connection succeeded")
    } else if probe.confirmed_address().is_some() {
        label("公网 IPv6", "Public IPv6")
    } else if probe.reported_ipv4 || probe.dual_stack_reported_ipv4() {
        label("站点回显 IPv4", "Site reported IPv4")
    } else if is_dns_failure(probe.dns_result) {
        label("系统未返回地址", "No address returned")
    } else if probe.non_public_target {
        label("检测地址不可用", "Probe address unavailable")
    } else if probe.timed_out || probe.outcome == Some(ProbeOutcome::Timeout) {
        label("超时", "Timed out")
    } else if probe.echo == Some(Ipv6EchoKind::Challenge) {
        label("返回验证页面", "Challenge page")
    } else if probe.outcome == Some(ProbeOutcome::Match) {
        label("站点可达", "Reachable")
    } else if probe.echo == Some(Ipv6EchoKind::Truncated) {
        label("回显被截断", "Echo truncated")
    } else if probe.status.is_some() && probe.outcome == Some(ProbeOutcome::RequestFailed) {
        label("响应读取失败", "Response read failed")
    } else if probe.outcome == Some(ProbeOutcome::BodyLimit) {
        label("响应内容过大", "Response too large")
    } else if probe.outcome == Some(ProbeOutcome::UnexpectedStatus) {
        label("响应状态与预期不同", "Unexpected status")
    } else if probe.status.is_some() {
        label("响应内容与预期不同", "Unexpected response body")
    } else if probe.attempted == 0 {
        label("未请求", "Not requested")
    } else {
        label("请求失败", "Request failed")
    }
}

pub fn ipv6_read_progress(
    probe: &bitnet_core::Ipv6ProbeObservation,
    english: bool,
) -> Option<String> {
    let failure = probe.failure?;
    let read = failure.bytes_read?;
    let label = t(english, "已读", "Read");
    Some(match failure.expected_bytes {
        Some(total) if total != read => format!("{label} {read}/{total} B"),
        _ => format!("{label} {read} B"),
    })
}

pub(crate) fn probe_result(probe: &bitnet_core::Ipv6ProbeObservation, english: bool) -> String {
    let status = probe
        .status
        .map_or_else(String::new, |code| format!("HTTP {code} · "));
    let result = ipv6_probe_label(probe, english);
    let progress =
        ipv6_read_progress(probe, english).map_or_else(String::new, |v| format!(" · {v}"));
    format!("{status}{result}{progress} · {} ms", probe.elapsed_ms)
}

pub(super) fn route_targets(health: &HealthStatus) -> Vec<IpAddr> {
    let mut destinations = vec![IpAddr::V6(REFERENCE)];
    for address in health
        .ipv6_probes
        .iter()
        .filter_map(|probe| probe.peer_address)
        .chain(
            health
                .ipv6_probes
                .iter()
                .flat_map(|probe| probe.resolved_addresses.iter().copied()),
        )
    {
        if destinations.len() >= 16 {
            break;
        }
        if !destinations.contains(&address) && !address.is_loopback() {
            destinations.push(address);
        }
    }
    destinations
}

fn is_dns_failure(result: Option<DnsProbeResult>) -> bool {
    matches!(
        result,
        Some(DnsProbeResult::Timeout | DnsProbeResult::Empty | DnsProbeResult::LookupFailed)
    )
}

pub(super) async fn confirm_dns_failure(health: &HealthStatus, settings: &Settings) -> bool {
    let failed = {
        let mut domains = health
            .connectivity_ipv6_probes()
            .filter_map(|probe| probe.dns_result)
            .peekable();
        domains.peek().is_some() && domains.all(|result| is_dns_failure(Some(result)))
    };
    if !failed {
        return false;
    }
    let hosts: Vec<_> = settings
        .ipv6_targets
        .iter()
        .filter_map(|target| bitnet_core::parse_ipv6_target(target).ok())
        .filter_map(|url| match url.host()? {
            url::Host::Domain(name) => Some(name.to_owned()),
            _ => None,
        })
        .collect();
    let results = futures_util::future::join_all(hosts.into_iter().map(|host| async move {
        match tokio::time::timeout(Duration::from_secs(2), tokio::net::lookup_host((host, 0))).await
        {
            Ok(Ok(mut addresses)) => addresses.next().is_none(),
            _ => true,
        }
    }))
    .await;
    !results.is_empty() && results.into_iter().all(|failed| failed)
}

fn selected_adapter<'a>(
    native: &'a NativeIpv6,
    health: &HealthStatus,
    selected: Option<&InterfaceTarget>,
) -> Option<&'a NativeAdapter> {
    if let Some(selected) = selected {
        return native
            .adapters
            .iter()
            .find(|adapter| adapter.target().as_ref() == Some(selected));
    }
    let observed: Vec<_> = health
        .ipv6_probes
        .iter()
        .filter_map(|probe| probe.peer_address)
        .filter(IpAddr::is_ipv6)
        .collect();
    let mut routes = native
        .routes
        .iter()
        .filter(|route| route.destination.is_some_and(|address| address.is_ipv6()))
        .filter(|route| {
            observed.is_empty()
                || route
                    .destination
                    .is_some_and(|peer| observed.contains(&peer))
        })
        .filter_map(|route| route.index);
    let index = routes.next()?;
    if routes.any(|other| other != index) {
        return None;
    }
    native.adapters.iter().find(|adapter| {
        adapter.index == index
            && (adapter.target().is_some()
                || (adapter.read_only && adapter.link_up && adapter.repair_eligible))
    })
}

pub(super) fn pending_address_check(
    native: &NativeIpv6,
    health: &HealthStatus,
    selected: Option<&InterfaceTarget>,
) -> Option<u32> {
    let adapter = selected_adapter(native, health, selected)?;
    let tentative = native.addresses.iter().any(|address| {
        address.index == adapter.index && address.state.eq_ignore_ascii_case("Tentative")
    });
    let usable = native
        .addresses
        .iter()
        .any(|address| address.index == adapter.index && address.can_be_source());
    (tentative && !usable && health.confirmed_ipv6().is_none()).then_some(adapter.index)
}

pub(super) fn assess(
    native: &NativeIpv6,
    health: HealthStatus,
    selected: Option<&InterfaceTarget>,
    resampled: Option<&NativeIpv6>,
    reference: &ReferenceProbe,
    repeated_dns_failure: bool,
    english: bool,
) -> Ipv6Assessment {
    let label = |zh, en| t(english, zh, en);
    let adapter = selected_adapter(native, &health, selected);
    let target = adapter.and_then(NativeAdapter::target);
    let adapters = native
        .adapters
        .iter()
        .filter_map(|adapter| {
            Some(Ipv6RepairAdapter {
                name: adapter.name.clone(),
                target: adapter.target()?,
            })
        })
        .collect::<Vec<_>>();
    let recovered = health.confirmed_ipv6().is_some();
    let mut result = Ipv6Assessment {
        checked_at: health.ipv6_checked_at,
        recovered,
        outcome: Ipv6Outcome::Inconclusive,
        summary: String::new(),
        adapters,
        target,
        recommendation: None,
        local_stack_suspected: false,
        health,
        evidence: Vec::new(),
    };
    let tentative = |address: &&NativeAddress| address.state.eq_ignore_ascii_case("Tentative");
    let relay_route = native
        .routes
        .iter()
        .filter_map(|route| route.index)
        .any(|index| {
            native.adapters.iter().any(|adapter| {
                adapter.index == index && adapter.link_up && !adapter.repair_eligible
            })
        });
    let addresses: Vec<_> = native
        .addresses
        .iter()
        .filter(|address| adapter.is_some_and(|a| a.index == address.index))
        .collect();
    let usable = addresses.iter().any(|address| address.can_be_source());
    let address_problem = adapter.is_some_and(|a| a.binding == Some(false) || !usable);
    let (outcome, summary, recommendation) = if recovered {
        (
            Ipv6Outcome::Normal,
            label(
                "检测站点确认了公网 IPv6",
                "A probe site confirmed public IPv6.",
            ),
            None,
        )
    } else if result.checked_at.is_none() || result.health.ipv6_probes.is_empty() {
        (
            Ipv6Outcome::NotRun,
            label("尚无 IPv6 探测结果", "No IPv6 probe has run."),
            None,
        )
    } else if !address_problem && (reference.connected || reference.https) && repeated_dns_failure {
        (
            Ipv6Outcome::Failed,
            label(
                "固定 IPv6 地址可达，但域名连续解析失败",
                "A fixed IPv6 address works, but DNS lookups repeatedly failed.",
            ),
            Some(Ipv6RepairKind::FlushDns),
        )
    } else if !address_problem && reference.https {
        (
            Ipv6Outcome::Inconclusive,
            label(
                "固定 IPv6 地址可达，检测站点未返回公网 IPv6",
                "A fixed IPv6 address works. The probe sites did not return public IPv6.",
            ),
            None,
        )
    } else if native
        .disabled_components
        .is_some_and(|value| value & 0x10 != 0)
    {
        (Ipv6Outcome::Failed, label("Windows 的 IPv6 配置禁止了常规网卡的 IPv6，请核对设备策略", "Windows IPv6 configuration disables IPv6 on regular adapters. Review the device policy."), None)
    } else if relay_route {
        (Ipv6Outcome::Inconclusive, label("部分 IPv6 目标经过隧道或其他虚拟接口，请检查其选路和代理配置", "Some targets use a tunnel or another virtual interface. Review its route and proxy configuration."), None)
    } else if let Some(adapter) = adapter {
        let update = address_updates(adapter, &addresses);
        let duplicate = !usable
            && addresses
                .iter()
                .any(|address| address.state.eq_ignore_ascii_case("Duplicate"));
        let pending = addresses.iter().any(tentative);
        if adapter.binding == Some(false) {
            (
                Ipv6Outcome::Failed,
                label(
                    "所选网卡的 IPv6 已关闭",
                    "IPv6 is disabled on the selected adapter.",
                ),
                Some(Ipv6RepairKind::Enable),
            )
        } else if duplicate {
            (Ipv6Outcome::Failed, label("所选网卡发现 IPv6 地址冲突，请检查同一网络中的重复地址", "The selected adapter has a duplicate IPv6 address. Check for another device using it."), None)
        } else if !usable && pending {
            let still_pending = resampled.is_some_and(|next| {
                next.adapters.iter().any(|current| {
                    current.index == adapter.index
                        && current.name == adapter.name
                        && current.target().as_ref() == result.target.as_ref()
                }) && !next
                    .addresses
                    .iter()
                    .any(|address| address.index == adapter.index && address.can_be_source())
                    && addresses
                        .iter()
                        .filter(|address| tentative(address))
                        .any(|old| {
                            next.addresses.iter().any(|address| {
                                address.index == adapter.index
                                    && address.address == old.address
                                    && tentative(&address)
                            })
                        })
            });
            if still_pending {
                result.local_stack_suspected = true;
                (
                    Ipv6Outcome::Failed,
                    label(
                        "网卡的 IPv6 地址持续处于初始化状态",
                        "The adapter's IPv6 address stays in the initializing state.",
                    ),
                    Some(Ipv6RepairKind::RestartAdapter),
                )
            } else {
                (
                    Ipv6Outcome::Inconclusive,
                    label(
                        "网卡正在确认地址可用性，请稍后复测",
                        "The adapter is checking its IPv6 address. Try another check shortly.",
                    ),
                    None,
                )
            }
        } else if let Some(target) = update.recommended() {
            match target {
                Ipv6UpdateTarget::Dhcp => (Ipv6Outcome::Failed, label(
                    "没有可用的首选 DHCPv6 地址。续租后若仍不可用，请检查上游 DHCPv6 租期。",
                    "No preferred DHCPv6 address. If renewal fails to restore it, check the upstream lease lifetime.",
                ), Some(Ipv6RepairKind::RenewDhcp)),
                Ipv6UpdateTarget::Slaac => (Ipv6Outcome::Failed, label(
                    "没有可用的首选 SLAAC 地址。刷新后若仍不可用，请检查路由通告和前缀有效期。",
                    "No preferred SLAAC address. If refreshing fails, check router advertisements and prefix lifetimes.",
                ), Some(Ipv6RepairKind::RefreshSlaac)),
            }
        } else if !usable {
            (Ipv6Outcome::Failed, label(
                "所选网卡没有可用的首选公网 IPv6 地址，请核对地址配置和有效期。",
                "No usable preferred public IPv6 address on this adapter. Check its configuration and lifetimes.",
            ), None)
        } else {
            result.local_stack_suspected = usable
                && matches!(reference.error, Some(10047 | 10049))
                && native.routes.iter().any(|route| {
                    route.index == Some(adapter.index)
                        && route.destination == Some(REFERENCE.into())
                });
            let summary = if result.local_stack_suspected {
                label(
                    "Windows 无法创建或选择 IPv6 本地套接字",
                    "Windows could not create or select a local IPv6 socket.",
                )
            } else {
                label("站点未确认 IPv6，请核对目标路由、下一跳和网络上游", "The sites did not confirm IPv6. Review the route, next hop and upstream network.")
            };
            (
                Ipv6Outcome::Inconclusive,
                summary,
                result
                    .local_stack_suspected
                    .then_some(Ipv6RepairKind::ResetBinding),
            )
        }
    } else if result.adapters.is_empty() {
        (
            Ipv6Outcome::Inconclusive,
            label(
                "无法确认可管理的 IPv6 网卡，请检查链路和网卡状态",
                "No manageable IPv6 adapter was identified. Check the link and adapters.",
            ),
            None,
        )
    } else {
        (
            Ipv6Outcome::Inconclusive,
            label(
                "请选择要检查的 IPv6 网卡",
                "Choose the IPv6 adapter to inspect.",
            ),
            None,
        )
    };
    result.outcome = outcome;
    result.summary = summary.into();
    result.recommendation =
        recommendation.filter(|kind| result.target.is_some() || *kind == Ipv6RepairKind::FlushDns);
    if let Some(adapter) = adapter {
        let binding = match adapter.binding {
            Some(true) => label("IPv6 已启用", "IPv6 enabled"),
            Some(false) => label("IPv6 已关闭", "IPv6 disabled"),
            None => label("无法确认绑定", "Binding unknown"),
        };
        result.evidence.push((
            label("所选网卡", "Selected adapter").into(),
            format!("{} · {binding}", adapter.name),
        ));
    }
    if result.checked_at.is_some() {
        let route_count = native
            .routes
            .iter()
            .filter(|route| route.index.is_some())
            .count();
        result.evidence.push((
            label("目标路由", "Destination routes").into(),
            if native.routes.is_empty() {
                label("未取得路由记录", "No route data collected").into()
            } else {
                let mut names = native
                    .adapters
                    .iter()
                    .filter(|a| native.routes.iter().any(|r| r.index == Some(a.index)))
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>();
                names.sort_unstable();
                names.dedup();
                let count = format!("{route_count}/{}", native.routes.len());
                if names.is_empty() {
                    count
                } else {
                    format!("{count} · {}", names.join(", "))
                }
            },
        ));
        result.evidence.push((
            label("固定 IPv6 地址", "Fixed IPv6 address").into(),
            reference.description(english),
        ));
        if repeated_dns_failure {
            result.evidence.push((
                label("系统 DNS", "System DNS").into(),
                label("连续解析失败", "Repeated lookup failures").into(),
            ));
        }
    }
    result
}

impl Ipv6Assessment {
    pub(super) fn add_probe_results(&mut self, settings: &Settings, english: bool) {
        use bitnet_core::Ipv6ProbeKind::*;
        let label = |zh, en| t(english, zh, en);
        for probe in &self.health.ipv6_probes {
            let configured = probe
                .target
                .checked_sub(1)
                .and_then(|i| settings.ipv6_targets.get(i));
            if !probe.is_education() && configured.is_some_and(|url| url == DNS_FREE_IPV6_TARGET) {
                // Covered by the independent TCP/HTTPS comparison.
                continue;
            }
            let kind = match probe.kind {
                Address => label("地址回显", "Address echo"),
                TestIpv6 => label("IPv6 连接", "IPv6 connection"),
                DualStack => label("双栈", "Dual stack"),
                LargePacket => label("大包 1600 B", "Large packet 1600 B"),
                Education => label("教育网", "Education"),
            };
            let site = match probe.kind {
                DualStack => Some("ds.test-ipv6.com".to_owned()),
                Education => probe.probe_id.clone(),
                _ => configured
                    .and_then(|s| bitnet_core::parse_ipv6_target(s).ok())
                    .and_then(|url| url.domain().map(str::to_owned)),
            }
            .unwrap_or_else(|| format!("#{}", probe.target));
            self.evidence.push((
                kind.into(),
                format!("{site} · {}", probe_result(probe, english)),
            ));
        }
    }
}

pub(super) fn evidence_rows(
    native: &NativeIpv6,
    health: &HealthStatus,
    reference: &ReferenceProbe,
) -> Rows {
    let show = |value: Option<IpAddr>| value.map_or_else(|| "—".into(), |value| value.to_string());
    let mut rows: Rows = native
        .adapters
        .iter()
        .map(|adapter| {
            vec![
                "IPv6 binding / adapter".into(),
                format!("{} ({})", adapter.name, adapter.index),
                format!(
                    "link={} · binding={} · DHCP={} · router discovery={}",
                    if adapter.link_up { "up" } else { "down" },
                    adapter.binding.map_or("unknown", |value| if value {
                        "enabled"
                    } else {
                        "disabled"
                    }),
                    adapter.dhcp,
                    adapter.router_discovery
                ),
            ]
        })
        .collect();
    rows.extend(native.addresses.iter().map(|address| {
        vec![
            "IPv6 address".into(),
            format!(
                "{} · ifIndex {}",
                show(address.address.map(IpAddr::V6)),
                address.index
            ),
            format!(
                "{} · origin {}/{} · skip as source {} · preferred {} · valid {}",
                address.state,
                address.prefix_origin,
                address.suffix_origin,
                address
                    .skip_as_source
                    .map_or("—", |skip| if skip { "true" } else { "false" }),
                address.preferred_lifetime,
                address.valid_lifetime
            ),
        ]
    }));
    rows.extend(native.routes.iter().map(|route| {
        vec![
            "System route / next hop".into(),
            show(route.destination),
            format!(
                "{} · ifIndex {} · source {} · next hop {} · NDP {}",
                route.prefix,
                route
                    .index
                    .map_or_else(|| "—".into(), |value| value.to_string()),
                show(route.source),
                show(route.next_hop),
                route.neighbor
            ),
        ]
    }));
    rows.extend(health.ipv6_probes.iter().map(|probe| {
        let family = |v6| {
            probe
                .resolved_addresses
                .iter()
                .filter(|ip| ip.is_ipv6() == v6)
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        vec![
            "DNS A / AAAA".into(),
            format!("IPv6 {:?} #{}", probe.kind, probe.target),
            format!(
                "{:?} · A [{}] · AAAA [{}] · socket {} → {}",
                probe.dns_result,
                family(false),
                family(true),
                show(probe.local_address),
                show(probe.peer_address)
            ),
        ]
    }));
    // Education-network results are joined to their configuration entry by the
    // stable identifier, so reordering the configured list cannot misattribute
    // a result.
    rows.extend(health.ipv6_probes.iter().filter_map(|probe| {
        let id = probe.probe_id.as_deref()?;
        Some(vec![
            "Education IPv6 measurement point".into(),
            format!("{id} · {:?}", probe.kind),
            format!(
                "echo {} · status {} · outcome {} · socket {} → {} · {} ms",
                probe
                    .echo
                    .map_or_else(|| "unknown".into(), |echo| format!("{echo:?}")),
                probe
                    .status
                    .map_or_else(|| "—".into(), |code| format!("HTTP {code}")),
                probe
                    .outcome
                    .map_or_else(|| "—".into(), |outcome| format!("{outcome:?}")),
                show(probe.local_address),
                show(probe.peer_address),
                probe.elapsed_ms
            ),
        ])
    }));
    if reference.tcp_ms.is_some() || reference.https_result.is_some() {
        rows.push(vec![
            "Fixed IPv6 TCP / HTTPS".into(),
            format!("[{REFERENCE}]:443"),
            format!(
                "{} · source {}",
                reference.description(true),
                show(reference.source)
            ),
        ]);
    }
    rows
}

pub(super) fn resample_rows(native: &NativeIpv6) -> Rows {
    native
        .addresses
        .iter()
        .map(|address| {
            vec![
                "IPv6 address after 5-second delay".into(),
                format!(
                    "{} · ifIndex {}",
                    address
                        .address
                        .map_or_else(|| "—".into(), |ip| ip.to_string()),
                    address.index
                ),
                address.state.clone(),
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn evidence(binding: bool, index: Option<u32>, routed_through_tunnel: bool) -> NativeIpv6 {
        serde_json::from_value(serde_json::json!({
            "adapters": [
                { "index": 15, "name": "vEthernet", "guid": "{11111111-2222-3333-4444-555555555555}",
                  "link_up": true, "binding": binding, "repair_eligible": true, "dhcp": "Enabled" },
                { "index": 16, "name": "Mihomo", "link_up": true, "binding": true, "repair_eligible": false }
            ],
            "routes": [{
                "destination": if routed_through_tunnel { "fdfe:dcba::1" } else { "2606:4700:4700::1111" },
                "index": index
            }]
        }))
        .unwrap()
    }

    fn observed(reported: Option<&str>) -> HealthStatus {
        serde_json::from_value(serde_json::json!({
            "internet": "unknown", "dns": "unknown", "ipv6": "unknown",
            "ipv6_checked_at": 100,
            "ipv6_probes": [{
                "target": 1, "kind": "test_ipv6", "attempted": 1, "succeeded": usize::from(reported.is_some()),
                "reported_address": reported, "peer_address": "fdfe:dcba::1", "timed_out": reported.is_none(), "elapsed_ms": 40
            }]
        }))
        .unwrap()
    }

    #[test]
    fn fake_ip_echo_keeps_working_even_with_no_default_or_literal_path() {
        let native = evidence(true, Some(16), true);
        let report = assess(
            &native,
            observed(Some("2001:4860::82")),
            None,
            None,
            &ReferenceProbe::default(),
            false,
            true,
        );
        assert!(report.recovered);
        assert_eq!(report.outcome, Ipv6Outcome::Normal);
        assert_eq!(report.recommendation, None);
    }

    #[test]
    fn failed_tunnel_is_reported_without_a_host_adapter_repair() {
        let native = evidence(true, Some(16), true);
        let report = assess(
            &native,
            observed(None),
            None,
            None,
            &ReferenceProbe::default(),
            false,
            true,
        );
        assert_eq!(report.outcome, Ipv6Outcome::Inconclusive);
        assert_eq!(report.recommendation, None);
        assert!(!report.local_stack_suspected);
    }

    #[test]
    fn ipv6_only_adapter_can_be_repaired_and_requires_choice_without_route() {
        let native = evidence(false, None, false);
        let reference = ReferenceProbe::default();
        let report = assess(&native, observed(None), None, None, &reference, false, true);
        assert_eq!(report.adapters.len(), 1);
        assert!(report.target.is_none());
        let report = assess(
            &native,
            observed(None),
            Some(&report.adapters[0].target),
            None,
            &reference,
            false,
            true,
        );
        assert_eq!(report.recommendation, Some(Ipv6RepairKind::Enable));
    }

    fn global(state: &str, origin: &str) -> NativeAddress {
        NativeAddress {
            index: 15,
            address: "2001:da8::1".parse().ok(),
            state: state.into(),
            prefix_origin: origin.into(),
            valid_lifetime: "00:30:00".into(),
            ..NativeAddress::default()
        }
    }

    fn diagnose(addresses: Vec<NativeAddress>, dns: bool) -> Ipv6Assessment {
        let mut native = evidence(true, None, false);
        native.adapters[0].managed_address = "Enabled".into();
        native.adapters[0].router_discovery = "Enabled".into();
        native.addresses = addresses;
        let reference = ReferenceProbe {
            connected: dns,
            https: dns,
            ..ReferenceProbe::default()
        };
        assess(
            &native,
            observed(None),
            native.adapters[0].target().as_ref(),
            None,
            &reference,
            dns,
            true,
        )
    }

    #[test]
    fn missing_preferred_address_precedes_repeated_lookup_failures() {
        let mut lease = global("Deprecated", "Other");
        lease.suffix_origin = "Dhcp".into();
        let report = diagnose(vec![lease], true);
        assert_eq!(report.recommendation, Some(Ipv6RepairKind::RenewDhcp));
        assert!(report.summary.contains("DHCPv6"));
        let mut stale = global("Preferred", "RouterAdvertisement");
        stale.preferred_lifetime = "00:00:00".into();
        assert_eq!(
            diagnose(vec![stale], true).recommendation,
            Some(Ipv6RepairKind::RefreshSlaac)
        );
        assert_eq!(
            diagnose(vec![global("Preferred", "Dhcp")], true).recommendation,
            Some(Ipv6RepairKind::FlushDns)
        );
    }

    #[test]
    fn mixed_address_repair_targets_only_the_failing_origin() {
        for (stale, good, expected) in [
            (
                "Dhcp",
                "RouterAdvertisement",
                Some(Ipv6RepairKind::RenewDhcp),
            ),
            (
                "RouterAdvertisement",
                "Dhcp",
                Some(Ipv6RepairKind::RefreshSlaac),
            ),
            ("RouterAdvertisement", "RouterAdvertisement", None),
        ] {
            let mut good = global("Preferred", good);
            good.address = "2001:da8::2".parse().ok();
            assert_eq!(
                diagnose(vec![global("Deprecated", stale), good], false).recommendation,
                expected
            );
        }
    }

    #[test]
    fn managed_fallback_needs_no_public_address() {
        assert_eq!(
            diagnose(vec![], false).recommendation,
            Some(Ipv6RepairKind::RenewDhcp)
        );
        for origin in ["Manual", "Other"] {
            assert_eq!(
                diagnose(vec![global("Deprecated", origin)], false).recommendation,
                None
            );
        }
        let expired = global("Deprecated", "Dhcp");
        let mut expired = expired;
        expired.valid_lifetime = "00:00:00".into();
        assert_eq!(
            diagnose(vec![expired], false).recommendation,
            Some(Ipv6RepairKind::RenewDhcp)
        );
        assert_eq!(
            diagnose(vec![global("Invalid", "Dhcp")], false).recommendation,
            Some(Ipv6RepairKind::RenewDhcp)
        );
        let mut untrusted = evidence(true, None, false);
        untrusted.addresses.clear();
        let report = assess(
            &untrusted,
            observed(None),
            untrusted.adapters[0].target().as_ref(),
            None,
            &ReferenceProbe::default(),
            false,
            true,
        );
        assert_eq!(report.recommendation, None);
    }

    #[test]
    fn healthy_origin_is_forced_while_diagnostic_recommends_only_the_failing_source() {
        let mut good_dhcp = global("Preferred", "Dhcp");
        good_dhcp.address = "2001:da8::2".parse().ok();
        let report = diagnose(
            vec![global("Deprecated", "RouterAdvertisement"), good_dhcp],
            false,
        );
        assert_eq!(report.recommendation, Some(Ipv6RepairKind::RefreshSlaac));
        let mut good_slaac = global("Preferred", "RouterAdvertisement");
        good_slaac.address = "2001:da8::3".parse().ok();
        let report = diagnose(vec![global("Deprecated", "Dhcp"), good_slaac], false);
        assert_eq!(report.recommendation, Some(Ipv6RepairKind::RenewDhcp));
    }

    #[test]
    fn route_fallback_needs_a_current_guid_and_index() {
        let mut native = evidence(true, None, false);
        let mut snapshot = bitnet_core::Snapshot::new(bitnet_core::Scope::User);
        snapshot.active_binding = Some(bitnet_core::NetworkBinding {
            interface_id: native.adapters[0].guid.clone(),
            interface_index: 15,
            source_ip: "192.0.2.1".parse().unwrap(),
        });
        assert!(native.active_target(&snapshot).is_some());
        native.routes[0].index = Some(16);
        assert!(native.active_target(&snapshot).is_none());
        native.routes.clear();
        native.adapters[0].index = 17;
        assert!(native.active_target(&snapshot).is_none());
    }

    #[test]
    fn dns_failure_needs_fixed_ip_and_repeated_failed_lookup() {
        let native = evidence(true, None, false);
        let reference = ReferenceProbe {
            connected: true,
            ..ReferenceProbe::default()
        };
        let report = assess(&native, observed(None), None, None, &reference, false, true);
        assert_eq!(report.recommendation, None);
        let report = assess(&native, observed(None), None, None, &reference, true, true);
        assert_eq!(report.recommendation, Some(Ipv6RepairKind::FlushDns));
    }

    #[test]
    fn education_measurement_results_are_listed_by_stable_identifier() {
        let health: HealthStatus = serde_json::from_value(serde_json::json!({
            "internet": "unknown", "dns": "unknown", "ipv6": "unknown",
            "ipv6_checked_at": 100,
            "ipv6_probes": [
                {"target": 2, "kind": "education", "probe_id": "fiti", "status": 200,
                 "outcome": "match", "echo": "invalid", "attempted": 1, "succeeded": 1,
                 "timed_out": false, "elapsed_ms": 12},
                {"target": 1, "kind": "education", "probe_id": "cernet", "status": 200,
                 "outcome": "unexpected_body", "echo": "challenge", "attempted": 1,
                 "succeeded": 0, "timed_out": false, "elapsed_ms": 9}
            ]
        }))
        .unwrap();
        let rows = evidence_rows(&NativeIpv6::default(), &health, &ReferenceProbe::default());
        let probes: Vec<_> = rows
            .iter()
            .filter(|row| row[0] == "Education IPv6 measurement point")
            .collect();
        assert_eq!(probes.len(), 2);
        assert!(probes[0][1].starts_with("fiti"));
        assert!(probes[0][2].contains("Invalid"));
        assert!(probes[1][1].starts_with("cernet"));
        assert!(probes[1][2].contains("Challenge"));
    }

    #[test]
    fn only_persisting_tentative_address_offers_adapter_restart() {
        let mut native = evidence(true, None, false);
        native.addresses.push(NativeAddress {
            index: 15,
            address: "2001:4860::82".parse().ok(),
            state: "Tentative".into(),
            ..NativeAddress::default()
        });
        let selected = native.adapters[0].target();
        let reference = ReferenceProbe::default();
        let report = assess(
            &native,
            observed(None),
            selected.as_ref(),
            None,
            &reference,
            false,
            true,
        );
        assert_eq!(report.recommendation, None);
        let report = assess(
            &native,
            observed(None),
            selected.as_ref(),
            Some(&native),
            &reference,
            false,
            true,
        );
        assert_eq!(report.recommendation, Some(Ipv6RepairKind::RestartAdapter));
        let mut passing = evidence(true, None, false);
        passing.addresses.push(NativeAddress {
            index: 15,
            address: "2001:4860::82".parse().ok(),
            state: "Preferred".into(),
            ..NativeAddress::default()
        });
        let report = assess(
            &native,
            observed(None),
            selected.as_ref(),
            Some(&passing),
            &reference,
            false,
            true,
        );
        assert_eq!(report.recommendation, None);
    }
}
