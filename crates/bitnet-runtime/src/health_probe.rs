use bitnet_core::{
    is_cernet_ipv6, is_public_ipv6, now_secs, parse_ipv6_target, DnsProbeObservation,
    DnsProbeResult, Health, HealthExpect, HealthProbeExpectation, HealthProbeObservation,
    HealthStatus, HealthTarget, Ipv6EchoKind, Ipv6ProbeFailure, Ipv6ProbeKind,
    Ipv6ProbeObservation, Ipv6Status, NetworkInterface, ProbeFailureKind as Failure, ProbeOutcome,
    ProbeStage, Settings, DNS_FREE_IPV6_TARGET,
};
use futures_util::future::join_all;
use hyper_util::client::legacy::connect::HttpInfo;
use std::{
    net::{IpAddr, Ipv6Addr, SocketAddr},
    time::{Duration, Instant},
};
use tokio::{net, time};

const DNS_HOST: &str = "www.bit.edu.cn";
const BODY_LIMIT: usize = 16 * 1024;

pub(crate) async fn run(
    settings: &Settings,
    interface: Option<&NetworkInterface>,
    interfaces: &[NetworkInterface],
) -> HealthStatus {
    let (mut health, ipv6_probes) =
        tokio::join!(run_web(settings, interface), ipv6_observations(settings));
    health.ipv6_checked_at = Some(now_secs());
    health.ipv6_probes = ipv6_probes;
    update_ipv6_status(&mut health, interface, interfaces, &settings.language);
    health
}

pub(crate) async fn run_web(
    settings: &Settings,
    interface: Option<&NetworkInterface>,
) -> HealthStatus {
    let targets = settings.configured_health_targets();
    let timeout = Duration::from_secs(settings.request_timeout_secs);
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .build()
        .ok();
    let health_probes = join_all(
        targets
            .iter()
            .enumerate()
            .map(|(index, target)| http_probe(client.as_ref(), index + 1, target, interface)),
    );
    let (health_probes, dns_probe) = tokio::join!(health_probes, dns_probe());
    let detail = |zh: &str, en: &str| localized(&settings.language, zh, en);
    let (internet, internet_detail) = if health_probes
        .iter()
        .any(|p| p.outcome == ProbeOutcome::Match)
    {
        (Health::Healthy, None)
    } else if health_probes.is_empty() {
        (
            Health::Unknown,
            detail("未配置探测地址", "No probe targets configured"),
        )
    } else if health_probes
        .iter()
        .all(|p| p.outcome == ProbeOutcome::InvalidTarget)
    {
        (
            Health::Unknown,
            detail("没有有效的探测地址", "No valid probe targets"),
        )
    } else {
        (
            Health::Degraded,
            detail("探测地址均未返回预期结果", "No probe met its expectation"),
        )
    };
    let (dns, dns_detail) = match dns_probe.result {
        DnsProbeResult::Ok => (Health::Healthy, None),
        DnsProbeResult::Timeout => (
            Health::Degraded,
            detail("DNS 查询超时", "DNS lookup timed out"),
        ),
        DnsProbeResult::Empty => (
            Health::Degraded,
            detail("DNS 未返回地址", "DNS returned no addresses"),
        ),
        DnsProbeResult::LookupFailed => (
            Health::Degraded,
            detail("DNS 查询失败", "DNS lookup failed"),
        ),
    };
    HealthStatus {
        internet,
        dns,
        checked_at: Some(now_secs()),
        health_probes,
        dns_probe: Some(dns_probe),
        internet_detail,
        dns_detail,
        ..HealthStatus::default()
    }
}

pub(crate) fn web_results(settings: &Settings, health: &HealthStatus, en: bool) -> Vec<String> {
    let t = |zh: &'static str, english: &'static str| if en { english } else { zh };
    let mut lines = Vec::new();
    for probe in &health.health_probes {
        let name = match probe
            .target
            .checked_sub(1)
            .and_then(|i| settings.health_targets.get(i))
            .map(String::as_str)
        {
            Some(bitnet_core::DEFAULT_HEALTH_TEXT_URL) => "Microsoft".into(),
            Some(bitnet_core::DEFAULT_HEALTH_STATUS_URL) => "Google".into(),
            _ => format!("{} {}", t("站点", "Site"), probe.target),
        };
        if let (ProbeOutcome::UnexpectedStatus, Some(actual)) = (probe.outcome, probe.status) {
            let expected = match probe.expect {
                HealthProbeExpectation::Status(code) => code.to_string(),
                _ => "2xx".into(),
            };
            let ms = probe.elapsed_ms;
            lines.push(if en {
                format!("{name} returned HTTP {actual} instead of {expected} ({ms} ms)")
            } else {
                format!("{name} 返回 HTTP {actual}（预期 {expected}，{ms} ms）")
            });
            continue;
        }
        let outcome = match probe.outcome {
            ProbeOutcome::Match => t("正常", "OK"),
            ProbeOutcome::Timeout => t("超时", "timed out"),
            ProbeOutcome::RequestFailed if probe.status.is_some() => {
                t("响应读取失败", "response read failed")
            }
            ProbeOutcome::RequestFailed => t("请求失败", "request failed"),
            ProbeOutcome::UnexpectedStatus => t("状态码不符", "unexpected status"),
            ProbeOutcome::UnexpectedBody => t("正文不符", "unexpected body"),
            ProbeOutcome::BodyLimit => t("正文过大", "body too large"),
            ProbeOutcome::InvalidTarget => t("地址无效", "invalid target"),
        };
        let status = probe
            .status
            .map(|code| format!("HTTP {code} "))
            .unwrap_or_default();
        lines.push(format!(
            "{name} {status}{outcome} ({} ms)",
            probe.elapsed_ms
        ));
    }
    lines
}

pub(crate) fn dns_result(probe: &DnsProbeObservation, en: bool) -> String {
    let t = |zh: &'static str, english: &'static str| if en { english } else { zh };
    let result = match probe.result {
        DnsProbeResult::Ok => t("正常", "OK"),
        DnsProbeResult::Timeout => t("超时", "timeout"),
        DnsProbeResult::Empty => t("未返回地址", "no addresses"),
        DnsProbeResult::LookupFailed => t("解析失败", "lookup failed"),
    };
    format!("DNS {result} ({} ms)", probe.elapsed_ms)
}

// Persist only the observations from this check. A custom URL, expected
// response body, DNS answers and local/remote IPs can contain private data.
pub(crate) fn degraded_event(
    settings: &Settings,
    health: &HealthStatus,
) -> (String, serde_json::Value) {
    let en = settings.language == "en";
    let t = |zh: &'static str, english: &'static str| if en { english } else { zh };
    let mut lines = web_results(settings, health, en);
    let probes = &health.health_probes;
    if probes.is_empty() {
        lines.push(t("缺少站点检测结果", "Site results missing").into());
    }
    let dns = health.dns_probe.as_ref().map(|probe| {
        lines.push(dns_result(probe,en));
        serde_json::json!({"result":probe.result, "elapsed_ms":probe.elapsed_ms, "address_count":probe.addresses})
    });
    let ipv6 = match health.ipv6_status {
        Ipv6Status::Normal | Ipv6Status::GlobalNotPreferred => t("可用", "available"),
        Ipv6Status::Disabled => t("已停用", "disabled"),
        Ipv6Status::LinkLocalOnly => t("仅本地链路", "link-local only"),
        Ipv6Status::GlobalUnreachable => t("未连通", "unreachable"),
        Ipv6Status::Unknown => t("待确认", "unconfirmed"),
    };
    lines.push(format!("IPv6 {ipv6}"));
    if let Some(probe) = health.ipv6_probes.iter().find(|p| p.failure.is_some()) {
        let result = crate::diagnostics::probe_result(probe, en);
        lines.push(format!("IPv6 #{} · {result}", probe.target));
    }
    let common = probes
        .first()
        .map(|p| p.outcome)
        .filter(|first| probes.iter().all(|p| p.outcome == *first));
    let message = format!(
        "{}{}{}",
        t("校园网已登录。", "Signed in. "),
        lines.join(t("。", ". ")),
        t("。", ".")
    );
    (
        message,
        serde_json::json!({
            "checked_at": health.checked_at, "common_outcome": common,
            "probes": probes, "dns": dns, "ipv6_status": health.ipv6_status,
            "ipv6_checked_at": health.ipv6_checked_at,
            "ipv6_probes": health.redacted().ipv6_probes,
            "internet": health.internet, "dns_health": health.dns, "ipv6_health": health.ipv6,
        }),
    )
}

pub(crate) async fn run_ipv6(
    settings: &Settings,
    interface: Option<&NetworkInterface>,
    interfaces: &[NetworkInterface],
    health: &mut HealthStatus,
) {
    health.ipv6_probes = ipv6_observations(settings).await;
    health.ipv6_checked_at = Some(now_secs());
    update_ipv6_status(health, interface, interfaces, &settings.language);
}

pub(crate) fn update_ipv6_status(
    health: &mut HealthStatus,
    interface: Option<&NetworkInterface>,
    interfaces: &[NetworkInterface],
    language: &str,
) {
    let addresses = interface
        .into_iter()
        .chain(interfaces.iter().filter(|_| interface.is_none()))
        .filter(|adapter| adapter.up && adapter.ipv6_enabled != Some(false))
        .flat_map(|adapter| adapter.ipv6.iter().copied());
    health.local_ipv6 = addresses
        .clone()
        .find(|address| is_cernet_ipv6(*address))
        .or_else(|| addresses.clone().find(|address| is_public_ipv6(*address)))
        .or_else(|| addresses.into_iter().find(Ipv6Addr::is_unique_local));
    health.public_ipv6 = health.confirmed_ipv6();
    health.ipv6_status = match interface {
        Some(i) if i.ipv6_enabled == Some(false) => Ipv6Status::Disabled,
        Some(i) if !i.ipv6.is_empty() && i.ipv6.iter().all(Ipv6Addr::is_unicast_link_local) => {
            Ipv6Status::LinkLocalOnly
        }
        _ => Ipv6Status::Unknown,
    };
    health.ipv6_status = health.observed_ipv6_status();
    health.ipv6 = match health.ipv6_status {
        Ipv6Status::Normal | Ipv6Status::GlobalNotPreferred => Health::Healthy,
        Ipv6Status::LinkLocalOnly | Ipv6Status::GlobalUnreachable => Health::Unavailable,
        Ipv6Status::Unknown | Ipv6Status::Disabled => Health::Unknown,
    };
    // The system resolver may filter IPv6-only answers when every
    // local global address is deprecated. Preserve per-probe results.
    if let Some(adapter) = interface.filter(|a| a.up && a.ipv6_enabled == Some(true)) {
        let mut global = adapter
            .ipv6_details
            .iter()
            .filter(|ip| ip.is_global())
            .peekable();
        if !matches!(
            health.ipv6_status,
            Ipv6Status::Normal | Ipv6Status::GlobalNotPreferred
        ) && health.connectivity_ipv6_probes().any(|p| p.attempted > 0)
            && global.peek().is_some()
            && global.all(|a| {
                a.state == bitnet_core::Ipv6AddressState::Deprecated
                    || a.preferred_lifetime == bitnet_core::Ipv6Lifetime::Seconds(0)
            })
            && adapter
                .ipv6
                .iter()
                .filter(|ip| is_public_ipv6(**ip))
                .all(|ip| adapter.ipv6_details.iter().any(|a| a.address == *ip))
        {
            health.ipv6_detail = localized(language, "所选网卡的公网 IPv6 地址均已弃用，请检查地址来源和有效期", "All public IPv6 addresses on this adapter are deprecated. Check their origins and lifetimes.");
            return;
        }
    }
    let (zh, en) = match health.ipv6_status {
        Ipv6Status::Normal if health.public_ipv6.is_some() => (
            "检测站点返回了公网 IPv6 地址",
            "A probe returned a public IPv6 address",
        ),
        Ipv6Status::Normal => (
            "已通过 IPv6 地址直连检测站点",
            "Reached the probe site directly over IPv6",
        ),
        Ipv6Status::GlobalNotPreferred => (
            "IPv6 可用，双栈站点回显了 IPv4",
            "IPv6 works. The dual-stack site reported IPv4.",
        ),
        Ipv6Status::GlobalUnreachable => (
            "未能连接到公网 IPv6 检测站点",
            "Could not reach a public IPv6 probe target",
        ),
        Ipv6Status::Disabled => (
            "所选网卡已关闭 IPv6",
            "IPv6 is disabled on the selected adapter",
        ),
        Ipv6Status::LinkLocalOnly => (
            "所选网卡只有链路本地 IPv6 地址",
            "The selected adapter has only link-local IPv6 addresses",
        ),
        Ipv6Status::Unknown if health.connectivity_ipv6_probes().next().is_none() => (
            "尚未测试公网 IPv6 连接",
            "Public IPv6 connectivity has not been tested",
        ),
        Ipv6Status::Unknown
            if health
                .connectivity_ipv6_probes()
                .any(|p| p.non_public_target) =>
        {
            (
                "有检测地址不可用，详情见各站点结果",
                "A probe address was unusable. See the site results.",
            )
        }
        Ipv6Status::Unknown => (
            "未测到有效的公网 IPv6 回显",
            "No valid public IPv6 echo received",
        ),
    };
    health.ipv6_detail = localized(language, zh, en);
}

fn localized(language: &str, zh: &str, en: &str) -> Option<String> {
    Some(if language == "zh-CN" { zh } else { en }.to_owned())
}

async fn http_probe(
    client: Option<&reqwest::Client>,
    index: usize,
    target: &HealthTarget,
    interface: Option<&NetworkInterface>,
) -> HealthProbeObservation {
    let started = Instant::now();
    let expect = match &target.expect {
        HealthExpect::AnySuccess => HealthProbeExpectation::AnySuccess,
        HealthExpect::Status(code) => HealthProbeExpectation::Status(*code),
        HealthExpect::BodyEquals(_) => HealthProbeExpectation::BodyEquals,
        HealthExpect::BodyContains(_) => HealthProbeExpectation::BodyContains,
    };
    let mut observation = HealthProbeObservation {
        target: index,
        expect,
        outcome: ProbeOutcome::InvalidTarget,
        status: None,
        body_match: None,
        used_ipv6: None,
        on_selected_interface: None,
        elapsed_ms: 0,
    };
    if let Ok(url) = target.parsed_url() {
        if let Some(client) = client {
            observe_http(client, url, &target.expect, interface, &mut observation).await;
        } else {
            observation.outcome = ProbeOutcome::RequestFailed;
        }
    }
    observation.elapsed_ms = elapsed_ms(started);
    observation
}

async fn observe_http(
    client: &reqwest::Client,
    url: url::Url,
    expect: &HealthExpect,
    interface: Option<&NetworkInterface>,
    observation: &mut HealthProbeObservation,
) {
    let mut response = match client.get(url).send().await {
        Ok(response) => response,
        Err(error) => {
            observation.outcome = request_outcome(error);
            return;
        }
    };
    let status = response.status();
    observation.status = Some(status.as_u16());
    if let Some(info) = response.extensions().get::<HttpInfo>() {
        let remote_address = info.remote_addr().ip().to_canonical();
        let local_address = info.local_addr().ip().to_canonical();
        observation.used_ipv6 = Some(remote_address.is_ipv6());
        observation.on_selected_interface = interface.map(|interface| match local_address {
            IpAddr::V4(address) => interface.ipv4.contains(&address),
            IpAddr::V6(address) => {
                interface.ipv6.contains(&address)
                    && is_public_ipv6(address)
                    && matches!(remote_address, IpAddr::V6(remote) if is_public_ipv6(remote))
            }
        });
    }
    let success = match expect {
        HealthExpect::AnySuccess => status.is_success(),
        HealthExpect::Status(expected) => *expected == status.as_u16(),
        _ => {
            if !status.is_success() {
                observation.outcome = ProbeOutcome::UnexpectedStatus;
                return;
            }
            match observe_body(&mut response, expect).await {
                Ok(matched) => observation.body_match = Some(matched),
                Err(outcome) => {
                    observation.outcome = outcome;
                    return;
                }
            }
            observation.outcome = if observation.body_match == Some(true) {
                ProbeOutcome::Match
            } else {
                ProbeOutcome::UnexpectedBody
            };
            return;
        }
    };
    observation.outcome = if success {
        ProbeOutcome::Match
    } else {
        ProbeOutcome::UnexpectedStatus
    };
}

async fn observe_body(
    response: &mut reqwest::Response,
    expect: &HealthExpect,
) -> Result<bool, ProbeOutcome> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(request_outcome)? {
        let previous_len = body.len();
        let admitted = chunk.len().min(BODY_LIMIT - previous_len);
        body.extend_from_slice(&chunk[..admitted]);
        match expect {
            HealthExpect::BodyEquals(expected) if !expected.as_bytes().starts_with(&body) => {
                return Ok(false);
            }
            HealthExpect::BodyContains(expected)
                if !expected.is_empty()
                    && body[previous_len.saturating_sub(expected.len() - 1)..]
                        .windows(expected.len())
                        .any(|window| window == expected.as_bytes()) =>
            {
                return Ok(true);
            }
            _ => {}
        }
        if admitted < chunk.len() {
            return Err(ProbeOutcome::BodyLimit);
        }
    }
    Ok(matches!(expect, HealthExpect::BodyEquals(expected) if body == expected.as_bytes()))
}

fn request_outcome(error: reqwest::Error) -> ProbeOutcome {
    if error.is_timeout() {
        ProbeOutcome::Timeout
    } else {
        ProbeOutcome::RequestFailed
    }
}

async fn dns_probe() -> DnsProbeObservation {
    let started = Instant::now();
    let (result, resolved_addresses) =
        match time::timeout(Duration::from_secs(3), net::lookup_host((DNS_HOST, 80))).await {
            Ok(Ok(addresses)) => {
                let addresses: Vec<_> = addresses
                    .map(|address| address.ip())
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .take(16)
                    .collect();
                let result = if addresses.is_empty() {
                    DnsProbeResult::Empty
                } else {
                    DnsProbeResult::Ok
                };
                (result, addresses)
            }
            Ok(Err(_)) => (DnsProbeResult::LookupFailed, Vec::new()),
            Err(_) => (DnsProbeResult::Timeout, Vec::new()),
        };
    DnsProbeObservation {
        host: DNS_HOST.to_owned(),
        result,
        addresses: resolved_addresses.len(),
        resolved_addresses,
        elapsed_ms: elapsed_ms(started),
    }
}

struct Ipv6Target {
    index: usize,
    url: url::Url,
    kind: Ipv6ProbeKind,
    /// Stable identifier of the configured education-network probe.
    probe_id: Option<String>,
}

fn ipv6_probe_targets(settings: &Settings) -> Vec<Ipv6Target> {
    let mut targets = Vec::new();
    let mut detailed = false;
    for (index, configured) in settings.ipv6_targets.iter().enumerate() {
        let Ok(url) = parse_ipv6_target(configured) else {
            continue;
        };
        let is_test_ipv6 = url
            .host_str()
            .is_some_and(|host| host.ends_with(".test-ipv6.com"))
            && url.path().trim_end_matches('/') == "/ip";
        targets.push(Ipv6Target {
            index: index + 1,
            url: url.clone(),
            kind: if is_test_ipv6 {
                Ipv6ProbeKind::TestIpv6
            } else {
                Ipv6ProbeKind::Address
            },
            probe_id: None,
        });
        if is_test_ipv6 && !detailed {
            detailed = true;
            let mut large_packet = url.clone();
            let parameters: Vec<_> = url
                .query_pairs()
                .into_owned()
                .filter(|(key, _)| key != "size" && key != "fill")
                .collect();
            large_packet
                .query_pairs_mut()
                .clear()
                .extend_pairs(parameters)
                .append_pair("size", "1600");
            targets.push(Ipv6Target {
                index: index + 1,
                url: large_packet,
                kind: Ipv6ProbeKind::LargePacket,
                probe_id: None,
            });
            targets.push(Ipv6Target {
                index: index + 1,
                url: url::Url::parse("http://ds.test-ipv6.com/ip/?callback=cb")
                    .expect("fixed dual stack URL"),
                kind: Ipv6ProbeKind::DualStack,
                probe_id: None,
            });
        }
    }
    for (index, probe) in settings.education_probes.iter().enumerate() {
        let Ok(url) = parse_ipv6_target(&probe.url) else {
            continue;
        };
        targets.push(Ipv6Target {
            index: index + 1,
            url,
            kind: Ipv6ProbeKind::Education,
            probe_id: Some(probe.id.clone()),
        });
    }
    targets
}

fn client(timeout: Duration) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let target = attempt.url();
            if attempt.previous().len() == 1
                && same_host_https_upgrade(&attempt.previous()[0], target)
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .timeout(timeout)
        .user_agent(concat!("BitNet/", env!("CARGO_PKG_VERSION")))
}

fn same_host_https_upgrade(source: &url::Url, target: &url::Url) -> bool {
    source.scheme() == "http"
        && target.scheme() == "https"
        && source.host() == target.host()
        && source.port().is_none()
        && target.port().is_none()
        && target.username().is_empty()
        && target.password().is_none()
}

async fn ipv6_observations(settings: &Settings) -> Vec<Ipv6ProbeObservation> {
    let timeout = Duration::from_secs(settings.request_timeout_secs.min(8));
    join_all(
        ipv6_probe_targets(settings)
            .iter()
            .map(|target| ipv6_probe(target, timeout)),
    )
    .await
}

#[derive(Default)]
struct ProviderResponse {
    status: Option<u16>,
    bytes_read: u64,
    expected_bytes: Option<u64>,
    reported: Option<IpAddr>,
    echo: Option<Ipv6EchoKind>,
    local_address: Option<IpAddr>,
    peer_address: Option<IpAddr>,
    literal_https_reachable: bool,
}

impl ProviderResponse {
    fn failure(&self, category: Failure) -> (Ipv6ProbeFailure, ProbeOutcome) {
        let stage = match category {
            Failure::LookupFailed => ProbeStage::Dns,
            Failure::NoDestination => ProbeStage::Destination,
            Failure::UnexpectedStatus => ProbeStage::Status,
            Failure::UnexpectedBody | Failure::Challenge | Failure::PacketTooSmall => {
                ProbeStage::Validate
            }
            _ if self.status.is_some() => ProbeStage::ReadBody,
            _ => ProbeStage::Request,
        };
        let outcome = match category {
            Failure::Timeout => ProbeOutcome::Timeout,
            Failure::UnexpectedStatus => ProbeOutcome::UnexpectedStatus,
            Failure::UnexpectedBody | Failure::Challenge | Failure::PacketTooSmall => {
                ProbeOutcome::UnexpectedBody
            }
            Failure::BodyLimit => ProbeOutcome::BodyLimit,
            _ => ProbeOutcome::RequestFailed,
        };
        let read_body = matches!(stage, ProbeStage::ReadBody | ProbeStage::Validate);
        (
            Ipv6ProbeFailure {
                stage,
                category,
                bytes_read: read_body.then_some(self.bytes_read),
                expected_bytes: self.expected_bytes,
            },
            outcome,
        )
    }

    fn finish(self, observation: &mut Ipv6ProbeObservation, result: Result<(), Failure>) {
        let outcome = match result {
            Ok(()) => ProbeOutcome::Match,
            Err(category) => {
                let (mut failure, outcome) = self.failure(category);
                if observation.attempted == 0 && category == Failure::Timeout {
                    failure.stage = ProbeStage::Dns;
                    observation.dns_result = Some(DnsProbeResult::Timeout);
                }
                observation.failure = Some(failure);
                outcome
            }
        };
        observation.status = self.status;
        observation.timed_out = outcome == ProbeOutcome::Timeout;
        if observation.attempted > 0 || observation.timed_out {
            observation.outcome = Some(outcome);
        }
        observation.echo = if observation.timed_out {
            Some(Ipv6EchoKind::Timeout)
        } else {
            self.echo
        };
        observation.local_address = self.local_address;
        observation.peer_address = self.peer_address;
        observation.local_is_v6 = self.local_address.map(|ip| ip.is_ipv6());
        observation.reported_ipv4 = matches!(self.reported, Some(IpAddr::V4(_)));
        observation.literal_https_reachable = self.literal_https_reachable;
        observation.succeeded = usize::from(outcome == ProbeOutcome::Match);
        observation.reported_address = match self.reported {
            Some(IpAddr::V6(address)) if is_public_ipv6(address) => Some(address),
            _ => None,
        };
    }

    fn transport_failure(&self, error: &reqwest::Error) -> Failure {
        use std::{error::Error, io::ErrorKind};
        if error.is_timeout() {
            return Failure::Timeout;
        }
        let mut cause = error.source();
        while let Some(err) = cause {
            if let Some(io) = err.downcast_ref::<std::io::Error>() {
                match io.kind() {
                    ErrorKind::ConnectionRefused => return Failure::ConnectionRefused,
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted => {
                        return Failure::ConnectionReset
                    }
                    ErrorKind::UnexpectedEof if self.status.is_some() => {
                        return Failure::IncompleteBody
                    }
                    _ => {}
                }
            }
            cause = err.source();
        }
        if self.expected_bytes.is_some_and(|n| self.bytes_read < n) {
            Failure::IncompleteBody
        } else if self.status.is_some() {
            Failure::ReadFailed
        } else if error.is_connect() {
            Failure::Connect
        } else {
            Failure::Request
        }
    }
}

async fn provider_request(
    client: reqwest::ClientBuilder,
    url: url::Url,
    probe: Ipv6ProbeKind,
    result: &mut ProviderResponse,
) -> Result<(), Failure> {
    let client = client.build().map_err(|_| Failure::ClientSetup)?;
    let callback = url
        .query_pairs()
        .find(|(key, _)| key == "callback")
        .map(|(_, value)| value.into_owned());
    let direct_https = url.as_str() == DNS_FREE_IPV6_TARGET;
    let mut request = client.get(url);
    if direct_https {
        request = request.header(reqwest::header::ACCEPT, "application/dns-message");
    }
    let mut response = request
        .send()
        .await
        .map_err(|error| result.transport_failure(&error))?;
    result.status = Some(response.status().as_u16());
    if let Some(info) = response.extensions().get::<HttpInfo>() {
        result.local_address = Some(info.local_addr().ip().to_canonical());
        result.peer_address = Some(info.remote_addr().ip().to_canonical());
    }
    if !response.status().is_success() {
        return Err(Failure::UnexpectedStatus);
    }
    result.expected_bytes = response.content_length();
    let dns_response = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .is_some_and(|header| header == "application/dns-message");
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| result.transport_failure(&e))?
    {
        result.bytes_read += chunk.len() as u64;
        if result.bytes_read > BODY_LIMIT as u64 {
            return Err(Failure::BodyLimit);
        }
        body.extend_from_slice(&chunk);
    }
    if direct_https {
        if dns_response && has_dns_reply_header(&body) {
            result.literal_https_reachable = true;
            return Ok(());
        }
        return Err(Failure::UnexpectedBody);
    }
    let reply = classify_echo(&body, callback.as_deref());
    result.echo = Some(reply.kind());
    result.reported = reply.address();
    if probe == Ipv6ProbeKind::Education {
        // A reachable measurement point is evidence on its own, but a challenge
        // page is not: it proves only that a gate answered.
        if reply.kind() == Ipv6EchoKind::Challenge {
            return Err(Failure::Challenge);
        }
        return Ok(());
    }
    let accepted = match probe {
        Ipv6ProbeKind::DualStack => {
            matches!(reply, EchoReply::Public(_))
                || matches!(reply, EchoReply::NonPublic(IpAddr::V4(_)))
        }
        _ => matches!(reply, EchoReply::Public(_)),
    };
    if !accepted {
        return Err(if reply.kind() == Ipv6EchoKind::Challenge {
            Failure::Challenge
        } else {
            Failure::UnexpectedBody
        });
    }
    if probe == Ipv6ProbeKind::LargePacket && body.len() < 1280 {
        return Err(Failure::PacketTooSmall);
    }
    Ok(())
}

fn has_dns_reply_header(body: &[u8]) -> bool {
    // A response to the fixed RFC 8484 GET uses the request's zero ID and sets QR.
    body.len() >= 12 && body[..2] == [0, 0] && body[2] & 0x80 != 0
}

/// What an echo endpoint's body contained. Only `Public` proves a public IPv6
/// address, and a challenge page is never treated as one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EchoReply {
    Public(Ipv6Addr),
    NonPublic(IpAddr),
    Truncated,
    Invalid,
    Challenge,
}

impl EchoReply {
    fn kind(self) -> Ipv6EchoKind {
        match self {
            Self::Public(_) => Ipv6EchoKind::PublicAddress,
            Self::NonPublic(_) => Ipv6EchoKind::NonPublicAddress,
            Self::Truncated => Ipv6EchoKind::Truncated,
            Self::Invalid => Ipv6EchoKind::Invalid,
            Self::Challenge => Ipv6EchoKind::Challenge,
        }
    }

    fn address(self) -> Option<IpAddr> {
        match self {
            Self::Public(address) => Some(IpAddr::V6(address)),
            Self::NonPublic(address) => Some(address),
            Self::Truncated | Self::Invalid | Self::Challenge => None,
        }
    }
}

fn classify_echo(body: &[u8], callback: Option<&str>) -> EchoReply {
    let Ok(text) = std::str::from_utf8(body) else {
        return EchoReply::Invalid;
    };
    let text = text.trim().trim_start_matches('\u{feff}');
    if text.is_empty() {
        return EchoReply::Invalid;
    }
    if let Some(reply) = classify_echo_text(text) {
        return reply;
    }
    // Test IPv6's endpoint returns JSONP. Only the JSON payload is parsed as data.
    let json = match callback
        .and_then(|name| text.strip_prefix(name))
        .and_then(|rest| rest.strip_prefix('('))
    {
        Some(payload) => payload
            .strip_suffix(");")
            .or_else(|| payload.strip_suffix(')'))
            .unwrap_or_default(),
        None => text,
    }
    .trim();
    if let Ok(reply) = serde_json::from_str::<serde_json::Value>(json) {
        let value = ["processedString", "ip"]
            .iter()
            .find_map(|key| reply.get(*key).and_then(serde_json::Value::as_str));
        return value
            .and_then(classify_echo_text)
            .unwrap_or(EchoReply::Invalid);
    }
    if looks_like_challenge(text) {
        EchoReply::Challenge
    } else if looks_truncated(text, json) {
        EchoReply::Truncated
    } else {
        EchoReply::Invalid
    }
}

/// Classifies a single plain token. `None` means the text is not an address at
/// all, so the caller can look for JSON or a challenge page instead.
fn classify_echo_text(value: &str) -> Option<EchoReply> {
    // Providers decorate the address with extra prose such as "… (CERNET)";
    // the address must still be the leading, complete token.
    let token = value.split_whitespace().next().unwrap_or_default();
    let token = token.split('%').next().unwrap_or_default();
    if let Ok(address) = token.parse::<IpAddr>() {
        return Some(match address {
            IpAddr::V6(address) if is_public_ipv6(address) => EchoReply::Public(address),
            address => EchoReply::NonPublic(address),
        });
    }
    (!token.is_empty() && looks_like_address_prefix(token)).then_some(EchoReply::Truncated)
}

/// An address-shaped fragment: hex digits and colons, and no complete address.
fn looks_like_address_prefix(token: &str) -> bool {
    token.contains(':')
        && token
            .chars()
            .all(|character| character.is_ascii_hexdigit() || matches!(character, ':' | '.'))
}

fn looks_like_challenge(text: &str) -> bool {
    const MARKERS: [&str; 9] = [
        "captcha",
        "recaptcha",
        "cf_chl",
        "cf-chl",
        "challenge-platform",
        "just a moment",
        "checking your browser",
        "enable javascript",
        "turnstile",
    ];
    let lower = text.to_ascii_lowercase();
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// Whether the body stopped before the payload its opening delimiter announced.
fn looks_truncated(text: &str, json: &str) -> bool {
    let unclosed = |value: &str| {
        (value.starts_with('{') || value.starts_with('['))
            && !(value.ends_with('}') || value.ends_with(']'))
    };
    unclosed(json) || (text.contains('(') && !text.trim_end().ends_with(')'))
}

fn probe_destinations(answers: &[IpAddr], from_dns: bool) -> Vec<SocketAddr> {
    answers
        .iter()
        .copied()
        .filter(|ip| match ip.to_canonical() {
            IpAddr::V6(ip) => is_public_ipv6(ip) || (from_dns && ip.is_unique_local()),
            IpAddr::V4(ip) => {
                from_dns
                    && !ip.is_unspecified()
                    && !ip.is_loopback()
                    && !ip.is_link_local()
                    && !ip.is_multicast()
                    && !ip.is_broadcast()
            }
        })
        // Let the system route fake IPs. The probe validates the site's response separately.
        // A port of zero leaves HTTP(S) port selection to the client.
        .map(|ip| SocketAddr::new(ip, 0))
        .collect()
}

async fn ipv6_probe(target: &Ipv6Target, timeout: Duration) -> Ipv6ProbeObservation {
    let started = Instant::now();
    let mut observation = Ipv6ProbeObservation {
        target: target.index,
        kind: target.kind,
        probe_id: target.probe_id.clone(),
        ..Default::default()
    };
    // Keep partial progress outside the future. The overall deadline can
    // expire after headers and several body chunks have already arrived.
    let mut response = ProviderResponse::default();
    let work = async {
        let host = target.url.host().expect("validated URL");
        let from_dns = matches!(host, url::Host::Domain(_));
        let answers = match host {
            url::Host::Ipv6(ip) => vec![IpAddr::V6(ip)],
            url::Host::Ipv4(_) => Vec::new(),
            url::Host::Domain(name) => match net::lookup_host((name, 0)).await {
                Ok(addresses) => {
                    let answers: Vec<_> = addresses.map(|a| a.ip()).collect();
                    observation.dns_result = Some(if answers.is_empty() {
                        DnsProbeResult::Empty
                    } else {
                        DnsProbeResult::Ok
                    });
                    answers
                }
                Err(_) => {
                    observation.dns_result = Some(DnsProbeResult::LookupFailed);
                    return Err(Failure::LookupFailed);
                }
            },
        };
        observation.addresses = Some(answers.len());
        observation
            .resolved_addresses
            .extend(answers.iter().take(8));
        let addresses = probe_destinations(&answers, from_dns);
        if addresses.is_empty() {
            observation.non_public_target = !answers.is_empty();
            return Err(Failure::NoDestination);
        }
        let mut builder = client(timeout);
        if let url::Host::Domain(name) = host {
            // Pin the checked destinations while leaving source and route selection to the OS.
            builder = builder.resolve_to_addrs(name, &addresses);
        }
        observation.attempted = 1;
        provider_request(builder, target.url.clone(), target.kind, &mut response).await
    };
    let result = time::timeout(timeout, work)
        .await
        .unwrap_or(Err(Failure::Timeout));
    response.finish(&mut observation, result);
    observation.elapsed_ms = elapsed_ms(started);
    observation
}

fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn deprecated_global_is_distinct_from_a_resolver_failure() {
        let mut adapter: NetworkInterface = serde_json::from_value(serde_json::json!({
            "id":"e", "name":"e", "index":1, "ipv4":[], "up":true, "wireless":false,
            "virtual_adapter":true, "ipv6_enabled":true, "ipv6":["2001:da8::1"],
            "ipv6_details":[{"address":"2001:da8::1", "state":"deprecated", "prefix_origin":"dhcp"}]
        }))
        .unwrap();
        let mut health: HealthStatus = serde_json::from_value(serde_json::json!({
            "internet":"unknown", "dns":"unknown", "ipv6":"unknown", "ipv6_checked_at":100,
            "ipv6_probes":[{"target":1, "kind":"test_ipv6", "attempted":1, "succeeded":0, "timed_out":false, "elapsed_ms":3}]
        })).unwrap();
        update_ipv6_status(&mut health, Some(&adapter), &[], "en");
        assert!(health
            .ipv6_detail
            .as_deref()
            .unwrap()
            .contains("deprecated"));
        adapter.ipv6_details[0].state = bitnet_core::Ipv6AddressState::Preferred;
        update_ipv6_status(&mut health, Some(&adapter), &[], "en");
        assert!(!health.ipv6_detail.unwrap().contains("deprecated"));
    }

    async fn http_fixture(
        expect: HealthExpect,
        raw_response: &'static [u8],
    ) -> HealthProbeObservation {
        let listener = net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            assert!(stream.read(&mut request).await.unwrap() > 0);
            stream.write_all(raw_response).await.unwrap();
        });
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let observation = http_probe(
            Some(&client),
            1,
            &HealthTarget {
                url: format!("http://{address}/?private=fixture"),
                expect,
            },
            None,
        )
        .await;
        server.await.unwrap();
        observation
    }

    #[tokio::test]
    async fn configured_body_and_status_expectations_use_direct_http_evidence() {
        let raw_body =
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nbody text";
        let observation = http_fixture(HealthExpect::BodyContains("text".into()), raw_body).await;
        assert_eq!(observation.outcome, ProbeOutcome::Match);
        assert_eq!(observation.status, Some(200));
        assert_eq!(observation.body_match, Some(true));
        assert_eq!(observation.used_ipv6, Some(false));
        let serialized = serde_json::to_string(&observation).unwrap();
        assert!(!serialized.contains("private="));
        assert!(!serialized.contains("text"));
        let observation = http_fixture(HealthExpect::BodyEquals("body".into()), raw_body).await;
        assert_eq!(observation.outcome, ProbeOutcome::UnexpectedBody);
        assert_eq!(observation.body_match, Some(false));

        let redirect = b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/unreachable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let observation = http_fixture(HealthExpect::Status(302), redirect).await;
        assert_eq!(observation.outcome, ProbeOutcome::Match);
        assert_eq!(observation.status, Some(302));
    }

    #[tokio::test]
    async fn incomplete_response_cannot_satisfy_exact_body_expectation() {
        let observation = http_fixture(
            HealthExpect::BodyEquals("body".into()),
            b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nbody",
        )
        .await;
        assert_eq!(observation.status, Some(200));
        assert_eq!(observation.body_match, None);
        assert_eq!(observation.outcome, ProbeOutcome::RequestFailed);
        let health = HealthStatus {
            health_probes: vec![observation],
            ..HealthStatus::default()
        };
        for (en, expected) in [
            (false, "HTTP 200 响应读取失败"),
            (true, "HTTP 200 response read failed"),
        ] {
            assert!(web_results(&Settings::default(), &health, en)[0].contains(expected));
        }
    }

    async fn partial_provider_reply(raw: String, keep_open: bool) -> Ipv6ProbeObservation {
        let listener = net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (release, done) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            assert!(stream.read(&mut request).await.unwrap() > 0);
            stream.write_all(raw.as_bytes()).await.unwrap();
            if keep_open {
                let _ = done.await;
            }
        });
        let url = url::Url::parse(&format!("http://{address}/secret-url?private=fixture")).unwrap();
        let mut response = ProviderResponse::default();
        let mut observation = Ipv6ProbeObservation {
            target: 1,
            attempted: 1,
            kind: Ipv6ProbeKind::Education,
            ..Default::default()
        };
        let result = time::timeout(
            Duration::from_secs(1),
            provider_request(
                client(Duration::from_secs(3)),
                url,
                observation.kind,
                &mut response,
            ),
        )
        .await
        .unwrap_or(Err(Failure::Timeout));
        response.finish(&mut observation, result);
        drop(release);
        server.await.unwrap();
        observation
    }

    #[tokio::test]
    async fn interrupted_body_preserves_headers_progress_and_safe_event_evidence() {
        use crate::diagnostics::{ipv6_probe_label, ipv6_read_progress};
        for (keep_open, category, outcome) in [
            (false, Failure::IncompleteBody, ProbeOutcome::RequestFailed),
            (true, Failure::Timeout, ProbeOutcome::Timeout),
        ] {
            let probe = partial_provider_reply(
                "HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nshhh".into(),
                keep_open,
            )
            .await;
            assert_eq!(probe.outcome, Some(outcome));
            assert_eq!(probe.status, Some(200));
            assert_eq!(probe.succeeded, 0);
            assert_eq!(probe.local_is_v6, Some(false));
            assert_eq!(
                probe.failure,
                Some(Ipv6ProbeFailure {
                    stage: ProbeStage::ReadBody,
                    category,
                    bytes_read: Some(4),
                    expected_bytes: Some(9),
                })
            );
            let mut snapshot = bitnet_core::Snapshot::new(bitnet_core::Scope::User);
            snapshot.health.ipv6_probes.push(probe.clone());
            for en in [false, true] {
                snapshot.settings.language = if en { "en" } else { "zh-CN" }.into();
                let (message, details) = degraded_event(&snapshot.settings, &snapshot.health);
                let saved = &details["ipv6_probes"][0];
                assert_eq!(saved["failure"]["stage"], "read_body");
                assert_eq!(saved["failure"]["bytes_read"], 4);
                assert_eq!(saved["failure"]["expected_bytes"], 9);
                for sensitive in ["secret-url", "private=", "127.0.0.1", "shhh"] {
                    assert!(!details.to_string().contains(sensitive));
                    assert!(!message.contains(sensitive));
                }
                let report = crate::diagnostics::collect_with_ipv6(
                    Some(snapshot.clone()),
                    en,
                    true,
                    None,
                    None,
                )
                .await;
                let progress = ipv6_read_progress(&probe, en).unwrap();
                assert!(progress.contains("4/9 B"));
                for fact in ["HTTP 200", ipv6_probe_label(&probe, en), &progress] {
                    assert!(message.contains(fact), "{fact}");
                    assert!(report.text.contains(fact), "{fact}");
                    assert!(report
                        .ipv6
                        .evidence
                        .iter()
                        .any(|(_, value)| value.contains(fact)));
                }
            }
        }
    }

    #[tokio::test]
    async fn provider_failures_distinguish_status_body_limit_and_challenge() {
        for (code, body, stage, category) in [
            (
                "403 Forbidden",
                "denied".to_owned(),
                ProbeStage::Status,
                Failure::UnexpectedStatus,
            ),
            (
                "200 OK",
                "a".repeat(BODY_LIMIT + 1),
                ProbeStage::ReadBody,
                Failure::BodyLimit,
            ),
            (
                "200 OK",
                "<html>captcha</html>".to_owned(),
                ProbeStage::Validate,
                Failure::Challenge,
            ),
        ] {
            let probe = partial_provider_reply(
                format!(
                    "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                ),
                false,
            )
            .await;
            let failure = probe.failure.unwrap();
            assert_eq!((failure.stage, failure.category), (stage, category));
            assert_eq!(probe.succeeded, 0);
            if stage == ProbeStage::Status {
                assert_eq!(failure.bytes_read, None);
            } else {
                assert_eq!(failure.bytes_read, Some(body.len() as u64));
            }
        }
    }

    #[test]
    fn older_observations_keep_status_without_inventing_read_lengths() {
        let old = serde_json::json!({"status":200,"outcome":"request_failed","target":1,
            "attempted":1,"succeeded":0,"timed_out":false,"elapsed_ms":26});
        let probe: Ipv6ProbeObservation = serde_json::from_value(old).unwrap();
        assert_eq!(
            crate::diagnostics::ipv6_probe_label(&probe, false),
            "响应读取失败"
        );
        assert!(crate::diagnostics::ipv6_read_progress(&probe, false).is_none());
        assert!(serde_json::to_value(&probe)
            .unwrap()
            .get("failure")
            .is_none());
    }

    async fn provider_fixture(
        bind: &str,
        body: &str,
        kind: Ipv6ProbeKind,
        path: &str,
    ) -> (ProviderResponse, ProbeOutcome) {
        let listener = net::TcpListener::bind(bind).await.unwrap();
        let address = listener.local_addr().unwrap();
        let raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            assert!(stream.read(&mut request).await.unwrap() > 0);
            stream.write_all(raw.as_bytes()).await.unwrap();
        });
        let url = url::Url::parse(&format!("http://{address}{path}")).unwrap();
        let mut response = ProviderResponse::default();
        let result =
            provider_request(client(Duration::from_secs(3)), url, kind, &mut response).await;
        server.await.unwrap();
        let outcome =
            result.map_or_else(|error| response.failure(error).1, |()| ProbeOutcome::Match);
        (response, outcome)
    }

    #[tokio::test]
    async fn ipv6_echo_over_system_route_accepts_public_address_and_large_packet() {
        let public: IpAddr = "2001:4860::1234".parse().unwrap();
        let (result, outcome) =
            provider_fixture("[::1]:0", "2001:4860::1234", Ipv6ProbeKind::Address, "/ip").await;
        assert!(result.local_address.is_some_and(|ip| ip.is_ipv6()));
        assert_eq!(result.reported, Some(public));
        assert_eq!(outcome, ProbeOutcome::Match);
        let reply = format!(
            r#"cb({{"ip":"2001:4860::1234","fill":"{}"}});"#,
            "a".repeat(1600)
        );
        let (result, outcome) = provider_fixture(
            "[::1]:0",
            &reply,
            Ipv6ProbeKind::LargePacket,
            "/ip/?callback=cb",
        )
        .await;
        assert_eq!(result.reported, Some(public));
        assert_eq!(outcome, ProbeOutcome::Match);
        for (body, path, kind) in [
            (
                r#"cb({"ip":"2001:4860::1234"});"#,
                "/ip/?callback=cb",
                Ipv6ProbeKind::LargePacket,
            ),
            ("fe80::1", "/ip", Ipv6ProbeKind::Address),
            ("fdfe:dcba:9876::1", "/ip", Ipv6ProbeKind::Address),
        ] {
            let (_, outcome) = provider_fixture("[::1]:0", body, kind, path).await;
            assert_eq!(outcome, ProbeOutcome::UnexpectedBody);
        }
    }

    #[test]
    fn literal_https_requires_a_dns_reply() {
        assert!(!has_dns_reply_header(b"<html>Sign in</html>"));
        assert!(!has_dns_reply_header(&[0; 12]));
        assert!(!has_dns_reply_header(&[0, 0, 0x80]));
        assert!(has_dns_reply_header(&[
            0, 0, 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0
        ]));
    }

    #[test]
    fn processed_string_echoes_are_parsed_strictly() {
        let public = "2001:da8:204::1".parse::<Ipv6Addr>().unwrap();
        let cases: [(&str, EchoReply); 12] = [
            (
                r#"{"processedString":"2001:da8:204::1","organization":"CERNET"}"#,
                EchoReply::Public(public),
            ),
            (
                r#"{"processedString":"2001:da8:204::1 (CERNET)"}"#,
                EchoReply::Public(public),
            ),
            (
                r#"{"processedString":"10.0.0.8 (Campus)"}"#,
                EchoReply::NonPublic("10.0.0.8".parse().unwrap()),
            ),
            (
                r#"{"processedString":"fdfe:dcba:9876::1"}"#,
                EchoReply::NonPublic("fdfe:dcba:9876::1".parse().unwrap()),
            ),
            (
                r#"{"processedString":"2001:da8:204"}"#,
                EchoReply::Truncated,
            ),
            (
                r#"{"processedString":"2001:da8:zzzz::1"}"#,
                EchoReply::Invalid,
            ),
            (r#"{"processedString":""}"#, EchoReply::Invalid),
            (
                r#"<!DOCTYPE html><html><head><title>Just a moment...</title></head></html>"#,
                EchoReply::Challenge,
            ),
            (r#"{"ip":"2001:da8:204::1""#, EchoReply::Truncated),
            ("2001:da8:204::1", EchoReply::Public(public)),
            (
                r#"cb({"processedString":"2001:da8:204::1"});"#,
                EchoReply::Public(public),
            ),
            ("", EchoReply::Invalid),
        ];
        for (body, expected) in cases {
            let callback = body.contains("cb(").then_some("cb");
            assert_eq!(classify_echo(body.as_bytes(), callback), expected, "{body}");
        }
    }

    #[tokio::test]
    async fn challenge_pages_and_truncated_echoes_are_not_success() {
        for (body, echo, education_outcome) in [
            (
                "<html><body>Checking your browser. Enable JavaScript.</body></html>",
                Ipv6EchoKind::Challenge,
                ProbeOutcome::UnexpectedBody,
            ),
            (
                r#"{"processedString":"2001:da8:204"}"#,
                Ipv6EchoKind::Truncated,
                ProbeOutcome::Match,
            ),
            (
                r#"{"processedString":"10.0.0.8"}"#,
                Ipv6EchoKind::NonPublicAddress,
                ProbeOutcome::Match,
            ),
        ] {
            for (kind, expected) in [
                (Ipv6ProbeKind::Address, ProbeOutcome::UnexpectedBody),
                (Ipv6ProbeKind::Education, education_outcome),
            ] {
                let (result, outcome) = provider_fixture("127.0.0.1:0", body, kind, "/ip").await;
                assert_eq!(result.echo, Some(echo), "{body} {kind:?}");
                assert_eq!(outcome, expected, "{body} {kind:?}");
                assert_eq!(
                    result.reported.is_some(),
                    echo == Ipv6EchoKind::NonPublicAddress
                );
            }
        }
    }

    #[tokio::test]
    async fn education_measurement_points_accept_any_page_but_not_a_challenge() {
        let (result, outcome) = provider_fixture(
            "127.0.0.1:0",
            "<!DOCTYPE html><html><body>CERNET</body></html>",
            Ipv6ProbeKind::Education,
            "/",
        )
        .await;
        assert_eq!(outcome, ProbeOutcome::Match);
        assert_eq!(result.echo, Some(Ipv6EchoKind::Invalid));
        assert_eq!(result.reported, None);

        let (result, outcome) = provider_fixture(
            "127.0.0.1:0",
            r#"{"processedString":"2001:da8:204::1"}"#,
            Ipv6ProbeKind::Education,
            "/ip",
        )
        .await;
        assert_eq!(outcome, ProbeOutcome::Match);
        assert_eq!(
            result.reported,
            Some("2001:da8:204::1".parse::<IpAddr>().unwrap())
        );
        assert_eq!(result.echo, Some(Ipv6EchoKind::PublicAddress));
    }

    #[tokio::test]
    async fn unusable_literals_are_skipped_before_connecting() {
        for (url, non_public, family_count) in [
            ("http://[fdfe:dcba:9876::10]/ip", true, 1),
            ("http://[::1]/ip", true, 1),
            ("http://127.0.0.1/ip", false, 0),
        ] {
            let observation = ipv6_probe(
                &Ipv6Target {
                    index: 1,
                    url: parse_ipv6_target(url).unwrap(),
                    kind: Ipv6ProbeKind::Address,
                    probe_id: None,
                },
                Duration::from_secs(1),
            )
            .await;
            assert_eq!(observation.non_public_target, non_public);
            assert_eq!(observation.attempted, 0);
            assert_eq!(observation.addresses, Some(family_count));
            assert!(observation.dns_result.is_none()); // Literal targets never use DNS.
            assert!(!observation.timed_out);
        }
    }

    #[test]
    fn dns_answers_keep_routable_fake_ips_for_site_requests() {
        let fake = "fdfe:dcba:9876::12".parse().unwrap();
        let global = "2606:4700:4700::1111".parse().unwrap();
        let fake_v4 = "198.18.0.18".parse().unwrap();
        let local = "::1".parse().unwrap();
        let link_local = "fe80::1".parse().unwrap();
        assert_eq!(
            probe_destinations(&[fake], true),
            [SocketAddr::new(fake, 0)]
        );
        assert_eq!(
            probe_destinations(&[fake, fake_v4, local, global, link_local], true),
            [fake, fake_v4, global].map(|ip| SocketAddr::new(ip, 0))
        );
    }

    #[tokio::test]
    async fn site_can_echo_ipv6_over_an_ipv4_proxy_socket() {
        let (result, outcome) = provider_fixture(
            "127.0.0.1:0",
            r#"cb({"ip":"2001:4860::1234"});"#,
            Ipv6ProbeKind::DualStack,
            "/ip/?callback=cb",
        )
        .await;
        assert!(result.local_address.is_some_and(|ip| ip.is_ipv4()));
        assert_eq!(result.reported, Some("2001:4860::1234".parse().unwrap()));
        assert_eq!(outcome, ProbeOutcome::Match);
    }

    #[test]
    fn only_successful_public_echo_proves_connectivity() {
        let mut interface: NetworkInterface = serde_json::from_value(serde_json::json!({
            "id": "fixture",
            "name": "Fixture",
            "index": 1,
            "ipv4": [],
            "up": true,
            "wireless": false,
            "virtual_adapter": false,
            "ipv6_enabled": false
        }))
        .unwrap();
        let mut health = HealthStatus::default();
        update_ipv6_status(
            &mut health,
            Some(&interface),
            std::slice::from_ref(&interface),
            "en",
        );
        assert_eq!(health.ipv6_status, Ipv6Status::Disabled);

        interface.ipv6_enabled = Some(true);
        interface.ipv6 = vec!["fe80::1".parse().unwrap()];
        update_ipv6_status(
            &mut health,
            Some(&interface),
            std::slice::from_ref(&interface),
            "en",
        );
        assert_eq!(health.ipv6_status, Ipv6Status::LinkLocalOnly);

        let cernet = "2001:da8::1".parse().unwrap();
        interface.ipv6.push(cernet);
        // The detected CERNET address can belong to another network adapter.
        update_ipv6_status(&mut health, None, std::slice::from_ref(&interface), "en");
        assert_eq!(health.ipv6_status, Ipv6Status::Unknown);
        assert_eq!(health.local_ipv6, Some(cernet));
        assert_eq!(health.public_ipv6, None);

        let outside_cernet = "2001:4860::1234".parse().unwrap();
        let provider = serde_json::from_value(serde_json::json!({
            "target": 1,
            "attempted": 1,
            "succeeded": 1,
            "elapsed_ms": 1,
            "timed_out": false,
            "reported_address": outside_cernet
        }))
        .unwrap();
        health.ipv6_probes = vec![provider];
        update_ipv6_status(
            &mut health,
            Some(&interface),
            std::slice::from_ref(&interface),
            "en",
        );
        assert_eq!(health.ipv6_status, Ipv6Status::Normal);
        assert_eq!(health.local_ipv6, Some(cernet));
        assert_eq!(health.public_ipv6, Some(outside_cernet));

        let private_address = "fd00::1234".parse().unwrap();
        interface.ipv6 = vec![private_address];
        update_ipv6_status(
            &mut health,
            Some(&interface),
            std::slice::from_ref(&interface),
            "en",
        );
        assert_eq!(health.ipv6_status, Ipv6Status::Normal);
        assert_eq!(health.local_ipv6, Some(private_address));
        assert_eq!(health.public_ipv6, Some(outside_cernet));

        health.ipv6_probes.clear();
        update_ipv6_status(
            &mut health,
            Some(&interface),
            std::slice::from_ref(&interface),
            "en",
        );
        assert_eq!(health.ipv6_status, Ipv6Status::Unknown);
    }

    #[test]
    fn dedicated_defaults_produce_ipv6_only_and_detailed_test_ipv6_probes() {
        let settings = Settings::default();
        let targets = ipv6_probe_targets(&settings);
        let echo_targets = &targets[..5];
        assert_eq!(
            echo_targets
                .iter()
                .map(|target| target.kind)
                .collect::<Vec<_>>(),
            [
                Ipv6ProbeKind::Address,
                Ipv6ProbeKind::TestIpv6,
                Ipv6ProbeKind::LargePacket,
                Ipv6ProbeKind::DualStack,
                Ipv6ProbeKind::Address
            ]
        );
        assert_eq!(echo_targets[2].index, 2);
        assert!(echo_targets[2]
            .url
            .query_pairs()
            .any(|(key, value)| key == "size" && value == "1600"));
        assert_eq!(echo_targets[3].url.host_str(), Some("ds.test-ipv6.com"));
        assert!(same_host_https_upgrade(
            &echo_targets[0].url,
            &url::Url::parse("https://api-ipv6.ip.sb/ip").unwrap()
        ));
        assert!(!same_host_https_upgrade(
            &echo_targets[0].url,
            &url::Url::parse("https://example.com/ip").unwrap()
        ));
        // The education group keeps its stable identifiers and stays informational.
        assert_eq!(
            targets[5..]
                .iter()
                .map(|target| (target.kind, target.probe_id.as_deref()))
                .collect::<Vec<_>>(),
            [
                (Ipv6ProbeKind::Education, Some("cernet")),
                (Ipv6ProbeKind::Education, Some("cernet2")),
                (Ipv6ProbeKind::Education, Some("fiti")),
            ]
        );
    }
}
