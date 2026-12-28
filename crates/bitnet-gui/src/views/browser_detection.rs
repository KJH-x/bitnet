use super::{
    badge_cell, health_badge_label, health_badge_role,
    panels::{probe_badge_width, probe_row},
    viewers, NARROW,
};
use crate::{design, App, BrowserDetectionScan, Message};
use bitnet_core::Health;
use bitnet_platform::browser_detection::{
    Browser, BrowserReport, Observation, ProbeStatus, ProfileSelection, ProxyMode, Report,
    SecureDnsMode, Source,
};
use iced::{
    widget::{button, column, text},
    Element, Length,
};
use std::{sync::LazyLock, time::UNIX_EPOCH};

static PREVIEW_REPORT: LazyLock<Report> = LazyLock::new(|| Report {
    system: vec![Observation {
        proxy: Some(ProxyMode::Direct),
        ..Observation::new(Source::SystemProxy, ProbeStatus::Observed)
    }],
    browsers: [Browser::Chrome, Browser::Firefox]
        .into_iter()
        .map(|browser| BrowserReport {
            browser,
            status: ProbeStatus::Observed,
            observations: vec![
                Observation {
                    proxy: Some(ProxyMode::System),
                    ..Observation::new(Source::Preferences, ProbeStatus::Observed)
                },
                Observation::new(Source::Runtime, ProbeStatus::NotTested),
                Observation::new(Source::TargetRequest, ProbeStatus::NotTested),
            ],
        })
        .collect(),
});

fn settings_read_counts(report: &Report) -> (usize, usize) {
    let mut readable = 0;
    let mut detected = 0;
    for browser in &report.browsers {
        if browser.status == ProbeStatus::Unsupported {
            continue;
        }
        let inputs = browser
            .observations
            .iter()
            .filter(|item| !matches!(item.source, Source::Runtime | Source::TargetRequest));
        let found = matches!(
            browser.status,
            ProbeStatus::Observed | ProbeStatus::PermissionDenied
        ) || inputs.clone().any(|item| {
            matches!(
                item.source,
                Source::Application
                    | Source::ProfileIndex
                    | Source::InstallIndex
                    | Source::LocalState
                    | Source::Preferences
                    | Source::UserPreferences
                    | Source::LaunchFlags
                    | Source::ProcessEnvironment
            ) && (matches!(item.status, ProbeStatus::Observed | ProbeStatus::Conflict)
                || item.modified.is_some()
                || item.profile.is_some())
        });
        if !found {
            continue;
        }
        detected += 1;
        let read = inputs.clone().any(|item| {
            !matches!(
                item.source,
                Source::Application | Source::ProfileIndex | Source::InstallIndex
            ) && (item.status == ProbeStatus::Observed
                || (item.status == ProbeStatus::Absent && item.modified.is_some()))
        });
        let incomplete = inputs.clone().any(|item| {
            matches!(
                item.status,
                ProbeStatus::PermissionDenied | ProbeStatus::Conflict | ProbeStatus::Stale // An empty, filtered command line is also reported as unknown.
            ) || (item.status == ProbeStatus::Unknown && item.source != Source::LaunchFlags)
        });
        readable += usize::from(read && !incomplete);
    }
    (readable, detected)
}

fn settings_read_health(readable: usize, detected: usize) -> Health {
    if detected == 0 {
        Health::Unknown
    } else if readable == detected {
        Health::Healthy
    } else if readable == 0 {
        Health::Unavailable
    } else {
        Health::Degraded
    }
}

impl App {
    fn browser_detection_current_report(&self) -> Option<&Report> {
        match &self.browser_detection_scan {
            BrowserDetectionScan::Complete(report) => Some(report),
            BrowserDetectionScan::Preview => Some(&PREVIEW_REPORT),
            _ => None,
        }
    }

    pub(super) fn browser_detection_entry(&self) -> Element<'_, Message> {
        let (count, health) = if let Some(report) = self.browser_detection_current_report() {
            let (readable, detected) = settings_read_counts(report);
            let health = settings_read_health(readable, detected);
            (format!("{readable}/{detected}"), health)
        } else {
            let health = if matches!(self.browser_detection_scan, BrowserDetectionScan::Failed) {
                Health::Unavailable
            } else {
                Health::Unknown
            };
            ("—".into(), health)
        };
        let caption = if matches!(self.browser_detection_scan, BrowserDetectionScan::Reading) {
            self.t("读取中", "Reading")
        } else {
            health_badge_label(&health, self.english())
        };
        let badge = button(badge_cell(
            caption,
            health_badge_role(&health),
            probe_badge_width(&health, self.english()),
        ))
        .padding(0)
        .on_press(Message::BrowserDetectionOpen(true))
        .style(design::bare_button)
        .into();
        probe_row(self.t("浏览器", "Browsers"), count, badge)
    }

    pub(super) fn browser_detection_refresh(&self) -> Element<'_, Message> {
        let reading = matches!(self.browser_detection_scan, BrowserDetectionScan::Reading);
        let caption = match self.browser_detection_scan {
            BrowserDetectionScan::Ready => self.t("读取配置", "Read settings"),
            BrowserDetectionScan::Reading => self.t("正在读取…", "Reading…"),
            _ => self.t("重新读取", "Read again"),
        };
        button(text(caption).size(design::get().typography.body))
            .on_press_maybe((!reading).then_some(Message::ReadBrowserDetection))
            .style(design::solid)
            .into()
    }

    pub(super) fn browser_detection_dialog(&self) -> Element<'_, Message> {
        let d = design::get();
        let description = self.t(
            "只读检查当前用户的浏览器代理、安全 DNS 和策略。浏览器一行的计数为成功读取配置的浏览器数与检出的浏览器数。",
            "Inspect browser proxy, secure DNS, and policies for this user. The Browsers row shows successful settings reads out of the browsers detected.",
        );
        let mut content = column![text(description)
            .size(d.typography.meta)
            .style(design::text_style(design::muted))]
        .spacing(d.space.md)
        .width(Length::Fill);
        if matches!(self.browser_detection_scan, BrowserDetectionScan::Failed) {
            content = content.push(
                text(self.t("读取配置失败，请重试。", "Settings read failed. Try again."))
                    .size(d.typography.body)
                    .style(design::text_style(design::warning)),
            );
        }
        if matches!(self.browser_detection_scan, BrowserDetectionScan::Preview) {
            content =
                content.push(text(self.t("模拟结果", "Simulated results")).size(d.typography.meta));
        }
        if let Some(report) = self.browser_detection_current_report() {
            content = content.push(self.browser_detection_report(report));
        }
        self.dialog(
            self.t("浏览器探测", "Browser detection"),
            content.into(),
            Message::BrowserDetectionOpen(false),
            NARROW,
            None,
        )
    }

    fn browser_detection_report(&self, report: &Report) -> Element<'_, Message> {
        let d = design::get();
        let (readable, detected) = settings_read_counts(report);
        let status = match settings_read_health(readable, detected) {
            Health::Unknown => self.t("未检测到浏览器", "No browsers detected"),
            Health::Unavailable => self.t("未能完整读取配置", "No complete settings reads"),
            Health::Degraded => self.t(
                "部分浏览器配置读取正常",
                "Some settings reads were incomplete",
            ),
            Health::Healthy => self.t("配置读取正常", "Settings read successfully"),
        };
        let mut content =
            column![text(format!("{status} · {readable}/{detected}")).size(d.typography.body)]
                .spacing(d.space.md)
                .width(Length::Fill);
        if !report.system.is_empty() {
            let system = column(
                report
                    .system
                    .iter()
                    .map(|entry| self.browser_observation(entry)),
            )
            .spacing(d.space.sm);
            content =
                content.push(self.group(self.t("系统配置", "System settings"), system.into()));
        }
        for browser in &report.browsers {
            let title = match browser.browser {
                Browser::Chrome => "Google Chrome",
                Browser::Edge => "Microsoft Edge",
                Browser::Chromium => "Chromium",
                Browser::Firefox => "Mozilla Firefox",
                Browser::Safari => "Safari",
            };
            let status = match browser.status {
                ProbeStatus::Observed => self.t("运行中", "Running"),
                status => self.browser_detection_status(status),
            };
            let observations = column![text(format!(
                "{} · {status}",
                self.t("进程状态", "Process status"),
            ))
            .size(d.typography.meta)
            .style(design::text_style(design::muted))]
            .extend(
                browser
                    .observations
                    .iter()
                    .map(|entry| self.browser_observation(entry)),
            )
            .spacing(d.space.sm);
            content = content.push(self.group(title, observations.into()));
        }
        if report.system.is_empty() && report.browsers.is_empty() {
            content = content.push(
                text(self.t("未发现可读取的配置。", "No readable settings found."))
                    .size(d.typography.body),
            );
        }
        content.into()
    }

    fn browser_observation(&self, observation: &Observation) -> Element<'_, Message> {
        let d = design::get();
        let source = match observation.source {
            Source::ProfileIndex => self.t("配置档案索引", "Profile index"),
            Source::InstallIndex => self.t("安装实例索引", "Install index"),
            Source::Application => self.t("应用程序", "Application"),
            Source::LocalState => self.t("全局配置文件", "Local State"),
            Source::Preferences => self.t("配置档案首选项", "Profile preferences"),
            Source::UserPreferences => self.t("用户覆盖设置", "User overrides"),
            Source::LaunchFlags => self.t("启动参数", "Launch flags"),
            Source::MachinePolicy => self.t("计算机策略", "Machine policy"),
            Source::UserPolicy => self.t("用户策略", "User policy"),
            Source::ManagedPolicy => self.t("受管策略", "Managed policy"),
            Source::RecommendedPolicy => self.t("建议策略", "Recommended policy"),
            Source::InstallationPolicy => self.t("安装实例策略", "Installation policy"),
            Source::SystemProxy => self.t("系统代理", "System proxy"),
            Source::SystemProxyRegistry => self.t("系统代理注册表", "System proxy registry"),
            Source::DesktopProxy => self.t("桌面环境代理", "Desktop proxy"),
            Source::ProcessEnvironment => self.t("进程环境变量", "Process environment"),
            Source::SystemDns => self.t("系统 DNS", "System DNS"),
            Source::Runtime => self.t("运行时有效设置", "Effective browser settings"),
            Source::TargetRequest => self.t("目标请求", "Target request"),
        };
        let status = self.browser_detection_status(observation.status);
        let heading = format!("{source} · {status}");
        let mut row = column![text(heading)
            .size(d.typography.body)
            .font(design::family_medium())]
        .spacing(d.space.xs)
        .width(Length::Fill);
        if let Some(version) = &observation.version {
            row = row.push(
                text(format!("{} · {version}", self.t("版本", "Version"))).size(d.typography.meta),
            );
        }
        if let Some(profile) = &observation.profile {
            let selection = match profile.selection {
                ProfileSelection::LaunchCandidate => self.t("启动候选", "Launch candidate"),
                ProfileSelection::LastUsed => self.t("最近使用记录", "Last used"),
                ProfileSelection::DefaultCandidate => self.t("默认候选", "Default candidate"),
                ProfileSelection::Candidate => self.t("候选", "Candidate"),
            };
            row = row.push(
                text(format!(
                    "{} {} · {selection}",
                    self.t("配置档案", "Profile"),
                    profile.index
                ))
                .size(d.typography.meta)
                .style(design::text_style(design::muted)),
            );
        }
        let mut settings = Vec::new();
        if let Some(mode) = observation.proxy {
            let value = match mode {
                ProxyMode::Direct => self.t("直连", "Direct"),
                ProxyMode::System => self.t("系统设置", "System settings"),
                ProxyMode::Manual => self.t("手动", "Manual"),
                ProxyMode::Pac => "PAC",
                ProxyMode::AutoDetect => self.t("自动发现", "Auto-detect"),
                ProxyMode::Unknown => self.t("未知", "Unknown"),
            };
            settings.push(format!("{} · {value}", self.t("代理", "Proxy")));
        }
        if let Some(mode) = observation.secure_dns {
            let value = match mode {
                SecureDnsMode::Off => self.t("关闭", "Off"),
                SecureDnsMode::Default => self.t("默认保护", "Default protection"),
                SecureDnsMode::Automatic => self.t("自动", "Automatic"),
                SecureDnsMode::Secure => self.t("安全模式", "Secure mode"),
                SecureDnsMode::First => self.t("优先使用加密 DNS", "Encrypted DNS first"),
                SecureDnsMode::Only => self.t("仅使用加密 DNS", "Encrypted DNS only"),
                SecureDnsMode::Unknown => self.t("未知", "Unknown"),
            };
            settings.push(format!("{} · {value}", self.t("安全 DNS", "Secure DNS")));
        }
        for (present, name) in [
            (
                observation.pac_configured,
                self.t("PAC 已配置", "PAC configured"),
            ),
            (
                observation.bypass_configured,
                self.t("代理例外已配置", "Bypass configured"),
            ),
            (
                observation.proxy_endpoint_configured,
                self.t("代理地址已配置", "Proxy endpoint configured"),
            ),
            (
                observation.dns_endpoint_configured,
                self.t("DNS 地址已配置", "DNS endpoint configured"),
            ),
        ] {
            if present {
                settings.push(name.into());
            }
        }
        if let Some(enabled) = observation.remote_dns {
            settings.push(
                if enabled {
                    self.t("代理 DNS 已开启", "Proxy DNS enabled")
                } else {
                    self.t("代理 DNS 已关闭", "Proxy DNS disabled")
                }
                .into(),
            );
        }
        if !settings.is_empty() {
            row = row.push(text(settings.join("  /  ")).size(d.typography.meta));
        }
        if let Some(modified) = observation
            .modified
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        {
            row = row.push(
                text(format!(
                    "{} · {}",
                    self.t("文件修改时间", "File modified"),
                    viewers::timestamp(modified.as_secs())
                ))
                .size(d.typography.meta)
                .style(design::text_style(design::muted)),
            );
        }
        row.into()
    }

    fn browser_detection_status(&self, status: ProbeStatus) -> &'static str {
        match status {
            ProbeStatus::Observed => self.t("已观察", "Observed"),
            ProbeStatus::Absent => self.t("未发现", "Absent"),
            ProbeStatus::NotRunning => self.t("未运行", "Not running"),
            ProbeStatus::PermissionDenied => self.t("权限受限", "Permission denied"),
            ProbeStatus::Unsupported => self.t("平台不支持", "Unsupported"),
            ProbeStatus::Unknown => self.t("未知", "Unknown"),
            ProbeStatus::Stale => self.t("记录较早", "Stale"),
            ProbeStatus::Conflict => self.t("来源冲突", "Conflicting observations"),
            ProbeStatus::NotTested => self.t("未测试", "Not tested"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    fn browser_status_distinguishes_missing_failed_partial_and_complete_reads() {
        assert_eq!(settings_read_health(0, 0), Health::Unknown);
        assert_eq!(settings_read_health(0, 2), Health::Unavailable);
        assert_eq!(settings_read_health(1, 2), Health::Degraded);
        assert_eq!(settings_read_health(2, 2), Health::Healthy);
    }

    #[test]
    fn browser_badge_counts_local_settings_reads() {
        assert_eq!(settings_read_counts(&Report::default()), (0, 0));
        assert_eq!(settings_read_counts(&PREVIEW_REPORT), (2, 2));

        let report = Report {
            system: Vec::new(),
            browsers: vec![
                BrowserReport {
                    browser: Browser::Chrome,
                    status: ProbeStatus::NotRunning,
                    observations: vec![Observation {
                        modified: Some(SystemTime::UNIX_EPOCH),
                        ..Observation::new(Source::Preferences, ProbeStatus::Absent)
                    }],
                },
                BrowserReport {
                    browser: Browser::Edge,
                    status: ProbeStatus::Observed,
                    observations: vec![
                        Observation::new(Source::Preferences, ProbeStatus::Observed),
                        Observation::new(Source::ManagedPolicy, ProbeStatus::Conflict),
                    ],
                },
                BrowserReport {
                    browser: Browser::Chromium,
                    status: ProbeStatus::Unknown,
                    observations: vec![
                        Observation::new(Source::ProfileIndex, ProbeStatus::Absent),
                        Observation::new(Source::MachinePolicy, ProbeStatus::Observed),
                    ],
                },
                BrowserReport {
                    browser: Browser::Firefox,
                    status: ProbeStatus::Observed,
                    observations: vec![
                        Observation::new(Source::Runtime, ProbeStatus::Observed),
                        Observation::new(Source::TargetRequest, ProbeStatus::Observed),
                    ],
                },
                BrowserReport {
                    browser: Browser::Safari,
                    status: ProbeStatus::Unsupported,
                    observations: Vec::new(),
                },
            ],
        };
        assert_eq!(settings_read_counts(&report), (1, 3));
    }
}
